import { glabJson, glabPaginatedNdjson } from './glab-runner.js';
import { buildProjectEndpoint } from './fields.js';
import { ForgeCacheRepo } from './cache-repo.js';
import { PipelineJobModelSchema, PipelineModelSchema, collectFlatItems, type PipelineJobReadModel, type PipelineReadModel } from './models.js';
import type { ForgeReadTransport } from './mr-read.js';

const defaultCiTransport: ForgeReadTransport = {
  glabJson: (opts) => glabJson(opts),
  glabPaginatedNdjson: (opts) => glabPaginatedNdjson(opts),
};

export interface CiReadDeps {
  transport?: ForgeReadTransport | undefined;
  runner?: ForgeReadTransport | undefined;
  cache?: ForgeCacheRepo | undefined;
  ttlMs?: number | undefined;
  hostname?: string | undefined;
}

export interface CiCallOverrides extends CiReadDeps {
  fresh?: boolean | undefined;
}

export class GitLabCiReader {
  private readonly transport: ForgeReadTransport;

  constructor(private readonly deps: CiReadDeps = {}) {
    this.transport = deps.transport ?? deps.runner ?? defaultCiTransport;
  }

  async listPipelinesBySha(project: string | number, sha: string, ref?: string, opts: { fresh?: boolean | undefined } = {}): Promise<PipelineReadModel[]> {
    if (typeof sha !== 'string' || sha.trim().length === 0) throw new Error('listPipelinesBySha requires a non-empty exact sha');
    const targetSha = sha.trim();
    const cacheKey = `${buildProjectEndpoint(project, 'pipelines')}:${targetSha}:${ref ?? ''}`;
    const cache = this.deps.cache;
    const ttlMs = this.deps.ttlMs ?? 10_000;

    if (cache && opts.fresh !== true) {
      const cached = cache.get<{ pipelines: unknown[] }>('pipelines_by_sha', cacheKey);
      if (cached && Array.isArray(cached.pipelines)) {
        const parsed = PipelineModelSchema.array().safeParse(cached.pipelines);
        if (parsed.success) return parsed.data;
      }
    }

    const raw = await this.transport.glabJson({
      method: 'GET',
      endpoint: buildProjectEndpoint(project, 'pipelines'),
      query: { sha: targetSha, per_page: 100, ...(ref !== undefined && ref !== '' ? { ref } : {}) },
      ...(this.deps.hostname !== undefined ? { hostname: this.deps.hostname } : {}),
    });
    const arr = Array.isArray(raw) ? raw : [];
    // Exact client-side SHA filter even if upstream/mock ignored sha query param.
    const filtered = arr
      .map((x) => PipelineModelSchema.parse(x))
      .filter((p) => p.sha === targetSha && (ref === undefined || ref === '' || p.ref === undefined || p.ref === ref))
      .sort((a, b) => b.id - a.id);

    if (cache) {
      cache.set('pipelines_by_sha', cacheKey, { pipelines: filtered }, { headSha: targetSha, ttlMs });
    }
    return filtered;
  }

  async listPipelineJobs(project: string | number, pipelineId: number | string): Promise<PipelineJobReadModel[]> {
    const idNum = Number(pipelineId);
    if (!Number.isFinite(idNum) || idNum <= 0) throw new Error(`invalid pipelineId: ${String(pipelineId)}`);
    const ep = buildProjectEndpoint(project, `pipelines/${idNum}/jobs`);
    const items = await collectFlatItems(
      this.transport.glabPaginatedNdjson({
        endpoint: ep,
        query: { per_page: 100 },
        ...(this.deps.hostname !== undefined ? { hostname: this.deps.hostname } : {}),
      }),
    );
    return items.map((x) => PipelineJobModelSchema.parse(x));
  }

  async getPipeline(project: string | number, pipelineId: number | string): Promise<PipelineReadModel> {
    const idNum = Number(pipelineId);
    if (!Number.isFinite(idNum) || idNum <= 0) throw new Error(`invalid pipelineId: ${String(pipelineId)}`);
    const raw = await this.transport.glabJson({
      method: 'GET',
      endpoint: buildProjectEndpoint(project, `pipelines/${idNum}`),
      ...(this.deps.hostname !== undefined ? { hostname: this.deps.hostname } : {}),
    });
    return PipelineModelSchema.parse(raw);
  }
}

export function createCiReader(deps: CiReadDeps = {}): GitLabCiReader {
  return new GitLabCiReader(deps);
}

export async function listPipelinesBySha(
  project: string | number,
  sha: string,
  ref?: string,
  opts: CiCallOverrides = {},
): Promise<PipelineReadModel[]> {
  return new GitLabCiReader(opts).listPipelinesBySha(project, sha, ref, { fresh: opts.fresh });
}

export async function listPipelineJobs(project: string | number, pipelineId: number | string, opts: CiCallOverrides = {}): Promise<PipelineJobReadModel[]> {
  return new GitLabCiReader(opts).listPipelineJobs(project, pipelineId);
}
