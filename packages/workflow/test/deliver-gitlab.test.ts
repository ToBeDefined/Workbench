import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { WorkflowIR, WorkflowNode } from '@wb/contracts/workflow-ir';
import { compileWorkflowIR } from '../src/ir.js';
import { validateWorkflowIR } from '../src/validate.js';
import { buildEndToEndWorkflow } from '../src/templates/end-to-end.js';
import { DELIVER_GITLAB_NODE_IDS, extendWithGitLabDelivery } from '../src/templates/deliver-gitlab.js';
import {
  buildGitLabDeliveryStartContext,
  evaluateCiLoopDecision,
  evaluateCommitEvidenceCarryOver,
  filterAllowedInfraRetryJobIds,
  isFreshPipelineForHead,
  normalizeGitLabDeliveryOptions,
} from '../src/gitlab-delivery-policy.js';
import { GITLAB_DELIVERY_COMMAND_REFS } from '../src/gitlab-ports.js';
import type { GitLabDeliveryPort } from '../src/gitlab-ports.js';
import { WorkflowExecutor } from '../src/executor.js';
import type { AgentStepRunnerPort, GatePort, JobStepRunnerPort, WorkflowPorts } from '../src/ports.js';

const TMP_PREFIX = 'wb-ciw1-test-';
const tmpDirs: string[] = [];

afterEach(() => {
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep) && path.basename(real).startsWith(TMP_PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch { /* ignore */ }
  }
});

function makeMiniBaseIr(): WorkflowIR {
  const compiled = compileWorkflowIR({
    schemaVersion: 1,
    id: 'mini-verify-base',
    name: 'Mini verified base',
    entryNodeId: 'base_verify',
    nodes: [
      { id: 'base_verify', kind: 'job', jobKind: 'verify', commandRef: 'verify:base', outcomes: ['pass'] },
    ],
    edges: [],
    limits: { maxConcurrency: 4 },
  });
  if (!compiled.ok) throw new Error(`mini base compile failed: ${JSON.stringify(compiled.errors)}`);
  return compiled.ir;
}

function assertNoMergeNodesOrActions(ir: WorkflowIR): void {
  const forbiddenIds = new Set([
    'merge', 'auto_merge', 'automerge', 'merge_mr', 'gitlab_merge', 'accept_mr', 'auto-merge', 'mr_merge', 'merge_and_close',
  ]);
  for (const n of ir.nodes) {
    expect(forbiddenIds.has(n.id.toLowerCase()), `node id '${n.id}' must not be a merge node`).toBe(false);
    expect(n.kind.toLowerCase().includes('merge')).toBe(false);
    const kindStr = (n.kind === 'job' ? (n.jobKind ?? '') : '') + ' ' + (n.kind === 'job' ? (n.commandRef ?? '') : '');
    expect(kindStr.toLowerCase().includes('merge'), `node ${n.id} jobKind/commandRef must not contain merge action`).toBe(false);
  }
}

function findNode(ir: WorkflowIR, id: string): WorkflowNode {
  const n = ir.nodes.find((x) => x.id === id);
  if (!n) throw new Error(`missing node ${id}`);
  return n;
}

describe('M4-CIW-01 template static IR and safety invariants', () => {
  it('extends end-to-end base IR, passes compileWorkflowIR and validateWorkflowIR, declares expected nodes/loops/gates', () => {
    const base = buildEndToEndWorkflow();
    const ir = extendWithGitLabDelivery(base);
    const compiled = compileWorkflowIR(ir);
    expect(compiled.ok).toBe(true);
    const report = validateWorkflowIR(ir);
    expect(report.ok, JSON.stringify(report.errors)).toBe(true);

    expect(findNode(ir, DELIVER_GITLAB_NODE_IDS.commitAndPush).kind).toBe('job');
    expect(findNode(ir, DELIVER_GITLAB_NODE_IDS.mrUpsertAndReport).kind).toBe('job');
    const waitCi = findNode(ir, DELIVER_GITLAB_NODE_IDS.waitCi);
    expect(waitCi.maxLoops).toBe(4);
    expect(waitCi.onMaxLoopsExceeded).toBe('needs_maintainer');
    expect(waitCi.onTimeout).toBe('ci_timeout');
    expect(waitCi.outcomes).toEqual(expect.arrayContaining(['ci_green', 'ci_code_fail', 'ci_infra_fail', 'ci_timeout']));

    expect(findNode(ir, 'repair_writer').maxLoops).toBe(3);
    expect(findNode(ir, 'needs_maintainer').kind).toBe('gate');
    expect(findNode(ir, 'waiting_human').kind).toBe('gate');
    expect(findNode(ir, 'needs_maintainer').gateId).toBe('needs_maintainer');
    expect(findNode(ir, 'waiting_human').gateId).toBe('waiting_human');

    const edgeExists = (from: string, to: string, on: string) =>
      ir.edges.some((e) => e.from === from && e.to === to && e.on === on);
    expect(edgeExists('delivery_prep', 'commit_and_push', 'pass')).toBe(true);
    expect(edgeExists('commit_and_push', 'mr_upsert_and_report', 'pass')).toBe(true);
    expect(edgeExists('mr_upsert_and_report', 'wait_ci', 'pass')).toBe(true);
    expect(edgeExists('wait_ci', 'repair_writer', 'ci_code_fail')).toBe(true);
    expect(edgeExists('repair_writer', 'commit_and_push', 'pass')).toBe(true);
    expect(edgeExists('wait_ci', 'waiting_human', 'ci_timeout')).toBe(true);
    expect(edgeExists('wait_ci', 'ci_infra_retry', 'ci_infra_fail')).toBe(true);
    expect(edgeExists('ci_infra_retry', 'wait_ci', 'retried')).toBe(true);
    expect(edgeExists('wait_ci', 'ready_to_merge_report', 'ci_green')).toBe(true);
    expect(ir.nodes[ir.nodes.length - 1] ? findNode(ir, 'ready_to_merge_report').commandRef : '').toBe('gitlab:ready-report-draft');

    assertNoMergeNodesOrActions(ir);
  });

  it('markReadyWhenGreen defaults false; autoMerge:true never injects merge nodes; node collision rejected; works with custom anchor outcome', () => {
    expect(normalizeGitLabDeliveryOptions({}).markReadyWhenGreen).toBe(false);
    expect(normalizeGitLabDeliveryOptions({ markReadyWhenGreen: true, autoMerge: true }).autoMerge).toBe(false);

    const base = buildEndToEndWorkflow();
    const irForced = extendWithGitLabDelivery(base, { markReadyWhenGreen: true, autoMerge: true });
    expect(validateWorkflowIR(irForced).ok).toBe(true);
    expect(findNode(irForced, 'ready_to_merge_report').commandRef).toBe('gitlab:mark-ready-report');
    assertNoMergeNodesOrActions(irForced);

    const ctx = buildGitLabDeliveryStartContext({ markReadyWhenGreen: true });
    expect(ctx.markReadyWhenGreen).toBe(true);
    expect((ctx.gitlabDelivery as Record<string, unknown>).autoMerge).toBe(false);
    expect(buildGitLabDeliveryStartContext({}).markReadyWhenGreen).toBe(false);

    expect(() => extendWithGitLabDelivery(base, { anchorNodeId: 'missing_anchor' })).toThrow(/not found/);

    // Custom anchor with declared outcomes and no edges: hook uses declared outcome.
    const custom = compileWorkflowIR({
      schemaVersion: 1,
      id: 'custom-base',
      entryNodeId: 'check_done',
      nodes: [{ id: 'check_done', kind: 'job', jobKind: 'verify', outcomes: ['approved'] }],
      edges: [],
    });
    expect(custom.ok).toBe(true);
    const ext = extendWithGitLabDelivery(custom.ir, { anchorNodeId: 'check_done', anchorOutcome: 'approved' });
    expect(validateWorkflowIR(ext).ok).toBe(true);
    expect(ext.edges.some((e) => e.from === 'check_done' && e.to === 'commit_and_push' && e.on === 'approved')).toBe(true);
  });

  it('GitLabDeliveryPort runtime object exposes no merge/auto-merge methods', () => {
    const port: GitLabDeliveryPort = {
      commitAllIfClean: async () => ({ ok: true }),
      pushTaskBranch: async () => ({ ok: true }),
      createOrUpdateDraftMr: async () => ({ iid: 1, draft: true }),
      upsertVerificationReport: async () => ({ ok: true }),
      startCiWatch: async () => ({ outcome: 'ci_green' }),
    };
    for (const k of Object.keys(port)) {
      expect(k.toLowerCase().includes('merge')).toBe(false);
      expect(k.toLowerCase()).not.toContain('auto');
    }
    for (const forbidden of ['merge', 'autoMerge', 'mergeMr', 'acceptMergeRequest']) {
      expect(forbidden in port).toBe(false);
    }
  });
});

describe('M4-CIW-01 gitlab-delivery-policy pure functions', () => {
  it('treeHash carry-over compares real git HEAD^{tree} (reuse only when identical; rebase/amend forces verification rerun)', () => {
    const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
    tmpDirs.push(dir);
    const git = (args: string[]) =>
      execFileSync('git', ['-c', 'user.name=CIW Test', '-c', 'user.email=ciw@test.local', '-c', 'core.hooksPath=/dev/null', ...args], {
        cwd: dir, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'],
      }).trim();

    git(['init', '-q', '-b', 'main']);
    fs.writeFileSync(path.join(dir, 'a.txt'), 'version 1\n');
    git(['add', '.']);
    git(['commit', '-qm', 'init']);

    // Use REAL default git exec (no execGit stub) to verify `HEAD^{tree}` argv works without shell expansion issues.
    const headTree = git(['rev-parse', 'HEAD^{tree}']);
    const calls: string[][] = [];
    const spyExec = (args: string[]) => { calls.push(args); return headTree; };

    const keep = evaluateCommitEvidenceCarryOver({ verifiedTreeHash: headTree, repoRoot: dir });
    expect(keep.action).toBe('reuse_verified_evidence');
    expect(keep.canCarryEvidence).toBe(true);
    expect(keep.headTreeSha).toBe(headTree);

    const keepViaFn = evaluateCommitEvidenceCarryOver({ verifiedTreeHash: headTree, execGit: spyExec });
    expect(keepViaFn.equivalentTreeHash).toBe(true);
    expect(calls).toEqual([['rev-parse', 'HEAD^{tree}']]);

    // Rebase/amend changes content treeHash -> forces verification rerun.
    fs.writeFileSync(path.join(dir, 'a.txt'), 'amended content\n');
    git(['add', '.']);
    git(['commit', '-qm', '--amend', '--no-edit']);
    const rerun = evaluateCommitEvidenceCarryOver({ verifiedTreeHash: headTree, repoRoot: dir });
    expect(rerun.action).toBe('rerun_verification');
    expect(rerun.equivalentTreeHash).toBe(false);
    expect(rerun.canCarryEvidence).toBe(false);
    expect(rerun.rerouteTo).toBe('static_gate');
  });

  it('evaluateCiLoopDecision ignores stale SHA green, counts only code repair rounds, routes infra retry and timeout safely', () => {
    expect(isFreshPipelineForHead('abc', 'abc')).toBe(true);
    expect(isFreshPipelineForHead('old', 'abc')).toBe(false);
    expect(isFreshPipelineForHead(undefined, 'abc')).toBe(false);

    const staleGreen = evaluateCiLoopDecision({
      outcome: 'ci_green', expectedHeadSha: 'new-head-sha', pipelineSha: 'old-head-sha', codeRepairRoundsUsed: 0,
    });
    expect(staleGreen.action).toBe('ignore_stale_or_waiting');
    expect(staleGreen.targetNodeId).toBe('wait_ci');

    const freshGreen = evaluateCiLoopDecision({
      outcome: 'ci_green', expectedHeadSha: 'new-head-sha', pipelineSha: 'new-head-sha', codeRepairRoundsUsed: 1,
    });
    expect(freshGreen.action).toBe('proceed_ready_report');
    expect(freshGreen.targetNodeId).toBe('ready_to_merge_report');
    expect(freshGreen.keepDraft).toBe(true); // default Draft retained

    // Code fail bounded at 3 code repairs then needs_maintainer.
    const r1 = evaluateCiLoopDecision({ outcome: 'ci_code_fail', expectedHeadSha: 'h', pipelineSha: 'h', codeRepairRoundsUsed: 0 });
    expect(r1.action).toBe('repair_writer');
    expect(r1.nextCodeRepairRoundsUsed).toBe(1);
    const r4 = evaluateCiLoopDecision({ outcome: 'ci_code_fail', expectedHeadSha: 'h', pipelineSha: 'h', codeRepairRoundsUsed: 3 });
    expect(r4.action).toBe('needs_maintainer');
    expect(r4.codeRepairRoundsIncremented).toBe(0);

    const infra = evaluateCiLoopDecision({ outcome: 'ci_infra_fail', expectedHeadSha: 'h', codeRepairRoundsUsed: 2 });
    expect(infra.action).toBe('retry_infra_jobs_only');
    expect(infra.codeRepairRoundsIncremented).toBe(0);
    expect(infra.nextCodeRepairRoundsUsed).toBe(2);
    expect(infra.retryAllowedJobsOnly).toBe(true);

    const timeout = evaluateCiLoopDecision({ outcome: 'ci_timeout', expectedHeadSha: 'h', codeRepairRoundsUsed: 1 });
    expect(timeout.action).toBe('waiting_human_gate');
    expect(timeout.targetNodeId).toBe('waiting_human');
    expect(timeout.allowAutoCodeChange).toBe(false);
    expect(timeout.codeRepairRoundsIncremented).toBe(0);

    const retryIds = filterAllowedInfraRetryJobIds(
      [
        { id: 1, status: 'failed', allow_failure: false },
        { id: 2, status: 'failed', allow_failure: true },
        { id: 3, status: 'passed' },
        { id: 4, status: 'canceled' },
      ],
      { allowedJobIds: [1, 2, 4] },
    );
    expect(retryIds).toEqual([1, 4]);
  });

  it('simulated CI watcher ignores old headSha green pipeline and only accepts new headSha pipeline as green', async () => {
    const expectedHeadSha = 'new-sha-after-repair';
    const responses = [
      { outcome: 'ci_green', pipelineSha: 'old-sha-before-repair' },
      { outcome: 'ci_green', pipelineSha: 'new-sha-after-repair' },
    ];
    const port = { startCiWatch: vi.fn(async () => responses.shift()!) };

    const decisions = [];
    for (let i = 0; i < 2; i++) {
      const res = await port.startCiWatch({ headSha: expectedHeadSha, expectedHeadSha });
      decisions.push(evaluateCiLoopDecision({
        outcome: res.outcome, expectedHeadSha, pipelineSha: res.pipelineSha, codeRepairRoundsUsed: 0,
      }));
    }
    expect(decisions[0].action).toBe('ignore_stale_or_waiting');
    expect(decisions[1].action).toBe('proceed_ready_report');
    expect(port.startCiWatch).toHaveBeenCalledTimes(2);
  });
});

interface Harness {
  ir: WorkflowIR;
  jobCalls: Array<{ nodeId: string; jobKind?: string; commandRef?: string }>;
  openedGates: Array<{ gateId: string; nodeId: string }>;
  agentNodesStarted: string[];
  executor: WorkflowExecutor;
}

function makeHarness(
  jobImpl: (req: { nodeId: string; jobKind?: string; commandRef?: string }) => { status: string; outcome?: string; exitCode?: number; output?: unknown },
  options?: Parameters<typeof extendWithGitLabDelivery>[1],
): Harness {
  const ir = extendWithGitLabDelivery(makeMiniBaseIr(), options);
  const jobCalls: Harness['jobCalls'] = [];
  const openedGates: Harness['openedGates'] = [];
  const agentNodesStarted: string[] = [];

  const jobRunner: JobStepRunnerPort = {
    start: async (req) => {
      jobCalls.push({ nodeId: req.nodeId, ...(req.jobKind !== undefined ? { jobKind: req.jobKind } : {}), ...(req.commandRef !== undefined ? { commandRef: req.commandRef } : {}) });
      const r = req.jobKind === 'workflow_halt' || req.commandRef === 'workflow:fail'
        ? { status: 'failed', exitCode: 1 }
        : jobImpl(req);
      return { executionId: req.executionId, jobId: `job_${req.executionId}`, ...r };
    },
    cancel: async () => ({}),
    inspect: async () => null,
  };

  const agentRunner: AgentStepRunnerPort = {
    start: async (req) => {
      agentNodesStarted.push(req.nodeId);
      return { executionId: req.executionId, status: 'succeeded', outcome: 'pass' };
    },
    cancel: async () => ({}),
    inspect: async () => null,
  };

  const gates: GatePort = {
    openGate: async (req) => {
      openedGates.push({ gateId: req.gateId, nodeId: req.nodeId });
      return { gateId: req.gateId, status: 'open' };
    },
  };

  const ports: WorkflowPorts = { agentRunner, jobRunner, gates };
  const executor = new WorkflowExecutor(ports, { autoFireTimers: false });
  return { ir, jobCalls, openedGates, agentNodesStarted, executor };
}

describe('M4-CIW-01 WorkflowExecutor runtime with GitLab delivery template', () => {
  it('happy path CI green on first wait -> reaches ready_to_merge_report terminal done (succeeded) with zero repair/merge/gate actions', async () => {
    const h = makeHarness((req) => {
      if (req.jobKind === 'ci_watch') return { status: 'succeeded', outcome: 'ci_green', output: { pipelineSha: 'h1' } };
      return { status: 'succeeded', exitCode: 0 };
    });
    await h.executor.startRun(h.ir, { runId: 'ciw_green_rt' });
    await h.executor.flush();

    expect(h.executor.state.status).toBe('succeeded');
    expect(h.executor.state.lastOutcome).toBe('pass');
    for (const id of ['commit_and_push', 'mr_upsert_and_report', 'wait_ci', 'ready_to_merge_report']) {
      expect(h.executor.state.completedNodes[id], `completed ${id}`).toBeDefined();
    }
    expect(h.executor.state.nodeVisits.wait_ci).toBe(1);
    expect(h.agentNodesStarted).toEqual([]); // repair_writer never started
    expect(h.openedGates).toEqual([]);
    expect(h.jobCalls.some((c) => (c.commandRef ?? '').toLowerCase().includes('merge'))).toBe(false);
    expect(h.jobCalls.at(-1)?.nodeId).toBe('ready_to_merge_report');
  });

  it('persistent CI code failure runs at most 4 wait_ci attempts and 3 code repair rounds, then routes to needs_maintainer gate', async () => {
    const h = makeHarness((req) => {
      if (req.jobKind === 'ci_watch') return { status: 'succeeded', outcome: 'ci_code_fail' };
      return { status: 'succeeded', exitCode: 0 };
    });
    await h.executor.startRun(h.ir, { runId: 'ciw_loop_bound' });
    await h.executor.flush();

    expect(h.executor.state.status).toBe('running'); // parked at human maintainer gate
    expect(h.executor.state.nodeVisits.wait_ci).toBe(4);
    expect(h.executor.state.nodeVisits.repair_writer).toBe(3);
    expect(h.agentNodesStarted).toHaveLength(3);
    expect(h.openedGates.map((g) => g.gateId)).toContain('needs_maintainer');
    expect(h.executor.state.completedNodes['ready_to_merge_report']).toBeUndefined();

    // Maintainer explicitly chooses to keep current state -> ready report -> terminal done (still no merge!).
    await h.executor.submitGateDecision({ gateId: 'needs_maintainer', choice: 'continue_to_report_keep_draft' });
    await h.executor.flush();
    expect(h.executor.state.status).toBe('succeeded');
    expect(h.executor.state.completedNodes['ready_to_merge_report']).toBeDefined();
    expect(h.executor.state.nodeVisits.repair_writer).toBe(3); // no extra auto-repair after maintainer decision

    // Separate run where maintainer aborts -> terminal failed via halt_failed.
    const hAbort = makeHarness((req) => {
      if (req.jobKind === 'ci_watch') return { status: 'succeeded', outcome: 'ci_code_fail' };
      return { status: 'succeeded', exitCode: 0 };
    });
    await hAbort.executor.startRun(hAbort.ir, { runId: 'ciw_loop_abort' });
    await hAbort.executor.flush();
    expect(hAbort.openedGates.map((g) => g.gateId)).toContain('needs_maintainer');
    await hAbort.executor.submitGateDecision({ gateId: 'needs_maintainer', choice: 'abort_delivery' });
    await hAbort.executor.flush();
    expect(hAbort.executor.state.status).toBe('failed');
  });

  it('CI infra failure retries only allowed jobs via ci_infra_retry and never increments code repair rounds', async () => {
    let ciCalls = 0;
    const h = makeHarness((req) => {
      if (req.jobKind === 'ci_watch') {
        ciCalls += 1;
        if (ciCalls === 1) return { status: 'succeeded', outcome: 'ci_infra_fail' };
        return { status: 'succeeded', outcome: 'ci_green', output: { pipelineSha: 'h2' } };
      }
      if (req.jobKind === 'ci_infra_retry') return { status: 'succeeded', outcome: 'retried' };
      return { status: 'succeeded', exitCode: 0 };
    });
    await h.executor.startRun(h.ir, { runId: 'ciw_infra_retry' });
    await h.executor.flush();

    expect(h.executor.state.status).toBe('succeeded');
    expect(ciCalls).toBe(2);
    expect(h.executor.state.nodeVisits.ci_infra_retry).toBe(1);
    expect(h.executor.state.nodeVisits.repair_writer ?? 0).toBe(0);
    expect(h.agentNodesStarted).toEqual([]);
    expect(h.executor.state.completedNodes['ready_to_merge_report']).toBeDefined();
  });

  it('CI timeout routes to waiting_human gate without auto code changes and only proceeds on explicit human choice', async () => {
    const h = makeHarness((req) => {
      if (req.jobKind === 'ci_watch') return { status: 'succeeded', outcome: 'ci_timeout' };
      return { status: 'succeeded', exitCode: 0 };
    });
    await h.executor.startRun(h.ir, { runId: 'ciw_timeout_rt' });
    await h.executor.flush();

    expect(h.executor.state.status).toBe('running');
    expect(h.openedGates.map((g) => g.gateId)).toEqual(['waiting_human']);
    expect(h.agentNodesStarted).toEqual([]);
    expect(h.executor.state.nodeVisits.repair_writer ?? 0).toBe(0);
    expect(h.executor.state.completedNodes['ready_to_merge_report']).toBeUndefined();

    await h.executor.submitGateDecision({ gateId: 'waiting_human', choice: 'accept_current_state' });
    await h.executor.flush();
    expect(h.executor.state.status).toBe('succeeded');
    expect(h.executor.state.completedNodes['ready_to_merge_report']).toBeDefined();
  });

  it('CI fail then push new commit and green on new headSha succeeds after exactly 1 repair round', async () => {
    let ciCalls = 0;
    const h = makeHarness((req) => {
      if (req.jobKind === 'ci_watch') {
        ciCalls += 1;
        return ciCalls === 1
          ? { status: 'succeeded', outcome: 'ci_code_fail', output: { pipelineSha: 'head-v1' } }
          : { status: 'succeeded', outcome: 'ci_green', output: { pipelineSha: 'head-v2' } };
      }
      return { status: 'succeeded', exitCode: 0 };
    });
    await h.executor.startRun(h.ir, { runId: 'ciw_repair_once' });
    await h.executor.flush();

    expect(h.executor.state.status).toBe('succeeded');
    expect(ciCalls).toBe(2);
    expect(h.executor.state.nodeVisits.commit_and_push).toBe(2);
    expect(h.executor.state.nodeVisits.repair_writer).toBe(1);
    expect(h.executor.state.nodeVisits.mr_upsert_and_report).toBe(2);
    expect(h.executor.state.completedNodes['ready_to_merge_report']).toBeDefined();
  });

  it('policy reference constants exported and non-merge', () => {
    for (const [k, v] of Object.entries(GITLAB_DELIVERY_COMMAND_REFS)) {
      void k;
      expect(v.toLowerCase().includes('merge')).toBe(false);
    }
  });
});
