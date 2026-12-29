import type {
  AgentInspectResult,
  JobInspectResult,
  JobStepRunnerPort,
  AgentStepRunnerPort,
  MobileVerifyPort,
  WorkspaceStepPort,
} from './ports.js';
import type { DirectorInput, NodeAttemptState, WorkflowRunState } from './director.js';
import { fallbackFailureOutcome, extractOutcomeCandidate } from './outcome-retry.js';

export type AttemptDisposition =
  | 'resumable'
  | 'completed_pending'
  | 'unknown_outcome'
  | 'failed_or_cancelled'
  | 'cancel_cleanup';

export type AnyInspection = (AgentInspectResult & JobInspectResult) | null | undefined;

export interface AttemptClassification {
  disposition: AttemptDisposition;
  reason: string;
  outcome?: string | undefined;
  output?: unknown;
  shouldInspectFallbackCandidate?: string | undefined;
}

const RESUMABLE_STATUSES = new Set(['queued', 'pending', 'running', 'in_progress', 'leased', 'spawned']);
const SUCCESS_STATUSES = new Set(['completed', 'succeeded']);
const SETTLED_NO_OUTCOME_STATUSES = new Set(['settled', 'idle']);
const FAILED_STATUSES = new Set(['failed', 'timed_out', 'spawn_error', 'orphaned', 'cancelled']);

function isSucceededLike(status: string): boolean {
  return SUCCESS_STATUSES.has(status);
}

export function classifyInspectedAttempt(
  attempt: Pick<NodeAttemptState, 'attemptId' | 'nodeId' | 'kind' | 'status' | 'declaredOutcomes' | 'generation'>,
  inspection: AnyInspection,
  opts: { allowImplicitOutcome?: boolean | undefined } = {},
): AttemptClassification {
  if (attempt.status === 'cancel_requested' || attempt.status === 'cancelled') {
    return { disposition: 'cancel_cleanup', reason: 'attempt_already_cancel_requested_or_cancelled' };
  }
  if (inspection === null || inspection === undefined) {
    return { disposition: 'unknown_outcome', reason: 'executor_handle_missing_after_restart' };
  }
  if (inspection.generation !== undefined && inspection.generation !== attempt.generation) {
    return { disposition: 'unknown_outcome', reason: 'inspection_generation_mismatch' };
  }
  const status = String(inspection.status ?? 'unknown').toLowerCase();

  if (attempt.declaredOutcomes.length > 0 && inspection.outcome !== undefined) {
    if (attempt.declaredOutcomes.includes(inspection.outcome)) {
      return { disposition: 'completed_pending', reason: 'completed_with_valid_outcome', outcome: inspection.outcome, output: inspection.output };
    }
    return { disposition: 'unknown_outcome', reason: `completed_with_undeclared_outcome:${inspection.outcome}` };
  }

  if (inspection.outcome !== undefined && attempt.declaredOutcomes.length === 0) {
    return { disposition: 'completed_pending', reason: 'completed_with_outcome_no_declared_list', outcome: inspection.outcome, output: inspection.output };
  }

  if (RESUMABLE_STATUSES.has(status) && inspection.turnSettled !== true) {
    return { disposition: 'resumable', reason: `still_${status}_in_executor` };
  }

  if (isSucceededLike(status) || SETTLED_NO_OUTCOME_STATUSES.has(status) || inspection.turnSettled === true) {
    if (opts.allowImplicitOutcome && inspection.lastReply) {
      const cand = extractOutcomeCandidate(inspection.lastReply, attempt.declaredOutcomes);
      if (cand !== undefined) {
        return { disposition: 'completed_pending', reason: 'implicit_outcome_candidate', outcome: cand, output: inspection.output };
      }
    }
    if (attempt.declaredOutcomes.length === 0) {
      return { disposition: 'completed_pending', reason: 'succeeded_no_declared_outcomes', outcome: inspection.outcome ?? 'pass', output: inspection.output };
    }
    if (isSucceededLike(status) && attempt.declaredOutcomes.includes('pass')) {
      return { disposition: 'completed_pending', reason: 'job_succeeded_mapped_to_pass', outcome: 'pass', output: inspection.output };
    }
    return { disposition: 'unknown_outcome', reason: 'completed_or_settled_without_reported_outcome' };
  }

  if (FAILED_STATUSES.has(status)) {
    return { disposition: 'failed_or_cancelled', reason: `executor_status_${status}` };
  }

  if (status === 'not_found' || status === 'unknown') {
    return { disposition: 'unknown_outcome', reason: `executor_status_${status}` };
  }

  return { disposition: 'unknown_outcome', reason: `unrecognized_executor_status:${status}` };
}

export interface AttemptReconciliationEntry {
  attemptId: string;
  nodeId: string;
  kind: string;
  internalExecutionId: string;
  externalExecutionId: string;
  disposition: AttemptDisposition;
  reason: string;
  outcome?: string | undefined;
  output?: unknown;
  input?: DirectorInput;
  input2?: DirectorInput;
}

export interface AttemptReconciliationPlan {
  entries: AttemptReconciliationEntry[];
  resumable: AttemptReconciliationEntry[];
  completedPending: AttemptReconciliationEntry[];
  unknownOutcomes: AttemptReconciliationEntry[];
  cancelledCleanups: AttemptReconciliationEntry[];
  failedOrCancelled: AttemptReconciliationEntry[];
  orphanRecords: Array<{ attemptId: string; executionId: string; nodeId: string; reason: string }>;
}

export interface AttemptReconcilerOptions {
  allowImplicitOutcome?: boolean | Record<string, boolean> | undefined;
}

function resolveAllowImplicit(opts: AttemptReconcilerOptions, nodeId: string): boolean {
  if (typeof opts.allowImplicitOutcome === 'boolean') return opts.allowImplicitOutcome;
  if (opts.allowImplicitOutcome && typeof opts.allowImplicitOutcome === 'object') return Boolean(opts.allowImplicitOutcome[nodeId]);
  return false;
}

export function buildReconciliationPlan(
  state: WorkflowRunState,
  inspections: Record<string, AnyInspection>,
  opts: AttemptReconcilerOptions & { resolveExternalExecutionId?: (att: NodeAttemptState) => string } = {},
): AttemptReconciliationPlan {
  const entries: AttemptReconciliationEntry[] = [];
  for (const att of Object.values(state.attempts)) {
    if (att.status !== 'running' && att.status !== 'cancel_requested') continue;
    if (att.kind !== 'agent_task' && att.kind !== 'job') continue;
    const externalExecutionId = opts.resolveExternalExecutionId ? opts.resolveExternalExecutionId(att) : att.executionId;
    const insp = inspections[externalExecutionId] ?? inspections[att.executionId];
    const cls = classifyInspectedAttempt(att, insp, { allowImplicitOutcome: resolveAllowImplicit(opts, att.nodeId) });
    const entry: AttemptReconciliationEntry = {
      attemptId: att.attemptId,
      nodeId: att.nodeId,
      kind: att.kind,
      internalExecutionId: att.executionId,
      externalExecutionId,
      disposition: cls.disposition,
      reason: cls.reason,
    };
    if (cls.outcome !== undefined) entry.outcome = cls.outcome;
    if (cls.output !== undefined) entry.output = cls.output;

    if (cls.disposition === 'completed_pending') {
      const outStr = cls.outcome ?? 'pass';
      entry.outcome = outStr;
      const inp: DirectorInput = { type: 'step_completed', attemptId: att.attemptId, outcome: outStr };
      if (cls.output !== undefined) inp.output = cls.output;
      entry.input = inp;
    } else if (cls.disposition === 'failed_or_cancelled') {
      entry.input = { type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(att.declaredOutcomes) };
    } else if (cls.disposition === 'unknown_outcome') {
      entry.input = { type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(att.declaredOutcomes) };
    }
    entries.push(entry);
  }

  return {
    entries,
    resumable: entries.filter((e) => e.disposition === 'resumable'),
    completedPending: entries.filter((e) => e.disposition === 'completed_pending'),
    unknownOutcomes: entries.filter((e) => e.disposition === 'unknown_outcome'),
    cancelledCleanups: entries.filter((e) => e.disposition === 'cancel_cleanup'),
    failedOrCancelled: entries.filter((e) => e.disposition === 'failed_or_cancelled'),
    orphanRecords: entries
      .filter((e) => e.disposition === 'unknown_outcome')
      .map((e) => ({ attemptId: e.attemptId, executionId: e.externalExecutionId, nodeId: e.nodeId, reason: e.reason })),
  };
}

export interface AttemptReconcilerPorts {
  agentRunner?: Pick<AgentStepRunnerPort, 'inspect'> | undefined;
  jobRunner?: Pick<JobStepRunnerPort, 'inspect'> | undefined;
  mobileVerify?: Pick<MobileVerifyPort, 'inspect'> | undefined;
  workspace?: Pick<WorkspaceStepPort, 'inspect'> | undefined;
}

export class AttemptReconciler {
  constructor(
    private readonly ports: AttemptReconcilerPorts,
    private readonly opts: AttemptReconcilerOptions = {},
  ) {}

  private portForAttempt(state: WorkflowRunState, att: NodeAttemptState): Pick<JobStepRunnerPort, 'inspect'> | undefined {
    if (att.kind === 'agent_task') return this.ports.agentRunner;
    const node = state.ir.nodes.find((n) => n.id === att.nodeId);
    const jobKind = node?.kind === 'job' ? node.jobKind : undefined;
    const cmdRef = node?.kind === 'job' ? node.commandRef : undefined;
    if (this.ports.mobileVerify && (jobKind === 'mobile_verify' || jobKind === 'mobile_build' || (cmdRef && cmdRef.startsWith('mobile:')))) {
      return this.ports.mobileVerify;
    }
    if (this.ports.workspace && (jobKind === 'workspace_provision' || jobKind === 'delivery_prep')) {
      return this.ports.workspace;
    }
    return this.ports.jobRunner;
  }

  async inspectAll(
    state: WorkflowRunState,
    opts: { resolveExternalExecutionId?: (att: NodeAttemptState) => string } = {},
  ): Promise<{ inspections: Record<string, AnyInspection>; plan: AttemptReconciliationPlan }> {
    const inspections: Record<string, AnyInspection> = {};
    const resolveExt = opts.resolveExternalExecutionId ?? ((att: NodeAttemptState) => {
      const map = state.context.externalExecutionByAttempt as Record<string, string> | undefined;
      return map?.[att.attemptId] ?? att.executionId;
    });

    for (const att of Object.values(state.attempts)) {
      if (att.status !== 'running' && att.status !== 'cancel_requested') continue;
      if (att.kind !== 'agent_task' && att.kind !== 'job') continue;
      const port = this.portForAttempt(state, att);
      const extId = resolveExt(att);
      if (!port) {
        inspections[extId] = undefined;
        continue;
      }
      try {
        inspections[extId] = (await port.inspect(extId)) as AnyInspection;
      } catch {
        inspections[extId] = undefined;
      }
    }
    const plan = buildReconciliationPlan(state, inspections, { ...this.opts, resolveExternalExecutionId: resolveExt });
    return { inspections, plan };
  }

  async reconcile(state: WorkflowRunState, opts: { resolveExternalExecutionId?: (att: NodeAttemptState) => string } = {}): Promise<AttemptReconciliationPlan> {
    const { plan } = await this.inspectAll(state, opts);
    return plan;
  }
}
