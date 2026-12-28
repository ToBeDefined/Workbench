import fs from 'node:fs';
import { describe, expect, it } from 'vitest';
import type { DomainEvent } from '@wb/contracts/events';
import { DomainEventSchema } from '@wb/contracts/events';
import {
  createInitialKernelState,
  serializeKernelState,
  deserializeKernelState,
  type KernelState,
} from '../src/state.js';
import { project, replayEvents } from '../src/project.js';
import { assertInvariants, checkInvariants } from '../src/invariants.js';

let seqCounter = 0;
function ev(type: string, payload: Record<string, unknown>, extra: Partial<DomainEvent> = {}): DomainEvent {
  const seq = ++seqCounter;
  return DomainEventSchema.parse({
    eventId: `evt_${seq}`,
    seq,
    epoch: 'ep-krn',
    type,
    schemaVersion: 1,
    occurredAt: 1_700_000_000_000 + seq,
    payload,
    ...extra,
  });
}

describe('kernel pure project & replay determinism', () => {
  it('snapshot + tail replay equals full replay; duplicate eventIds ignored; pending requests closed in order', () => {
    seqCounter = 0;
    const events: DomainEvent[] = [
      ev('task_created', { title: 'T', objective: 'O', budget: { maxCostUsd: 5, maxTurns: 10 } }, { taskId: 'task_1' }),
      ev('work_unit_created', { title: 'WU1' }, { taskId: 'task_1', workUnitId: 'wu_1' }),
      ev('run_started', {}, { taskId: 'task_1', runId: 'run_1' }),
      ev('binding_opened', { bindingId: 'bind_1', driverKind: 'omp-rpc' }, { taskId: 'task_1', runId: 'run_1', threadId: 'thr_1' }),
      ev('attempt_started', { attemptId: 'att_1' }, { taskId: 'task_1', runId: 'run_1', workUnitId: 'wu_1' }),
      ev('permission_requested', { requestId: 'req_b', bindingId: 'bind_1' }, { runId: 'run_1' }),
      ev('permission_requested', { requestId: 'req_a', bindingId: 'bind_1' }, { runId: 'run_1' }),
      ev('prompt_intent', { promptId: 'p1', logicalTurnKey: 'lt_1', text: 'go' }, { taskId: 'task_1', runId: 'run_1' }),
      ev('turn_started', { turnId: 'turn_1' }, { taskId: 'task_1', runId: 'run_1' }),
      ev('request_resolved', { requestId: 'req_b', outcome: 'selected' }, { runId: 'run_1' }),
      // Later cancel -> closes req_a (still pending); req_b already resolved so its earlier close index retained
      ev('run_cancelled', { reason: 'stop' }, { taskId: 'task_1', runId: 'run_1' }),
      // Late tool/turn events after terminal run must not reactivate run
      ev('tool_started', { toolCallId: 'late_tool_1' }, { taskId: 'task_1', runId: 'run_1' }),
      ev('prompt_intent', { promptId: 'late_p', logicalTurnKey: 'late_lt' }, { taskId: 'task_1', runId: 'run_1' }),
      ev('turn_started', { turnId: 'late_turn' }, { taskId: 'task_1', runId: 'run_1' }),
    ];

    const all = events.map((e) => DomainEventSchema.parse(e));
    for (const e of all) assertInvariants(replayEvents(createInitialKernelState('ep-krn'), all));

    const fromScratch = replayEvents(createInitialKernelState('ep-krn'), all);
    const mid = replayEvents(createInitialKernelState('ep-krn'), all.slice(0, 8));
    const fromSnap = replayEvents(deserializeKernelState(serializeKernelState(mid)), all.slice(8));

    expect(fromSnap).toEqual(fromScratch);
    expect(serializeKernelState(fromSnap)).toBe(serializeKernelState(fromScratch));

    // Check pending requests close semantics
    const b = fromScratch.bindings.get('bind_1')!;
    expect(b.pendingRequests.req_b.status).toBe('resolved');
    expect(b.pendingRequests.req_a.status).toBe('cancelled');
    expect(b.pendingRequests.req_a.closedAtAppliedIndex).toBeGreaterThan(b.pendingRequests.req_b.closedAtAppliedIndex!);

    // Late events must not reactivate run or count new prompts/turns
    const run = fromScratch.runs.get('run_1')!;
    expect(run.status).toBe('cancelled');
    expect(run.promptCount).toBe(1);
    expect(run.toolCalls.late_tool_1).toBeUndefined();
    expect(run.turns.late_turn).toBeUndefined();
    assertInvariants(fromScratch);
  });

  it('replaying same eventId twice returns exact same state reference without double counting', () => {
    seqCounter = 100;
    const s0 = createInitialKernelState();
    const s1 = project(s0, ev('task_created', { title: 'T', objective: 'O' }, { taskId: 't1' }));
    const s2 = project(s1, ev('run_started', {}, { runId: 'r1' }));
    const prompt = ev('prompt_intent', { logicalTurnKey: 'L1', promptId: 'p1' }, { runId: 'r1' });
    const s3 = project(s2, prompt);
    const s4 = project(s3, prompt); // exact same eventId
    const dupLogicalNewEventId = project(s4, { ...prompt, eventId: 'evt_different_id' }); // same logicalTurnKey, diff eventId

    expect(s4).toBe(s3);
    expect(dupLogicalNewEventId.runs.get('r1')!.promptCount).toBe(1);
    expect(dupLogicalNewEventId.budgets.get('t1')).toBeDefined();
    assertInvariants(dupLogicalNewEventId);
  });

  it('assertInvariants catches >1 active attempt, negative budget and active attempt on terminal run', () => {
    const base: KernelState = createInitialKernelState();
    const badAttempts = {
      ...base,
      attempts: new Map([
        ['a1', { id: 'a1', workUnitId: 'w', runId: 'r', generation: 1, status: 'running' as const, startedAt: 1 }],
        ['a2', { id: 'a2', workUnitId: 'w', runId: 'r', generation: 1, status: 'queued' as const, startedAt: 1 }],
      ]),
    };
    expect(checkInvariants(badAttempts).some((v) => v.includes('active attempts'))).toBe(true);
    expect(() => assertInvariants(badAttempts)).toThrow(/active attempts/);

    const badBudget = {
      ...base,
      budgets: new Map([['t', { taskId: 't', maxCostUsd: 1, spentCostUsd: 2, reservedCostUsd: 0, spentTokens: 0, usedTurns: 0, exhausted: false }]]),
    };
    expect(checkInvariants(badBudget).length).toBeGreaterThan(0);

    const badTerminal = {
      ...base,
      runs: new Map([['r1', { id: 'r1', taskId: 't', status: 'succeeded' as const, generation: 1, promptCount: 0, turnCount: 0, promptIntents: {}, promptStates: {}, turns: {}, toolCalls: {}, startedAt: 1, updatedAt: 1 }]]),
      attempts: new Map([['a1', { id: 'a1', workUnitId: 'w', runId: 'r1', generation: 1, status: 'running' as const, startedAt: 1 }]]),
    };
    expect(checkInvariants(badTerminal).some((v) => v.includes('terminal run'))).toBe(true);
  });

  it('kernel src uses zero node:* imports and no Date.now/Math.random', () => {
    const dir = new URL('../src/', import.meta.url).pathname;
    const files = fs.readdirSync(dir).filter((f) => f.endsWith('.ts'));
    for (const f of files) {
      const txt = fs.readFileSync(`${dir}/${f}`, 'utf8');
      expect(txt).not.toMatch(/from\s+['"]node:/);
      expect(txt).not.toContain('Date.now');
      expect(txt).not.toContain('Math.random');
    }
  });
});
