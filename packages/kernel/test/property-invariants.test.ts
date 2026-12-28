import { describe, expect, it } from 'vitest';
import * as fc from 'fast-check';
import type { DomainEvent } from '@wb/contracts/events';
import { decide } from '../src/decide.js';
import { project } from '../src/project.js';
import { checkInvariants } from '../src/invariants.js';
import {
  createInitialKernelState,
  isTerminalRunStatus,
  serializeKernelState,
  type KernelState,
} from '../src/state.js';

// Boundary note: @wb/kernel's allowedDependencies is only ["@wb/contracts"] and package.json is owned by
// an earlier task, so this test deliberately uses fast-check + local test clock without importing @wb/testkit.

const NUM_RUNS = 220;
const BASE_SEED = 20261228;

async function assertPropertyPasses(prop: Parameters<typeof fc.assert>[0], label: string, seedOffset = 0): Promise<void> {
  const seed = BASE_SEED + seedOffset;
  let calls = 0;
  // Wrap predicate through fc.property when passed via helper
  try {
    await fc.assert(prop, { numRuns: NUM_RUNS, seed });
  } catch (err) {
    const e = err as Error & { cause?: Error };
    const msg = [
      `Property "${label}" FAILED (seed=${seed}, numRuns=${NUM_RUNS}). Re-run with fast-check seed=${seed}.`,
      `counterexample report:\n${e.message}`,
      e.cause ? `underlying failure: ${e.cause.message}\n${e.cause.stack ?? ''}` : '',
      calls > 0 ? `predicate invocations before failure: ${calls}` : '',
    ].filter(Boolean).join('\n');
    throw new Error(msg, { cause: err });
  }
  void calls;
  expect(NUM_RUNS).toBeGreaterThanOrEqual(200);
}

function cmd(commandId: string, type: string, payload: Record<string, unknown>, issuedAt: number): Record<string, unknown> {
  return { commandId, type, payload, issuedAt, principal: 'prop-test' };
}

function applyDecision(state: KernelState, envelope: Record<string, unknown>): { state: KernelState; ok: boolean; events: DomainEvent[] } {
  const res = decide(state, envelope);
  if (!res.ok) return { state, ok: false, events: [] };
  let next = state;
  for (const e of res.events) next = project(next, e);
  return { state: next, ok: true, events: res.events };
}

function assertBasicInvariants(state: KernelState): void {
  expect(checkInvariants(state)).toEqual([]);
  // Explicit single active attempt per workUnit check
  const activeByWu = new Map<string, number>();
  for (const a of state.attempts.values()) {
    if (a.status === 'running' || a.status === 'queued') {
      activeByWu.set(a.workUnitId, (activeByWu.get(a.workUnitId) ?? 0) + 1);
    }
  }
  for (const count of activeByWu.values()) expect(count).toBeLessThanOrEqual(1);
  // Budget remaining non-negative
  for (const b of state.budgets.values()) {
    if (b.maxCostUsd !== undefined) expect(b.spentCostUsd + b.reservedCostUsd).toBeLessThanOrEqual(b.maxCostUsd + 1e-6);
    if (b.maxTokens !== undefined) expect(b.spentTokens).toBeLessThanOrEqual(b.maxTokens);
    if (b.maxTurns !== undefined) expect(b.usedTurns).toBeLessThanOrEqual(b.maxTurns);
  }
}

const CMD_KINDS = [
  'task.create',
  'run.start',
  'prompt.submit',
  'run.cancel',
  'run.resume',
  'run.reconcileResult',
  'budget.recordUsage',
  'effect_failed',
] as const;

describe('Kernel property invariants under random command sequences (fast-check, numRuns=220)', () => {
  it('random task/run/prompt/cancel/reconcile/budget sequences preserve invariants, budget non-negativity and terminal cancel state', async () => {
    const taskIds = ['pt-a', 'pt-b', 'pt-c'];
    const runIds = ['pr-0', 'pr-1', 'pr-2', 'pr-3', 'pr-4'];
    const outcomes = ['completed', 'verified', 'failed', 'error', 'needs_human', 'running', 'done'];

    const cmdArb = fc.record({
      kind: fc.constantFrom(...CMD_KINDS),
      taskIdx: fc.integer({ min: 0, max: 2 }),
      runIdx: fc.integer({ min: 0, max: 4 }),
      cost: fc.double({ min: 0, max: 0.06, noNaN: true }),
      tokens: fc.integer({ min: 0, max: 80 }),
      outcomeIdx: fc.integer({ min: 0, max: outcomes.length - 1 }),
      duplicateCancel: fc.boolean(),
    });

    const scenarioArb = fc.array(cmdArb, { minLength: 8, maxLength: 70 });

    await assertPropertyPasses(
      fc.property(scenarioArb, (ops) => {
        let state = createInitialKernelState('epoch-prop-1');
        let commandCounter = 0;
        const historyEnvelopes: Array<Record<string, unknown>> = [];

        // Seed 3 tasks with tight cost budgets so budget_exhausted branches get exercised frequently
        for (const [i, tid] of taskIds.entries()) {
          const created = applyDecision(state, cmd(`seed-create-${i}`, 'task.create', {
            taskId: tid,
            title: `Task ${tid}`,
            objective: 'property test',
            autonomyProfile: 'A2',
            budget: { maxCostUsd: 0.08, maxTokens: 500, maxTurns: 25 },
          }, i));
          state = created.state;
        }

        for (const op of ops) {
          commandCounter += 1;
          const issuedAt = 1_700_000_000_000 + commandCounter * 10;
          const tid = taskIds[op.taskIdx]!;
          const rid = runIds[op.runIdx]!;
          const commandId = `pcmd_${commandCounter}`;
          let envelope: Record<string, unknown>;

          switch (op.kind) {
            case 'task.create':
              envelope = cmd(commandId, 'task.create', { taskId: `extra-${commandCounter}`, title: 'Extra', objective: 'extra objective', budget: { maxCostUsd: 0.05 } }, issuedAt);
              break;
            case 'run.start':
              envelope = cmd(commandId, 'run.start', { taskId: tid, runId: rid, bindingId: `b_${rid}` }, issuedAt);
              break;
            case 'prompt.submit':
              envelope = cmd(commandId, 'prompt.submit', { runId: rid, text: `prompt ${commandCounter}`, estimatedCostUsd: Number(op.cost.toFixed(4)) }, issuedAt);
              break;
            case 'run.cancel':
              envelope = cmd(commandId, 'run.cancel', { runId: rid, reason: 'prop-cancel' }, issuedAt);
              break;
            case 'run.resume':
              envelope = cmd(commandId, 'run.resume', { runId: rid, allowWithBudget: false }, issuedAt);
              break;
            case 'run.reconcileResult':
              envelope = cmd(commandId, 'run.reconcileResult', { runId: rid, outcome: outcomes[op.outcomeIdx]! }, issuedAt);
              break;
            case 'budget.recordUsage':
              envelope = cmd(commandId, 'budget.recordUsage', { taskId: tid, runId: rid, costUsd: 0, tokens: 0 }, issuedAt);
              break;
            default:
              envelope = cmd(commandId, 'effect_failed', { outboxId: `out_${commandCounter}`, runId: rid, taskId: tid, error: 'simulated' }, issuedAt);
          }

          const beforeRunStatus = envelope.type === 'prompt.submit'
            ? (() => {
              const target = String((envelope.payload as Record<string, unknown>).runId);
              const r = state.runs.get(target);
              return r?.status;
            })()
            : undefined;

          const beforeJson = serializeKernelState(state);
          const res = decide(state, envelope);
          if (!res.ok) {
            // Failed decide must be pure: input state untouched byte-for-byte (serialization identical)
            expect(serializeKernelState(state)).toBe(beforeJson);
          }

          let nextState = state;
          if (res.ok) for (const e of res.events) nextState = project(nextState, e);
          state = nextState;
          assertBasicInvariants(state);

          // Terminal runs never reactivated by late prompt.submit
          if (beforeRunStatus && isTerminalRunStatus(beforeRunStatus) && envelope.type === 'prompt.submit') {
            const runAfter = state.runs.get(String((envelope.payload as Record<string, unknown>).runId));
            expect(runAfter?.status).toBe(beforeRunStatus);
          }

          historyEnvelopes.push(envelope);

          // Occasionally replay an earlier exact cancel command or duplicate envelope
          if (op.duplicateCancel && envelope.type === 'run.cancel' && res.ok) {
            const cancelAgain = applyDecision(state, cmd(`${commandId}_again`, 'run.cancel', envelope.payload as Record<string, unknown>, issuedAt + 1));
            // Repeated cancel of an already-cancelled run produces zero new events/effects
            const rAfterFirst = state.runs.get(rid);
            if (rAfterFirst?.status === 'cancelled') {
              expect(cancelAgain.events).toHaveLength(0);
              expect(cancelAgain.state).toBe(state);
            }
            state = cancelAgain.state;
            assertBasicInvariants(state);
          }
        }

        // Replaying the exact last envelope against the final state must never violate invariants
        const lastEnv = historyEnvelopes[historyEnvelopes.length - 1];
        if (lastEnv) {
          const replay = applyDecision(state, { ...lastEnv, commandId: `${String(lastEnv.commandId)}_replay_${commandCounter}` });
          assertBasicInvariants(replay.state);
        }
      }),
      'random command sequences',
      0,
    );
  }, 30_000);
});

function makeRawEvent(eventId: string, type: string, payload: Record<string, unknown>, refs: { runId?: string; workUnitId?: string; taskId?: string }, now: number): DomainEvent {
  return {
    eventId,
    epoch: 'epoch-prop-2',
    type,
    schemaVersion: 1,
    occurredAt: now,
    payload,
    ...(refs.runId ? { runId: refs.runId } : {}),
    ...(refs.workUnitId ? { workUnitId: refs.workUnitId } : {}),
    ...(refs.taskId ? { taskId: refs.taskId } : {}),
  } as unknown as DomainEvent;
}

describe('Kernel project idempotency and out-of-order event stream properties (numRuns=220)', () => {
  it('shuffled attempt lifecycle, supersede, terminal late events and duplicate eventId replays never violate invariants', async () => {
    const stepArb = fc.array(fc.integer({ min: 0, max: 999 }), { minLength: 20, maxLength: 120 });

    await assertPropertyPasses(
      fc.property(stepArb, (nums) => {
        let state = createInitialKernelState('epoch-prop-2');
        // Seed 2 tasks with generous budget caps (invariant 2) and 4 runs + 3 work units
        for (const tid of ['wt-0', 'wt-1']) {
          state = applyDecision(state, cmd(`s2-tc-${tid}`, 'task.create', { taskId: tid, title: 'WT', budget: {} }, 1)).state;
        }
        const runIds = ['wr_0', 'wr_1', 'wr_2', 'wr_3'];
        for (let r = 0; r < 4; r++) {
          state = applyDecision(state, cmd(`s2-rs-${r}`, 'run.start', { taskId: r % 2 === 0 ? 'wt-0' : 'wt-1', runId: runIds[r], workUnitId: `wu_${r % 3}` }, 10 + r)).state;
        }
        for (let w = 0; w < 3; w++) {
          state = project(state, makeRawEvent(`ev_init_wu_${w}`, 'work_unit_created', { workUnitId: `wu_${w}`, taskId: 'wt-0', title: `WU ${w}` }, { workUnitId: `wu_${w}`, taskId: 'wt-0' }, 50 + w));
        }

        const historyEvents: DomainEvent[] = [];
        const outOfOrderBuffer: DomainEvent[] = [];
        let attemptSeq = 0;
        const knownAttemptIds: string[] = [];
        let evSeq = 0;
        let nowMs = 1_000;

        const emitRaw = (ev: DomainEvent) => {
          const next = project(state, ev);
          state = next;
          historyEvents.push(ev);
        };

        for (const n of nums) {
          nowMs += 5;
          const action = n % 10;
          const runId = runIds[(n >>> 3) % runIds.length]!;
          const wuId = `wu_${(n >>> 5) % 3}`;

          if (action <= 2) {
            // attempt_started on a NON-TERMINAL run only (runtime guards this upstream of project)
            const run = state.runs.get(runId);
            if (run && !isTerminalRunStatus(run.status)) {
              attemptSeq += 1;
              const attemptId = `att_${attemptSeq % 14}`; // reuse ids deliberately to stress map replacement
              emitRaw(makeRawEvent(`ev_${++evSeq}`, 'attempt_started', { attemptId, workUnitId: wuId, runId, attempt: { id: attemptId, workUnitId: wuId, runId } }, { runId, workUnitId: wuId }, nowMs));
              knownAttemptIds.push(attemptId);
            }
          } else if (action === 3 && knownAttemptIds.length > 0) {
            // Out-of-order completion/failure/cancel of a random known attempt (could already be superseded!)
            const aid = knownAttemptIds[n % knownAttemptIds.length]!;
            const kind = (['attempt_completed', 'attempt_failed', 'attempt_cancelled'] as const)[n % 3]!;
            emitRaw(makeRawEvent(`ev_${++evSeq}`, kind, { attemptId: aid, id: aid }, {}, nowMs));
          } else if (action === 4) {
            // Duplicate event replay from history must be exact no-op (same state object reference)
            if (historyEvents.length > 0) {
              const old = historyEvents[n % historyEvents.length]!;
              const afterDup = project(state, old);
              expect(afterDup).toBe(state);
              state = afterDup;
            }
          } else if (action === 5) {
            // Command interleaving: cancel or reconcile a random run via decide (kernel guards)
            const env = n % 2 === 0
              ? cmd(`ev-cancel-${evSeq++}`, 'run.cancel', { runId }, nowMs)
              : cmd(`ev-recon-${evSeq++}`, 'run.reconcileResult', { runId, outcome: n % 3 === 0 ? 'completed' : 'failed' }, nowMs);
            state = applyDecision(state, env).state;
          } else if (action === 6) {
            // Queue prompt_delivered into jitter buffer (delivered out of order later)
            const ev = makeRawEvent(`ev_${++evSeq}`, 'prompt_sent', { logicalTurnKey: `lt_${runId}_${n}`, promptId: `p_${n}` }, { runId }, nowMs);
            outOfOrderBuffer.push(ev);
          } else if (action === 7 && outOfOrderBuffer.length > 0) {
            // Flush a random element out of the middle of out-of-order buffer (late arrival)
            const idx = n % outOfOrderBuffer.length;
            const [ev] = outOfOrderBuffer.splice(idx, 1);
            if (ev) emitRaw(ev);
          } else if (action === 8) {
            // Late tool_started / tool_completed events on runs (including terminal runs -> project guards them)
            emitRaw(makeRawEvent(`ev_${++evSeq}`, 'tool_started', { toolCallId: `tc_${n}`, toolName: 'bash' }, { runId }, nowMs));
          } else {
            // prompt_intent directly on non-terminal runs (guarded in project too)
            emitRaw(makeRawEvent(`ev_${++evSeq}`, 'prompt_intent', { promptId: `pi_${n}`, logicalTurnKey: `ltk_${n}` }, { runId }, nowMs));
          }

          assertBasicInvariants(state);

          // Terminal runs never regain running attempts or non-terminal status from late events
          for (const r of state.runs.values()) {
            if (isTerminalRunStatus(r.status)) {
              for (const a of state.attempts.values()) {
                if (a.runId === r.id) expect(['running', 'queued']).not.toContain(a.status);
              }
            }
          }
        }
      }),
      'shuffled attempt and event replay sequences',
      1000,
    );
  }, 30_000);
});

// Minimal local TimerPort model for cross-window timer order property (keeps kernel test free of cross-package deps).
interface LocalTimer { id: number; seq: number; dueAt: number; label: string; cancelledAt: number | null }

class LocalManualTimerClock {
  private nowMs: number;
  private timers = new Map<number, LocalTimer>();
  private nextId = 1;
  private seq = 0;
  readonly fired: Array<{ label: string; at: number }> = [];

  constructor(startMs: number) { this.nowMs = startMs; }
  now(): number { return this.nowMs; }

  setTimeout(label: string, ms: number): number {
    const id = this.nextId++;
    this.timers.set(id, { id, seq: this.seq++, dueAt: this.nowMs + Math.max(0, ms), label, cancelledAt: null });
    return id;
  }

  clearTimeout(h: number): void {
    const t = this.timers.get(h);
    if (t) {
      t.cancelledAt = this.nowMs;
      this.timers.delete(h);
    }
  }

  advance(ms: number): void {
    const target = this.nowMs + ms;
    for (;;) {
      let best: LocalTimer | undefined;
      for (const t of this.timers.values()) {
        if (t.dueAt > target) continue;
        if (!best || t.dueAt < best.dueAt || (t.dueAt === best.dueAt && t.seq < best.seq)) best = t;
      }
      if (!best) break;
      this.timers.delete(best.id);
      this.nowMs = Math.max(this.nowMs, best.dueAt);
      this.fired.push({ label: best.label, at: this.nowMs });
    }
    this.nowMs = target;
  }

  activeTimersSnapshot(): LocalTimer[] {
    return [...this.timers.values()].map((t) => ({ ...t }));
  }
}

describe('FakeClock cross-window timer ordering property (numRuns=220)', () => {
  it('timers across many windows fire in exact (dueAt, insertionSeq) order ignoring cleared timers', async () => {
    const opArb = fc.array(fc.record({
      kind: fc.integer({ min: 0, max: 4 }),
      delay: fc.integer({ min: 0, max: 800 }),
      advanceMs: fc.integer({ min: 0, max: 350 }),
      cancelPick: fc.integer({ min: 0, max: 1000 }),
    }), { minLength: 10, maxLength: 50 });

    await assertPropertyPasses(
      fc.property(opArb, (ops) => {
        const clock = new LocalManualTimerClock(1_000_000);
        const liveModel = new Map<number, { label: string; dueAt: number; seq: number }>();
        const modelFired: string[] = [];
        const handles: number[] = [];
        let labelCounter = 0;
        let modelSeq = 0;

        const modelFlushUpTo = (targetNow: number) => {
          const due = [...liveModel.values()]
            .filter((t) => t.dueAt <= targetNow)
            .sort((a, b) => a.dueAt - b.dueAt || a.seq - b.seq);
          for (const t of due) {
            modelFired.push(t.label);
            for (const [id, mt] of liveModel) if (mt.label === t.label) liveModel.delete(id);
          }
        };

        for (const op of ops) {
          if (op.kind <= 2) {
            labelCounter += 1;
            const label = `T${labelCounter}`;
            const dueAt = clock.now() + Math.max(0, op.delay);
            const h = clock.setTimeout(label, op.delay);
            handles.push(h);
            liveModel.set(h, { label, dueAt, seq: modelSeq++ });
          } else if (op.kind === 3 && handles.length > 0) {
            const h = handles[op.cancelPick % handles.length]!;
            clock.clearTimeout(h);
            liveModel.delete(h);
          } else {
            modelFlushUpTo(clock.now() + op.advanceMs);
            clock.advance(op.advanceMs);
          }
          expect(clock.fired.map((f) => f.label)).toEqual(modelFired);
        }

        modelFlushUpTo(Number.MAX_SAFE_INTEGER);
        clock.advance(100_000);
        expect(clock.fired.map((f) => f.label)).toEqual(modelFired);
        expect(clock.activeTimersSnapshot()).toHaveLength(0);
        expect(liveModel.size).toBe(0);
      }),
      'cross-window FakeClock timer ordering',
      2000,
    );
  }, 30_000);
});

describe('Seed reproducibility and targeted cancel/budget idempotency checks', () => {
  it('same seed produces identical fast-check counterexample on failure and passes identically on success', async () => {
    const arb = fc.array(fc.integer(), { maxLength: 20 });
    await fc.assert(fc.property(arb, () => true), { seed: 777, numRuns: 30 });
    const extractReport = async () => {
      try {
        await fc.assert(fc.property(arb, (xs) => xs.length < 5), { seed: 777, numRuns: 100, endOnFailure: true });
        return 'NO_FAILURE';
      } catch (e) {
        const msg = (e as Error).message;
        const m = msg.match(/\{[^}]+\}[\s\S]*?Counterexample:[^\n]+/) || msg.match(/Counterexample:[^\n]+/);
        return m ? m[0] : msg;
      }
    };
    expect(await extractReport()).toBe(await extractReport());
    expect(await extractReport()).not.toBe('NO_FAILURE');
  });

  it('first run.cancel emits cancel-lane abort effect and repeated cancel is exact no-op', () => {
    let state = createInitialKernelState('epoch-unit');
    state = applyDecision(state, cmd('c1', 'task.create', { taskId: 't1', title: 'T', objective: 'test objective' }, 1)).state;
    state = applyDecision(state, cmd('c2', 'run.start', { taskId: 't1', runId: 'r1' }, 2)).state;

    const first = decide(state, cmd('cancel-1', 'run.cancel', { runId: 'r1', reason: 'user' }, 3));
    expect(first.ok).toBe(true);
    if (first.ok) {
      expect(first.effects.some((e) => e.lane === 'cancel' && e.kind === 'binding.abort')).toBe(true);
      for (const e of first.events) state = project(state, e);
    }
    expect(state.runs.get('r1')?.status).toBe('cancelled');

    const second = decide(state, cmd('cancel-2', 'run.cancel', { runId: 'r1' }, 4));
    expect(second.ok).toBe(true);
    if (second.ok) {
      expect(second.events).toHaveLength(0);
      expect(second.effects).toHaveLength(0);
    }
    assertBasicInvariants(state);
  });

  it('budget exhaustion rejects or transitions without negative remaining budget', () => {
    let state = createInitialKernelState('epoch-budget');
    state = applyDecision(state, cmd('b1', 'task.create', { taskId: 'tb', title: 'B', objective: 'budget test objective', budget: { maxCostUsd: 0.01 } }, 1)).state;
    state = applyDecision(state, cmd('b2', 'run.start', { taskId: 'tb', runId: 'rb' }, 2)).state;

    for (let i = 0; i < 20; i++) {
      const r = applyDecision(state, cmd(`bp-${i}`, 'prompt.submit', { runId: 'rb', text: 'x', estimatedCostUsd: 0.02 }, 10 + i));
      state = r.state;
      assertBasicInvariants(state);
    }
    expect(state.runs.get('rb')?.status).toBe('budget_exhausted');
  });
});
