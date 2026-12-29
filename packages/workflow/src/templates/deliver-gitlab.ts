import type { WorkflowEdge, WorkflowIR, WorkflowNode } from '@wb/contracts/workflow-ir';
import { compileWorkflowIR } from '../ir.js';
import { validateWorkflowIR } from '../validate.js';
import { DEFAULT_ROLE_PROFILES } from '../profiles.js';
import {
  GITLAB_DELIVERY_COMMAND_REFS,
  GITLAB_DELIVERY_JOB_KINDS,
} from '../gitlab-ports.js';
import { normalizeGitLabDeliveryOptions, type GitLabDeliveryOptions } from '../gitlab-delivery-policy.js';

export const DELIVER_GITLAB_NODE_IDS = Object.freeze({
  commitAndPush: 'commit_and_push',
  mrUpsertAndReport: 'mr_upsert_and_report',
  waitCi: 'wait_ci',
  repairWriter: 'repair_writer',
  ciInfraRetry: 'ci_infra_retry',
  waitingHuman: 'waiting_human',
  needsMaintainer: 'needs_maintainer',
  readyToMergeReport: 'ready_to_merge_report',
  haltFailed: 'halt_failed',
} as const);

export const GITLAB_DELIVERY_TEMPLATE_ID = 'deliver-gitlab-extension';

function chooseAnchor(baseIr: WorkflowIR, options: ReturnType<typeof normalizeGitLabDeliveryOptions>): string {
  if (options.anchorNodeId) {
    const found = baseIr.nodes.find((n) => n.id === options.anchorNodeId);
    if (!found) throw new Error(`extendWithGitLabDelivery anchorNodeId '${options.anchorNodeId}' not found in baseIr`);
    return found.id;
  }
  if (baseIr.nodes.some((n) => n.id === 'delivery_prep')) return 'delivery_prep';
  const outgoingFrom = new Set(baseIr.edges.map((e) => e.from));
  const leaves = baseIr.nodes.filter((n) => !outgoingFrom.has(n.id) && !/fail|halt/i.test(n.id));
  if (leaves.length === 0) throw new Error('baseIr has no suitable leaf anchor node for GitLab delivery extension; pass options.anchorNodeId');
  return leaves[0].id;
}

/**
 * Extends a verified+reviewed base workflow IR with bounded GitLab Draft MR + CI watch delivery segment:
 *   (anchor) -> commit_and_push -> mr_upsert_and_report -> wait_ci (maxLoops 4) -> ready_to_merge_report (terminal, no merge).
 * Safety invariants:
 *  - CI code fail goes to repair_writer (maxLoops 3) -> commit_and_push -> mr_upsert_and_report -> wait_ci (<= 4 CI attempts, <= 3 repairs).
 *  - Exhausted loops / push conflict route to needs_maintainer gate.
 *  - CI infra failure routes to ci_infra_retry (job retry only, no code edit) without touching repair_writer.
 *  - CI timeout routes to waiting_human gate (no automatic code changes).
 *  - NO merge / auto-merge nodes exist anywhere; ready_to_merge_report is terminal -> run status succeeded.
 */
export function extendWithGitLabDelivery(baseIr: WorkflowIR, options: GitLabDeliveryOptions = {}): WorkflowIR {
  const o = normalizeGitLabDeliveryOptions(options);
  const ids = DELIVER_GITLAB_NODE_IDS;
  const existingIds = new Set(baseIr.nodes.map((n) => n.id));

  const requiredNewIds = [
    ids.commitAndPush, ids.mrUpsertAndReport, ids.waitCi, ids.repairWriter,
    ids.ciInfraRetry, ids.waitingHuman, ids.needsMaintainer, ids.readyToMergeReport,
  ];
  for (const id of requiredNewIds) {
    if (existingIds.has(id)) throw new Error(`extendWithGitLabDelivery node id collision with baseIr: '${id}' already exists`);
  }

  const hasHaltInBase = existingIds.has(ids.haltFailed);
  const haltNodeId = hasHaltInBase ? ids.haltFailed : ids.haltFailed;

  const writerProf = DEFAULT_ROLE_PROFILES.writer;
  const newNodes: WorkflowNode[] = [
    {
      id: ids.commitAndPush,
      kind: 'job',
      jobKind: GITLAB_DELIVERY_JOB_KINDS.commitPush,
      commandRef: GITLAB_DELIVERY_COMMAND_REFS.commitPush,
      outcomes: ['pass', 'push_conflict', 'fail'],
      timeoutMs: 300_000,
    },
    {
      id: ids.mrUpsertAndReport,
      kind: 'job',
      jobKind: GITLAB_DELIVERY_JOB_KINDS.mrUpsertReport,
      commandRef: GITLAB_DELIVERY_COMMAND_REFS.mrUpsertReport,
      outcomes: ['pass', 'fail'],
      timeoutMs: 300_000,
    },
    {
      id: ids.waitCi,
      kind: 'job',
      jobKind: GITLAB_DELIVERY_JOB_KINDS.ciWatch,
      commandRef: GITLAB_DELIVERY_COMMAND_REFS.ciWatch,
      outcomes: ['ci_green', 'ci_code_fail', 'ci_infra_fail', 'ci_timeout', 'pass', 'fail'],
      maxLoops: o.maxCiWaitLoops,
      onMaxLoopsExceeded: ids.needsMaintainer,
      timeoutMs: o.ciJobTimeoutMs,
      onTimeout: 'ci_timeout',
      loopGroup: 'ci_repair_loop',
    },
    {
      id: ids.repairWriter,
      kind: 'agent_task',
      role: 'writer',
      profileId: 'wb:writer',
      modelRole: writerProf.modelRole,
      prompt: 'Repair ONLY CI code-failure evidence for the current MR head. Do not push directly; commit_and_push handles scoped commit/push. Report outcome via wb_outcome_report.',
      outcomes: ['pass', 'fail'],
      maxLoops: o.maxCodeRepairRounds,
      onMaxLoopsExceeded: ids.needsMaintainer,
      loopGroup: 'ci_repair_loop',
    },
    {
      id: ids.ciInfraRetry,
      kind: 'job',
      jobKind: GITLAB_DELIVERY_JOB_KINDS.ciInfraRetry,
      commandRef: GITLAB_DELIVERY_COMMAND_REFS.ciInfraRetry,
      outcomes: ['retried', 'pass', 'fail'],
      timeoutMs: 180_000,
    },
    {
      id: ids.waitingHuman,
      kind: 'gate',
      gateId: ids.waitingHuman,
      riskClass: 'high',
      choices: ['accept_current_state', 'abort_delivery'],
      recommended: 'accept_current_state',
      outcomes: ['accept_current_state', 'abort_delivery'],
      timeoutMs: o.ciGateTimeoutMs,
      onTimeout: 'abort_delivery',
    },
    {
      id: ids.needsMaintainer,
      kind: 'gate',
      gateId: ids.needsMaintainer,
      riskClass: 'high',
      choices: ['continue_to_report_keep_draft', 'abort_delivery'],
      recommended: 'abort_delivery',
      outcomes: ['continue_to_report_keep_draft', 'abort_delivery'],
      timeoutMs: o.ciGateTimeoutMs,
      onTimeout: 'abort_delivery',
    },
    {
      id: ids.readyToMergeReport,
      kind: 'job',
      jobKind: GITLAB_DELIVERY_JOB_KINDS.readyReport,
      commandRef: o.markReadyWhenGreen ? GITLAB_DELIVERY_COMMAND_REFS.readyReportMarkReady : GITLAB_DELIVERY_COMMAND_REFS.readyReportDraft,
      timeoutMs: 180_000,
      // Terminal leaf with NO declared outcomes -> WorkflowExecutor completes with lastOutcome='pass' -> run 'succeeded' (done).
    },
  ];

  if (!hasHaltInBase) {
    newNodes.push({
      id: ids.haltFailed,
      kind: 'job',
      jobKind: GITLAB_DELIVERY_JOB_KINDS.workflowHalt,
      commandRef: GITLAB_DELIVERY_COMMAND_REFS.workflowHalt,
      timeoutMs: 60_000,
    });
  }

  const anchorId = chooseAnchor(baseIr, o);
  const anchorNode = baseIr.nodes.find((n) => n.id === anchorId)!;
  let anchorOutcome = 'pass';
  if (Array.isArray(anchorNode.outcomes) && anchorNode.outcomes.length > 0) {
    if (o.anchorOutcome) {
      if (!anchorNode.outcomes.includes(o.anchorOutcome)) {
        throw new Error(`anchorOutcome '${o.anchorOutcome}' is not declared on anchor node '${anchorId}'`);
      }
      anchorOutcome = o.anchorOutcome;
    } else if (anchorNode.outcomes.includes('pass')) anchorOutcome = 'pass';
    else if (anchorNode.outcomes.includes('approve')) anchorOutcome = 'approve';
    else anchorOutcome = anchorNode.outcomes[0];
  } else if (o.anchorOutcome) {
    anchorOutcome = o.anchorOutcome;
  }

  const edges: WorkflowEdge[] = [
    { from: anchorId, to: ids.commitAndPush, on: anchorOutcome },
    // commit_and_push
    { from: ids.commitAndPush, to: ids.mrUpsertAndReport, on: 'pass' },
    { from: ids.commitAndPush, to: ids.needsMaintainer, on: 'push_conflict' },
    { from: ids.commitAndPush, to: ids.needsMaintainer, on: 'fail' },
    // mr_upsert_and_report
    { from: ids.mrUpsertAndReport, to: ids.waitCi, on: 'pass' },
    { from: ids.mrUpsertAndReport, to: ids.needsMaintainer, on: 'fail' },
    // wait_ci outcomes (all declared outcomes explicitly routed)
    { from: ids.waitCi, to: ids.readyToMergeReport, on: 'ci_green' },
    { from: ids.waitCi, to: ids.readyToMergeReport, on: 'pass' },
    { from: ids.waitCi, to: ids.repairWriter, on: 'ci_code_fail' },
    { from: ids.waitCi, to: ids.repairWriter, on: 'fail' },
    { from: ids.waitCi, to: ids.ciInfraRetry, on: 'ci_infra_fail' },
    { from: ids.waitCi, to: ids.waitingHuman, on: 'ci_timeout' },
    // repair_writer outcomes
    { from: ids.repairWriter, to: ids.commitAndPush, on: 'pass' },
    { from: ids.repairWriter, to: ids.needsMaintainer, on: 'fail' },
    // ci_infra_retry outcomes
    { from: ids.ciInfraRetry, to: ids.waitCi, on: 'retried' },
    { from: ids.ciInfraRetry, to: ids.waitCi, on: 'pass' },
    { from: ids.ciInfraRetry, to: ids.needsMaintainer, on: 'fail' },
    // waiting_human outcomes
    { from: ids.waitingHuman, to: ids.readyToMergeReport, on: 'accept_current_state' },
    { from: ids.waitingHuman, to: haltNodeId, on: 'abort_delivery' },
    // needs_maintainer outcomes
    { from: ids.needsMaintainer, to: ids.readyToMergeReport, on: 'continue_to_report_keep_draft' },
    { from: ids.needsMaintainer, to: haltNodeId, on: 'abort_delivery' },
  ];

  const seenEdge = new Set<string>();
  const mergedEdges: WorkflowEdge[] = [];
  for (const e of [...baseIr.edges, ...edges]) {
    const k = `${e.from}\0${e.to}\0${e.on}`;
    if (seenEdge.has(k)) continue;
    seenEdge.add(k);
    mergedEdges.push(e);
  }

  const allDeclaredOutcomes = new Set<string>([anchorOutcome]);
  for (const n of newNodes) for (const oLabel of n.outcomes ?? []) allDeclaredOutcomes.add(oLabel);

  const candidate = {
    schemaVersion: 1,
    id: options.title ? `${baseIr.id ?? 'workflow'}-gitlab` : (baseIr.id ? `${baseIr.id}-gitlab-delivery` : GITLAB_DELIVERY_TEMPLATE_ID),
    name: `${baseIr.name ?? baseIr.id ?? 'Workflow'} + GitLab Draft MR & CI Delivery`,
    entryNodeId: baseIr.entryNodeId,
    nodes: [...baseIr.nodes, ...newNodes],
    edges: mergedEdges,
    ...(baseIr.outcomes ? { outcomes: Array.from(new Set([...baseIr.outcomes, ...allDeclaredOutcomes])) } : {}),
    limits: { ...baseIr.limits },
  };

  const compiled = compileWorkflowIR(candidate);
  if (!compiled.ok) {
    throw new Error(`extendWithGitLabDelivery produced invalid IR schema: ${JSON.stringify(compiled.errors)}`);
  }
  const report = validateWorkflowIR(compiled.ir);
  if (!report.ok) {
    throw new Error(`extendWithGitLabDelivery failed validateWorkflowIR: ${JSON.stringify(report.errors)}`);
  }
  return compiled.ir;
}

export function buildDeliverGitLabWorkflow(baseIr: WorkflowIR, options: GitLabDeliveryOptions = {}): WorkflowIR {
  return extendWithGitLabDelivery(baseIr, options);
}
