import { describe, it, expect } from 'vitest';
import {
  DEFAULT_ROLE_PROFILES,
  ROLE_NAMES,
  LOGICAL_MODEL_ROLES,
  getRoleProfile,
  filterToolsForProfile,
} from '../src/profiles.js';
import {
  evaluateReviewFindings,
  normalizeReviewFindings,
  normalizeIssueSummary,
} from '../src/review-loop.js';
import {
  canParallelizeWrites,
  evaluateParallelWrites,
  globsOverlap,
} from '../src/parallel-write.js';
import type { ParallelWriteSubtask } from '../src/parallel-write.js';
import {
  buildEndToEndWorkflow,
  resolveEndToEndResourcePolicy,
} from '../src/templates/end-to-end.js';
import { validateWorkflowIR } from '../src/validate.js';
import { createWorkflowRun, decideTransition } from '../src/director.js';
import type { WorkflowRunState } from '../src/director.js';

function enumerateSimplePaths(irNodes: string[], edges: Array<{ from: string; to: string }>, start: string, goal: string): string[][] {
  const adj = new Map<string, string[]>();
  for (const id of irNodes) adj.set(id, []);
  for (const e of edges) {
    if (adj.has(e.from)) adj.get(e.from)!.push(e.to);
  }
  const paths: string[][] = [];
  const dfs = (cur: string, path: string[], seen: Set<string>) => {
    if (cur === goal) {
      paths.push([...path]);
      return;
    }
    for (const nxt of adj.get(cur) ?? []) {
      if (seen.has(nxt)) continue;
      seen.add(nxt);
      path.push(nxt);
      dfs(nxt, path, seen);
      path.pop();
      seen.delete(nxt);
    }
  };
  dfs(start, [start], new Set([start]));
  return paths;
}

describe('M3-WFL-04 default end-to-end workflow template', () => {
  it('passes static IR validation and bounds every verify/review/plan loop with maxLoops and explicit exit route', () => {
    const ir = buildEndToEndWorkflow();
    const report = validateWorkflowIR(ir);
    expect(report.errors).toEqual([]);
    expect(report.ok).toBe(true);

    expect(ir.entryNodeId).toBe('intake');
    for (const n of ir.nodes) {
      if (n.kind === 'job' && (n.gateId || n.jobKind === 'verify' || n.jobKind === 'mobile_verify')) {
        expect(n.maxLoops, `verify job ${n.id} must be loop-bounded`).toBeGreaterThan(0);
        expect(n.onMaxLoopsExceeded).toBeTruthy();
      }
      if (n.kind === 'agent_task' && (n.role === 'writer' || n.role === 'diagnostician' || n.role === 'reviewer')) {
        expect(n.maxLoops, `looping agent ${n.id} must be loop-bounded`).toBeGreaterThan(0);
      }
      if (n.kind === 'gate') {
        expect(n.timeoutMs || n.expiresAt).toBeTruthy();
      }
      if (n.maxLoops !== undefined) {
        expect(Number.isInteger(n.maxLoops)).toBe(true);
        expect(n.onMaxLoopsExceeded).toBeTruthy();
        const targetExists = ir.nodes.some((x) => x.id === n.onMaxLoopsExceeded);
        const labelExists = ir.edges.some((e) => e.from === n.id && e.on === n.onMaxLoopsExceeded);
        expect(targetExists || labelExists).toBe(true);
      }
    }

    const escalation = ir.nodes.find((n) => n.id === 'escalation_gate');
    expect(escalation?.kind).toBe('gate');
    if (escalation?.kind === 'gate') {
      expect(escalation.recommended).not.toBe('accept_risk');
      expect(escalation.onTimeout).toBe('halt_failed');
    }
  });

  it('has no model self-report shortcut to delivery_prep (every non-human simple path passes all verification gates)', () => {
    const ir = buildEndToEndWorkflow();
    const paths = enumerateSimplePaths(ir.nodes.map((n) => n.id), ir.edges, 'intake', 'delivery_prep');
    expect(paths.length).toBeGreaterThan(0);

    const requiredGates = ['static_gate', 'mobile_build', 'mobile_ui_gate', 'full_regression'];
    for (const p of paths) {
      const viaHumanGate = p.includes('escalation_gate');
      if (!viaHumanGate) {
        for (const g of requiredGates) {
          expect(p, `path ${p.join('->')} bypasses ${g}`).toContain(g);
        }
      }
    }

    // Custom loop options stay strictly bounded (never unbounded).
    const custom = buildEndToEndWorkflow({ maxRepairLoops: 9999, maxReviewLoops: 0, pace: '5s' });
    expect(custom.nodes.find((n) => n.id === 'write')?.maxLoops).toBeLessThanOrEqual(10);
    expect(custom.nodes.find((n) => n.id === 'independent_review')?.maxLoops).toBeGreaterThanOrEqual(1);
    expect(resolveEndToEndResourcePolicy({ pace: '5s' }).pace).toBe('5s');
    expect(validateWorkflowIR(custom).ok).toBe(true);
  });

  it('executes end-to-end template through WorkflowDirector happy path and bounded repair loop to terminal success', () => {
    const ir = buildEndToEndWorkflow({ maxRepairLoops: 4 });
    let started = createWorkflowRun('run-tpl-happy', ir, 1000);
    let state: WorkflowRunState = started.nextState;
    let effects = started.effects;
    let clock = 1000;
    let sawMobileUiGate = false;
    let guard = 0;

    while (state.status === 'running' && guard < 80) {
      guard++;
      clock += 10;
      const eff = effects.find((e) => e.type === 'start_agent_step' || e.type === 'start_job' || e.type === 'open_gate');
      if (!eff) {
        // Reconcile / schedule_timer only left: advance timers if any pending else break.
        const pendingTimer = Object.values(state.timers).find((t) => t.status === 'pending');
        if (!pendingTimer) break;
        const res = decideTransition(state, { type: 'timer_fired', timerId: pendingTimer.timerId }, clock);
        state = res.nextState;
        effects = res.effects;
        continue;
      }
      if (eff.type === 'open_gate') {
        const res = decideTransition(state, { type: 'gate_resolved', attemptId: eff.attemptId, choice: 'abort' }, clock);
        state = res.nextState;
        effects = res.effects;
        continue;
      }
      if (eff.nodeId === 'mobile_ui_gate') sawMobileUiGate = true;
      const outcomeMap: Record<string, string> = { plan_critic: 'approved', independent_review: 'approve' };
      const outcome = outcomeMap[eff.nodeId] ?? 'pass';
      const res = decideTransition(state, { type: 'step_completed', attemptId: eff.attemptId, outcome }, clock);
      state = res.nextState;
      effects = res.effects;
    }

    expect(sawMobileUiGate).toBe(true);
    expect(state.completedNodes.delivery_prep).toBeDefined();
    expect(state.status).toBe('succeeded');

    // Failure once then repair path: write fails -> diagnose(repair) -> write passes -> happy completion.
    const s0 = createWorkflowRun('run-tpl-repair', ir, 0);
    let st = s0.nextState;
    let effs = s0.effects;
    const drive = (fn: (e: typeof effs[number]) => string | null) => {
      for (let i = 0; i < 80 && st.status === 'running'; i++) {
        const e = effs.find((x) => x.type === 'start_agent_step' || x.type === 'start_job');
        if (!e) break;
        const out = fn(e);
        if (!out) break;
        const r = decideTransition(st, { type: 'step_completed', attemptId: e.attemptId, outcome: out }, i * 10 + 1);
        st = r.nextState;
        effs = r.effects;
      }
    };
    let firstWrite = true;
    drive((e) => {
      if (e.nodeId === 'write' && firstWrite) {
        firstWrite = false;
        return 'fail';
      }
      if (e.nodeId === 'diagnose') return 'repair';
      if (e.nodeId === 'plan_critic') return 'approved';
      if (e.nodeId === 'independent_review') return 'approve';
      return 'pass';
    });
    expect(firstWrite).toBe(false);
    expect(st.completedNodes.diagnose?.outcome).toBe('repair');
    expect(st.completedNodes.delivery_prep).toBeDefined();
    expect(st.status).toBe('succeeded');
  });
});

describe('M3-WFL-04 RoleProfile and tool whitelist', () => {
  it('provides all 6 profiles with logical modelRole names, toolFilter, defaultBudget and outputSchema', () => {
    expect(Object.keys(DEFAULT_ROLE_PROFILES).sort()).toEqual([...ROLE_NAMES].sort());
    for (const role of ROLE_NAMES) {
      const p = getRoleProfile(role);
      expect(LOGICAL_MODEL_ROLES).toContain(p.modelRole);
      expect(p.modelRole).not.toMatch(/claude|gpt|gemini|kimi/i);
      expect(p.toolFilter.allow.length).toBeGreaterThan(0);
      expect(Array.isArray(p.toolFilter.deny)).toBe(true);
      expect(p.defaultBudget.maxCostUsd).toBeGreaterThan(0);
      expect(p.defaultBudget.maxTurns).toBeGreaterThan(0);
      expect(p.outputSchema.type).toBe('object');
    }
    expect(getRoleProfile('reviewer').toolFilter.deny).toContain('edit');
    expect(getRoleProfile('scout').toolFilter.deny).toContain('write');
  });

  it('intersects profile allowlist with harness capabilities and always applies deny list', () => {
    const harnessCaps = ['read', 'grep', 'edit', 'write', 'bash'];
    const scoutTools = filterToolsForProfile('scout', harnessCaps);
    expect(scoutTools).toEqual(['grep', 'read']);
    const writerTools = filterToolsForProfile('writer', { tools: ['read', 'write', 'edit'], capabilities: ['lsp'] });
    expect(writerTools).toEqual(['edit', 'lsp', 'read', 'write']);
  });
});

describe('M3-WFL-04 review convergence rules', () => {
  it('does not trigger forced repair for a P3 aesthetic opinion newly raised in round 3', () => {
    const res = evaluateReviewFindings(
      [
        { file: 'src/ui/Button.tsx', severity: 'P3', category: 'aesthetic', summary: 'Prefer slightly rounder corners' },
      ],
      3,
    );
    expect(res.requiresRepair).toBe(false);
    expect(res.shouldRepair).toBe(false);
    expect(res.converge).toBe(true);
    expect(res.blocking).toHaveLength(0);
    expect(res.nonBlocking).toHaveLength(1);
  });

  it('filters findings lacking criterion or objective category, and deduplicates by file + normalized signature', () => {
    const noCriterionStyle = evaluateReviewFindings(
      [{ file: 'src/a.ts', severity: 'P2', category: 'style', summary: 'Maybe rename this variable' }],
      1,
    );
    expect(noCriterionStyle.requiresRepair).toBe(false);
    expect(noCriterionStyle.dropped.length).toBe(1);

    const dup = normalizeReviewFindings([
      { file: 'src/a.ts', line: 10, category: 'correctness', summary: 'Null pointer crash at line 10!' },
      { file: 'src/a.ts', line: 42, category: 'correctness', summary: 'null pointer crash (line 42)' },
    ]);
    expect(dup).toHaveLength(1);
    expect(normalizeIssueSummary('Crash at 0xdeadbeef:12')).toBe('crash');

    const ev = evaluateReviewFindings(
      [
        { file: 'src/a.ts', line: 10, severity: 'P1', category: 'correctness', summary: 'Crash on null deref', criterion: 'AC-1' },
        { file: 'src/a.ts', line: 22, severity: 'P1', category: 'correctness', summary: 'crash on null deref', criterion: 'AC-1' },
      ],
      1,
    );
    expect(ev.deduplicatedCount).toBe(1);
    expect(ev.blocking).toHaveLength(1);
    expect(ev.requiresRepair).toBe(true);
  });

  it('round >= 2 permits only prior finding status rechecks and tagged new direct regressions', () => {
    // Existing finding re-checked open in round 2 still blocks.
    const recheckOpen = evaluateReviewFindings(
      [{ findingId: 'F-7', file: 'src/pay.ts', severity: 'P1', category: 'security', criterion: 'SEC-1', summary: 'Missing auth check', status: 'open' }],
      2,
    );
    expect(recheckOpen.requiresRepair).toBe(true);
    expect(recheckOpen.rechecked.length).toBeGreaterThanOrEqual(1);

    // Prior finding marked fixed in round 2 converges.
    const recheckFixed = evaluateReviewFindings(
      [{ findingId: 'F-7', file: 'src/pay.ts', severity: 'P1', category: 'security', criterion: 'SEC-1', summary: 'Missing auth check', status: 'fixed' }],
      2,
      { priorFindings: [{ id: 'F-7', findingId: 'F-7', file: 'src/pay.ts', category: 'security', summary: 'Missing auth check' }] },
    );
    expect(recheckFixed.requiresRepair).toBe(false);

    // Brand new non-regression P2 in round 3 is deferred, does not force another repair loop.
    const newLateNonReg = evaluateReviewFindings(
      [{ file: 'src/new.ts', severity: 'P2', category: 'correctness', criterion: 'AC-9', summary: 'Minor edge case formatting' }],
      3,
    );
    expect(newLateNonReg.requiresRepair).toBe(false);
    expect(newLateNonReg.deferred).toHaveLength(1);

    // New direct regression in round 3 IS blocking and explicitly tagged as direct regression.
    const reg = evaluateReviewFindings(
      [{ file: 'src/core.ts', severity: 'P1', category: 'regression', isNewRegression: true, summary: 'Previously passing login flow now crashes' }],
      3,
    );
    expect(reg.requiresRepair).toBe(true);
    expect(reg.blocking[0].isDirectRegression).toBe(true);
    expect(reg.blocking[0].taggedAsDirectRegression).toBe(true);
  });
});

describe('M3-WFL-04 parallel write guard', () => {
  const base = (id: string, ownsGlobs: string[]): ParallelWriteSubtask => ({
    id,
    contractFrozen: true,
    ownsGlobs,
    verifyCommand: `pnpm vitest run ${id}`,
    worktreeIsolation: 'required',
  });

  it('allows disjoint ownsGlobs with frozen contracts, independent verify commands and required worktree isolation', () => {
    expect(canParallelizeWrites([base('A', ['src/auth/**']), base('B', ['src/billing/**'])])).toBe(true);
    expect(globsOverlap('src/foo/*.ts', 'src/foobar/*.ts')).toBe(false);
    expect(globsOverlap('src/*/*.ts', 'src/a/b.ts')).toBe(true);
    expect(globsOverlap('packages/{a,b}/src/**', 'packages/b/src/x.ts')).toBe(true);
  });

  it('rejects overlapping ownsGlobs (including glob wildcard overlaps)', () => {
    expect(canParallelizeWrites([base('A', ['src/core/**']), base('B', ['src/core/util.ts'])])).toBe(false);
    const detail = evaluateParallelWrites([base('A', ['src/core/**']), base('B', ['src/core/util.ts'])]);
    expect(detail.allowed).toBe(false);
    expect(detail.conflicts).toHaveLength(1);

    expect(canParallelizeWrites([base('A', ['src/*/*.ts']), base('B', ['src/**/b.ts'])])).toBe(false);
    expect(canParallelizeWrites([base('A', ['packages/a/**']), base('B', ['packages/a/src/{x,y}.ts'])])).toBe(false);
  });

  it('rejects unfrozen interface contracts, missing verify commands or non-required worktree isolation', () => {
    expect(canParallelizeWrites([{ ...base('A', ['src/a/**']), contractFrozen: false }, base('B', ['src/b/**'])])).toBe(false);
    expect(canParallelizeWrites([{ ...base('A', ['src/a/**']), verifyCommand: '' }, base('B', ['src/b/**'])])).toBe(false);
    expect(canParallelizeWrites([{ ...base('A', ['src/a/**']), worktreeIsolation: 'optional' }, base('B', ['src/b/**'])])).toBe(false);
    expect(canParallelizeWrites([base('A', []), base('B', ['src/b/**'])])).toBe(false);
  });
});
