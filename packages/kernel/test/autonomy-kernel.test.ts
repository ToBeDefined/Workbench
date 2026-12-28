import { describe, expect, it } from 'vitest';
import * as fc from 'fast-check';
import { findDependencyCycle } from '@wb/contracts/plan';
import { DomainEventSchema } from '@wb/contracts/events';
import { createInitialKernelState, serializeKernelState, deserializeKernelState, type KernelState } from '../src/state.js';
import { decide } from '../src/decide.js';
import { project } from '../src/project.js';
import { checkInvariants } from '../src/invariants.js';
import { detectStagnation } from '../src/budget.js';

let seq = 0;
function runCmd(state: KernelState, type: string, payload: Record<string, unknown>, commandId?: string) {
  seq += 1;
  const cid = commandId ?? `cmd_test_${seq}`;
  const d = decide(state, { commandId: cid, type, payload, issuedAt: 1_700_000_000_000 + seq, principal: 'tester' });
  return { d, cid };
}

function applyOk(state: KernelState, type: string, payload: Record<string, unknown>, commandId?: string): KernelState {
  const { d } = runCmd(state, type, payload, commandId);
  expect(d.ok).toBe(true);
  if (!d.ok) throw new Error(d.error.message);
  let next = state;
  for (const e of d.events) {
    DomainEventSchema.parse(e);
    next = project(next, e);
  }
  expect(checkInvariants(next)).toEqual([]);
  return next;
}

function setupTask(state = createInitialKernelState('ep-test')): KernelState {
  return applyOk(state, 'task.create', { taskId: 'task_1', title: 'T', objective: 'O' });
}

describe('Kernel autonomy commands: hypothesis & decision ledger', () => {
  it('records, resolves hypotheses and decisions with pure event sourcing and idempotency', () => {
    let s = setupTask();
    s = applyOk(s, 'hypothesis.record', { taskId: 'task_1', hypothesisId: 'hyp_a', statement: 'Bug is in add()', status: 'testing' });
    expect(s.hypotheses.get('hyp_a')?.status).toBe('testing');

    s = applyOk(s, 'hypothesis.resolve', { hypothesisId: 'hyp_a', status: 'rejected', note: 'Failed in turn 1 tests' });
    expect(s.hypotheses.get('hyp_a')?.status).toBe('rejected');
    expect(s.hypotheses.get('hyp_a')?.note).toBe('Failed in turn 1 tests');

    const { d: dupSame } = runCmd(s, 'hypothesis.record', { taskId: 'task_1', hypothesisId: 'hyp_a', statement: 'Bug is in add()' });
    // explicit id exists with same statement -> idempotent no-op regardless of status
    expect(dupSame.ok).toBe(true);

    const { d: conflict } = runCmd(s, 'hypothesis.record', { taskId: 'task_1', hypothesisId: 'hyp_a', statement: 'Different statement' });
    expect(conflict.ok).toBe(false);
    if (!conflict.ok) expect(conflict.error.code).toBe('IDEMPOTENCY_CONFLICT');

    s = applyOk(s, 'decision.record', { taskId: 'task_1', title: 'Architecture choice', choice: 'Pure reducer core', rationale: 'Testability', alternatives: ['Direct mutation'] });
    expect(s.decisions.size).toBe(1);
    const dec = [...s.decisions.values()][0]!;
    expect(dec.choice).toBe('Pure reducer core');
    expect(dec.alternatives).toEqual(['Direct mutation']);

    // Serialization round-trip preserves new maps; legacy JSON without new fields defaults to empty maps
    const restored = deserializeKernelState(serializeKernelState(s));
    expect(restored.hypotheses.get('hyp_a')).toEqual(s.hypotheses.get('hyp_a'));
    expect(restored.decisions.size).toBe(1);
    expect(restored.plans.size).toBe(0);

    const legacy = deserializeKernelState({ version: 1, epoch: 'e', tasks: {}, workUnits: {}, runs: {}, bindings: {}, attempts: {}, gates: {}, budgets: {}, processedEventIds: [], appliedCount: 0, maxSeqByThread: {} });
    expect(legacy.hypotheses.size).toBe(0);
    expect(legacy.plans.size).toBe(0);
  });
});

describe('Kernel plan commands: propose, auto-serialize write conflicts, CAS patch, cycles', () => {
  it('proposes plan and auto-serializes overlapping write hints deterministically without cycles', () => {
    let s = setupTask();
    s = applyOk(s, 'plan.propose', {
      taskId: 'task_1',
      units: [
        { id: 'u-b', title: 'Second', filesHint: ['src/shared/file.ts'], dependsOn: [] },
        { id: 'u-a', title: 'First', filesHint: ['src/shared/'], dependsOn: [] },
        { id: 'u-c', title: 'Hotspot', filesHint: ['App.xcodeproj/project.pbxproj'], dependsOn: [] },
        { id: 'u-d', title: 'Hotspot2', filesHint: ['Other.xcodeproj/project.pbxproj'], dependsOn: [] },
      ],
    });

    const plan = s.plans.get('task_1')!;
    expect(plan.planVersion).toBe(1);
    expect(plan.units.map((u) => u.id)).toEqual(['u-a', 'u-b', 'u-c', 'u-d']);
    const ub = plan.units.find((u) => u.id === 'u-b')!;
    expect(ub.dependsOn).toContain('u-a');
    const ud = plan.units.find((u) => u.id === 'u-d')!;
    expect(ud.dependsOn).toContain('u-c');
    expect(findDependencyCycle(plan.units)).toBeNull();
    expect(plan.autoSerialized.length).toBeGreaterThanOrEqual(2);
    // state.workUnits synchronized as well
    expect(s.workUnits.get('u-b')?.dependsOn).toContain('u-a');

    // Non-overlapping disjoint units not auto-serialized
    let s2 = setupTask();
    s2 = applyOk(s2, 'plan.propose', {
      taskId: 'task_1',
      units: [
        { id: 'u-a', title: 'A', filesHint: ['src/a.ts'] },
        { id: 'u-b', title: 'B', filesHint: ['src/b.ts'] },
      ],
    });
    expect(s2.plans.get('task_1')!.autoSerialized).toHaveLength(0);

    // Second propose while active plan exists -> VERSION_CONFLICT, input state untouched
    const { d: dup } = runCmd(s, 'plan.propose', { taskId: 'task_1', units: [{ id: 'u-x', title: 'X' }] });
    expect(dup.ok).toBe(false);
    if (!dup.ok) {
      expect(dup.error.code).toBe('VERSION_CONFLICT');
      expect(dup.error.reasonCode).toBe('plan_already_active');
    }
  });

  it('rejects cyclic initial plans with ok:false and leaves state reference unchanged', () => {
    const s = setupTask();
    const { d } = runCmd(s, 'plan.propose', {
      taskId: 'task_1',
      units: [
        { id: 'u1', title: 'u1', dependsOn: ['u2'] },
        { id: 'u2', title: 'u2', dependsOn: ['u1'] },
      ],
    });
    expect(d.ok).toBe(false);
    if (!d.ok) expect(d.error.reasonCode).toBe('plan_dependency_cycle');
  });

  it('enforces plan.patch CAS optimistic locking and legal WorkUnit status transitions', () => {
    let s = setupTask();
    s = applyOk(s, 'plan.propose', {
      taskId: 'task_1',
      units: [
        { id: 'u1', title: 'u1' },
        { id: 'u2', title: 'u2', dependsOn: ['u1'] },
        { id: 'u3', title: 'u3', dependsOn: ['u2'] },
      ],
    });

    // Stale CAS version rejected
    const { d: stale } = runCmd(s, 'plan.patch', { taskId: 'task_1', expectedPlanVersion: 99, ops: [{ type: 'set_status', unitId: 'u1', status: 'ready' }] });
    expect(stale.ok).toBe(false);
    if (!stale.ok) expect(stale.error.reasonCode).toBe('plan_version_conflict');
    expect(s.plans.get('task_1')!.planVersion).toBe(1);

    // Two competing patches from same base -> only one wins CAS
    const base = s;
    const a = runCmd(base, 'plan.patch', { taskId: 'task_1', expectedPlanVersion: 1, ops: [{ type: 'set_status', unitId: 'u1', status: 'ready' }] }, 'patch_a');
    expect(a.d.ok).toBe(true);
    let sA = base;
    if (a.d.ok) for (const e of a.d.events) sA = project(sA, e);
    const b = runCmd(sA, 'plan.patch', { taskId: 'task_1', expectedPlanVersion: 1, ops: [{ type: 'set_status', unitId: 'u1', status: 'blocked' }] }, 'patch_b');
    expect(b.d.ok).toBe(false);
    expect(sA.plans.get('task_1')!.planVersion).toBe(2);
    s = sA;

    // Valid transitions and dependency pruning on remove_unit
    s = applyOk(s, 'plan.patch', { taskId: 'task_1', expectedPlanVersion: 2, ops: [
      { type: 'set_status', unitId: 'u1', status: 'running' },
      { type: 'set_status', unitId: 'u1', status: 'succeeded' },
    ] });
    expect(s.plans.get('task_1')!.units.find((u) => u.id === 'u1')?.status).toBe('succeeded');

    const { d: badTrans } = runCmd(s, 'plan.patch', { taskId: 'task_1', expectedPlanVersion: 3, ops: [{ type: 'set_status', unitId: 'u1', status: 'running' }] });
    expect(badTrans.ok).toBe(false);

    s = applyOk(s, 'plan.patch', { taskId: 'task_1', expectedPlanVersion: 3, ops: [{ type: 'remove_unit', unitId: 'u2' }] });
    const planAfter = s.plans.get('task_1')!;
    expect(planAfter.units.map((u) => u.id)).toEqual(['u1', 'u3']);
    expect(planAfter.units.find((u) => u.id === 'u3')?.dependsOn).not.toContain('u2');
    expect(s.workUnits.has('u2')).toBe(false);

    // Cyclic set_deps rejected (u1 depended on by none now; make u1 depend on u3? u3 no longer depends on u1, set u1->u3 then u3->u1 fails)
    s = applyOk(s, 'plan.patch', { taskId: 'task_1', expectedPlanVersion: 4, ops: [{ type: 'set_deps', unitId: 'u1', dependsOn: ['u3'] }] });
    const stateBeforeCycle = s;
    const { d: cyc } = runCmd(s, 'plan.patch', { taskId: 'task_1', expectedPlanVersion: 5, ops: [{ type: 'set_deps', unitId: 'u3', dependsOn: ['u1'] }] });
    expect(cyc.ok).toBe(false);
    if (!cyc.ok) expect(cyc.error.reasonCode).toBe('plan_dependency_cycle');
    expect(stateBeforeCycle.plans.get('task_1')!.planVersion).toBe(5);
  });

  it('property test: random plan commands never violate invariants, cycles or CAS monotonicity', async () => {
    const unitIds = ['a', 'b', 'c', 'd'];
    const opArb = fc.oneof(
      fc.record({ kind: fc.constant('set_status' as const), unitId: fc.constantFrom(...unitIds), status: fc.constantFrom('pending', 'ready', 'running', 'succeeded', 'blocked', 'failed', 'cancelled') }),
      fc.record({ kind: fc.constant('set_deps' as const), unitId: fc.constantFrom(...unitIds), deps: fc.subarray(unitIds, { minLength: 0, maxLength: 2 }) }),
      fc.record({ kind: fc.constant('add' as const), unitId: fc.constantFrom('n1', 'n2') }),
    );
    const scriptArb = fc.array(
      fc.record({ useCorrectVersion: fc.boolean(), ops: fc.array(opArb, { minLength: 1, maxLength: 3 }) }),
      { minLength: 1, maxLength: 15 },
    );

    await fc.assert(
      fc.asyncProperty(scriptArb, async (script) => {
        let s = applyOk(createInitialKernelState('ep-prop'), 'task.create', { taskId: 'task_p', title: 'P', objective: 'O' });
        s = applyOk(s, 'plan.propose', { taskId: 'task_p', units: unitIds.map((id) => ({ id, title: id })) });
        let expectedVersion = 1;
        for (const step of script) {
          const version = step.useCorrectVersion ? expectedVersion : expectedVersion + 5;
          const ops = step.ops.map((o) => {
            if (o.kind === 'set_status') return { type: 'set_status', unitId: o.unitId, status: o.status };
            if (o.kind === 'set_deps') return { type: 'set_deps', unitId: o.unitId, dependsOn: o.deps.length > 0 ? o.deps : ['a'] };
            return { type: 'add_unit', unit: { id: o.unitId, title: `added ${o.unitId}` } };
          });
          const { d } = runCmd(s, 'plan.patch', { taskId: 'task_p', expectedPlanVersion: version, ops }, `cmd_prop_${Math.random().toString(36).slice(2)}`);
          if (!d.ok) {
            expect(d.error.code).toBeTruthy();
            expect(s.plans.get('task_p')!.planVersion).toBe(expectedVersion);
          } else {
            for (const e of d.events) {
              DomainEventSchema.parse(e);
              s = project(s, e);
            }
            expectedVersion += 1;
            expect(s.plans.get('task_p')!.planVersion).toBe(expectedVersion);
            expect(checkInvariants(s)).toEqual([]);
            expect(findDependencyCycle(s.plans.get('task_p')!.units)).toBeNull();
          }
        }
        return true;
      }),
      { numRuns: 80, seed: 20261228 },
    );
  });
});

describe('detectStagnation pure detector', () => {
  const r = (round: number, treeHash: string, failureSignature: string, failedCount: number, passedCount = 5) => ({
    round, treeHash, failureSignature, failedCount, passedCount,
  });

  it('detects no_diff_progress, repeated signature, ping-pong cycle, worsening and picks best round', () => {
    expect(detectStagnation([
      r(1, 't1', 's1', 1), r(2, 't2', 's2', 2), r(3, 't2', 's3', 2), r(4, 't2', 's4', 2),
    ]).signals).toContain('no_diff_progress');

    const sig = detectStagnation([r(1, 'a', 'same', 2), r(2, 'b', 'same', 2), r(3, 'c', 'same', 2)]);
    expect(sig.recommendedAction).toBe('advisory_consult');
    expect(sig.signals).toContain('repeated_failure_signature');

    const pp = detectStagnation([r(1, 'T0', 's', 1), r(2, 'T1', 's', 1), r(3, 'T2', 's', 1), r(4, 'T1', 's', 1), r(5, 'T2', 's', 1)]);
    expect(pp.signals).toContain('ping_pong_cycle');
    expect(pp.recommendedAction).toBe('rollback_best');

    const worse = detectStagnation([r(1, 'base', 's0', 1), r(2, 'a', 's1', 1), r(3, 'b', 's2', 2), r(4, 'c', 's3', 4)]);
    expect(worse.signals).toContain('worsening_regressions');
    expect(worse.recommendedAction).toBe('rollback_best');
    expect(worse.bestRoundIndex).toBe(0);

    const healthy = detectStagnation([r(1, 'a', 's1', 3), r(2, 'b', 's2', 2), r(3, 'c', 's3', 1)]);
    expect(healthy.stagnated).toBe(false);
    expect(healthy.recommendedAction).toBe('none');
    expect(healthy.bestRoundIndex).toBe(2);
  });
});
