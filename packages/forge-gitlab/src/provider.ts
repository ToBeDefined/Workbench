import { execFile } from 'node:child_process';
import {
  FORGE_METHOD_RISK_CLASS,
  type ChangeRequest,
  type CheckRun,
  type CreateOrUpdateDraftMrInput,
  type DiffSummary,
  type Discussion,
  type FileDiff,
  type ForgeProvider,
  type JobLogTail,
  type Pipeline,
  type PipelineJob,
  type ProjectRef,
  type ReplyDiscussionInput,
  type UpsertReportCommentInput,
  type DiscussionNote,
  type ReportCommentResult,
} from '@wb/contracts/forge';
import type { RiskClass } from '@wb/contracts/policy';
import { buildProjectEndpoint } from './fields.js';
import { glabJson as defaultGlabJson, type GlabJsonOptions, type GlabRunner } from './glab-runner.js';
import { GitLabMrReader, type ForgeReadTransport, type MrReadDeps } from './mr-read.js';
import { GitLabCiReader } from './ci-read.js';
import { PipelineJobModelSchema, type MrDiffFileModel, type MrModel, type PipelineJobReadModel, type PipelineReadModel } from './models.js';
import {
  createOrUpdateDraftMr as writeCreateOrUpdateDraftMr,
  upsertReportComment as writeUpsertReportComment,
  replyDiscussion as writeReplyDiscussion,
  retryCiJob,
  type ForgeWriteTransport,
  type MrWriteDeps,
} from './mr-write.js';
import { discussionToContract } from './discussions.js';
import { getFilePatch } from './diff-slicer.js';
import { redactTokenText } from './secure-fetch.js';

export const FORGE_READ_SCOPE = 'forge:read';
export const FORGE_WRITE_SCOPE = 'forge:write';
export const FORGE_PUSH_SCOPE = 'forge:push';

export const GITLAB_PROVIDER_METHOD_SCOPES: Readonly<Record<string, readonly string[]>> = Object.freeze({
  getChangeRequest: Object.freeze([FORGE_READ_SCOPE]),
  getDiffSummary: Object.freeze([FORGE_READ_SCOPE]),
  getFileDiff: Object.freeze([FORGE_READ_SCOPE]),
  getDiscussions: Object.freeze([FORGE_READ_SCOPE]),
  listPipelines: Object.freeze([FORGE_READ_SCOPE]),
  getJobLogTail: Object.freeze([FORGE_READ_SCOPE]),
  listChecks: Object.freeze([FORGE_READ_SCOPE]),
  createOrUpdateDraftMr: Object.freeze([FORGE_WRITE_SCOPE]),
  upsertReportComment: Object.freeze([FORGE_WRITE_SCOPE]),
  replyDiscussion: Object.freeze([FORGE_WRITE_SCOPE]),
  pushBranch: Object.freeze([FORGE_PUSH_SCOPE]),
  retryJob: Object.freeze([FORGE_WRITE_SCOPE]),
});

export interface GitLabMethodMetadata {
  requiredScopes: readonly string[];
  requiredScope: string;
  riskClass: RiskClass;
  isWrite: boolean;
}

export const GITLAB_PROVIDER_METHOD_METADATA: Readonly<Record<string, GitLabMethodMetadata>> = Object.freeze(
  Object.fromEntries(
    Object.entries(GITLAB_PROVIDER_METHOD_SCOPES).map(([method, scopes]) => {
      const isWrite = scopes.includes(FORGE_WRITE_SCOPE) || scopes.includes(FORGE_PUSH_SCOPE);
      return [
        method,
        Object.freeze({
          requiredScopes: scopes,
          requiredScope: scopes[0],
          riskClass: FORGE_METHOD_RISK_CLASS[method] ?? (method === 'pushBranch' ? 'high' : isWrite ? 'medium' : 'low'),
          isWrite,
        }),
      ];
    }),
  ),
);

export function getMethodRequiredScopes(method: string): readonly string[] {
  return GITLAB_PROVIDER_METHOD_SCOPES[method] ?? [FORGE_READ_SCOPE];
}

export interface GitLabProviderDeps {
  runner?: (ForgeReadTransport & Partial<ForgeWriteTransport>) | GlabRunner | undefined;
  transport?: (ForgeReadTransport & Partial<ForgeWriteTransport>) | undefined;
  cache?: MrReadDeps['cache'];
  hostname?: string | undefined;
  writeDeps?: MrWriteDeps | undefined;
  fetchTraceText?: ((project: ProjectRef, jobId: number | string, maxBytes: number) => Promise<string>) | undefined;
  traceTextImpl?: ((args: string[], opts: { maxBuffer: number; timeoutMs: number }) => Promise<string>) | undefined;
  glabBin?: string | undefined;
  uploadPolicy?: { allowSensitiveScreenshots?: boolean | undefined } | undefined;
}

function defaultTraceText(args: string[], opts: { maxBuffer: number; timeoutMs: number }): Promise<string> {
  return new Promise<string>((resolve, reject) => {
    execFile(
      'glab',
      args,
      { env: { ...process.env, GIT_TERMINAL_PROMPT: '0' }, encoding: 'utf8', maxBuffer: opts.maxBuffer, timeout: opts.timeoutMs },
      (error, stdout, stderr) => {
        if (error) {
          const e = new Error(`glab trace fetch failed: ${stderr || error.message}`) as Error & { code?: string };
          e.code = 'GITLAB_TRACE_FETCH_FAILED';
          reject(e);
          return;
        }
        resolve(String(stdout));
      },
    );
  });
}

export class GitLabProvider implements ForgeProvider {
  readonly kind = 'gitlab';
  readonly requiredScopes = GITLAB_PROVIDER_METHOD_SCOPES;
  readonly methodScopes = GITLAB_PROVIDER_METHOD_SCOPES;
  readonly methodMetadata = GITLAB_PROVIDER_METHOD_METADATA;

  private readonly deps: GitLabProviderDeps;
  private readonly mrReader: GitLabMrReader;
  private readonly ciReader: GitLabCiReader;

  constructor(deps: GitLabProviderDeps = {}) {
    this.deps = deps;
    const readDeps = {
      ...(deps.transport !== undefined ? { transport: deps.transport } : deps.runner !== undefined ? { transport: deps.runner as unknown as ForgeReadTransport } : {}),
      ...(deps.cache !== undefined ? { cache: deps.cache } : {}),
      ...(deps.hostname !== undefined ? { hostname: deps.hostname } : {}),
    };
    this.mrReader = new GitLabMrReader(readDeps);
    this.ciReader = new GitLabCiReader(readDeps);
  }

  private writeDeps(): MrWriteDeps {
    const base = this.deps.writeDeps ?? {};
    return {
      ...base,
      ...(base.transport !== undefined || base.runner !== undefined ? {} : this.deps.transport !== undefined ? { transport: this.deps.transport as ForgeWriteTransport } : this.deps.runner !== undefined ? { runner: this.deps.runner } : {}),
      ...(base.hostname !== undefined || this.deps.hostname === undefined ? {} : { hostname: this.deps.hostname }),
    };
  }

  async getChangeRequest(input: { project: ProjectRef; iid: number }): Promise<ChangeRequest> {
    const mr = await this.mrReader.getMergeRequest(input.project, input.iid);
    return this.mapMr(mr);
  }

  async getDiffSummary(input: { project: ProjectRef; iid: number }): Promise<DiffSummary> {
    const [mr, diffs] = await Promise.all([
      this.mrReader.getMergeRequest(input.project, input.iid),
      this.mrReader.listMrDiffs(input.project, input.iid),
    ]);
    let additions = 0;
    let deletions = 0;
    const files = diffs.map((f) => {
      const counts = countDiffLines(f.diff);
      additions += counts.additions;
      deletions += counts.deletions;
      return {
        oldPath: f.old_path,
        newPath: f.new_path,
        status: mapFileStatus(f),
        additions: counts.additions,
        deletions: counts.deletions,
        ...(f.collapsed !== undefined ? { collapsed: f.collapsed } : {}),
        ...(f.too_large !== undefined ? { tooLarge: f.too_large } : {}),
      };
    });
    return {
      ...(mr.diff_refs?.base_sha !== undefined ? { baseSha: mr.diff_refs.base_sha } : {}),
      ...(mr.diff_refs?.start_sha !== undefined ? { startSha: mr.diff_refs.start_sha } : {}),
      ...(mr.diff_refs?.head_sha !== undefined ? { headSha: mr.diff_refs.head_sha } : mr.sha !== undefined ? { headSha: mr.sha } : {}),
      ...(mr.diff_refs
        ? {
            diffRefs: {
              ...(mr.diff_refs.base_sha !== undefined ? { base_sha: mr.diff_refs.base_sha } : {}),
              ...(mr.diff_refs.start_sha !== undefined ? { start_sha: mr.diff_refs.start_sha } : {}),
              ...(mr.diff_refs.head_sha !== undefined ? { head_sha: mr.diff_refs.head_sha } : {}),
            },
          }
        : {}),
      filesCount: files.length,
      additions,
      deletions,
      hasTooLargeDiff: diffs.some((f) => Boolean(f.too_large)),
      files,
      forgeSpecific: {
        requiredScopes: [...getMethodRequiredScopes('getDiffSummary')],
        apiCollapsedFiles: diffs.filter((f) => f.collapsed).map((f) => f.new_path),
        apiTooLargeFiles: diffs.filter((f) => f.too_large).map((f) => f.new_path),
      },
    };
  }

  async getFileDiff(input: { project: ProjectRef; iid: number; path?: string; oldPath?: string; cursor?: string }): Promise<FileDiff[]> {
    const diffs = await this.mrReader.listMrDiffs(input.project, input.iid);
    const filtered = diffs.filter((f) => {
      if (input.path !== undefined && f.new_path !== input.path && f.old_path !== input.path) return false;
      if (input.oldPath !== undefined && f.old_path !== input.oldPath) return false;
      return true;
    });
    return filtered.map((f) => {
      let patch = f.diff;
      let nextCursor: string | undefined;
      if (input.cursor !== undefined && input.cursor !== '') {
        const page = getFilePatch({ diff: [{ patch: f.diff }], path: f.new_path, cursor: input.cursor });
        patch = page.patch;
        if (page.nextCursor) nextCursor = page.nextCursor;
      }
      return {
        oldPath: f.old_path,
        newPath: f.new_path,
        status: mapFileStatus(f),
        patch,
        ...(f.collapsed !== undefined ? { collapsed: f.collapsed } : {}),
        ...(f.too_large !== undefined ? { tooLarge: f.too_large } : {}),
        ...(nextCursor !== undefined ? { nextCursor } : {}),
        forgeSpecific: { completePatchAvailableLocally: Boolean(f.too_large || f.collapsed) },
      };
    });
  }

  async getDiscussions(input: { project: ProjectRef; iid: number }): Promise<Discussion[]> {
    const [mr, discussions] = await Promise.all([
      this.mrReader.getMergeRequest(input.project, input.iid),
      this.mrReader.listDiscussions(input.project, input.iid),
    ]);
    const refs = {
      ...(mr.diff_refs?.head_sha !== undefined ? { head_sha: mr.diff_refs.head_sha } : mr.sha !== undefined ? { head_sha: mr.sha } : {}),
      ...(mr.diff_refs?.base_sha !== undefined ? { base_sha: mr.diff_refs.base_sha } : {}),
      ...(mr.diff_refs?.start_sha !== undefined ? { start_sha: mr.diff_refs.start_sha } : {}),
    };
    return discussions.map((d) => discussionToContract(d, refs));
  }

  async listPipelines(input: { project: ProjectRef; iid?: number; sha?: string; ref?: string }): Promise<Pipeline[]> {
    let sha = input.sha;
    if (!sha && input.iid !== undefined) {
      const mr = await this.mrReader.getMergeRequest(input.project, input.iid, { fresh: true });
      sha = mr.diff_refs?.head_sha ?? mr.sha;
    }
    if (!sha) {
      const pipelines = await this.mrReaderRefPipelines(input.project, input.ref);
      return pipelines.map((p) => mapPipeline(p));
    }
    const list = await this.ciReader.listPipelinesBySha(input.project, sha, input.ref, { fresh: true });
    return list.map((p) => mapPipeline(p));
  }

  private async mrReaderRefPipelines(project: ProjectRef, ref?: string): Promise<PipelineReadModel[]> {
    const transport = (this.deps.transport ?? this.deps.runner) as ForgeReadTransport | undefined;
    const fn = transport ? transport.glabJson.bind(transport) : defaultGlabJson;
    const raw = await fn({
      method: 'GET',
      endpoint: buildProjectEndpoint(project, 'pipelines'),
      query: { per_page: 20, ...(ref !== undefined ? { ref } : {}) },
      ...(this.deps.hostname !== undefined ? { hostname: this.deps.hostname } : {}),
    });
    if (!Array.isArray(raw)) return [];
    return raw.map((r) => ({
      id: Number((r as Record<string, unknown>).id),
      sha: String((r as Record<string, unknown>).sha ?? ''),
      status: String((r as Record<string, unknown>).status ?? ''),
      ...(typeof (r as Record<string, unknown>).ref === 'string' ? { ref: (r as Record<string, unknown>).ref as string } : {}),
    })).filter((p) => Number.isFinite(p.id) && p.sha.length > 0);
  }

  async listChecks(input: { project: ProjectRef; sha?: string; iid?: number }): Promise<CheckRun[]> {
    const pipelines = await this.listPipelines({ project: input.project, ...(input.sha !== undefined ? { sha: input.sha } : {}), ...(input.iid !== undefined ? { iid: input.iid } : {}) });
    const allJobs: PipelineJob[] = [];
    for (const p of pipelines) {
      if (p.id === undefined) continue;
      const jobs = await this.ciReader.listPipelineJobs(input.project, p.id);
      for (const j of jobs) allJobs.push(mapJob(j));
    }
    return allJobs;
  }

  async getJobLogTail(input: { project: ProjectRef; jobId: number | string; maxBytes?: number }): Promise<JobLogTail> {
    const maxBytes = Math.max(256, Math.min(input.maxBytes ?? 64 * 1024, 256 * 1024));
    let rawText: string;
    if (this.deps.fetchTraceText) {
      rawText = await this.deps.fetchTraceText(input.project, input.jobId, maxBytes * 4);
    } else {
      const ep = buildProjectEndpoint(input.project, `jobs/${input.jobId}/trace`);
      const args = ['api', ep, '--method', 'GET', ...(this.deps.hostname ? ['--hostname', this.deps.hostname] : [])];
      const impl = this.deps.traceTextImpl ?? defaultTraceText;
      rawText = await impl(args, { maxBuffer: maxBytes * 8, timeoutMs: 60_000 });
    }
    const clean = redactTokenText(rawText, []);
    const buf = Buffer.from(clean, 'utf8');
    const totalBytes = buf.length;
    const start = Math.max(0, totalBytes - maxBytes);
    let alignedStart = start;
    while (alignedStart < totalBytes && (buf[alignedStart] & 0xc0) === 0x80) alignedStart += 1;
    const text = buf.subarray(alignedStart).toString('utf8');
    return { text, truncated: start > 0, jobId: input.jobId, totalBytes };
  }

  async createOrUpdateDraftMr(input: CreateOrUpdateDraftMrInput): Promise<ChangeRequest> {
    return writeCreateOrUpdateDraftMr(input, this.writeDeps());
  }

  async upsertReportComment(input: UpsertReportCommentInput): Promise<ReportCommentResult> {
    return writeUpsertReportComment(input, this.writeDeps());
  }

  async replyDiscussion(input: ReplyDiscussionInput): Promise<DiscussionNote> {
    return writeReplyDiscussion(input, this.writeDeps());
  }

  async retryJob(input: { project: ProjectRef; jobId: number | string }): Promise<Record<string, unknown>> {
    return retryCiJob({ project: input.project, jobId: input.jobId }, this.writeDeps());
  }

  getMethodScopeInfo(method: string): { requiredScopes: readonly string[]; riskClass: RiskClass } {
    return {
      requiredScopes: getMethodRequiredScopes(method),
      riskClass: GITLAB_PROVIDER_METHOD_METADATA[method]?.riskClass ?? 'medium',
    };
  }

  private mapMr(mr: MrModel): ChangeRequest {
    const isDraft = Boolean(mr.draft ?? mr.work_in_progress);
    const state = isDraft && mr.state === 'opened' ? 'draft' : mr.state;
    return {
      forge: 'gitlab',
      ...(mr.project_id !== undefined ? { projectId: mr.project_id } : {}),
      iid: mr.iid,
      title: mr.title ?? '',
      description: mr.description ?? '',
      state,
      draft: isDraft,
      sha: mr.diff_refs?.head_sha ?? mr.sha ?? '',
      ...(mr.web_url !== undefined ? { url: mr.web_url } : {}),
      sourceBranch: mr.source_branch,
      targetBranch: mr.target_branch,
      ...(mr.source_project_id !== undefined && mr.source_project_id !== null ? { sourceProjectId: mr.source_project_id } : {}),
      ...(mr.target_project_id !== undefined && mr.target_project_id !== null ? { targetProjectId: mr.target_project_id } : {}),
      ...(mr.detailed_merge_status !== undefined ? { detailedMergeStatus: mr.detailed_merge_status } : mr.merge_status !== undefined ? { detailedMergeStatus: mr.merge_status } : {}),
      ...(mr.has_conflicts !== undefined ? { hasConflicts: mr.has_conflicts } : {}),
      ...(mr.blocking_discussions_resolved !== undefined ? { blockingDiscussionsResolved: mr.blocking_discussions_resolved } : {}),
      ...(mr.diff_refs
        ? {
            diffRefs: {
              ...(mr.diff_refs.base_sha !== undefined ? { base_sha: mr.diff_refs.base_sha } : {}),
              ...(mr.diff_refs.start_sha !== undefined ? { start_sha: mr.diff_refs.start_sha } : {}),
              ...(mr.diff_refs.head_sha !== undefined ? { head_sha: mr.diff_refs.head_sha } : {}),
            },
          }
        : {}),
      ...(mr.head_pipeline
        ? {
            headPipeline: {
              id: mr.head_pipeline.id,
              sha: mr.head_pipeline.sha ?? '',
              status: mr.head_pipeline.status ?? '',
              ...(mr.head_pipeline.ref !== undefined ? { ref: mr.head_pipeline.ref } : {}),
              ...(mr.head_pipeline.web_url !== undefined ? { webUrl: mr.head_pipeline.web_url } : {}),
            },
          }
        : {}),
      ...(mr.updated_at !== undefined ? { updatedAt: mr.updated_at } : {}),
      forgeSpecific: { requiredScopes: [...getMethodRequiredScopes('getChangeRequest')] },
    };
  }
}

function mapPipeline(p: PipelineReadModel): Pipeline {
  return {
    id: p.id,
    sha: p.sha,
    status: p.status,
    ...(p.ref !== undefined ? { ref: p.ref } : {}),
    ...(p.web_url !== undefined ? { webUrl: p.web_url } : {}),
    ...(p.created_at !== undefined ? { createdAt: p.created_at } : {}),
    ...(p.updated_at !== undefined ? { updatedAt: p.updated_at } : {}),
    ...(p.source !== undefined ? { source: p.source } : {}),
  };
}

function mapJob(j: PipelineJobReadModel): PipelineJob {
  const parsed = PipelineJobModelSchema.parse(j);
  return {
    id: parsed.id,
    name: parsed.name,
    status: parsed.status,
    ...(parsed.stage !== undefined ? { stage: parsed.stage } : {}),
    ...(parsed.allow_failure !== undefined ? { allowFailure: parsed.allow_failure } : {}),
    ...(parsed.web_url !== undefined ? { webUrl: parsed.web_url } : {}),
    ...(parsed.started_at ? { startedAt: parsed.started_at } : {}),
    ...(parsed.finished_at ? { finishedAt: parsed.finished_at } : {}),
  };
}

function mapFileStatus(f: MrDiffFileModel): 'added' | 'modified' | 'deleted' | 'renamed' {
  if (f.new_file) return 'added';
  if (f.deleted_file) return 'deleted';
  if (f.renamed_file) return 'renamed';
  return 'modified';
}

function countDiffLines(diff: string): { additions: number; deletions: number } {
  let additions = 0;
  let deletions = 0;
  for (const line of diff.split('\n')) {
    if (line.startsWith('+') && !line.startsWith('+++')) additions += 1;
    else if (line.startsWith('-') && !line.startsWith('---')) deletions += 1;
  }
  return { additions, deletions };
}

export function createGitLabProvider(deps: GitLabProviderDeps = {}): GitLabProvider {
  return new GitLabProvider(deps);
}

export function describeProviderMethodScopes(): typeof GITLAB_PROVIDER_METHOD_METADATA {
  return GITLAB_PROVIDER_METHOD_METADATA;
}

export type { GlabJsonOptions };
