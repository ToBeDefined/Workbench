import { describe, expect, it } from 'vitest';
import { compileWorkflowIR, parseWorkflowIR, WorkflowIRSchema, WorkflowIRCompileError } from '../src/ir.js';
import { validateWorkflowIR } from '../src/validate.js';
import type { WorkflowIR } from '../src/ir.js';

function baseLinear(): WorkflowIR {
  return {
    schemaVersion: 1,
    id: 'wf-linear',
    entryNodeId: 'a',
    nodes: [
      { id: 'a', kind: 'agent_task', role: 'writer', outcomes: ['pass', 'fail'] },
      { id: 'b', kind: 'job', commandRef: 'unit-tests', timeoutMs: 60_000 },
    ],
    edges: [
      { from: 'a', to: 'b', on: 'pass' },
      { from: 'a', to: 'b', on: 'fail' },
    ],
    limits: {},
  };
}

describe('WorkflowIR schema & compile (ir.ts)', () => {
  it('compiles valid IR with defaults and rejects malformed nodes via parseWorkflowIR', () => {
    const compiled = compileWorkflowIR(baseLinear());
    expect(compiled.ok).toBe(true);
    if (compiled.ok) expect(compiled.ir.limits).toEqual({});
    expect(parseWorkflowIR(baseLinear()).id).toBe('wf-linear');
    expect(() => parseWorkflowIR({ nodes: [] })).toThrow(WorkflowIRCompileError);
    const bad = compileWorkflowIR({ nodes: [{ id: 'x', kind: 'not_a_kind' }] });
    expect(bad.ok).toBe(false);
    expect(bad.errors.length).toBeGreaterThan(0);
    expect(WorkflowIRSchema.safeParse(baseLinear()).success).toBe(true);
  });
});

describe('validateWorkflowIR static safety rules', () => {
  it('accepts valid linear workflow and dependsOn/next DAG forms', () => {
    expect(validateWorkflowIR(baseLinear())).toEqual({ ok: true, errors: [] });
    const dag = validateWorkflowIR({
      nodes: [
        { id: 'start', kind: 'agent_task' },
        { id: 'left', kind: 'job', commandRef: 'a', dependsOn: ['start'], timeoutMs: 5000 },
        { id: 'right', kind: 'job', commandRef: 'b', dependsOn: ['start'], timeoutMs: 5000 },
        { id: 'merge', kind: 'agent_task', dependsOn: ['left', 'right'], next: ['finish'] },
        { id: 'finish', kind: 'agent_task' },
      ],
    });
    expect(dag).toEqual({ ok: true, errors: [] });
  });

  it('rejects A->B->A cycle without maxLoops and accepts bounded cycle with exit', () => {
    const cyc: WorkflowIR = {
      nodes: [
        { id: 'a', kind: 'agent_task', outcomes: ['pass', 'retry'] },
        { id: 'b', kind: 'job', timeoutMs: 1000 },
      ],
      edges: [
        { from: 'a', to: 'b', on: 'retry' },
        { from: 'b', to: 'a', on: '*' },
      ],
    };
    const r1 = validateWorkflowIR(cyc);
    expect(r1.ok).toBe(false);
    expect(r1.errors.some((e) => e.code === 'LOOP_LIMIT_MISSING')).toBe(true);

    const bounded: WorkflowIR = {
      ...cyc,
      nodes: [
        { ...cyc.nodes[0], maxLoops: 3, onMaxLoopsExceeded: 'pass' },
        cyc.nodes[1],
      ],
    };
    const r2 = validateWorkflowIR(bounded);
    expect(r2.ok).toBe(true);

    const badExit = {
      ...bounded,
      nodes: [{ ...bounded.nodes[0], onMaxLoopsExceeded: 'nonexistent_node' }, bounded.nodes[1]],
    };
    expect(validateWorkflowIR(badExit).errors.some((e) => e.code === 'LOOP_EXIT_NOT_FOUND')).toBe(true);
  });

  it('rejects fan_out missing or non-finite maxItems and enforces limits.maxFanOutItems', () => {
    for (const maxItems of [undefined, Number.POSITIVE_INFINITY, 0, -3]) {
      const r = validateWorkflowIR({
        nodes: [{ id: 'fo', kind: 'fan_out', items: [1, 2], ...(maxItems !== undefined ? { maxItems } : {}) }],
      });
      expect(r.ok).toBe(false);
      expect(r.errors.some((e) => e.code === 'FAN_OUT_MAX_ITEMS_MISSING')).toBe(true);
    }
    const overCap = validateWorkflowIR({
      limits: { maxFanOutItems: 4 },
      nodes: [{ id: 'fo', kind: 'fan_out', maxItems: 10 }],
    });
    expect(overCap.errors.some((e) => e.code === 'FAN_OUT_MAX_ITEMS_EXCEEDS_LIMIT')).toBe(true);
  });

  it('rejects join pointing to nonexistent fan_out, wrong kind, missing strategy or quorum', () => {
    const baseNodes = [
      { id: 'fo', kind: 'fan_out', maxItems: 4 },
      { id: 'j', kind: 'join', strategy: 'all', fanOutId: 'missing-fo' },
    ];
    const rMissing = validateWorkflowIR({ nodes: baseNodes });
    expect(rMissing.ok).toBe(false);
    expect(rMissing.errors.some((e) => e.code === 'JOIN_FAN_OUT_NOT_FOUND')).toBe(true);

    const rKind = validateWorkflowIR({
      nodes: [
        { id: 't1', kind: 'job', timeoutMs: 1000 },
        { id: 'j', kind: 'join', strategy: 'all', fanOutId: 't1' },
      ],
    });
    expect(rKind.errors.some((e) => e.code === 'JOIN_FAN_OUT_KIND_MISMATCH')).toBe(true);

    const rStrategy = validateWorkflowIR({ nodes: [{ id: 'j', kind: 'join', fanOutId: 'fo' }, ...baseNodes.slice(0, 1)] });
    expect(rStrategy.errors.some((e) => e.code === 'JOIN_STRATEGY_MISSING')).toBe(true);

    const rQuorum = validateWorkflowIR({ nodes: [{ id: 'j', kind: 'join', strategy: 'quorum', upstreamIds: ['fo'] }, ...baseNodes.slice(0, 1)] });
    expect(rQuorum.errors.some((e) => e.code === 'JOIN_QUORUM_MISSING')).toBe(true);

    const rNone = validateWorkflowIR({ nodes: [{ id: 'j', kind: 'join', strategy: 'all' }] });
    expect(rNone.errors.some((e) => e.code === 'JOIN_SOURCE_MISSING')).toBe(true);

    const rOk = validateWorkflowIR({
      nodes: [
        { id: 'fo', kind: 'fan_out', maxItems: 4 },
        { id: 'j', kind: 'join', strategy: 'quorum', quorum: 2, fanOutId: 'fo' },
      ],
    });
    expect(rOk.ok).toBe(true);
  });

  it('enforces edge outcome declaration and un-routed outcome fallback rules', () => {
    const undeclaredEdge = {
      nodes: [{ id: 'a', kind: 'agent_task', outcomes: ['pass', 'fail'] }],
      edges: [{ from: 'a', to: 'a', on: 'bogus' }],
    };
    const r1 = validateWorkflowIR(undeclaredEdge);
    expect(r1.errors.some((e) => e.code === 'OUTCOME_NOT_DECLARED')).toBe(true);

    const unrouted = {
      nodes: [
        { id: 'a', kind: 'agent_task', outcomes: ['pass', 'retry', 'fail'] },
        { id: 'b', kind: 'job', timeoutMs: 100 },
      ],
      edges: [{ from: 'a', to: 'b', on: 'pass' }],
    };
    const r2 = validateWorkflowIR(unrouted);
    expect(r2.ok).toBe(false);
    expect(r2.errors.some((e) => e.code === 'OUTCOME_UNROUTED')).toBe(true);

    const withCatchAll = {
      ...unrouted,
      edges: [
        { from: 'a', to: 'b', on: 'pass' },
        { from: 'a', to: 'b', on: '*' },
      ],
    };
    expect(validateWorkflowIR(withCatchAll).ok).toBe(true);

    const withFailFallback = {
      ...unrouted,
      nodes: [{ id: 'a', kind: 'agent_task', outcomes: ['pass', 'fail'] }, { id: 'b', kind: 'job', timeoutMs: 100 }],
      edges: [
        { from: 'a', to: 'b', on: 'pass' },
        { from: 'a', to: 'b', on: 'fail' },
      ],
    };
    expect(validateWorkflowIR(withFailFallback).ok).toBe(true);
  });

  it('requires timeout safety policies for gate and wait_event and duration for sleep', () => {
    const rGate = validateWorkflowIR({ nodes: [{ id: 'g', kind: 'gate' }] });
    expect(rGate.errors.some((e) => e.code === 'TIMEOUT_POLICY_MISSING')).toBe(true);
    expect(validateWorkflowIR({ nodes: [{ id: 'g', kind: 'gate', expiresAt: 1_700_000_000_000 }] }).ok).toBe(true);

    const rWait = validateWorkflowIR({ nodes: [{ id: 'w', kind: 'wait_event', eventType: 'ci.done' }] });
    expect(rWait.errors.some((e) => e.code === 'TIMEOUT_POLICY_MISSING')).toBe(true);

    const rSleep = validateWorkflowIR({ nodes: [{ id: 's', kind: 'sleep' }] });
    expect(rSleep.errors.some((e) => e.code === 'SLEEP_DURATION_MISSING')).toBe(true);
    expect(validateWorkflowIR({ nodes: [{ id: 's', kind: 'sleep', durationMs: 100 }] }).ok).toBe(true);
  });

  it('rejects duplicate node ids, missing refs, self/entry errors and recursive subgraphs', () => {
    const dup = validateWorkflowIR({ entryNodeId: 'missing-entry', nodes: [{ id: 'a', kind: 'job' }, { id: 'a', kind: 'job' }] });
    expect(dup.errors.some((e) => e.code === 'DUPLICATE_NODE_ID')).toBe(true);
    expect(dup.errors.some((e) => e.code === 'ENTRY_NOT_FOUND')).toBe(true);

    const selfRef = validateWorkflowIR({
      id: 'root-wf',
      nodes: [{ id: 's', kind: 'subgraph', workflowId: 'root-wf' }],
    });
    expect(selfRef.errors.some((e) => e.code === 'SUBGRAPH_SELF_RECURSION')).toBe(true);

    const mutual = validateWorkflowIR({
      id: 'root-wf',
      nodes: [{ id: 's1', kind: 'subgraph', subgraphId: 'subA' }],
      subgraphs: {
        subA: { nodes: [{ id: 'x', kind: 'subgraph', subgraphId: 'subB' }] },
        subB: { nodes: [{ id: 'y', kind: 'subgraph', subgraphId: 'subA' }] },
      },
    });
    expect(mutual.ok).toBe(false);
    expect(mutual.errors.some((e) => e.code === 'SUBGRAPH_RECURSION_CYCLE')).toBe(true);
  });
});
