import { describe, it, expect } from 'vitest';
import type { WorkflowIR } from '../src/ir.js';
import { compileWorkflowIR } from '../src/ir.js';
import {
  createWorkflowRun,
  decideTransition,
  computeQuorumNeeded,
  computeResourceSlotLeases,
} from '../src/director.js';
import type { DirectorEffect, WorkflowRunState } from '../src/director.js';

function compileIr(raw: Record<string, unknown>): WorkflowIR {
  const r = compileWorkflowIR(raw);
  if (!r.ok) throw new Error(`IR compile failed: ${JSON.stringify(r.errors)}`);
  return r.ir;
}

function fanOutIr(joinExtra: Record<string, unknown>, fanExtra: Record<string, unknown> = {}): WorkflowIR {
  return compileIr({
    id: 'wf_fan',
    entryNodeId: 'fan',
    nodes: [
      { id: 'fan', kind: 'fan_out', items: ['alpha', 'beta', 'gamma'], targetNodeId: 'work', maxItems: 5, ...fanExtra },
      { id: 'work', kind: 'agent_task', role: 'scout', outcomes: ['pass', 'fail'] },
      { id: 'j', kind: 'join', fanOutId: 'fan', ...joinExtra },
      { id: 'after', kind: 'job', commandRef: 'cmd:after', outcomes: ['pass'] },
    ],
    edges: [
      { from: 'fan', to: 'work', on: 'branch' },
      { from: 'j', to: 'after', on: 'joined' },
    ],
  });
}

function runningBranchAttempts(state: WorkflowRunState, fanOutId: string): Array<{ branchId: string; attemptId: string; executionId: string }> {
  const g = state.fanOuts[fanOutId];
  const out: Array<{ branchId: string; attemptId: string; executionId: string }> = [];
  for (const [bid, br] of Object.entries(g.branches)) {
    if (br.status === 'running' && br.attemptId) {
      out.push({ branchId: bid, attemptId: br.attemptId, executionId: state.attempts[br.attemptId].executionId });
    }
  }
  return out.sort((a, b) => a.branchId.localeCompare(b.branchId));
}

function countEffects(effects: DirectorEffect[], type: string): number {
  return effects.filter((e) => e.type === type).length;
}

describe('fan_out / join and resource slot leases', () => {
  it('quorum=2 (2/3) joins once on second completion, cancels remaining branch with evidence, ignores late/duplicate completions', () => {
    const ir = fanOutIr({ strategy: 'quorum', quorum: 2 });
    const r0 = createWorkflowRun('run-fan-q', ir, 1000);

    const spawn = r0.effects.find((e) => e.type === 'spawn_fan_out');
    expect(spawn).toBeDefined();
    expect(spawn && spawn.type === 'spawn_fan_out' ? spawn.branchIds : []).toHaveLength(3);

    const agentStarts = r0.effects.filter((e) => e.type === 'start_agent_step');
    expect(agentStarts).toHaveLength(3);
    expect(agentStarts.map((e) => (e.type === 'start_agent_step' ? e.input : null)).sort()).toEqual(['alpha', 'beta', 'gamma']);

    const running0 = runningBranchAttempts(r0.nextState, 'fan');
    expect(running0).toHaveLength(3);

    // First branch completes: join NOT triggered yet.
    const r1 = decideTransition(r0.nextState, { type: 'step_completed', attemptId: running0[0].attemptId, outcome: 'pass' }, 1100);
    expect(countEffects(r1.effects, 'join_completed')).toBe(0);
    expect(countEffects(r1.effects, 'cancel_branch')).toBe(0);
    expect(r1.effects.some((e) => e.type === 'start_job' && e.nodeId === 'after')).toBe(false);

    // Duplicate delivery of first branch completion: still nothing.
    const r1dup = decideTransition(r1.nextState, { type: 'step_completed', attemptId: running0[0].attemptId, outcome: 'pass' }, 1150);
    expect(r1dup.effects).toEqual([]);

    // Second branch completes: quorum reached -> join once + cancel 3rd branch + record cancel evidence.
    const r2 = decideTransition(r1.nextState, { type: 'step_completed', attemptId: running0[1].attemptId, outcome: 'pass' }, 1200);
    expect(countEffects(r2.effects, 'join_completed')).toBe(1);
    const cancels = r2.effects.filter((e) => e.type === 'cancel_branch');
    expect(cancels).toHaveLength(1);
    expect(cancels[0]).toMatchObject({
      type: 'cancel_branch',
      branchId: running0[2].branchId,
      attemptId: running0[2].attemptId,
      fanOutId: 'fan',
      reason: 'quorum_reached',
    });

    const group = r2.nextState.fanOuts.fan;
    expect(group.joined).toBe(true);
    expect(group.completedBranchIds).toHaveLength(2);
    expect(group.cancelEvidence).toHaveLength(1);
    expect(group.cancelEvidence[0].branchId).toBe(running0[2].branchId);
    expect(group.cancelEvidence[0].attemptId).toBe(running0[2].attemptId);
    expect(group.cancelEvidence[0].reason).toBe('quorum_reached_cancel_remaining');
    expect(r2.nextState.attempts[running0[2].attemptId].status).toBe('cancel_requested');

    // Downstream of join started exactly once.
    expect(r2.effects.filter((e) => e.type === 'start_job' && e.nodeId === 'after')).toHaveLength(1);
    expect(r2.nextState.completedNodes.j.outcome).toBe('joined');

    // Late completion from cancelled branch and duplicate from completed branch must not re-join or respawn after.
    const lateThird = decideTransition(r2.nextState, { type: 'step_completed', attemptId: running0[2].attemptId, outcome: 'pass' }, 1300);
    expect(countEffects(lateThird.effects, 'join_completed')).toBe(0);
    expect(lateThird.effects.filter((e) => e.type === 'start_job' && e.nodeId === 'after')).toHaveLength(0);

    const dupSecond = decideTransition(lateThird.nextState, { type: 'step_completed', attemptId: running0[1].attemptId, outcome: 'pass' }, 1400);
    expect(countEffects(dupSecond.effects, 'join_completed')).toBe(0);
    expect(Object.values(dupSecond.nextState.attempts).filter((a) => a.nodeId === 'after')).toHaveLength(1);
  });

  it('supports fractional quorum 0.66 ratio (ceil(0.66*3)=2) via pure computeQuorumNeeded and runtime state', () => {
    const irBase = fanOutIr({ strategy: 'quorum', quorum: 2 });
    // Ratio form (0.66) is exercised at pure-core boundary (IR schema quorum is int count).
    const rawNodes = structuredClone(irBase.nodes) as Array<Record<string, unknown>>;
    const jNode = rawNodes.find((n) => n.id === 'j')!;
    jNode.quorum = 0.66;
    const irRatio = { ...irBase, nodes: rawNodes } as unknown as WorkflowIR;

    const jJoinNode = rawNodes.find((n) => n.id === 'j') as unknown as Extract<WorkflowIR['nodes'][number], { kind: 'join' }>;
    expect(computeQuorumNeeded(jJoinNode, 'quorum', 3)).toBe(2);

    const r0 = createWorkflowRun('run-fan-ratio', irRatio, 0);
    const running = runningBranchAttempts(r0.nextState, 'fan');
    const r1 = decideTransition(r0.nextState, { type: 'step_completed', attemptId: running[0].attemptId, outcome: 'pass' }, 1);
    expect(countEffects(r1.effects, 'join_completed')).toBe(0);
    const r2 = decideTransition(r1.nextState, { type: 'step_completed', attemptId: running[1].attemptId, outcome: 'pass' }, 2);
    expect(countEffects(r2.effects, 'join_completed')).toBe(1);
    expect(countEffects(r2.effects, 'cancel_branch')).toBe(1);
  });

  it('strategy=all waits for every branch and cancels nothing on normal join', () => {
    const ir = fanOutIr({ strategy: 'all' });
    const r0 = createWorkflowRun('run-fan-all', ir, 0);
    const running = runningBranchAttempts(r0.nextState, 'fan');

    const r1 = decideTransition(r0.nextState, { type: 'step_completed', attemptId: running[0].attemptId, outcome: 'pass' }, 1);
    const r2 = decideTransition(r1.nextState, { type: 'step_completed', attemptId: running[1].attemptId, outcome: 'pass' }, 2);
    expect(countEffects(r2.effects, 'join_completed')).toBe(0);

    const r3 = decideTransition(r2.nextState, { type: 'step_completed', attemptId: running[2].attemptId, outcome: 'pass' }, 3);
    expect(countEffects(r3.effects, 'join_completed')).toBe(1);
    expect(countEffects(r3.effects, 'cancel_branch')).toBe(0);
    expect(r3.nextState.fanOuts.fan.cancelEvidence).toEqual([]);
  });

  it('honors fan_out concurrency slot limit and promotes queued branches as running slots free up', () => {
    const ir = fanOutIr({ strategy: 'all' }, { concurrency: 1 });
    const r0 = createWorkflowRun('run-fan-conc', ir, 0);

    expect(runningBranchAttempts(r0.nextState, 'fan')).toHaveLength(1);
    expect(r0.nextState.fanOuts.fan.pendingBranchIds).toHaveLength(2);
    expect(countEffects(r0.effects, 'start_agent_step')).toBe(1);

    const slots0 = computeResourceSlotLeases(r0.nextState);
    expect(slots0).toHaveLength(1);
    expect(slots0[0].limit).toBe(1);
    expect(slots0[0].activeAttemptIds).toHaveLength(1);
    expect(slots0[0].availableSlots).toBe(0);

    const b0 = runningBranchAttempts(r0.nextState, 'fan')[0];
    const r1 = decideTransition(r0.nextState, { type: 'step_completed', attemptId: b0.attemptId, outcome: 'pass' }, 10);
    expect(countEffects(r1.effects, 'start_agent_step')).toBe(1);
    expect(countEffects(r1.effects, 'join_completed')).toBe(0);
    expect(runningBranchAttempts(r1.nextState, 'fan')).toHaveLength(1);

    const b1 = runningBranchAttempts(r1.nextState, 'fan')[0];
    const r2 = decideTransition(r1.nextState, { type: 'step_completed', attemptId: b1.attemptId, outcome: 'pass' }, 20);
    expect(countEffects(r2.effects, 'start_agent_step')).toBe(1);

    const b2 = runningBranchAttempts(r2.nextState, 'fan')[0];
    const r3 = decideTransition(r2.nextState, { type: 'step_completed', attemptId: b2.attemptId, outcome: 'pass' }, 30);
    expect(countEffects(r3.effects, 'join_completed')).toBe(1);
    expect(computeResourceSlotLeases(r3.nextState).filter((s) => s.nodeId === 'work')).toHaveLength(0);
  });

  it('supports static graph branches (fan_out -> b1,b2 with no items) joining on upstreamIds', () => {
    const ir = compileIr({
      id: 'wf_static_fan',
      entryNodeId: 'fan',
      nodes: [
        { id: 'fan', kind: 'fan_out' },
        { id: 'b1', kind: 'job', commandRef: 'cmd:b1', outcomes: ['pass'] },
        { id: 'b2', kind: 'job', commandRef: 'cmd:b2', outcomes: ['pass'] },
        { id: 'j', kind: 'join', strategy: 'all', fanOutId: 'fan' },
        { id: 'done', kind: 'job', commandRef: 'cmd:done', outcomes: ['pass'] },
      ],
      edges: [
        { from: 'fan', to: 'b1', on: 'branch' },
        { from: 'fan', to: 'b2', on: 'branch' },
        { from: 'b1', to: 'j', on: 'pass' },
        { from: 'b2', to: 'j', on: 'pass' },
        { from: 'j', to: 'done', on: 'joined' },
      ],
    });
    const r0 = createWorkflowRun('run-static-fan', ir, 0);
    const startedJobs = r0.effects.filter((e) => e.type === 'start_job').map((e) => e.nodeId);
    expect(startedJobs.sort()).toEqual(['b1', 'b2']);

    const b1Att = r0.nextState.activeAttemptIds.find((id) => r0.nextState.attempts[id].nodeId === 'b1')!;
    const b2Att = r0.nextState.activeAttemptIds.find((id) => r0.nextState.attempts[id].nodeId === 'b2')!;

    const r1 = decideTransition(r0.nextState, { type: 'step_completed', attemptId: b1Att, outcome: 'pass' }, 1);
    expect(countEffects(r1.effects, 'join_completed')).toBe(0);

    const r2 = decideTransition(r1.nextState, { type: 'step_completed', attemptId: b2Att, outcome: 'pass' }, 2);
    expect(countEffects(r2.effects, 'join_completed')).toBe(1);
    expect(r2.effects.filter((e) => e.type === 'start_job' && e.nodeId === 'done')).toHaveLength(1);
  });
});
