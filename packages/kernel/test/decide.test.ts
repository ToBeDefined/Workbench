import { describe, expect, it } from 'vitest';
import { DomainEventSchema } from '@wb/contracts/events';
import { ERROR_CODES } from '@wb/contracts/errors';
import { createInitialKernelState } from '../src/state.js';
import { project } from '../src/project.js';
import { decide } from '../src/decide.js';
import { assertInvariants } from '../src/invariants.js';
import type { DecisionResult } from '../src/ports.js';

function applyDecision(state: ReturnType<typeof createInitialKernelState>, d: DecisionResult) {
  expect(d.ok).toBe(true);
  if (!d.ok) return state;
  let next = state;
  for (const e of d.events) {
    DomainEventSchema.parse(e);
    next = project(next, e);
  }
  assertInvariants(next);
  return next;
}

function envelope(type: string, payload: Record<string, unknown>, commandId = `cmd_${type}_${Math.random().toString(36).slice(2, 8)}`) {
  return { commandId, type, payload, issuedAt: 1_700_000_000_000, principal: 'local-owner' };
}

describe('kernel decide pure command state machine', () => {
  it('task.create + run.start + prompt.submit produce prompt_intent event and lane=agent effect with generation & logicalTurnKey', () => {
    let s = createInitialKernelState('ep1');
    s = applyDecision(s, decide(s, envelope('task.create', { taskId: 't1', title: 'Fix', objective: 'Fix bug', budget: { maxCostUsd: 2, maxTurns: 3 } }, 'c-create')));
    s = applyDecision(s, decide(s, envelope('run.start', { taskId: 't1', runId: 'r1' }, 'c-run')));
    expect(s.runs.get('r1')?.status).toBe('running');

    const d = decide(s, envelope('prompt.submit', { runId: 'r1', text: 'implement feature' }, 'c-prompt-1'));
    expect(d.ok).toBe(true);
    if (d.ok) {
      expect(d.events.map((e) => e.type)).toContain('prompt_intent');
      expect(d.effects).toHaveLength(1);
      expect(d.effects[0].lane).toBe('agent');
      expect(d.effects[0].generation).toBe(1);
      expect(d.effects[0].logicalTurnKey).toBeTruthy();
      const s2 = applyDecision(s, d);
      expect(s2.runs.get('r1')?.promptCount).toBe(1);
      expect(s2.budgets.get('t1')?.usedTurns).toBe(1);
    }
  });

  it('budget insufficient rejects run.start with zero state change; prompt hitting ceiling produces budget_exhausted without prompt_intent', () => {
    let s = createInitialKernelState();
    // Set budget maxCostUsd=0 via task.create
    s = applyDecision(s, decide(s, envelope('task.create', { taskId: 'tb', title: 'B', objective: 'O', budget: { maxCostUsd: 0 } }, 'c-b1')));
    const beforeJson = JSON.stringify([...s.tasks.entries()]);
    const badStart = decide(s, envelope('run.start', { taskId: 'tb', runId: 'rb' }, 'c-b2'));
    expect(badStart.ok).toBe(false);
    if (!badStart.ok) expect(badStart.error.code).toBe(ERROR_CODES.BUDGET_EXCEEDED);
    expect(s.runs.has('rb')).toBe(false);
    expect(JSON.stringify([...s.tasks.entries()])).toBe(beforeJson); // input state untouched

    // Budget exhausted on prompt.submit when maxTurns=1 already used
    let s2 = createInitialKernelState();
    s2 = applyDecision(s2, decide(s2, envelope('task.create', { taskId: 't2', title: 'T2', objective: 'O', budget: { maxTurns: 1 } }, 'c-t2')));
    s2 = applyDecision(s2, decide(s2, envelope('run.start', { taskId: 't2', runId: 'r2' }, 'c-r2')));
    s2 = applyDecision(s2, decide(s2, envelope('prompt.submit', { runId: 'r2', text: 'first' }, 'c-p1')));
    // Second prompt exceeds maxTurns=1 -> emits budget_exhausted transition, NOT prompt_intent
    const overPrompt = decide(s2, envelope('prompt.submit', { runId: 'r2', text: 'second' }, 'c-p2'));
    expect(overPrompt.ok).toBe(true);
    if (overPrompt.ok) {
      expect(overPrompt.events.map((e) => e.type)).toContain('budget_exhausted');
      expect(overPrompt.events.map((e) => e.type)).not.toContain('prompt_intent');
      const s3 = applyDecision(s2, overPrompt);
      expect(s3.runs.get('r2')?.status).toBe('budget_exhausted');
    }
  });

  it('cancel is idempotent (1 abort effect total, duplicate cancel yields 0 new effects) and completes pending requests', () => {
    let s = createInitialKernelState();
    s = applyDecision(s, decide(s, envelope('task.create', { taskId: 'tc', title: 'T', objective: 'O' }, 'cc1')));
    s = applyDecision(s, decide(s, envelope('run.start', { taskId: 'tc', runId: 'rc', bindingId: 'bind_rc' }, 'cc2')));
    // Inject pending permission via project event to test cancel closes it
    s = project(s, DomainEventSchema.parse({
      eventId: 'evt_perm_manual_1',
      epoch: 'kernel-epoch',
      type: 'permission_requested',
      schemaVersion: 1,
      occurredAt: 100,
      runId: 'rc',
      payload: { requestId: 'req_open_1', bindingId: 'bind_rc' },
    }));

    const firstCancel = decide(s, envelope('run.cancel', { runId: 'rc', reason: 'user stop' }, 'cc-cancel-1'));
    expect(firstCancel.ok).toBe(true);
    const sAfter = applyDecision(s, firstCancel);
    expect(sAfter.runs.get('rc')?.status).toBe('cancelled');
    expect(sAfter.bindings.get('bind_rc')?.status).toBe('cancelling');
    expect(sAfter.bindings.get('bind_rc')?.pendingRequests.req_open_1?.status).toBe('cancelled');

    const secondCancel = decide(sAfter, envelope('run.cancel', { runId: 'rc', reason: 'user stop again' }, 'cc-cancel-2'));
    expect(secondCancel.ok).toBe(true);
    if (firstCancel.ok && secondCancel.ok) {
      expect(firstCancel.effects.filter((e) => e.lane === 'cancel')).toHaveLength(1);
      expect(firstCancel.effects[0].kind).toBe('binding.abort');
      expect(secondCancel.effects).toHaveLength(0);
      expect(secondCancel.events).toHaveLength(0);
    }
  });

  it('completed run rejects new prompt unless explicit run.resume is called first', () => {
    let s = createInitialKernelState();
    s = applyDecision(s, decide(s, envelope('task.create', { taskId: 'td', title: 'D', objective: 'O' }, 'cd1')));
    s = applyDecision(s, decide(s, envelope('run.start', { taskId: 'td', runId: 'rd' }, 'cd2')));
    s = applyDecision(s, decide(s, envelope('run.reconcileResult', { runId: 'rd', outcome: 'verified' }, 'cd3')));
    expect(s.runs.get('rd')?.status).toBe('succeeded');

    const rejected = decide(s, envelope('prompt.submit', { runId: 'rd', text: 'again' }, 'cd4'));
    expect(rejected.ok).toBe(false);
    if (!rejected.ok) expect(rejected.error.reasonCode).toBe('run_terminal_prompt_rejected');

    // Explicit resume -> allowed
    const resumed = decide(s, envelope('run.resume', { runId: 'rd' }, 'cd5'));
    s = applyDecision(s, resumed);
    expect(s.runs.get('rd')?.status).toBe('running');
    const promptAfterResume = decide(s, envelope('prompt.submit', { runId: 'rd', text: 'after resume' }, 'cd6'));
    expect(promptAfterResume.ok).toBe(true);
  });

  it('gate.resolve idempotent on same choice and GATE_ALREADY_RESOLVED on different choice', () => {
    let s = createInitialKernelState();
    s = project(s, DomainEventSchema.parse({
      eventId: 'evt_gate_open_1',
      epoch: 'kernel-epoch',
      type: 'gate_opened',
      schemaVersion: 1,
      occurredAt: 10,
      payload: { gateId: 'g1', title: 'Approve?' },
    }));
    const r1 = decide(s, envelope('gate.resolve', { gateId: 'g1', choice: 'approve' }, 'cg1'));
    s = applyDecision(s, r1);
    const rSame = decide(s, envelope('gate.resolve', { gateId: 'g1', choice: 'approve' }, 'cg2'));
    expect(rSame.ok).toBe(true);
    if (rSame.ok) expect(rSame.events).toHaveLength(0);
    const rDiff = decide(s, envelope('gate.resolve', { gateId: 'g1', choice: 'reject' }, 'cg3'));
    expect(rDiff.ok).toBe(false);
    if (!rDiff.ok) expect(rDiff.error.code).toBe(ERROR_CODES.GATE_ALREADY_RESOLVED);
  });

  it('same state + same command produces byte-identical events and effects (pure determinism)', () => {
    let s = createInitialKernelState('ep-det');
    s = applyDecision(s, decide(s, envelope('task.create', { taskId: 't', title: 'T', objective: 'O' }, 'deterministic-1')));
    s = applyDecision(s, decide(s, envelope('run.start', { taskId: 't', runId: 'r' }, 'deterministic-2')));
    const cmd = envelope('prompt.submit', { runId: 'r', text: 'hello' }, 'deterministic-3');
    const a = decide(s, cmd);
    const b = decide(s, cmd);
    expect(JSON.stringify(a)).toBe(JSON.stringify(b));
  });
});
