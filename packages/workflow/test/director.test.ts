import { describe, it, expect, afterEach } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import type { WorkflowIR } from '../src/ir.js';
import { compileWorkflowIR } from '../src/ir.js';
import {
  decideTransition,
  completeNodeAttempt,
  createWorkflowRun,
  recoverRunState,
  InvalidOutcomeError,
  WorkflowDirector,
} from '../src/director.js';
import type { DirectorEffect } from '../src/director.js';
import { WorkflowRunRepo } from '../src/run-repo.js';

const tmpDirs: string[] = [];
const openDbs: DatabaseSync[] = [];

function makeTempDir(): string {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'wb-wfl02-dir-')));
  expect(dir.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  expect(path.basename(dir).startsWith('wb-wfl02-dir-')).toBe(true);
  tmpDirs.push(dir);
  return dir;
}

function openMigratedDb(file: string): DatabaseSync {
  const db = new DatabaseSync(file);
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec(fs.readFileSync('packages/storage/migrations/001_core.sql', 'utf8'));
  db.exec(fs.readFileSync('packages/storage/migrations/003_workflow_verification.sql', 'utf8'));
  openDbs.push(db);
  return db;
}

function closeDb(db: DatabaseSync): void {
  const idx = openDbs.indexOf(db);
  if (idx >= 0) openDbs.splice(idx, 1);
  db.close();
}

afterEach(() => {
  while (openDbs.length > 0) {
    try { openDbs.pop()?.close(); } catch { /* already closed */ }
  }
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop();
    if (!d) continue;
    const real = fs.realpathSync(d);
    expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
    expect(path.basename(real).startsWith('wb-wfl02-dir-')).toBe(true);
    fs.rmSync(real, { recursive: true, force: true });
  }
});

function compileIr(raw: Record<string, unknown>): WorkflowIR {
  const r = compileWorkflowIR(raw);
  if (!r.ok) throw new Error(`IR compile failed: ${JSON.stringify(r.errors)}`);
  return r.ir;
}

function deepFreeze<T>(value: T): T {
  if (value && typeof value === 'object') {
    for (const k of Object.keys(value as Record<string, unknown>)) {
      deepFreeze((value as Record<string, unknown>)[k]);
    }
    Object.freeze(value);
  }
  return value;
}

function activeEffects(effects: DirectorEffect[]): DirectorEffect[] {
  return effects.filter((e) => e.type === 'start_agent_step' || e.type === 'start_job' || e.type === 'open_gate');
}

describe('WorkflowDirector pure state machine', () => {
  it('emits start_agent_step with outcomes and outputSchema and supports both completeNodeAttempt call forms', () => {
    const ir = compileIr({
      id: 'wf_agent',
      entryNodeId: 'write',
      nodes: [
        {
          id: 'write',
          kind: 'agent_task',
          role: 'writer',
          outcomes: ['pass', 'needs_repair'],
          outcomeSchema: { type: 'object', properties: { summary: { type: 'string' } } },
        },
        { id: 'verify', kind: 'job', jobKind: 'verify', commandRef: 'gate:static' },
      ],
      edges: [
        { from: 'write', to: 'verify', on: 'pass' },
        { from: 'write', to: 'write', on: 'needs_repair' },
      ],
    });

    const started = createWorkflowRun('run-agent-1', ir, 1000);
    expect(started.nextState.status).toBe('running');
    const agentEff = started.effects.find((e) => e.type === 'start_agent_step');
    expect(agentEff).toMatchObject({
      type: 'start_agent_step',
      nodeId: 'write',
      outcomes: ['pass', 'needs_repair'],
      outputSchema: { type: 'object', properties: { summary: { type: 'string' } } },
      role: 'writer',
    });

    const attemptId = started.nextState.activeAttemptIds[0];
    const att = started.nextState.attempts[attemptId];
    expect(att.status).toBe('running');

    const r1 = completeNodeAttempt({
      runState: started.nextState,
      runId: 'run-agent-1',
      attemptId,
      executionId: att.executionId,
      outcome: 'pass',
      output: { summary: 'done' },
      now: 2000,
    });
    expect(r1.nextState.completedNodes.write.outcome).toBe('pass');
    expect(r1.effects.some((e) => e.type === 'start_job' && e.nodeId === 'verify')).toBe(true);
    expect(r1.nextState.attempts[attemptId].status).toBe('completed');

    // Positional overload + duplicate delivery idempotency.
    const dup = completeNodeAttempt(r1.nextState, { attemptId, outcome: 'pass' }, 2500);
    expect(dup.effects).toEqual([]);
    const verifyEffCount = r1.effects.filter((e) => e.type === 'start_job').length;
    expect(verifyEffCount).toBe(1);
  });

  it('throws InvalidOutcomeError on undeclared outcome without mutating attempt (remains running, re-reportable)', () => {
    const ir = compileIr({
      id: 'wf_outcome',
      entryNodeId: 'write',
      nodes: [{ id: 'write', kind: 'agent_task', outcomes: ['pass', 'fail'] }],
      edges: [],
    });
    const started = createWorkflowRun('run-oc', ir, 10);
    const frozen = deepFreeze(started.nextState);
    const attemptId = frozen.activeAttemptIds[0];

    expect(() => completeNodeAttempt(frozen, { attemptId, outcome: 'bogus_outcome' }, 20)).toThrow(InvalidOutcomeError);
    try {
      completeNodeAttempt(frozen, { attemptId, outcome: 'bogus_outcome' }, 20);
    } catch (err) {
      expect(err).toBeInstanceOf(InvalidOutcomeError);
      expect((err as InvalidOutcomeError).code).toBe('INVALID_OUTCOME');
    }
    expect(frozen.attempts[attemptId].status).toBe('running');
    expect(frozen.activeAttemptIds).toContain(attemptId);

    const retry = completeNodeAttempt(frozen, { attemptId, outcome: 'pass' }, 30);
    expect(retry.nextState.attempts[attemptId].status).toBe('completed');
    expect(retry.nextState.status).toBe('succeeded');
  });

  it('bounds loop maxLoops=3 and routes 4th entry through onMaxLoopsExceeded (node id and edge label forms)', () => {
    const irById = compileIr({
      id: 'wf_loop_id',
      entryNodeId: 'loop_job',
      nodes: [
        { id: 'loop_job', kind: 'job', commandRef: 'cmd:loop', outcomes: ['again'], maxLoops: 3, onMaxLoopsExceeded: 'exit_job' },
        { id: 'exit_job', kind: 'job', commandRef: 'cmd:exit', outcomes: ['pass'] },
      ],
      edges: [
        { from: 'loop_job', to: 'loop_job', on: 'again' },
        { from: 'exit_job', to: 'loop_job', on: 'pass' },
      ],
    });

    let state = createWorkflowRun('run-loop-1', irById, 0).nextState;
    for (let i = 0; i < 3; i++) {
      const loopAttempt = Object.values(state.attempts).find((a) => a.nodeId === 'loop_job' && a.status === 'running');
      expect(loopAttempt, `loop iteration ${i + 1} should be running`).toBeDefined();
      const res = decideTransition(state, { type: 'step_completed', attemptId: loopAttempt!.attemptId, outcome: 'again' }, 100 + i * 10);
      state = res.nextState;
    }
    const loopAttempts = Object.values(state.attempts).filter((a) => a.nodeId === 'loop_job');
    expect(loopAttempts).toHaveLength(3);
    expect(state.nodeAttemptSeq.loop_job).toBe(3);
    expect(state.attempts[state.activeAttemptIds[0]].nodeId).toBe('exit_job');

    const irByLabel = compileIr({
      id: 'wf_loop_label',
      entryNodeId: 'agent_loop',
      nodes: [
        { id: 'agent_loop', kind: 'agent_task', outcomes: ['continue', 'stop'], maxLoops: 3, onMaxLoopsExceeded: 'exhausted' },
        { id: 'finish', kind: 'job', commandRef: 'cmd:finish' },
      ],
      edges: [
        { from: 'agent_loop', to: 'agent_loop', on: 'continue' },
        { from: 'agent_loop', to: 'finish', on: 'exhausted' },
      ],
    });
    let s2 = createWorkflowRun('run-loop-2', irByLabel, 0).nextState;
    for (let i = 0; i < 3; i++) {
      const aid = s2.activeAttemptIds[0];
      s2 = decideTransition(s2, { type: 'step_completed', attemptId: aid, outcome: 'continue' }, i + 1).nextState;
    }
    expect(Object.values(s2.attempts).filter((a) => a.nodeId === 'agent_loop')).toHaveLength(3);
    expect(s2.activeAttemptIds.map((id) => s2.attempts[id].nodeId)).toEqual(['finish']);
  });

  it('handles sleep, gate (resolve/expire), wait_event and subgraph transitions with persistent timer ops', () => {
    const ir = compileIr({
      id: 'wf_types',
      entryNodeId: 'slp',
      nodes: [
        { id: 'slp', kind: 'sleep', durationMs: 500 },
        { id: 'wt', kind: 'wait_event', eventType: 'pr_merged', correlationKey: 'repo-1', timeoutMs: 2000, onTimeout: 'fallback' },
        { id: 'fallback', kind: 'job', commandRef: 'cmd:fallback' },
        { id: 'g', kind: 'gate', gateId: 'gate-risk', choices: ['approve', 'reject'], timeoutMs: 3000, onTimeout: 'fallback' },
        { id: 'sub', kind: 'subgraph', workflowId: 'wf_sub_child' },
      ],
      edges: [
        { from: 'slp', to: 'wt', on: 'pass' },
        { from: 'wt', to: 'g', on: 'event_received' },
        { from: 'g', to: 'sub', on: 'approve' },
      ],
    });

    const r0 = createWorkflowRun('run-types', ir, 1000);
    expect(r0.effects.some((e) => e.type === 'schedule_timer' && e.kind === 'sleep' && e.fireAt === 1500)).toBe(true);
    expect(r0.timers.some((t) => t.op === 'schedule' && t.fireAt === 1500)).toBe(true);
    const sleepTimerId = r0.timers[0].op === 'schedule' ? r0.timers[0].timerId : '';

    const r1 = decideTransition(r0.nextState, { type: 'timer_fired', timerId: sleepTimerId }, 1500);
    expect(r1.effects.some((e) => e.type === 'schedule_timer' && e.kind === 'wait_event_timeout')).toBe(true);

    // Wrong event type / correlation does not satisfy wait_event.
    const wrongEv = decideTransition(r1.nextState, { type: 'event_received', eventType: 'other_event', correlationKey: 'repo-1' }, 1600);
    expect(wrongEv.nextState.activeAttemptIds).toHaveLength(1);

    const goodEv = decideTransition(wrongEv.nextState, { type: 'event_received', eventType: 'pr_merged', correlationKey: 'repo-1' }, 1700);
    expect(goodEv.effects.some((e) => e.type === 'open_gate' && e.gateId === 'gate-risk')).toBe(true);
    expect(goodEv.timers.some((t) => t.op === 'cancel')).toBe(true);

    // Duplicate timer_fired is a pure no-op.
    const dupTimer = decideTransition(goodEv.nextState, { type: 'timer_fired', timerId: sleepTimerId }, 1800);
    expect(dupTimer.effects).toEqual([]);

    // Gate timeout routes to onTimeout fallback rather than approving.
    const gateTimer = Object.values(goodEv.nextState.timers).find((t) => t.kind === 'gate_timeout');
    expect(gateTimer).toBeDefined();
    const expired = decideTransition(goodEv.nextState, { type: 'timer_fired', timerId: gateTimer!.timerId }, 4700);
    expect(expired.effects.some((e) => e.type === 'start_job' && e.nodeId === 'fallback')).toBe(true);
    expect(expired.effects.some((e) => e.nodeId === 'sub')).toBe(false);

    // gate_resolved happy path to subgraph.
    const resolved = decideTransition(goodEv.nextState, { type: 'gate_resolved', choice: 'approve', gateId: 'gate-risk' }, 2000);
    const subEff = resolved.effects.find((e) => e.type === 'start_job' && e.jobKind === 'subgraph');
    expect(subEff).toMatchObject({ type: 'start_job', nodeId: 'sub', jobKind: 'subgraph', commandRef: 'wf_sub_child' });
  });

  it('supports pause/resume (deferred activation) and cancel (attempt + timer cancellation)', () => {
    const ir = compileIr({
      id: 'wf_pause',
      entryNodeId: 'a',
      nodes: [
        { id: 'a', kind: 'agent_task', outcomes: ['pass'] },
        { id: 'b', kind: 'sleep', durationMs: 1000 },
        { id: 'c', kind: 'agent_task', outcomes: ['pass'] },
      ],
      edges: [
        { from: 'a', to: 'b', on: 'pass' },
        { from: 'b', to: 'c', on: 'pass' },
      ],
    });
    const r0 = createWorkflowRun('run-pause', ir, 0);
    const paused = decideTransition(r0.nextState, { type: 'pause' }, 10);
    expect(paused.nextState.status).toBe('paused');

    const aId = paused.nextState.activeAttemptIds[0];
    const whilePaused = decideTransition(paused.nextState, { type: 'step_completed', attemptId: aId, outcome: 'pass' }, 20);
    expect(whilePaused.effects.filter((e) => e.type === 'schedule_timer')).toEqual([]);
    expect(whilePaused.nextState.deferredNodeIds).toContain('b');

    const resumed = decideTransition(whilePaused.nextState, { type: 'resume' }, 30);
    expect(resumed.nextState.status).toBe('running');
    expect(resumed.effects.some((e) => e.type === 'schedule_timer' && e.kind === 'sleep')).toBe(true);

    const cancelled = decideTransition(resumed.nextState, { type: 'cancel', reason: 'user_abort' }, 40);
    expect(cancelled.nextState.status).toBe('cancelled');
    expect(cancelled.effects.some((e) => e.type === 'cancel_attempt')).toBe(true);
    expect(cancelled.timers.some((t) => t.op === 'cancel')).toBe(true);

    const afterCancel = decideTransition(cancelled.nextState, { type: 'timer_fired', timerId: Object.keys(cancelled.nextState.timers)[0] }, 50);
    expect(afterCancel.effects).toEqual([]);
  });

  it('is deterministic, side-effect-free (no Date.now / Math.random / randomUUID), and never mutates frozen input', () => {
    const ir = compileIr({
      id: 'wf_pure',
      entryNodeId: 'a',
      nodes: [
        { id: 'a', kind: 'agent_task', outcomes: ['pass'] },
        { id: 'g', kind: 'gate', timeoutMs: 1000 },
      ],
      edges: [{ from: 'a', to: 'g', on: 'pass' }],
    });
    const r0 = createWorkflowRun('run-pure', ir, 1000);
    const frozen = deepFreeze(r0.nextState);
    const snapshot = JSON.stringify(frozen);

    const realDateNow = Date.now;
    const realRandom = Math.random;
    const realUuid = crypto.randomUUID;
    try {
      Date.now = () => { throw new Error('Date.now forbidden in pure transition'); };
      Math.random = () => { throw new Error('Math.random forbidden in pure transition'); };
      crypto.randomUUID = () => { throw new Error('randomUUID forbidden in pure transition'); };

      const input = { type: 'step_completed' as const, attemptId: frozen.activeAttemptIds[0], outcome: 'pass' };
      const out1 = decideTransition(frozen, input, 123456);
      const out2 = WorkflowDirector.decideTransition(frozen, input, 123456);
      expect(out1).toEqual(out2);
      expect(out1.nextState.timers && Object.keys(out1.nextState.timers).length).toBe(1);
    } finally {
      Date.now = realDateNow;
      Math.random = realRandom;
      crypto.randomUUID = realUuid;
    }

    expect(JSON.stringify(frozen)).toBe(snapshot);
  });

  it('persists via WorkflowRunRepo and recovers after kill without re-spawning completed/running nodes or double-firing timers', () => {
    const dir = makeTempDir();
    const dbFile = path.join(dir, 'runs.sqlite');
    const ir = compileIr({
      id: 'wf_recover',
      entryNodeId: 'a',
      nodes: [
        { id: 'a', kind: 'agent_task', outcomes: ['pass'] },
        { id: 'b', kind: 'job', commandRef: 'cmd:b', outcomes: ['pass'] },
        { id: 's', kind: 'sleep', durationMs: 500 },
        { id: 'tail', kind: 'agent_task', outcomes: ['pass'] },
      ],
      edges: [
        { from: 'a', to: 'b', on: 'pass' },
        { from: 'b', to: 's', on: 'pass' },
        { from: 's', to: 'tail', on: 'pass' },
      ],
    });

    const db1 = openMigratedDb(dbFile);
    const repo1 = new WorkflowRunRepo(db1, { now: () => 1000 });
    const r0 = createWorkflowRun('run-kill-1', ir, 1000);
    repo1.saveRun(r0.nextState);
    const aAttemptId = r0.nextState.activeAttemptIds[0];

    // Advance a -> b (b is running when "crash" happens).
    const r1 = decideTransition(r0.nextState, { type: 'step_completed', attemptId: aAttemptId, outcome: 'pass' }, 1100);
    repo1.save(r1.nextState);
    expect(repo1.loadAttempts('run-kill-1')).toHaveLength(2);

    // Kill process 1 (close DB without checkpoint hooks) and reopen fresh instances.
    closeDb(db1);

    const db2 = openMigratedDb(dbFile);
    const repo2 = new WorkflowRunRepo(db2, { now: () => 1200 });
    const loaded = repo2.loadRun('run-kill-1');
    expect(loaded).not.toBeNull();
    expect(loaded!.status).toBe('running');

    const rec1 = recoverRunState(loaded!, 1200);
    const reconcile = rec1.effects.filter((e) => e.type === 'reconcile_attempt');
    expect(reconcile).toHaveLength(1);
    const bAtt = Object.values(loaded!.attempts).find((a) => a.nodeId === 'b')!;
    expect(reconcile[0]).toMatchObject({ attemptId: bAtt.attemptId, executionId: bAtt.executionId, nodeId: 'b' });
    expect(activeEffects(rec1.effects)).toEqual([]);

    // Replay stale completion of already-completed 'a' -> no duplicate spawn of b.
    const replayA = decideTransition(loaded!, { type: 'step_completed', attemptId: aAttemptId, outcome: 'pass' }, 1210);
    expect(replayA.effects).toEqual([]);
    expect(Object.values(replayA.nextState.attempts).filter((a) => a.nodeId === 'b')).toHaveLength(1);

    // Finish b -> schedules sleep timer -> persist -> simulate crash before timer fires -> restart at time past fireAt.
    const r2 = decideTransition(loaded!, { type: 'step_completed', attemptId: bAtt.attemptId, outcome: 'pass' }, 1300);
    repo2.save(r2.nextState);
    const sleepTimerRow = repo2.loadPendingTimers('run-kill-1', 99999).find((t) => t.kind === 'sleep');
    expect(sleepTimerRow).toBeDefined();
    const sleepTimerId = String(sleepTimerRow!.id);

    closeDb(db2);

    const db3 = openMigratedDb(dbFile);
    const repo3 = new WorkflowRunRepo(db3, { now: () => 2000 });
    const loaded3 = repo3.loadRun('run-kill-1')!;
    const rec3 = recoverRunState(loaded3, 2000);
    // requeue_timer emitted once, status NOT blindly marked fired by recovery itself.
    const requeue = rec3.effects.filter((e) => e.type === 'requeue_timer');
    expect(requeue.map((e) => e.timerId)).toEqual([sleepTimerId]);
    expect(rec3.nextState.timers[sleepTimerId].status).toBe('pending');
    expect(rec3.timers.some((t) => t.op === 'schedule')).toBe(false); // already due, requeued instead of re-scheduled far future
    expect(activeEffects(rec3.effects)).toEqual([]); // sleep has no executor reconcile

    // Re-running recovery is idempotent for already requeued timers (state tracks requeuedTimerIds).
    const rec3again = recoverRunState(rec3.nextState, 2001);
    expect(rec3again.nextState.requeuedTimerIds).toEqual([sleepTimerId]);

    // Deliver timer_fired twice after restart: only first advances to tail.
    const fire1 = decideTransition(rec3.nextState, { type: 'timer_fired', timerId: sleepTimerId }, 2002);
    expect(fire1.effects.some((e) => e.type === 'start_agent_step' && e.nodeId === 'tail')).toBe(true);
    repo3.saveRun(fire1.nextState);
    const fire2 = decideTransition(fire1.nextState, { type: 'timer_fired', timerId: sleepTimerId }, 2003);
    expect(fire2.effects).toEqual([]);

    // DB cascade cleanup check.
    expect(repo3.loadAttempts('run-kill-1').length).toBe(4);
    repo3.deleteRun('run-kill-1');
    expect(repo3.loadRun('run-kill-1')).toBeNull();
    expect(repo3.loadAttempts('run-kill-1')).toEqual([]);
    expect(repo3.loadPendingTimers('run-kill-1')).toEqual([]);
  });
});
