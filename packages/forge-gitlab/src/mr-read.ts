import { glabJson, glabPaginatedNdjson, type GlabJsonOptions, type GlabPaginatedOptions } from './glab-runner.js';
import { buildProjectEndpoint, encodeProjectPath } from './fields.js';
import { ForgeCacheRepo } from './cache-repo.js';
import {
  DiscussionModelSchema,
  IncompleteDiffRefsError,
  MrModelSchema,
  DiffFileModelSchema,
  collectFlatItems,
  hasCompleteDiffRefs,
  isDraftMr,
  type DiscussionReadModel,
  type MrDiffFileModel,
  type MrModel,
} from './models.js';

export interface ForgeReadTransport {
  glabJson(opts: GlabJsonOptions): Promise<unknown>;
  glabPaginatedNdjson(opts: GlabPaginatedOptions): AsyncIterable<Record<string, unknown>> | Promise<Record<string, unknown>[]> | Iterable<Record<string, unknown>>;
}

export interface MrReadDeps {
  transport?: ForgeReadTransport | undefined;
  runner?: ForgeReadTransport | undefined;
  cache?: ForgeCacheRepo | undefined;
  ttlMs?: number | undefined;
  hostname?: string | undefined;
}

export interface CallOverrides {
  transport?: ForgeReadTransport | undefined;
  runner?: ForgeReadTransport | undefined;
  cache?: ForgeCacheRepo | undefined;
  ttlMs?: number | undefined;
  hostname?: string | undefined;
  fresh?: boolean | undefined;
}

const defaultTransport: ForgeReadTransport = {
  glabJson: (opts) => glabJson(opts),
  glabPaginatedNdjson: (opts) => glabPaginatedNdjson(opts),
};

function resolveTransport(deps: { transport?: ForgeReadTransport | undefined; runner?: ForgeReadTransport | undefined }): ForgeReadTransport {
  return deps.transport ?? deps.runner ?? defaultTransport;
}

export interface ResolvedDiffRefs {
  baseSha: string;
  headSha: string;
  startSha: string;
  source: 'mr' | 'versions_fallback';
}

export class GitLabMrReader {
  private readonly deps: MrReadDeps;
  private readonly transport: ForgeReadTransport;

  constructor(deps: MrReadDeps = {}) {
    this.deps = deps;
    this.transport = resolveTransport(deps);
  }

  async getMergeRequest(projectIdOrPath: string | number, iid: number, opts: { fresh?: boolean | undefined } = {}): Promise<MrModel> {
    if (!Number.isInteger(iid) || iid <= 0) throw new Error(`invalid MR iid: ${String(iid)}`);
    const ep = buildProjectEndpoint(projectIdOrPath, `merge_requests/${iid}`);
    const cacheKey = `${encodeProjectPath(projectIdOrPath)}:${iid}`;
    const cache = this.deps.cache;
    const effectiveTtlMs = this.deps.ttlMs ?? 15_000;

    if (cache && opts.fresh !== true) {
      const cached = cache.get<{ mr: unknown }>('mr', cacheKey);
      if (cached && typeof cached === 'object' && cached.mr) {
        const parsed = MrModelSchema.safeParse(cached.mr);
        if (parsed.success) return { ...parsed.data, draft: isDraftMr(parsed.data) };
      }
    }

    const raw = await this.transport.glabJson({
      method: 'GET',
      endpoint: ep,
      ...(this.deps.hostname !== undefined ? { hostname: this.deps.hostname } : {}),
    });
    const mr = MrModelSchema.parse(raw);
    const out: MrModel = { ...mr, draft: isDraftMr(mr) };

    if (cache) {
      const fp = `${out.sha ?? ''}|${out.updated_at ?? ''}`;
      cache.set('mr', cacheKey, { mr: out }, { headSha: fp, ttlMs: effectiveTtlMs });
    }
    return out;
  }

  async listMrDiffs(project: string | number, iid: number): Promise<MrDiffFileModel[]> {
    if (!Number.isInteger(iid) || iid <= 0) throw new Error(`invalid MR iid: ${String(iid)}`);
    const ep = buildProjectEndpoint(project, `merge_requests/${iid}/diffs`);
    const items = await collectFlatItems(
      this.transport.glabPaginatedNdjson({
        endpoint: ep,
        query: { per_page: 100 },
        ...(this.deps.hostname !== undefined ? { hostname: this.deps.hostname } : {}),
      }),
    );
    return items.map((x) => DiffFileModelSchema.parse(x));
  }

  async listDiscussions(project: string | number, iid: number): Promise<DiscussionReadModel[]> {
    if (!Number.isInteger(iid) || iid <= 0) throw new Error(`invalid MR iid: ${String(iid)}`);
    const ep = buildProjectEndpoint(project, `merge_requests/${iid}/discussions`);
    const items = await collectFlatItems(
      this.transport.glabPaginatedNdjson({
        endpoint: ep,
        query: { per_page: 100 },
        ...(this.deps.hostname !== undefined ? { hostname: this.deps.hostname } : {}),
      }),
    );
    return items.map((x) => DiscussionModelSchema.parse(x));
  }

  /**
   * Returns verified diff_refs from MR payload, or fetches /versions fallback when missing.
   * NEVER fills fake SHAs: throws IncompleteDiffRefsError if both sources lack real base/head SHAs.
   */
  async getDiffRefsWithFallback(project: string | number, iid: number): Promise<ResolvedDiffRefs> {
    const mr = await this.getMergeRequest(project, iid, { fresh: true });
    if (hasCompleteDiffRefs(mr) && mr.diff_refs) {
      const base = mr.diff_refs.base_sha!;
      const head = mr.diff_refs.head_sha ?? mr.sha!;
      return {
        baseSha: base,
        headSha: head,
        startSha: mr.diff_refs.start_sha && mr.diff_refs.start_sha.length > 0 ? mr.diff_refs.start_sha : base,
        source: 'mr',
      };
    }

    const versionsEndpoint = buildProjectEndpoint(project, `merge_requests/${iid}/versions`);
    const rawVersions = await this.transport.glabJson({
      method: 'GET',
      endpoint: versionsEndpoint,
      ...(this.deps.hostname !== undefined ? { hostname: this.deps.hostname } : {}),
    });
    const versions = Array.isArray(rawVersions) ? rawVersions : [];
    for (const v of versions) {
      if (!v || typeof v !== 'object') continue;
      const rec = v as Record<string, unknown>;
      const base = typeof rec.base_commit_sha === 'string' ? rec.base_commit_sha : '';
      const head = typeof rec.head_commit_sha === 'string' ? rec.head_commit_sha : '';
      const start = typeof rec.start_commit_sha === 'string' && rec.start_commit_sha ? rec.start_commit_sha : base;
      if (base && head) {
        return { baseSha: base, headSha: head, startSha: start, source: 'versions_fallback' };
      }
    }

    throw new IncompleteDiffRefsError(project, iid, 'MR diff_refs missing/incomplete and /versions fallback lacked real commit SHAs');
  }
}

export function createMrReader(deps: MrReadDeps = {}): GitLabMrReader {
  return new GitLabMrReader(deps);
}

export async function getMergeRequest(projectIdOrPath: string | number, iid: number, opts: CallOverrides = {}): Promise<MrModel> {
  const reader = new GitLabMrReader(opts);
  return reader.getMergeRequest(projectIdOrPath, iid, { fresh: opts.fresh });
}

export async function listMrDiffs(project: string | number, iid: number, opts: CallOverrides = {}): Promise<MrDiffFileModel[]> {
  return new GitLabMrReader(opts).listMrDiffs(project, iid);
}

export async function listMrDiscussions(project: string | number, iid: number, opts: CallOverrides = {}): Promise<DiscussionReadModel[]> {
  return new GitLabMrReader(opts).listDiscussions(project, iid);
}
