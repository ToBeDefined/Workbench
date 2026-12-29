import { describe, it, expect, afterEach } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { WorkflowExecutor } from '../src/executor.js';
import { WorkflowRunRepo } from '../src/run-repo.js';
import { classifyInspectedAttempt } from '../src/attempt-reconciler.js';
import { compileWorkflowIR } from '../src/ir.js';
import type { WorkflowIR } from '../src/ir.js';
import type { NodeAttemptState } from '../src/director.js';
import type { AgentStepRunnerPort, JobStepRunnerPort } from '../src/ports.js';

const tmpDirs: string[] = [];
const openDbs: DatabaseSync[] = [];

function makeTempDir(): string {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'wb-wfe01-rec-')));
  expect(dir.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  expect(path.basename(dir).startsWith('wb-wfe01-rec-')).toBe(true);
  tmpDirs.push(dir);
  return dir;
}

function openDb(file: string): DatabaseSync {
  const db = new DatabaseSync(file);
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec(fs.readFileSync('packages/storage/migrations/001_core.sql', 'utf8'));
  db.exec(fs.readFileSync('packages/storage/migrations/003_workflow_verification.sql', 'utf8'));
  openDbs.push(db);
  return db;
}

function closeDb(db: DatabaseSync): void {
  const i = openDbs.indexOf(db);
  if (i >= 0) openDbs.splice(i, 1);
  db.close();
}

afterEach(() => {
  while (openDbs.length > 0) {
    try { openDbs.pop()?.close(); } catch { /* closed */ }
  }
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop();
    if (!d) continue;
    const real = fs.realpathSync(d);
    expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
    expect(path.basename(real).startsWith('wb-wfe01-rec-')).toBe(true);
    fs.rmSync(real, { recursive: true, force: true });
  }
});

function compileIr(raw: Record<string, unknown>): WorkflowIR {
  const r = compileWorkflowIR(raw);
  if (!r.ok) throw new Error(`IR invalid: ${JSON.stringify(r.errors)}`);
  return r.ir;
}

const sampleAtt: Pick<NodeAttemptState, 'attemptId' | 'nodeId' | 'kind' | 'status' | 'declaredOutcomes' | 'generation'> = {
  attemptId: 'att_1',
  nodeId: 'n1',
  kind: 'job',
  status: 'running',
  declaredOutcomes: ['pass', 'fail'],
  generation: 1,
};

describe('AttemptReconciler classification', () => {
  it('distinguishes resumable, completed_pending, unknown_outcome, failed_or_cancelled and cancel_cleanup', () => {
    expect(classifyInspectedAttempt(sampleAtt, { status: 'running' }).disposition).toBe('resumable');
    expect(classifyInspectedAttempt(sampleAtt, { status: 'succeeded', outcome: 'pass' }).disposition).toBe('completed_pending');
    expect(classifyInspectedAttempt(sampleAtt, null).disposition).toBe('unknown_outcome');
    expect(classifyInspectedAttempt(sampleAtt, { status: 'not_found' }).disposition).toBe('unknown_outcome');
    expect(classifyInspectedAttempt(sampleAtt, { status: 'failed' }).disposition).toBe('failed_or_cancelled');
    expect(classifyInspectedAttempt({ ...sampleAtt, status: 'cancel_requested' }, { status: 'running' }).disposition).toBe('cancel_cleanup');
    expect(
      classifyInspectedAttempt({ ...sampleAtt, kind: 'agent_task' }, { status: 'settled', turnSettled: true, lastReply: 'done, outcome: pass' }, { allowImplicitOutcome: true }),
    ).toMatchObject({ disposition: 'completed_pending', outcome: 'pass' });
    expect(
      classifyInspectedAttempt({ ...sampleAtt, kind: 'agent_task' }, { status: 'settled', turnSettled: true, lastReply: 'done, outcome: pass' }, { allowImplicitOutcome: false }).disposition,
    ).toBe('unknown_outcome');
  });
});

describe('Executor restart reconciliation with WorkflowRunRepo persistence (no blind side-effect replay)', () => {
  const ir = (): WorkflowIR =>
    compileIr({
      id: 'wf_recovery',
      entryNodeId: 'prep',
      nodes: [
        { id: 'prep', kind: 'agent_task', outcomes: ['pass'] },
        { id: 'side_effect', kind: 'job', commandRef: 'deploy:non-idempotent-side-effect', outcomes: ['pass', 'fail'] },
        { id: 'done_ok', kind: 'job', commandRef: 'cmd:done-ok', outcomes: ['pass'] },
        { id: 'recovery_fail', kind: 'job', commandRef: 'cmd:recovery-fail', outcomes: ['pass'] },
      ],
      edges: [
        { from: 'prep', to: 'side_effect', on: 'pass' },
        { from: 'side_effect', to: 'done_ok', on: 'pass' },
        { from: 'side_effect', to: 'recovery_fail', on: 'fail' },
      ],
    });

  function makePersistenceRepo(db: DatabaseSync): WorkflowRunRepo {
    return new WorkflowRunRepo(db, { now: () => 1000 });
  }

  async function seedRunningSideEffect(dbFile: string): Promise<{ attemptId: string; extId: string; prepStarts: number }> {
    const db1 = openDb(dbFile);
    const repo1 = makePersistenceRepo(db1);
    let prepStarts = 0;
    const agentRunner: AgentStepRunnerPort = {
      start: async (req) => {
        if (req.nodeId === 'prep') prepStarts++;
        return { executionId: `agent_ext_${req.attemptId}`, status: 'running' };
      },
      cancel: async () => undefined,
      inspect: async () => ({ status: 'running' }),
    };
    let sideEffectTotalStarts = 0;
    const jobRunner: JobStepRunnerPort = {
      start: async (req) => {
        if (req.nodeId === 'side_effect') sideEffectTotalStarts++;
        return { executionId: `job_ext_${req.attemptId}`, status: 'running' };
      },
      cancel: async () => undefined,
      inspect: async () => ({ status: 'running' }),
    };

    const exec1 = new WorkflowExecutor(
      { agentRunner, jobRunner, persistence: { saveRun: (s) => repo1.saveRun(s), loadRun: (id) => repo1.loadRun(id) } },
      { autoFireTimers: false, clock: () => 1000 },
    );
    await exec1.startRun(ir(), { runId: 'run-rec' });
    const prepAttId = exec1.state.activeAttemptIds[0];
    await exec1.receiveOutcomeReport({ attemptId: prepAttId, outcome: 'pass' });

    const sideAtt = Object.values(exec1.state.attempts).find((a) => a.nodeId === 'side_effect')!;
    expect(sideAtt.status).toBe('running');
    expect(sideEffectTotalStarts).toBe(1);
    expect(exec1.getExternalExecutionId(sideAtt.attemptId)).toBe(`job_ext_${sideAtt.attemptId}`);

    // Simulate abrupt daemon kill (no graceful cancel/finalize on running side_effect).
    closeDb(db1);
    return { attemptId: sideAtt.attemptId, extId: `job_ext_${sideAtt.attemptId}`, prepStarts };
  }

  it('resumable running handle: re-attaches via inspect without re-calling start, then finishes normally once', async () => {
    const dir = makeTempDir();
    const dbFile = path.join(dir, 'resumable.sqlite');
    const seed = await seedRunningSideEffect(dbFile);

    const db2 = openDb(dbFile);
    const repo2 = makePersistenceRepo(db2);
    const agentStarts: string[] = [];
    const jobStarts: string[] = [];
    const inspectedIds: string[] = [];

    const agentRunner: AgentStepRunnerPort = {
      start: async (req) => {
        agentStarts.push(req.nodeId);
        return { executionId: `new_agent_${req.attemptId}`, status: 'running' };
      },
      cancel: async () => undefined,
      inspect: async () => ({ status: 'running' }),
    };
    const jobRunner: JobStepRunnerPort = {
      start: async (req) => {
        jobStarts.push(req.nodeId);
        if (req.nodeId === 'done_ok') return { executionId: `job_${req.attemptId}`, status: 'succeeded', outcome: 'pass' };
        return { executionId: `job_${req.attemptId}`, status: 'running' };
      },
      cancel: async () => undefined,
      inspect: async (execId) => {
        inspectedIds.push(execId);
        if (execId === seed.extId) return { executionId: execId, status: 'running' };
        return { executionId: execId, status: 'running' };
      },
    };

    const exec2 = new WorkflowExecutor(
      { agentRunner, jobRunner, persistence: { saveRun: (s) => repo2.saveRun(s), loadRun: (id) => repo2.loadRun(id) } },
      { autoFireTimers: false, clock: () => 2000 },
    );
    await exec2.restore('run-rec');

    // side_effect was re-attached by external handle id; neither prep nor side_effect was re-spawned.
    expect(inspectedIds).toContain(seed.extId);
    expect(jobStarts).toEqual([]); // done_ok not started while side_effect still running
    expect(agentStarts).toEqual([]); // prep already completed
    expect(exec2.lastReconciliation?.resumable.map((e) => e.attemptId)).toContain(seed.attemptId);
    expect(exec2.state.attempts[seed.attemptId].status).toBe('running');

    // Now external side_effect reports completion -> downstream done_ok starts once -> run succeeds.
    await exec2.receiveOutcomeReport({ attemptId: seed.attemptId, executionId: seed.extId, outcome: 'pass' });
    expect(jobStarts).toEqual(['done_ok']);
    expect(exec2.state.status).toBe('succeeded');
    closeDb(db2);
  });

  it('completed_pending: inspect finds outcome already produced during downtime and settles it exactly once', async () => {
    const dir = makeTempDir();
    const dbFile = path.join(dir, 'completed.sqlite');
    const seed = await seedRunningSideEffect(dbFile);

    const db2 = openDb(dbFile);
    const repo2 = makePersistenceRepo(db2);
    const jobStarts: string[] = [];
    const jobRunner: JobStepRunnerPort = {
      start: async (req) => {
        jobStarts.push(req.nodeId);
        return { executionId: `job_${req.attemptId}`, status: 'succeeded', outcome: 'pass' };
      },
      cancel: async () => undefined,
      inspect: async (execId) => (execId === seed.extId ? { executionId: execId, status: 'succeeded', outcome: 'pass' } : { executionId: execId, status: 'succeeded' }),
    };
    const agentRunner: AgentStepRunnerPort = {
      start: async (req) => ({ executionId: `a_${req.attemptId}`, status: 'running' }),
      cancel: async () => undefined,
      inspect: async () => ({ status: 'running' }),
    };

    const exec2 = new WorkflowExecutor(
      { agentRunner, jobRunner, persistence: { saveRun: (s) => repo2.saveRun(s), loadRun: (id) => repo2.loadRun(id) } },
      { autoFireTimers: false, clock: () => 2000 },
    );
    await exec2.restore('run-rec');

    expect(jobStarts).toEqual(['done_ok']); // side_effect NOT re-run; done_ok started exactly once from reconciled result
    expect(exec2.state.attempts[seed.attemptId].status).toBe('completed');
    expect(exec2.lastReconciliation?.completedPending.map((e) => e.attemptId)).toEqual([seed.attemptId]);
    expect(exec2.state.status).toBe('succeeded');
    closeDb(db2);
  });

  it('unknown_outcome orphan: marks interrupted/unknown and routes bounded fail path instead of re-running non-idempotent side effect', async () => {
    const dir = makeTempDir();
    const dbFile = path.join(dir, 'orphan.sqlite');
    const seed = await seedRunningSideEffect(dbFile);

    const db2 = openDb(dbFile);
    const repo2 = makePersistenceRepo(db2);
    const jobStarts: string[] = [];
    const jobRunner: JobStepRunnerPort = {
      start: async (req) => {
        jobStarts.push(req.nodeId);
        return { executionId: `job_${req.attemptId}`, status: 'succeeded', outcome: 'pass' };
      },
      cancel: async () => undefined,
      inspect: async () => null, // handle lost after daemon restart
    };
    const agentRunner: AgentStepRunnerPort = {
      start: async (req) => ({ executionId: `a_${req.attemptId}`, status: 'running' }),
      cancel: async () => undefined,
      inspect: async () => ({ status: 'running' }),
    };

    const exec2 = new WorkflowExecutor(
      { agentRunner, jobRunner, persistence: { saveRun: (s) => repo2.saveRun(s), loadRun: (id) => repo2.loadRun(id) } },
      { autoFireTimers: false, clock: () => 2000 },
    );
    await exec2.restore('run-rec');

    // Never blindly re-ran side_effect: Process 2 only started recovery_fail.
    expect(jobStarts).toEqual(['recovery_fail']);
    expect(exec2.state.attempts[seed.attemptId].status).toBe('failed');
    expect(exec2.lastReconciliation?.unknownOutcomes.map((e) => e.attemptId)).toEqual([seed.attemptId]);
    expect(exec2.orphanRecords.some((o) => o.attemptId === seed.attemptId && o.reason.startsWith('unknown_outcome'))).toBe(true);
    expect(exec2.state.completedNodes.recovery_fail).toBeDefined();

    // Persisted DB reflects failed/interrupted side_effect attempt, not a phantom second run.
    const persisted = repo2.loadRun('run-rec')!;
    expect(persisted.attempts[seed.attemptId].status).toBe('failed');
    expect(Object.values(persisted.attempts).filter((a) => a.nodeId === 'side_effect')).toHaveLength(1);
    closeDb(db2);
  });

  it('overdue persisted timer after crash is requeued and fired idempotently once; already-running downstream re-attached on 2nd restart', async () => {
    const timerIr = compileIr({
      id: 'wf_timer_rec',
      entryNodeId: 'slp',
      nodes: [
        { id: 'slp', kind: 'sleep', durationMs: 1000 },
        { id: 'tail', kind: 'agent_task', outcomes: ['pass'] },
      ],
      edges: [{ from: 'slp', to: 'tail', on: 'pass' }],
    });

    const dir = makeTempDir();
    const dbFile = path.join(dir, 'timer.sqlite');
    let now = 100;
    const db1 = openDb(dbFile);
    const repo1 = new WorkflowRunRepo(db1, { now: () => now });
    const exec1 = new WorkflowExecutor(
      { agentRunner: { start: async (r) => ({ executionId: r.executionId, status: 'running' }), cancel: async () => {}, inspect: async () => ({ status: 'running' }) }, jobRunner: { start: async (r) => ({ executionId: r.executionId, status: 'succeeded' }), cancel: async () => {}, inspect: async () => ({ status: 'succeeded' }) }, persistence: { saveRun: (s) => repo1.saveRun(s) } },
      { autoFireTimers: false, clock: () => now },
    );
    await exec1.startRun(timerIr, { runId: 'run-timer' });
    expect(Object.values(exec1.state.timers).some((t) => t.status === 'pending' && t.fireAt === 1100)).toBe(true);
    closeDb(db1);

    // Restart at t=5000 (well past fireAt) with fresh instances.
    now = 5000;
    const db2 = openDb(dbFile);
    const repo2 = new WorkflowRunRepo(db2, { now: () => now });
    const tailStarts: string[] = [];
    const exec2 = new WorkflowExecutor(
      {
        agentRunner: {
          start: async (r) => {
            tailStarts.push(r.attemptId);
            return { executionId: `ext_${r.attemptId}`, status: 'running' };
          },
          cancel: async () => {},
          inspect: async (execId) => ({ executionId: execId, status: 'running' }),
        },
        jobRunner: { start: async (r) => ({ executionId: r.executionId, status: 'succeeded' }), cancel: async () => {}, inspect: async () => ({ status: 'succeeded' }) },
        persistence: { saveRun: (s) => repo2.saveRun(s), loadRun: (id) => repo2.loadRun(id) },
      },
      { autoFireTimers: false, clock: () => now },
    );
    await exec2.restore('run-timer');
    expect(tailStarts).toHaveLength(1); // fired once -> tail started once
    expect(exec2.state.timers && Object.values(exec2.state.timers).every((t) => t.status !== 'pending')).toBe(true);

    // Second restart: tail already running -> reconciler inspects & re-attaches, zero duplicate start of tail.
    closeDb(db2);
    now = 6000;
    const db3 = openDb(dbFile);
    const repo3 = new WorkflowRunRepo(db3, { now: () => now });
    const exec3Starts: string[] = [];
    const exec3 = new WorkflowExecutor(
      {
        agentRunner: {
          start: async (r) => {
            exec3Starts.push(r.attemptId);
            return { executionId: `ext_${r.attemptId}`, status: 'running' };
          },
          cancel: async () => {},
          inspect: async (execId) => ({ executionId: execId, status: 'running' }),
        },
        jobRunner: { start: async (r) => ({ executionId: r.executionId, status: 'succeeded' }), cancel: async () => {}, inspect: async () => ({ status: 'succeeded' }) },
        persistence: { saveRun: (s) => repo3.saveRun(s), loadRun: (id) => repo3.loadRun(id) },
      },
      { autoFireTimers: false, clock: () => now },
    );
    await exec3.restore('run-timer');
    expect(exec3Starts).toHaveLength(0);
    expect(exec3.state.activeAttemptIds).toHaveLength(1);
    expect(Object.keys(exec3.state.attempts).filter((id) => exec3.state.attempts[id].nodeId === 'tail')).toHaveLength(1);
    closeDb(db3);
  });
});
