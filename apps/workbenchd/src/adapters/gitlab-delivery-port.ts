import {
  GITLAB_DELIVERY_COMMAND_REFS,
  GITLAB_DELIVERY_JOB_KINDS,
  type CommitPushPortInput,
  type CommitResult,
  type DraftMrResult,
  type DraftMrUpsertInput,
  type GitLabDeliveryPort,
  type MarkReadyInput,
  type MarkReadyResult,
  type PushResult,
  type RetryInfraJobsInput,
  type RetryInfraJobsResult,
  type VerificationReportInput,
  type VerificationReportResult,
  type CiWatchPortInput,
  type CiWatchPortResult,
} from '@wb/workflow/gitlab-ports';
import { filterAllowedInfraRetryJobIds } from '@wb/workflow/gitlab-delivery-policy';
import type { JobInspectResult, JobStepRunnerPort, JobStepStartRequest, JobStepStartResult } from '@wb/workflow/ports';
import { runGit, resolveCommitSha } from '@wb/workspace/git';
import { computeTreeHash } from '@wb/workspace/tree';
import { pushBranch, markReadyMr, upsertDraftMr, type MrWriteDeps, type ForgeWriteTransport } from '@wb/forge-gitlab/mr-write';
import type { GitLabProvider } from '@wb/forge-gitlab/provider';
import type { GitLabCiReader } from '@wb/forge-gitlab/ci-read';
import { resolveRemoteUrl } from '@wb/forge-core/remote-url';
import type { ForgeProvider, ProjectRef } from '@wb/contracts/forge';
import type { PolicyEngine } from '@wb/policy/engine';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import type { CiWatchPort } from './ci-watch-port.js';

export interface GitLabDeliveryPortDeps {
  provider: ForgeProvider;
  policyEngine?: PolicyEngine | undefined;
  ciWatchPort?: CiWatchPort | undefined;
  ciReader?: Pick<GitLabCiReader, 'listPipelineJobs'> | undefined;
  writeTransport?: ForgeWriteTransport | undefined;
  hostname?: string | undefined;
  defaultProject?: ProjectRef | undefined;
  defaultRepoRoot?: string | undefined;
  defaultAutonomyProfile?: 'A0' | 'A1' | 'A2' | 'A3' | 'A4' | undefined;
  approveAskUser?: ((decision: PolicyDecision, request: PolicyRequest) => Promise<boolean> | boolean) | undefined;
  logger?: { info?: (msg: string, meta?: Record<string, unknown>) => void; warn?: (msg: string, meta?: Record<string, unknown>) => void } | undefined;
}

export interface PolicyGateOutcome {
  allowed: boolean;
  decision: PolicyDecision;
  reason: string;
}

export class GitLabDeliveryPortAdapter implements GitLabDeliveryPort {
  constructor(private readonly deps: GitLabDeliveryPortDeps) {}

  private async checkPolicy(req: PolicyRequest): Promise<PolicyGateOutcome> {
    let decision: PolicyDecision;
    if (this.deps.policyEngine) {
      try {
        decision = this.deps.policyEngine.evaluate(req);
      } catch (err) {
        decision = {
          decision: 'deny',
          reasonCode: 'policy_engine_error_fail_closed',
          ruleId: 'delivery-fail-closed',
          matchedSummary: `PolicyEngine threw: ${err instanceof Error ? err.message : String(err)}`,
        };
      }
    } else {
      decision = { decision: 'allow', reasonCode: 'policy_engine_not_configured', ruleId: 'no-policy-engine', matchedSummary: 'PolicyEngine not injected (adapter unit default)' };
    }

    if (decision.decision === 'allow') return { allowed: true, decision, reason: decision.reasonCode };
    if (decision.decision === 'ask_user' && this.deps.approveAskUser) {
      try {
        const approved = await this.deps.approveAskUser(decision, req);
        if (approved) return { allowed: true, decision, reason: `approved_by_gate:${decision.reasonCode}` };
      } catch {
        // fail closed on approval callback failure
      }
    }
    return { allowed: false, decision, reason: `${decision.decision}:${decision.reasonCode}` };
  }

  private writeDeps(): MrWriteDeps {
    return {
      ...(this.deps.writeTransport !== undefined ? { transport: this.deps.writeTransport } : {}),
      ...(this.deps.hostname !== undefined ? { hostname: this.deps.hostname } : {}),
    };
  }

  private resolveProject(explicit: ProjectRef | string | number | undefined, repoRoot?: string): string | number {
    if (explicit !== undefined && explicit !== '') return explicit;
    if (this.deps.defaultProject !== undefined) return this.deps.defaultProject;
    if (repoRoot) {
      try {
        const r = resolveRemoteUrl(repoRoot);
        if (r?.projectPath) return r.projectPath;
      } catch {
        // fall through
      }
    }
    return repoRoot ?? 'default';
  }

  async commitAllIfClean(input: { repoRoot?: string | undefined; branch?: string | undefined; message: string; allowedPaths?: string[] | undefined } & { verifiedTreeHash?: string | undefined }): Promise<CommitResult> {
    const repoRoot = input.repoRoot ?? this.deps.defaultRepoRoot;
    if (!repoRoot) return { ok: false, committed: false, error: 'repoRoot is required for commitAllIfClean' };
    if (!input.message || typeof input.message !== 'string' || input.message.includes('\0')) {
      return { ok: false, committed: false, error: 'commit message must be a non-empty string without NUL' };
    }

    try {
      const branchName = input.branch;
      if (branchName) {
        const headBranch = (await runGit(['rev-parse', '--abbrev-ref', 'HEAD'], { cwd: repoRoot, allowNonZero: true })).stdout.trim();
        if (headBranch && headBranch !== 'HEAD' && headBranch !== branchName) {
          return { ok: false, committed: false, error: `current branch ${headBranch} != expected task branch ${branchName}`, summary: 'branch mismatch' };
        }
      }

      const statusOut = (await runGit(['status', '--porcelain'], { cwd: repoRoot, allowNonZero: true })).stdout;
      const dirtyLines = statusOut.split('\n').filter((l) => l.trim().length > 0);
      const headSha = (await runGit(['rev-parse', 'HEAD'], { cwd: repoRoot, allowNonZero: true })).stdout.trim();
      const headTree = (await runGit(['rev-parse', 'HEAD^{tree}'], { cwd: repoRoot, allowNonZero: true })).stdout.trim();

      if (dirtyLines.length === 0) {
        return { ok: true, committed: false, hasChanges: false, commitSha: headSha, treeHash: headTree, treeSha: headTree, summary: 'working tree clean, nothing to commit' };
      }

      if (input.allowedPaths && input.allowedPaths.length > 0) {
        for (const p of input.allowedPaths) {
          if (p.startsWith('-') || p.includes('\0')) {
            return { ok: false, committed: false, error: `invalid allowedPath entry: ${p}` };
          }
        }
        const dirtyPaths = dirtyLines.map((l) => l.slice(3).replace(/^"|"$/g, '').split(' -> ').pop()!).map((p) => p.trim());
        const outside = dirtyPaths.filter((p) => !input.allowedPaths!.some((allow) => p === allow || p.startsWith(`${allow}/`)));
        if (outside.length > 0) {
          return { ok: false, committed: false, error: `unscoped dirty paths outside allowedPaths: ${outside.slice(0, 5).join(', ')}`, summary: 'commit scope violation' };
        }
        await runGit(['add', '--', ...input.allowedPaths], { cwd: repoRoot });
      } else {
        await runGit(['add', '-A', '--', '.'], { cwd: repoRoot });
      }

      const stagedTree = (await runGit(['write-tree'], { cwd: repoRoot })).stdout.trim();
      const worktreeTree = await computeTreeHash(repoRoot);
      if (input.verifiedTreeHash && input.verifiedTreeHash !== stagedTree && input.verifiedTreeHash !== worktreeTree) {
        return {
          ok: false,
          committed: false,
          treeHash: stagedTree,
          error: `verifiedTreeHash mismatch: expected ${input.verifiedTreeHash}, staged tree is ${stagedTree} (worktree ${worktreeTree})`,
          summary: 'treeHash verification failed; refusing to commit unverified tree',
        };
      }

      if (stagedTree === headTree) {
        return { ok: true, committed: false, hasChanges: false, commitSha: headSha, treeHash: headTree, treeSha: headTree, summary: 'no tree changes after staging' };
      }

      await runGit(['commit', '-m', input.message, '--no-verify'], { cwd: repoRoot, disableHooks: true });
      const commitSha = await resolveCommitSha(repoRoot, 'HEAD');
      const newTree = (await runGit(['rev-parse', 'HEAD^{tree}'], { cwd: repoRoot })).stdout.trim();
      return {
        ok: true,
        committed: true,
        hasChanges: true,
        commitSha,
        treeHash: newTree,
        treeSha: newTree,
        summary: `committed ${commitSha.slice(0, 12)} (${input.message.slice(0, 60)})`,
      };
    } catch (err) {
      return { ok: false, committed: false, error: err instanceof Error ? err.message : String(err) };
    }
  }

  async pushTaskBranch(input: CommitPushPortInput & { allowForceWithLease?: boolean | undefined; autonomyProfile?: 'A0' | 'A1' | 'A2' | 'A3' | 'A4' | undefined; agentKind?: 'main' | 'sub' | 'writer' | undefined }): Promise<PushResult> {
    const repoRoot = input.repoRoot ?? this.deps.defaultRepoRoot;
    if (!repoRoot) return { ok: false, outcome: 'fail', error: 'repoRoot is required for pushTaskBranch' };
    const remote = input.remote ?? 'origin';
    const branch = input.branch;
    const forceRequested = input.allowForceWithLease === true;
    const commandPreview = forceRequested
      ? `git push --force-with-lease ${remote} ${branch}`
      : `git push ${remote} ${branch}`;

    const policy = await this.checkPolicy({
      toolKind: 'git_push',
      command: commandPreview,
      argv: forceRequested ? ['git', 'push', '--force-with-lease', remote, branch] : ['git', 'push', remote, branch],
      cwd: repoRoot,
      worktreeRoot: repoRoot,
      autonomyProfile: input.autonomyProfile ?? this.deps.defaultAutonomyProfile ?? 'A3',
      input: { branch, remote, forceWithLease: forceRequested, ...(input.expectedRemoteSha ? { expectedRemoteSha: input.expectedRemoteSha } : {}) },
      ...(input.agentKind ? { agentKind: input.agentKind } : {}),
    });

    if (!policy.allowed) {
      this.deps.logger?.warn?.(`pushTaskBranch blocked by policy: ${policy.reason}`, { branch, remote });
      return {
        ok: false,
        outcome: policy.decision.reasonCode.includes('push') || forceRequested ? 'push_conflict' : 'fail',
        error: `POLICY_DENIED: ${policy.reason}`,
        summary: `push blocked by policy (${policy.reason})`,
      };
    }

    const res = await pushBranch(
      {
        repoRoot,
        remote,
        branch,
        ...(input.expectedRemoteSha !== undefined ? { expectedRemoteSha: input.expectedRemoteSha } : {}),
        allowForceWithLease: forceRequested,
      },
      {},
    );

    return {
      ok: res.ok,
      outcome: res.ok ? 'pass' : (res.reasonCode === 'push_non_fast_forward' || res.reasonCode === 'push_remote_sha_mismatch' ? 'push_conflict' : 'fail'),
      ...(res.remoteShaAfter !== undefined ? { remoteSha: res.remoteShaAfter } : res.remoteShaBefore !== undefined ? { remoteSha: res.remoteShaBefore } : {}),
      headSha: res.localSha,
      summary: res.ok ? `pushed ${branch} to ${remote}${res.forcedWithLease ? ' (force-with-lease)' : ''}` : `push rejected: ${res.reasonCode ?? res.code}`,
      ...(res.error !== undefined ? { error: res.error } : {}),
    };
  }

  async createOrUpdateDraftMr(input: DraftMrUpsertInput & { autonomyProfile?: 'A0' | 'A1' | 'A2' | 'A3' | 'A4' | undefined }): Promise<DraftMrResult> {
    const project = this.resolveProject(input.project, input.repoRoot);
    const policy = await this.checkPolicy({
      toolKind: 'mr_write',
      autonomyProfile: input.autonomyProfile ?? this.deps.defaultAutonomyProfile ?? 'A3',
      input: { project: String(project), sourceBranch: input.sourceBranch, targetBranch: input.targetBranch, draft: input.draft },
    });
    if (!policy.allowed) {
      throw new Error(`POLICY_DENIED createOrUpdateDraftMr: ${policy.reason}`);
    }

    const outcome = await upsertDraftMr(
      {
        project,
        sourceBranch: input.sourceBranch,
        targetBranch: input.targetBranch,
        title: input.title,
        ...(input.description !== undefined ? { description: input.description } : {}),
        keepDraft: input.draft,
      },
      this.writeDeps(),
    );

    const mr = outcome.mr;
    return {
      iid: mr.iid,
      webUrl: mr.url,
      url: mr.url,
      draft: mr.draft,
      state: mr.state,
      sha: mr.sha,
      created: outcome.created,
      updated: outcome.updated,
      summary: `${outcome.action} MR !${mr.iid} (draft=${mr.draft})`,
    };
  }

  async upsertVerificationReport(input: VerificationReportInput & { autonomyProfile?: 'A0' | 'A1' | 'A2' | 'A3' | 'A4' | undefined }): Promise<VerificationReportResult> {
    const project = this.resolveProject(input.project, undefined);
    const policy = await this.checkPolicy({
      toolKind: 'mr_write',
      autonomyProfile: input.autonomyProfile ?? this.deps.defaultAutonomyProfile ?? 'A3',
      input: { project: String(project), iid: input.mrIid, kind: 'report_comment' },
    });
    if (!policy.allowed) {
      return { ok: false, summary: `report comment blocked by policy: ${policy.reason}` };
    }

    try {
      const res = await this.deps.provider.upsertReportComment({
        project,
        iid: input.mrIid,
        logicalKey: input.logicalKey ?? 'verification-report',
        body: input.reportMarkdown,
      });
      const noteId = typeof res.commentId === 'number' ? res.commentId : Number(res.commentId);
      return {
        ok: true,
        ...(Number.isFinite(noteId) ? { noteId } : {}),
        summary: `${res.created ? 'created' : 'updated'} verification report comment ${String(res.commentId)}`,
      };
    } catch (err) {
      return { ok: false, summary: err instanceof Error ? err.message : String(err) };
    }
  }

  async startCiWatch(input: CiWatchPortInput): Promise<CiWatchPortResult> {
    if (!this.deps.ciWatchPort) {
      throw new Error('ciWatchPort is not configured on GitLabDeliveryPortAdapter');
    }
    return this.deps.ciWatchPort.startCiWatch(input);
  }

  async retryInfraJobs(input: RetryInfraJobsInput): Promise<RetryInfraJobsResult> {
    const project = this.resolveProject(input.project, undefined);
    const policy = await this.checkPolicy({
      toolKind: 'forge_write',
      autonomyProfile: this.deps.defaultAutonomyProfile ?? 'A3',
      input: { project: String(project), pipelineId: input.pipelineId, kind: 'retry_infra_jobs' },
    });
    if (!policy.allowed) {
      return { retriedJobIds: [], skippedJobIds: input.jobIds ?? [], summary: `retry infra jobs blocked by policy: ${policy.reason}` };
    }

    const retriedJobIds: number[] = [];
    const skippedJobIds: number[] = [];

    if (input.pipelineId !== undefined && this.deps.ciReader) {
      const jobs = await this.deps.ciReader.listPipelineJobs(project, input.pipelineId);
      const ids = filterAllowedInfraRetryJobIds(
        jobs.map((j) => ({ id: j.id, status: j.status, ...(j.allow_failure !== undefined ? { allow_failure: j.allow_failure } : {}) })),
        { failedJobIds: input.jobIds },
      );
      for (const id of ids) {
        await this.retryJob(project, id);
        retriedJobIds.push(id);
      }
      for (const j of jobs) {
        if (!ids.includes(j.id)) skippedJobIds.push(j.id);
      }
    } else if (input.jobIds) {
      for (const id of input.jobIds) {
        await this.retryJob(project, id);
        retriedJobIds.push(id);
      }
    }

    return {
      retriedJobIds,
      skippedJobIds,
      summary: `retried ${retriedJobIds.length} infra CI job(s), skipped ${skippedJobIds.length}`,
    };
  }

  private async retryJob(project: ProjectRef, jobId: number): Promise<void> {
    const p = this.deps.provider as GitLabProvider;
    if (typeof p.retryJob === 'function') {
      await p.retryJob({ project, jobId });
      return;
    }
    const transport = this.deps.writeTransport;
    if (transport) {
      await transport.glabJson({
        method: 'POST',
        endpoint: `projects/${encodeURIComponent(String(project)).replace(/%2F/g, '%2F')}/jobs/${jobId}/retry`,
        bodyJson: {},
      });
    }
  }

  async markReady(input: MarkReadyInput & { autonomyProfile?: 'A0' | 'A1' | 'A2' | 'A3' | 'A4' | undefined }): Promise<MarkReadyResult> {
    const project = this.resolveProject(input.project, undefined);
    const policy = await this.checkPolicy({
      toolKind: 'mr_write',
      autonomyProfile: input.autonomyProfile ?? 'A4',
      input: { project: String(project), iid: input.mrIid, action: 'mark_ready' },
    });
    if (!policy.allowed) {
      return { ok: false, summary: `markReady blocked by policy: ${policy.reason}` };
    }
    const mr = await markReadyMr({ project, iid: input.mrIid }, this.writeDeps());
    return { ok: true, draft: mr.draft, summary: `MR !${input.mrIid} marked ready (draft=${mr.draft})` };
  }
}

export function createGitLabDeliveryPort(deps: GitLabDeliveryPortDeps): GitLabDeliveryPortAdapter {
  return new GitLabDeliveryPortAdapter(deps);
}

const GITLAB_COMMAND_TO_KIND: Readonly<Record<string, string>> = Object.freeze({
  [GITLAB_DELIVERY_COMMAND_REFS.commitPush]: GITLAB_DELIVERY_JOB_KINDS.commitPush,
  [GITLAB_DELIVERY_COMMAND_REFS.mrUpsertReport]: GITLAB_DELIVERY_JOB_KINDS.mrUpsertReport,
  [GITLAB_DELIVERY_COMMAND_REFS.ciWatch]: GITLAB_DELIVERY_JOB_KINDS.ciWatch,
  [GITLAB_DELIVERY_COMMAND_REFS.ciInfraRetry]: GITLAB_DELIVERY_JOB_KINDS.ciInfraRetry,
  [GITLAB_DELIVERY_COMMAND_REFS.readyReportDraft]: GITLAB_DELIVERY_JOB_KINDS.readyReport,
  [GITLAB_DELIVERY_COMMAND_REFS.readyReportMarkReady]: GITLAB_DELIVERY_JOB_KINDS.readyReport,
});

export function isGitLabDeliveryJobRequest(req: Pick<JobStepStartRequest, 'jobKind' | 'commandRef'>): boolean {
  if (req.jobKind === GITLAB_DELIVERY_JOB_KINDS.workflowHalt || req.commandRef === GITLAB_DELIVERY_COMMAND_REFS.workflowHalt) {
    return false; // leave halt node to base workflow job runner (immediate fail terminal)
  }
  if (req.commandRef && Object.prototype.hasOwnProperty.call(GITLAB_COMMAND_TO_KIND, req.commandRef)) return true;
  if (req.jobKind) {
    const known = [
      GITLAB_DELIVERY_JOB_KINDS.commitPush,
      GITLAB_DELIVERY_JOB_KINDS.mrUpsertReport,
      GITLAB_DELIVERY_JOB_KINDS.ciWatch,
      GITLAB_DELIVERY_JOB_KINDS.ciInfraRetry,
      GITLAB_DELIVERY_JOB_KINDS.readyReport,
    ];
    if (known.includes(req.jobKind as (typeof known)[number])) return true;
  }
  return false;
}

interface DeliveryJobEntry {
  executionId: string;
  result?: JobInspectResult;
  abort: AbortController;
  promise: Promise<JobInspectResult>;
}

function extractDeliveryContext(req: JobStepStartRequest): Record<string, unknown> {
  const ctx = req.context ?? {};
  const nested = ctx.gitlabDelivery;
  const merged: Record<string, unknown> = {
    ...(nested && typeof nested === 'object' ? nested as Record<string, unknown> : {}),
  };
  for (const key of ['project', 'repoRoot', 'sourceBranch', 'targetBranch', 'title', 'verifiedTreeHash', 'markReadyWhenGreen', 'commitMessage', 'mrIid', 'remote', 'expectedRemoteSha', 'commitSha']) {
    if (merged[key] === undefined && ctx[key] !== undefined) merged[key] = ctx[key];
  }
  if (merged.repoRoot === undefined && req.cwd !== undefined) merged.repoRoot = req.cwd;
  return merged;
}

export interface GitLabDeliveryJobRunnerOptions {
  deliveryPort: GitLabDeliveryPort;
  innerJobRunner: JobStepRunnerPort;
}

/**
 * JobStepRunnerPort bridge: routes deliver-gitlab template job kinds / commandRefs to GitLabDeliveryPort
 * (returning immediate settled JobStepStartResult with declared outcome) and delegates all other jobs to innerJobRunner.
 */
export function createGitLabDeliveryJobStepRunner(opts: GitLabDeliveryJobRunnerOptions): JobStepRunnerPort {
  const delivery = opts.deliveryPort;
  const inner = opts.innerJobRunner;
  const entries = new Map<string, DeliveryJobEntry>();

  return {
    async start(req: JobStepStartRequest): Promise<JobStepStartResult> {
      if (!isGitLabDeliveryJobRequest(req)) {
        return inner.start(req);
      }

      const abort = new AbortController();
      const entry: DeliveryJobEntry = {
        executionId: req.executionId,
        abort,
        promise: Promise.resolve({ executionId: req.executionId, status: 'running' }),
      };

      const kind = (req.commandRef ? GITLAB_COMMAND_TO_KIND[req.commandRef] : undefined) ?? req.jobKind;
      const execPromise = (async (): Promise<JobInspectResult> => {
        const c = extractDeliveryContext(req);
        const repoRoot = typeof c.repoRoot === 'string' ? c.repoRoot : undefined;
        const project = (typeof c.project === 'string' || typeof c.project === 'number') ? c.project : undefined;
        const sourceBranch = (typeof c.sourceBranch === 'string' && c.sourceBranch) || req.branchId || `wb/task-${req.taskId ?? req.runId}`;
        const targetBranch = typeof c.targetBranch === 'string' && c.targetBranch ? c.targetBranch : 'main';

        try {
          if (kind === GITLAB_DELIVERY_JOB_KINDS.commitPush) {
            const commitRes: CommitResult = await delivery.commitAllIfClean({
              ...(repoRoot !== undefined ? { repoRoot } : {}),
              branch: sourceBranch,
              message: typeof c.commitMessage === 'string' && c.commitMessage ? c.commitMessage : `chore(workbench): task ${req.taskId ?? req.runId} update`,
            });
            if (!commitRes.ok) {
              return { executionId: req.executionId, status: 'failed', outcome: 'fail', exitCode: 1, output: { error: commitRes.error, summary: commitRes.summary } };
            }
            const pushInput: CommitPushPortInput = {
              commitMessage: typeof c.commitMessage === 'string' && c.commitMessage ? c.commitMessage : `chore(workbench): task ${req.taskId ?? req.runId} update`,
              branch: sourceBranch,
              ...(repoRoot !== undefined ? { repoRoot } : {}),
              ...(typeof c.remote === 'string' ? { remote: c.remote } : {}),
              ...(typeof c.expectedRemoteSha === 'string' ? { expectedRemoteSha: c.expectedRemoteSha } : {}),
            };
            const pushRes: PushResult = await delivery.pushTaskBranch(pushInput);
            const out = pushRes.outcome === 'pass' ? 'pass' : (pushRes.outcome === 'push_conflict' ? 'push_conflict' : 'fail');
            return {
              executionId: req.executionId,
              status: pushRes.ok ? 'succeeded' : 'failed',
              outcome: out,
              exitCode: pushRes.ok ? 0 : 1,
              output: { commit: commitRes, push: pushRes, summary: pushRes.summary },
            };
          }

          if (kind === GITLAB_DELIVERY_JOB_KINDS.mrUpsertReport) {
            const mrRes: DraftMrResult = await delivery.createOrUpdateDraftMr({
              sourceBranch,
              targetBranch,
              title: typeof c.title === 'string' && c.title ? c.title : `Draft: Workbench MR (${sourceBranch})`,
              draft: true,
              ...(project !== undefined ? { project } : {}),
              ...(repoRoot !== undefined ? { repoRoot } : {}),
            });
            const reportRes = await delivery.upsertVerificationReport({
              mrIid: mrRes.iid,
              reportMarkdown: typeof c.reportMarkdown === 'string' && c.reportMarkdown ? c.reportMarkdown : `## Workbench Verification Report\n\nMR !${mrRes.iid} delivered by Workbench workflow.\n`,
              logicalKey: typeof c.logicalKey === 'string' ? c.logicalKey : 'workbench-verification-report',
              ...(project !== undefined ? { project } : {}),
            });
            return {
              executionId: req.executionId,
              status: reportRes.ok ? 'succeeded' : 'failed',
              outcome: reportRes.ok ? 'pass' : 'fail',
              exitCode: reportRes.ok ? 0 : 1,
              output: { mr: mrRes, report: reportRes },
            };
          }

          if (kind === GITLAB_DELIVERY_JOB_KINDS.ciWatch) {
            const headSha = typeof c.headSha === 'string' && c.headSha ? c.headSha : (typeof c.commitSha === 'string' && c.commitSha ? c.commitSha : '');
            if (!headSha) {
              return { executionId: req.executionId, status: 'failed', outcome: 'ci_timeout', exitCode: 1, output: { summary: 'ci_watch missing expected headSha in workflow context' } };
            }
            const ciRes = await delivery.startCiWatch({
              expectedHeadSha: headSha,
              headSha,
              ...(project !== undefined ? { project } : {}),
              ...(typeof c.mrIid === 'number' ? { mrIid: c.mrIid } : {}),
              ...(typeof c.targetBranch === 'string' ? { ref: sourceBranch } : {}),
              signal: abort.signal,
            });
            const allowedCi = ['ci_green', 'ci_code_fail', 'ci_infra_fail', 'ci_timeout', 'pass', 'fail'];
            const outcome = allowedCi.includes(ciRes.outcome) ? ciRes.outcome : 'ci_timeout';
            return {
              executionId: req.executionId,
              status: outcome === 'ci_green' || outcome === 'pass' ? 'succeeded' : 'failed',
              outcome,
              exitCode: outcome === 'ci_green' || outcome === 'pass' ? 0 : 1,
              output: ciRes as unknown as Record<string, unknown>,
            };
          }

          if (kind === GITLAB_DELIVERY_JOB_KINDS.ciInfraRetry) {
            if (!delivery.retryInfraJobs) {
              return { executionId: req.executionId, status: 'failed', outcome: 'fail', exitCode: 1, output: { summary: 'retryInfraJobs not supported' } };
            }
            const r = await delivery.retryInfraJobs({
              headSha: typeof c.headSha === 'string' ? c.headSha : '',
              ...(project !== undefined ? { project } : {}),
              ...(typeof c.pipelineId === 'number' ? { pipelineId: c.pipelineId } : {}),
            });
            return {
              executionId: req.executionId,
              status: 'succeeded',
              outcome: r.retriedJobIds.length > 0 ? 'retried' : 'pass',
              exitCode: 0,
              output: r as unknown as Record<string, unknown>,
            };
          }

          if (kind === GITLAB_DELIVERY_JOB_KINDS.readyReport) {
            const markReadyWhenGreen = c.markReadyWhenGreen === true || req.commandRef === GITLAB_DELIVERY_COMMAND_REFS.readyReportMarkReady;
            let ok = true;
            let summary = '';
            const mrIid = typeof c.mrIid === 'number' ? c.mrIid : undefined;
            if (markReadyWhenGreen && mrIid !== undefined && delivery.markReady) {
              const r = await delivery.markReady({ mrIid, ...(project !== undefined ? { project } : {}) });
              ok = r.ok;
              summary = r.summary ?? '';
            } else if (mrIid !== undefined) {
              const r = await delivery.upsertVerificationReport({
                mrIid,
                reportMarkdown: `## Workbench Delivery Complete\n\nDraft MR is ready for maintainer review.\n`,
                logicalKey: 'workbench-delivery-ready',
                ...(project !== undefined ? { project } : {}),
              });
              ok = r.ok;
              summary = r.summary ?? '';
            }
            // ready_to_merge_report is a terminal leaf with no declared outcomes: report exitCode/status only.
            return { executionId: req.executionId, status: ok ? 'succeeded' : 'failed', exitCode: ok ? 0 : 1, output: { ok, summary } };
          }

          return { executionId: req.executionId, status: 'failed', outcome: 'fail', exitCode: 1, output: { summary: `unknown gitlab job kind ${String(kind)}` } };
        } catch (err) {
          return { executionId: req.executionId, status: 'failed', outcome: 'fail', exitCode: 1, output: { error: err instanceof Error ? err.message : String(err) } };
        }
      })();

      entry.promise = execPromise;
      entries.set(req.executionId, entry);
      const finalRes = await execPromise;
      entry.result = finalRes;
      return {
        executionId: req.executionId,
        jobId: req.executionId,
        status: finalRes.status,
        ...(finalRes.outcome !== undefined ? { outcome: finalRes.outcome } : {}),
        ...(finalRes.exitCode !== undefined ? { exitCode: finalRes.exitCode } : {}),
        output: finalRes.output,
      };
    },

    async cancel(executionId: string): Promise<unknown> {
      const e = entries.get(executionId);
      if (e) e.abort.abort();
      return Promise.resolve(inner.cancel(executionId)).catch(() => undefined);
    },

    async inspect(executionId: string): Promise<JobInspectResult | null | undefined> {
      const e = entries.get(executionId);
      if (!e) return inner.inspect(executionId);
      return e.result ?? { executionId, status: 'running' };
    },

    async wait(executionId: string): Promise<JobInspectResult> {
      const e = entries.get(executionId);
      if (e) return e.promise;
      if (inner.wait) return inner.wait(executionId);
      const insp = await inner.inspect(executionId);
      return insp ?? { executionId, status: 'unknown' };
    },
  };
}
