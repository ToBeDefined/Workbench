import { describe, it, expect } from 'vitest';
import type {
  AgentStepStartRequest,
  AgentStepRunnerPort,
  AgentInspectResult,
  JobStepRunnerPort,
  JobStepStartRequest,
  JobInspectResult,
  MobileVerifyPort,
  GatePort,
  WorkflowPorts,
  RunPersistencePort,
} from '../src/ports.js';
import { WorkflowExecutor } from '../src/executor.js';
import { buildEndToEndWorkflow } from '../src/templates/end-to-end.js';
import { compileWorkflowIR } from '../src/ir.js';
import type { WorkflowIR } from '../src/ir.js';
import type { WorkflowRunState } from '../src/director.js';

function compileIr(raw: Record<string, unknown>): WorkflowIR {
  const r = compileWorkflowIR(raw);
  if (!r.ok) throw new Error(`IR invalid: ${JSON.stringify(r.errors)}`);
  return r.ir;
}

interface FakeAgentPort extends AgentStepRunnerPort {
  startCalls: AgentStepStartRequest[];
  followUps: Array<{ executionId: string; prompt: string }>;
  cancelCalls: string[];
  inspectMap: Map<string, AgentInspectResult>;
}

function makeFakeAgent(overrides: Partial<AgentStepRunnerPort> = {}): FakeAgentPort {
  const base: FakeAgentPort = {
    startCalls: [],
    followUps: [],
    cancelCalls: [],
    inspectMap: new Map(),
    start: undefined as unknown as AgentStepRunnerPort['start'],
    cancel: undefined as unknown as AgentStepRunnerPort['cancel'],
    inspect: undefined as unknown as AgentStepRunnerPort['inspect'],
  };
  base.start = async (req) => {
    base.startCalls.push(req);
    return { executionId: `ext_${req.attemptId}`, status: 'running' };
  };
  base.cancel = async (executionId) => {
    base.cancelCalls.push(executionId);
    return { cancelled: true };
  };
  base.inspect = async (executionId) => base.inspectMap.get(executionId) ?? { executionId, status: 'running' };
  base.followUp = async (executionId, prompt) => {
    base.followUps.push({ executionId, prompt });
  };
  Object.assign(base, overrides);
  return base;
}

interface FakeJobPort extends JobStepRunnerPort {
  startCalls: JobStepStartRequest[];
  cancelCalls: string[];
  inspectMap: Map<string, JobInspectResult>;
}

function makeFakeJob(handler?: (req: JobStepStartRequest) => Partial<JobInspectResult> & { status: string }): FakeJobPort & { startCalls: JobStepStartRequest[] } {
  const startCalls: JobStepStartRequest[] = [];
  const inspectMap = new Map<string, JobInspectResult>();
  return {
    startCalls,
    cancelCalls: [],
    inspectMap,
    start: async (req) => {
      startCalls.push(req);
      const r = handler ? handler(req) : { status: 'succeeded', outcome: 'pass' };
      const extId = `job_${req.attemptId}`;
      inspectMap.set(extId, { executionId: extId, ...r });
      return { executionId: extId, status: r.status, outcome: r.outcome, output: r.output, exitCode: r.exitCode };
    },
    cancel: async (executionId) => {
      inspectMap.set(executionId, { executionId, status: 'cancelled' });
    },
    inspect: async (executionId) => inspectMap.get(executionId),
  };
}

describe('WorkflowExecutor bridge with fake ports', () => {
  it('runs full built-in end-to-end template with write-fail -> diagnose-repair -> verify pass -> review 1-round approve to M3 terminal', async () => {
    const ir = buildEndToEndWorkflow({ maxRepairLoops: 4 });
    const persistenceSaved: WorkflowRunState[] = [];
    let lastPersisted: WorkflowRunState | null = null;
    let intentPersistedBeforePortStart = true;

    const persistence: RunPersistencePort = {
      saveRun: async (s) => {
        lastPersisted = structuredClone(s);
        persistenceSaved.push(structuredClone(s));
      },
      loadRun: async () => lastPersisted,
    };

    const nodeStartsByAttempt = new Map<string, { nodeId: string; extExecutionId: string }>();
    const answered = new Set<string>();
    let writeStarts = 0;
    let reviewStarts = 0;
    let writeTurnIndex = 0;

    const agentRunner = makeFakeAgent({
      start: async (req) => {
        if (!lastPersisted || !lastPersisted.attempts[req.attemptId]) intentPersistedBeforePortStart = false;
        agentRunner.startCalls.push(req);
        nodeStartsByAttempt.set(req.attemptId, {
          nodeId: req.nodeId,
          extExecutionId: `sess_${req.attemptId}`,
        });
        if (req.nodeId === 'write') writeStarts++;
        if (req.nodeId === 'independent_review') reviewStarts++;
        return { executionId: `sess_${req.attemptId}`, status: 'running' };
      },
    });

    const jobRunner = makeFakeJob(() => ({ status: 'succeeded', outcome: 'pass' }));
    const mobileVerify: MobileVerifyPort = makeFakeJob(() => ({ status: 'succeeded', outcome: 'pass' }));

    const ports: WorkflowPorts = { agentRunner, jobRunner, mobileVerify, persistence };
    const exec = new WorkflowExecutor(ports, { autoFireTimers: false });

    await exec.startRun(ir, { runId: 'run-e2e-template' });

    // Pump model turns: simulate child agents calling wb_outcome_report via ToolGateway outcome callback.
    for (let step = 0; step < 80 && exec.state.status === 'running'; step++) {
      await exec.flush();
      for (const req of agentRunner.startCalls.slice()) {
        if (answered.has(req.attemptId)) continue;
        answered.add(req.attemptId);
        const meta = nodeStartsByAttempt.get(req.attemptId)!;
        let outcome = 'pass';
        if (meta.nodeId === 'write') {
          writeTurnIndex++;
          outcome = writeTurnIndex === 1 ? 'fail' : 'pass';
        }
        if (meta.nodeId === 'diagnose') outcome = 'repair';
        if (meta.nodeId === 'plan_critic') outcome = 'approved';
        if (meta.nodeId === 'independent_review') outcome = 'approve';
        await exec.onToolGatewayOutcome({
          tool: 'wb_outcome_report',
          attemptId: req.attemptId,
          executionId: meta.extExecutionId,
          generation: exec.state.attempts[req.attemptId].generation,
          outcome,
        });
      }
      if (exec.state.status === 'running' && agentRunner.startCalls.every((r) => answered.has(r.attemptId))) {
        await exec.tick();
      }
    }

    const finalState = await exec.waitForIdle({ timeoutMs: 500 });
    expect(intentPersistedBeforePortStart).toBe(true);
    expect(writeStarts).toBe(2);
    expect(reviewStarts).toBe(1);
    expect(finalState.completedNodes.diagnose?.outcome).toBe('repair');
    expect(finalState.completedNodes.static_gate?.outcome).toBe('pass');
    expect(finalState.completedNodes.mobile_ui_gate?.outcome).toBe('pass');
    expect(finalState.completedNodes.full_regression?.outcome).toBe('pass');
    expect(finalState.completedNodes.independent_review?.outcome).toBe('approve');
    expect(finalState.completedNodes.delivery_prep).toBeDefined();
    expect(finalState.status).toBe('succeeded');
    expect(mobileVerify.startCalls.length).toBeGreaterThanOrEqual(2); // mobile_build + mobile_ui_gate
    expect(persistenceSaved.length).toBeGreaterThan(0);
  });

  it('rejects undeclared agent outcome via outcome-retry without advancing state, requests follow-up and accepts valid re-report', async () => {
    const ir = compileIr({
      id: 'wf_retry',
      entryNodeId: 'work',
      nodes: [
        { id: 'work', kind: 'agent_task', outcomes: ['pass', 'fail'] },
        { id: 'after', kind: 'job', commandRef: 'cmd:after', outcomes: ['pass'] },
      ],
      edges: [{ from: 'work', to: 'after', on: 'pass' }],
    });
    const agentRunner = makeFakeAgent();
    const jobRunner = makeFakeJob();
    const exec = new WorkflowExecutor({ agentRunner, jobRunner }, { autoFireTimers: false, maxInvalidOutcomeRetries: 2 });
    const st = await exec.startRun(ir, { runId: 'run-retry' });
    const attId = st.activeAttemptIds[0];
    const att = st.attempts[attId];

    const r1 = await exec.receiveOutcomeReport({ attemptId: attId, executionId: `ext_${attId}`, generation: att.generation, outcome: 'undeclared_magic' });
    expect(r1.accepted).toBe(false);
    expect(r1.retryRequested).toBe(true);
    expect(exec.state.attempts[attId].status).toBe('running');
    expect(exec.state.completedNodes.work).toBeUndefined();
    expect(agentRunner.startCalls.filter((r) => r.nodeId === 'after')).toHaveLength(0);
    expect(jobRunner.startCalls).toHaveLength(0);
    expect(agentRunner.followUps).toHaveLength(1);
    expect(agentRunner.followUps[0].prompt).toContain('wb_outcome_report');
    expect(agentRunner.followUps[0].prompt).toContain('undeclared_magic');
    expect(exec.rejectedOutcomes).toHaveLength(1);

    const ok = await exec.receiveOutcomeReport({ attemptId: attId, executionId: `ext_${attId}`, generation: att.generation, outcome: 'pass' });
    expect(ok.accepted).toBe(true);
    expect(exec.state.attempts[attId].status).toBe('completed');
    expect(jobRunner.startCalls).toHaveLength(1);
    expect(exec.state.status).toBe('succeeded');
  });

  it('exhausts invalid outcome retries and routes declared failure rather than hanging forever', async () => {
    const ir = compileIr({
      id: 'wf_retry_exhaust',
      entryNodeId: 'work',
      nodes: [
        { id: 'work', kind: 'agent_task', outcomes: ['pass', 'fail'] },
        { id: 'repair', kind: 'job', commandRef: 'cmd:repair', outcomes: ['pass'] },
      ],
      edges: [{ from: 'work', to: 'repair', on: 'fail' }],
    });
    const agentRunner = makeFakeAgent();
    const jobRunner = makeFakeJob();
    const exec = new WorkflowExecutor({ agentRunner, jobRunner }, { autoFireTimers: false, maxInvalidOutcomeRetries: 1 });
    const st = await exec.startRun(ir);
    const attId = st.activeAttemptIds[0];

    const first = await exec.receiveOutcomeReport({ attemptId: attId, outcome: 'bad1' });
    expect(first.retryRequested).toBe(true);
    const second = await exec.receiveOutcomeReport({ attemptId: attId, outcome: 'bad2' });
    expect(second.accepted).toBe(false);
    expect(exec.state.attempts[attId].status).toBe('failed');
    expect(jobRunner.startCalls.map((r) => r.nodeId)).toEqual(['repair']);
    expect(exec.state.status).toBe('succeeded'); // repair job passed and run finished
  });

  it('handles missing outcome: implicit candidate only when allowed, otherwise max 2 compact follow-ups then timeout/fail route', async () => {
    const ir = compileIr({
      id: 'wf_settle',
      entryNodeId: 'write',
      nodes: [
        { id: 'write', kind: 'agent_task', outcomes: ['pass', 'fail'], timeoutMs: 60_000 },
        { id: 'next_ok', kind: 'job', commandRef: 'cmd:ok', outcomes: ['pass'] },
        { id: 'next_fail', kind: 'job', commandRef: 'cmd:fail', outcomes: ['pass'] },
      ],
      edges: [
        { from: 'write', to: 'next_ok', on: 'pass' },
        { from: 'write', to: 'next_fail', on: 'fail' },
      ],
    });

    // Case A: implicit allowed -> natural language reply parsed to candidate without follow-up.
    const agentA = makeFakeAgent();
    const execA = new WorkflowExecutor({ agentRunner: agentA, jobRunner: makeFakeJob() }, {
      autoFireTimers: false,
      allowImplicitOutcome: { write: true },
    });
    const stA = await execA.startRun(ir);
    const attA = stA.activeAttemptIds[0];
    agentA.inspectMap.set(`ext_${attA}`, { executionId: `ext_${attA}`, status: 'settled', turnSettled: true, lastReply: 'Implemented everything. outcome: pass' });
    await execA.notifyTurnSettled({ attemptId: attA });
    expect(agentA.followUps).toHaveLength(0);
    expect(execA.state.completedNodes.write?.outcome).toBe('pass');
    expect(execA.state.completedNodes.next_ok).toBeDefined();

    // Case B: implicit disallowed -> 2 follow-ups max, then failure route.
    const agentB = makeFakeAgent();
    const execB = new WorkflowExecutor({ agentRunner: agentB, jobRunner: makeFakeJob() }, {
      autoFireTimers: false,
      allowImplicitOutcome: false,
    });
    const stB = await execB.startRun(ir);
    const attB = stB.activeAttemptIds[0];
    agentB.inspectMap.set(`ext_${attB}`, { executionId: `ext_${attB}`, status: 'settled', turnSettled: true, lastReply: 'All done in my opinion.' });

    await execB.notifyTurnSettled({ attemptId: attB });
    expect(agentB.followUps).toHaveLength(1);
    expect(execB.state.attempts[attB].status).toBe('running');

    await execB.notifyTurnSettled({ attemptId: attB });
    expect(agentB.followUps).toHaveLength(2);
    expect(execB.state.attempts[attB].status).toBe('running');

    await execB.notifyTurnSettled({ attemptId: attB });
    expect(agentB.followUps).toHaveLength(2); // still max 2
    expect(execB.state.attempts[attB].status).toBe('failed');
    expect(execB.state.completedNodes.next_fail).toBeDefined();
    expect(execB.state.completedNodes.next_ok).toBeUndefined();
  });

  it('rejects stale generation / old external executionId late results, records orphan entries, and never mutates current attempt', async () => {
    const ir = compileIr({
      id: 'wf_stale',
      entryNodeId: 'loop_node',
      nodes: [
        { id: 'loop_node', kind: 'agent_task', outcomes: ['pass', 'revise'], maxLoops: 3, onMaxLoopsExceeded: 'done_node' },
        { id: 'done_node', kind: 'job', commandRef: 'cmd:done', outcomes: ['pass'] },
      ],
      edges: [
        { from: 'loop_node', to: 'loop_node', on: 'revise' },
        { from: 'loop_node', to: 'done_node', on: 'pass' },
      ],
    });
    const agentRunner = makeFakeAgent();
    const exec = new WorkflowExecutor({ agentRunner, jobRunner: makeFakeJob() }, { autoFireTimers: false });
    const st0 = await exec.startRun(ir, { runId: 'run-stale' });
    const a1Id = st0.activeAttemptIds[0];
    const a1 = st0.attempts[a1Id];
    const extOld = `ext_${a1Id}`;

    // Complete gen1 with 'revise' -> starts gen2 on same node.
    await exec.receiveOutcomeReport({ attemptId: a1Id, executionId: extOld, generation: a1.generation, outcome: 'revise' });
    const a2Id = exec.state.activeAttemptIds.find((id) => exec.state.attempts[id].nodeId === 'loop_node')!;
    const a2 = exec.state.attempts[a2Id];
    expect(a2.generation).toBe(2);
    expect(a2.attemptId).not.toBe(a1Id);
    expect(exec.state.attempts[a1Id].status).toBe('completed');

    // 1) Late report carrying old attemptId/generation.
    const r1 = await exec.receiveOutcomeReport({ attemptId: a1Id, executionId: extOld, generation: 1, outcome: 'pass' });
    expect(r1.accepted).toBe(false);
    // 2) Report targeting current attemptId but stale generation.
    const r2 = await exec.receiveOutcomeReport({ attemptId: a2Id, generation: 1, outcome: 'pass' });
    expect(r2.accepted).toBe(false);
    // 3) Report with old external executionId and no generation.
    const r3 = await exec.receiveOutcomeReport({ executionId: extOld, outcome: 'pass' });
    expect(r3.accepted).toBe(false);

    expect(exec.state.attempts[a2Id].status).toBe('running');
    expect(exec.state.attempts[a2Id].outcome).toBeUndefined();
    expect(exec.state.completedNodes.done_node).toBeUndefined();
    expect(exec.orphanRecords.length).toBeGreaterThanOrEqual(3);
    expect(exec.state.orphanResults.length).toBeGreaterThanOrEqual(3);
    expect(agentRunner.startCalls.filter((r) => r.nodeId === 'loop_node')).toHaveLength(2); // no extra spawn from orphans

    // Valid current generation result advances cleanly.
    const ok = await exec.receiveOutcomeReport({ attemptId: a2Id, generation: 2, outcome: 'pass' });
    expect(ok.accepted).toBe(true);
    expect(exec.state.completedNodes.done_node).toBeDefined();
  });

  it('enforces per-node semaphore on parallel branch attempts and propagates cancel with device lease release', async () => {
    const ir = compileIr({
      id: 'wf_sem',
      entryNodeId: 'fan',
      nodes: [
        { id: 'fan', kind: 'fan_out', items: [1, 2, 3], targetNodeId: 'work', maxItems: 3 },
        { id: 'work', kind: 'agent_task', outcomes: ['pass', 'fail'] },
        { id: 'j', kind: 'join', strategy: 'all', fanOutId: 'fan' },
        { id: 'end', kind: 'job', commandRef: 'cmd:end', outcomes: ['pass'] },
      ],
      edges: [
        { from: 'fan', to: 'work', on: 'branch' },
        { from: 'j', to: 'end', on: 'joined' },
      ],
    });
    let active = 0;
    let maxActive = 0;
    const agentRunner = makeFakeAgent();
    agentRunner.start = async (req) => {
      active++;
      maxActive = Math.max(maxActive, active);
      agentRunner.startCalls.push(req);
      return { executionId: `ext_${req.attemptId}`, status: 'running' };
    };
    const origCancel = agentRunner.cancel;
    agentRunner.cancel = async (execId) => {
      active = Math.max(0, active - 1);
      return origCancel(execId);
    };
    const releasedAttempts: string[] = [];
    let releasedRun: string | undefined;
    let deviceSessionsClosed = 0;
    const mobileVerify: MobileVerifyPort = {
      ...makeFakeJob(),
      cancelDeviceSessions: async () => {
        deviceSessionsClosed++;
      },
    };

    const exec = new WorkflowExecutor(
      {
        agentRunner,
        jobRunner: makeFakeJob(),
        mobileVerify,
        deviceLeases: {
          releaseForAttempt: async (attemptId) => { releasedAttempts.push(attemptId); },
          releaseForRun: async (runId) => { releasedRun = runId; },
        },
      },
      { nodeConcurrency: { work: 2 }, autoFireTimers: false },
    );

    await exec.startRun(ir, { runId: 'run-sem' });
    expect(agentRunner.startCalls).toHaveLength(2); // capped by semaphore limit 2
    expect(maxActive).toBe(2);

    // Complete one running branch -> 3rd queued branch starts, never exceeding 2 concurrently.
    const firstId = exec.state.activeAttemptIds[0];
    active = Math.max(0, active - 1);
    await exec.receiveOutcomeReport({ attemptId: firstId, outcome: 'pass' });
    expect(agentRunner.startCalls).toHaveLength(3);
    expect(maxActive).toBeLessThanOrEqual(2);

    // Cancel whole run while branches still running -> cancels ports, releases leases and closes device sessions.
    await exec.cancel('user_cancelled');
    expect(exec.state.status).toBe('cancelled');
    expect(agentRunner.cancelCalls.length).toBeGreaterThanOrEqual(2);
    expect(releasedAttempts.length).toBeGreaterThanOrEqual(2);
    expect(releasedRun).toBe('run-sem');
    expect(deviceSessionsClosed).toBe(1);
  });

  it('bridges open_gate effects through GatePort and resolves via submitGateDecision', async () => {
    const ir = compileIr({
      id: 'wf_gate_bridge',
      entryNodeId: 'g',
      nodes: [
        { id: 'g', kind: 'gate', gateId: 'deploy_gate', choices: ['approve', 'reject'], timeoutMs: 60_000, onTimeout: 'abort_job' },
        { id: 'ok_job', kind: 'job', commandRef: 'cmd:ok', outcomes: ['pass'] },
        { id: 'abort_job', kind: 'job', commandRef: 'cmd:abort', outcomes: ['pass'] },
      ],
      edges: [
        { from: 'g', to: 'ok_job', on: 'approve' },
        { from: 'g', to: 'abort_job', on: 'reject' },
      ],
    });
    const opened: string[] = [];
    const gates: GatePort = {
      openGate: async (req) => {
        opened.push(req.gateId);
        return { gateId: req.gateId, status: 'open' };
      },
    };
    const jobRunner = makeFakeJob();
    const exec = new WorkflowExecutor({ agentRunner: makeFakeAgent(), jobRunner, gates }, { autoFireTimers: false });
    await exec.startRun(ir);
    expect(opened).toEqual(['deploy_gate']);
    expect(jobRunner.startCalls).toHaveLength(0);

    await exec.submitGateDecision('deploy_gate', 'approve');
    expect(jobRunner.startCalls.map((r) => r.nodeId)).toEqual(['ok_job']);
    expect(exec.state.status).toBe('succeeded');
  });
});
