// Pure declarative ports for GitLab delivery workflow segment.
// Implemented by daemon adapters (M4-DMN-01). Deliberately contains NO merge / auto-merge method.

export const GITLAB_DELIVERY_JOB_KINDS = Object.freeze({
  commitPush: 'gitlab_commit_push',
  mrUpsertReport: 'gitlab_mr_upsert',
  ciWatch: 'ci_watch',
  ciInfraRetry: 'ci_infra_retry',
  readyReport: 'gitlab_ready_report',
  workflowHalt: 'workflow_halt',
} as const);

export const GITLAB_DELIVERY_COMMAND_REFS = Object.freeze({
  commitPush: 'gitlab:commit-push',
  mrUpsertReport: 'gitlab:mr-upsert-report',
  ciWatch: 'ci:watch-head-sha',
  ciInfraRetry: 'ci:retry-infra-jobs',
  readyReportDraft: 'gitlab:ready-report-draft',
  readyReportMarkReady: 'gitlab:mark-ready-report',
  workflowHalt: 'workflow:fail',
} as const);

export type CiOutcomeKind = 'ci_green' | 'ci_code_fail' | 'ci_infra_fail' | 'ci_timeout';

export interface CommitResult {
  ok: boolean;
  commitSha?: string | undefined;
  treeHash?: string | undefined;
  treeSha?: string | undefined;
  committed?: boolean | undefined;
  hasChanges?: boolean | undefined;
  summary?: string | undefined;
  error?: string | undefined;
}

export interface PushResult {
  ok: boolean;
  outcome?: 'pass' | 'push_conflict' | 'fail' | string | undefined;
  remoteSha?: string | undefined;
  headSha?: string | undefined;
  summary?: string | undefined;
  error?: string | undefined;
}

export interface CommitPushPortInput {
  repoRoot?: string | undefined;
  branch: string;
  commitMessage: string;
  expectedRemoteSha?: string | undefined;
  remote?: string | undefined;
  verifiedTreeHash?: string | undefined;
}

export interface DraftMrUpsertInput {
  project?: string | number | undefined;
  repoRoot?: string | undefined;
  sourceBranch: string;
  targetBranch: string;
  title: string;
  description?: string | undefined;
  draft: boolean;
  removeSourceBranch?: boolean | undefined;
  squash?: boolean | undefined;
}

export interface DraftMrResult {
  iid: number;
  id?: number | undefined;
  webUrl?: string | undefined;
  url?: string | undefined;
  draft?: boolean | undefined;
  state?: string | undefined;
  sha?: string | undefined;
  created?: boolean | undefined;
  updated?: boolean | undefined;
  summary?: string | undefined;
}

export interface VerificationReportInput {
  project?: string | number | undefined;
  mrIid: number;
  reportMarkdown: string;
  logicalKey?: string | undefined;
  headSha?: string | undefined;
}

export interface VerificationReportResult {
  ok: boolean;
  noteId?: number | undefined;
  summary?: string | undefined;
}

export interface CiWatchPortInput {
  project?: string | number | undefined;
  mrIid?: number | undefined;
  expectedHeadSha: string;
  headSha: string;
  ref?: string | undefined;
  timeoutMs?: number | undefined;
  signal?: AbortSignal | undefined;
}

export interface CiWatchPortResult {
  outcome: CiOutcomeKind | string;
  pipelineId?: number | undefined;
  pipelineSha?: string | undefined;
  status?: string | undefined;
  failedJobIds?: number[] | undefined;
  failedJobs?: Array<{ id: number; name: string; failureCategory?: string | undefined }> | undefined;
  summary?: string | undefined;
}

export interface RetryInfraJobsInput {
  project?: string | number | undefined;
  pipelineId?: number | undefined;
  jobIds?: number[] | undefined;
  headSha: string;
}

export interface RetryInfraJobsResult {
  retriedJobIds: number[];
  skippedJobIds?: number[] | undefined;
  summary?: string | undefined;
}

export interface MarkReadyInput {
  project?: string | number | undefined;
  mrIid: number;
}

export interface MarkReadyResult {
  ok: boolean;
  draft?: boolean | undefined;
  summary?: string | undefined;
}

/**
 * Structured GitLab delivery port. All external side effects go through these methods (never shell in template code).
 * Note: NO merge / accept / auto-merge API exists on this interface.
 */
export interface GitLabDeliveryPort {
  commitAllIfClean(input: { repoRoot?: string | undefined; branch?: string | undefined; message: string; allowedPaths?: string[] | undefined }): Promise<CommitResult>;
  pushTaskBranch(input: { repoRoot?: string | undefined; remote?: string | undefined; branch: string; expectedRemoteSha?: string | undefined }): Promise<PushResult>;
  createOrUpdateDraftMr(input: DraftMrUpsertInput): Promise<DraftMrResult>;
  upsertVerificationReport(input: VerificationReportInput): Promise<VerificationReportResult>;
  startCiWatch(input: CiWatchPortInput): Promise<CiWatchPortResult>;
  retryInfraJobs?(input: RetryInfraJobsInput): Promise<RetryInfraJobsResult>;
  markReady?(input: MarkReadyInput): Promise<MarkReadyResult>;
}

export interface GitLabDeliveryStartContext {
  project?: string | number;
  repoRoot?: string;
  sourceBranch?: string;
  targetBranch: string;
  title?: string;
  verifiedTreeHash?: string;
  markReadyWhenGreen: boolean;
  commitMessage?: string;
  maxCodeRepairRounds: number;
  maxCiWaitRounds: number;
}

export const GITLAB_DELIVERY_PORT_SCOPES: Readonly<Record<string, string>> = Object.freeze({
  commitAllIfClean: 'workspace:write',
  pushTaskBranch: 'forge:push',
  createOrUpdateDraftMr: 'forge:write',
  upsertVerificationReport: 'forge:write',
  startCiWatch: 'forge:read',
  retryInfraJobs: 'forge:write',
  markReady: 'forge:write',
});
