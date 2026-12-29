import { execFileSync } from 'node:child_process';

export interface GitLabDeliveryOptions {
  project?: string | number | undefined;
  repoRoot?: string | undefined;
  sourceBranch?: string | undefined;
  targetBranch?: string | undefined;
  title?: string | undefined;
  commitMessage?: string | undefined;
  verifiedTreeHash?: string | undefined;
  anchorNodeId?: string | undefined;
  anchorOutcome?: string | undefined;
  /** Default false: MR stays Draft after CI green. Never auto-merges. */
  markReadyWhenGreen?: boolean | undefined;
  /** Number of code-repair rounds allowed AFTER initial CI run (default 3 -> 4 CI attempts). */
  maxCodeRepairRounds?: number | undefined;
  /** Explicit CI watch node maxLoops override (default maxCodeRepairRounds + 1 = 4). */
  maxCiWaitLoops?: number | undefined;
  ciJobTimeoutMs?: number | undefined;
  ciGateTimeoutMs?: number | undefined;
  /** Accepted only to be forced to false: workflow never merges. */
  autoMerge?: boolean | undefined;
}

export interface ResolvedGitLabDeliveryOptions {
  project?: string | number | undefined;
  repoRoot?: string | undefined;
  sourceBranch?: string | undefined;
  targetBranch: string;
  title?: string | undefined;
  commitMessage?: string | undefined;
  verifiedTreeHash?: string | undefined;
  anchorNodeId?: string | undefined;
  anchorOutcome?: string | undefined;
  markReadyWhenGreen: boolean;
  maxCodeRepairRounds: number;
  maxCiWaitLoops: number;
  ciJobTimeoutMs: number;
  ciGateTimeoutMs: number;
  autoMerge: false;
}

export function normalizeGitLabDeliveryOptions(options: GitLabDeliveryOptions = {}): ResolvedGitLabDeliveryOptions {
  const maxCodeRepairRounds = clampInt(options.maxCodeRepairRounds, 3, 1, 10);
  const defaultCiLoops = Math.min(16, maxCodeRepairRounds + 1);
  const maxCiWaitLoops = clampInt(options.maxCiWaitLoops, defaultCiLoops, 1, 16);
  return {
    project: options.project,
    repoRoot: options.repoRoot,
    sourceBranch: options.sourceBranch,
    targetBranch: options.targetBranch ?? 'main',
    title: options.title,
    commitMessage: options.commitMessage,
    verifiedTreeHash: options.verifiedTreeHash,
    anchorNodeId: options.anchorNodeId,
    anchorOutcome: options.anchorOutcome,
    markReadyWhenGreen: options.markReadyWhenGreen === true, // strictly default false
    maxCodeRepairRounds,
    maxCiWaitLoops,
    ciJobTimeoutMs: options.ciJobTimeoutMs ?? 3_900_000,
    ciGateTimeoutMs: options.ciGateTimeoutMs ?? 3_600_000,
    autoMerge: false,
  };
}

function clampInt(v: number | undefined, fallback: number, min: number, max: number): number {
  if (v === undefined || !Number.isFinite(v)) return fallback;
  return Math.max(min, Math.min(max, Math.floor(v)));
}

export type GitExecFn = (args: string[]) => string;

function defaultGitExec(repoRoot?: string): GitExecFn {
  return (args: string[]) =>
    execFileSync('git', args, {
      cwd: repoRoot,
      encoding: 'utf8',
      timeout: 20_000,
      shell: false,
      stdio: ['ignore', 'pipe', 'pipe'],
    }).trim();
}

export function headTreeRevSpec(rev = 'HEAD'): string {
  return `${rev}^{tree}`;
}

export function resolveTreeShaOfRevision(rev: string, opts: { repoRoot?: string; execGit?: GitExecFn } = {}): string {
  const exec = opts.execGit ?? defaultGitExec(opts.repoRoot);
  return exec(['rev-parse', headTreeRevSpec(rev)]).trim();
}

export interface EvidenceCarryOverDecision {
  action: 'reuse_verified_evidence' | 'rerun_verification';
  equivalentTreeHash: boolean;
  canCarryEvidence: boolean;
  verifiedTreeHash: string;
  headTreeSha: string;
  rerouteTo?: string;
  reason: string;
}

/**
 * After commit/push (or rebase/amend), compare HEAD^{tree} with the treeHash verified earlier.
 * Only reuses verification evidence when tree content is bit-identical; any treeHash change forces re-verification.
 */
export function evaluateCommitEvidenceCarryOver(input: {
  verifiedTreeHash: string;
  headTreeSha?: string | undefined;
  commitRef?: string | undefined;
  repoRoot?: string | undefined;
  execGit?: GitExecFn | undefined;
  rerunTargetNodeId?: string | undefined;
}): EvidenceCarryOverDecision {
  const verified = String(input.verifiedTreeHash ?? '').trim().toLowerCase();
  if (!verified) throw new Error('verifiedTreeHash is required to decide evidence carry-over');
  const headTreeSha = (input.headTreeSha ?? resolveTreeShaOfRevision(input.commitRef ?? 'HEAD', {
    ...(input.repoRoot !== undefined ? { repoRoot: input.repoRoot } : {}),
    ...(input.execGit !== undefined ? { execGit: input.execGit } : {}),
  })).trim().toLowerCase();

  const same = verified === headTreeSha && headTreeSha.length > 0;
  if (same) {
    return {
      action: 'reuse_verified_evidence',
      equivalentTreeHash: true,
      canCarryEvidence: true,
      verifiedTreeHash: verified,
      headTreeSha,
      reason: 'HEAD^{tree} matches verified treeHash; previous verification evidence remains valid',
    };
  }
  return {
    action: 'rerun_verification',
    equivalentTreeHash: false,
    canCarryEvidence: false,
    verifiedTreeHash: verified,
    headTreeSha,
    rerouteTo: input.rerunTargetNodeId ?? 'static_gate',
    reason: 'HEAD^{tree} differs from verified treeHash (rebase/amend/content change); verification evidence invalidated, must rerun verification segment',
  };
}

export function isFreshPipelineForHead(pipelineSha: string | null | undefined, expectedHeadSha: string): boolean {
  return typeof pipelineSha === 'string' && pipelineSha.length > 0 && pipelineSha === expectedHeadSha;
}

export type CiLoopAction =
  | 'proceed_ready_report'
  | 'ignore_stale_or_waiting'
  | 'repair_writer'
  | 'retry_infra_jobs_only'
  | 'waiting_human_gate'
  | 'needs_maintainer';

export interface CiLoopDecision {
  action: CiLoopAction;
  targetNodeId?: string | undefined;
  codeRepairRoundsIncremented: number;
  nextCodeRepairRoundsUsed: number;
  retryAllowedJobsOnly?: boolean;
  allowAutoCodeChange: boolean;
  keepDraft: boolean;
  reason: string;
}

export function evaluateCiLoopDecision(input: {
  outcome: string;
  expectedHeadSha: string;
  pipelineSha?: string | null | undefined;
  codeRepairRoundsUsed: number;
  maxCodeRepairRounds?: number | undefined;
  markReadyWhenGreen?: boolean | undefined;
}): CiLoopDecision {
  const used = Math.max(0, Math.floor(input.codeRepairRoundsUsed));
  const maxRounds = clampInt(input.maxCodeRepairRounds, 3, 0, 10);
  const keepDraft = input.markReadyWhenGreen === true ? false : true; // default keep Draft

  if (input.outcome === 'ci_green' || input.outcome === 'pass') {
    if (isFreshPipelineForHead(input.pipelineSha, input.expectedHeadSha)) {
      return {
        action: 'proceed_ready_report',
        targetNodeId: 'ready_to_merge_report',
        codeRepairRoundsIncremented: 0,
        nextCodeRepairRoundsUsed: used,
        allowAutoCodeChange: false,
        keepDraft,
        reason: `CI pipeline green on current headSha (${input.expectedHeadSha})`,
      };
    }
    return {
      action: 'ignore_stale_or_waiting',
      targetNodeId: 'wait_ci',
      codeRepairRoundsIncremented: 0,
      nextCodeRepairRoundsUsed: used,
      allowAutoCodeChange: false,
      keepDraft: true,
      reason: `pipelineSha (${String(input.pipelineSha ?? 'missing')}) does not equal current headSha (${input.expectedHeadSha}); ignoring stale green pipeline`,
    };
  }

  if (input.outcome === 'ci_code_fail' || input.outcome === 'fail') {
    if (used < maxRounds) {
      return {
        action: 'repair_writer',
        targetNodeId: 'repair_writer',
        codeRepairRoundsIncremented: 1,
        nextCodeRepairRoundsUsed: used + 1,
        allowAutoCodeChange: true,
        keepDraft: true,
        reason: `CI code failure -> bounded repair round ${used + 1}/${maxRounds}`,
      };
    }
    return {
      action: 'needs_maintainer',
      targetNodeId: 'needs_maintainer',
      codeRepairRoundsIncremented: 0,
      nextCodeRepairRoundsUsed: used,
      allowAutoCodeChange: false,
      keepDraft: true,
      reason: `code repair rounds exhausted (${used}/${maxRounds}); escalate to needs_maintainer without auto code changes`,
    };
  }

  if (input.outcome === 'ci_infra_fail') {
    return {
      action: 'retry_infra_jobs_only',
      targetNodeId: 'ci_infra_retry',
      codeRepairRoundsIncremented: 0,
      nextCodeRepairRoundsUsed: used,
      retryAllowedJobsOnly: true,
      allowAutoCodeChange: false,
      keepDraft: true,
      reason: 'CI infrastructure failure retries only allowed CI jobs and never increments code repair rounds',
    };
  }

  if (input.outcome === 'ci_timeout' || input.outcome === 'timeout') {
    return {
      action: 'waiting_human_gate',
      targetNodeId: 'waiting_human',
      codeRepairRoundsIncremented: 0,
      nextCodeRepairRoundsUsed: used,
      allowAutoCodeChange: false,
      keepDraft: true,
      reason: 'CI watch timeout escalates to waiting_human gate; never auto-modify code on timeout',
    };
  }

  return {
    action: 'needs_maintainer',
    targetNodeId: 'needs_maintainer',
    codeRepairRoundsIncremented: 0,
    nextCodeRepairRoundsUsed: used,
    allowAutoCodeChange: false,
    keepDraft: true,
    reason: `unknown CI outcome '${input.outcome}'; safe escalation to needs_maintainer`,
  };
}

export function filterAllowedInfraRetryJobIds(
  jobs: ReadonlyArray<{ id: number; status: string; allow_failure?: boolean | undefined }>,
  opts: { failedJobIds?: number[] | undefined; allowedJobIds?: number[] | undefined } = {},
): number[] {
  const allowSet = opts.allowedJobIds ? new Set(opts.allowedJobIds) : undefined;
  const failedSet = opts.failedJobIds ? new Set(opts.failedJobIds) : undefined;
  const out: number[] = [];
  for (const j of jobs) {
    if (j.status !== 'failed' && j.status !== 'canceled' && j.status !== 'timeout') continue;
    if (j.allow_failure === true) continue;
    if (failedSet && !failedSet.has(j.id)) continue;
    if (allowSet && !allowSet.has(j.id)) continue;
    out.push(j.id);
  }
  return out;
}

export function buildGitLabDeliveryStartContext(options: GitLabDeliveryOptions = {}) {
  const o = normalizeGitLabDeliveryOptions(options);
  const context: Record<string, unknown> = {
    targetBranch: o.targetBranch,
    markReadyWhenGreen: o.markReadyWhenGreen,
    maxCodeRepairRounds: o.maxCodeRepairRounds,
    gitlabDelivery: {
      ...(o.project !== undefined ? { project: o.project } : {}),
      ...(o.repoRoot !== undefined ? { repoRoot: o.repoRoot } : {}),
      ...(o.sourceBranch !== undefined ? { sourceBranch: o.sourceBranch } : {}),
      targetBranch: o.targetBranch,
      ...(o.title !== undefined ? { title: o.title } : {}),
      ...(o.commitMessage !== undefined ? { commitMessage: o.commitMessage } : {}),
      ...(o.verifiedTreeHash !== undefined ? { verifiedTreeHash: o.verifiedTreeHash } : {}),
      markReadyWhenGreen: o.markReadyWhenGreen,
      maxCodeRepairRounds: o.maxCodeRepairRounds,
      maxCiWaitRounds: o.maxCiWaitLoops,
      autoMerge: false,
    },
  };
  if (o.sourceBranch !== undefined) context.sourceBranch = o.sourceBranch;
  return context;
}
