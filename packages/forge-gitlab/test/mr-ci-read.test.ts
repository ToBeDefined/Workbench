import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { GlabRunner } from '../src/glab-runner.js';
import { ForgeCacheRepo } from '../src/cache-repo.js';
import {
  IncompleteDiffRefsError,
  hasCompleteDiffRefs,
  resolveMergeStatus,
} from '../src/models.js';
import { createMrReader } from '../src/mr-read.js';
import type { ForgeReadTransport } from '../src/mr-read.js';
import { createCiReader } from '../src/ci-read.js';

const TMP_PREFIX = 'wb-glb2-test-';
const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..', '..');
const migration004Path = path.join(repoRoot, 'packages', 'storage', 'migrations', '004_forge.sql');
const fakeGlabPath = path.join(here, '..', 'test-fixtures', 'fake-glab.mjs');

const tmpDirs: string[] = [];
const openDbs: DatabaseSync[] = [];

afterEach(() => {
  while (openDbs.length) {
    try { openDbs.pop()!.close(); } catch { /* ignore */ }
  }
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

function makeTmp(): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  tmpDirs.push(d);
  return d;
}

function openForgeDb(): { db: DatabaseSync; now: { v: number } } {
  const dir = makeTmp();
  const db = new DatabaseSync(path.join(dir, 'forge.db'));
  openDbs.push(db);
  db.exec(fs.readFileSync(migration004Path, 'utf8'));
  return { db, now: { v: 1_700_000_000_000 } };
}

function sampleMr(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: 1001,
    iid: 7,
    project_id: 55,
    sha: 'headsha001',
    diff_refs: { base_sha: 'base001', start_sha: 'start001', head_sha: 'headsha001' },
    source_branch: 'feat/topic',
    target_branch: 'main',
    source_project_id: 55,
    target_project_id: 55,
    state: 'opened',
    draft: true,
    detailed_merge_status: 'mergeable',
    has_conflicts: false,
    blocking_discussions_resolved: true,
    head_pipeline: { id: 900, sha: 'headsha001', status: 'running' },
    updated_at: '2026-12-29T00:00:00Z',
    web_url: 'https://gitlab.example.com/ns/sub/repo/-/merge_requests/7',
    ...overrides,
  };
}

describe('M4-GLB-02 migration 004_forge.sql and ForgeCacheRepo', () => {
  it('creates exact forge_cache schema idempotently and enforces TTL + head_sha/fingerprint match + purgeExpired', () => {
    const { db, now } = openForgeDb();
    db.exec(fs.readFileSync(migration004Path, 'utf8')); // second exec idempotent

    const cols = db.prepare("PRAGMA table_info('forge_cache')").all() as Array<{ name: string; pk: number }>;
    expect(cols.map((c) => c.name)).toEqual(['kind', 'cache_key', 'head_sha', 'payload_json', 'fetched_at', 'expires_at']);
    const pkCols = cols.filter((c) => c.pk > 0).sort((a, b) => a.pk - b.pk).map((c) => c.name);
    expect(pkCols).toEqual(['kind', 'cache_key']);

    const repo = new ForgeCacheRepo(db, { now: () => now.v });
    repo.set('mr', 'p:1', { v: 1 }, { headSha: 'fpA', ttlMs: 1000 });
    expect(repo.get('mr', 'p:1')).toEqual({ v: 1 });
    expect(repo.get('mr', 'p:1', { fingerprint: 'fpA' })).toEqual({ v: 1 });
    expect(repo.get('mr', 'p:1', { fingerprint: 'fpB' })).toBeNull();

    now.v += 1001;
    expect(repo.get('mr', 'p:1')).toBeNull();
    expect(repo.getEntry('mr', 'p:1')?.fresh).toBe(false);
    expect(repo.purgeExpired()).toBe(1);
    expect(repo.getEntry('mr', 'p:1')).toBeNull();

    repo.set('mr', 'k1', { a: 1 }, { ttlMs: 5000 });
    repo.set('mr', 'k2', { a: 2 }, { ttlMs: 5000 });
    expect(repo.invalidate('mr', 'k1')).toBe(1);
    expect(repo.get('mr', 'k1')).toBeNull();
    expect(repo.get('mr', 'k2')).toEqual({ a: 2 });
    expect(repo.invalidate('mr')).toBe(1);
  });
});

describe('M4-GLB-02 MR models, encoding, diff_refs completeness and passthrough', () => {
  it('encodes namespace/subgroup/repo to single %2F, caches by TTL and preserves passthrough unknown fields', async () => {
    const payload = sampleMr({ brand_new_api_field: { nested: 123, list: [1, 2] } });
    const glabJson = vi.fn(async () => payload);
    const transport: ForgeReadTransport = {
      glabJson,
      glabPaginatedNdjson: () => (async function* () {})(),
    };
    const { db, now } = openForgeDb();
    const cache = new ForgeCacheRepo(db, { now: () => now.v });
    const reader = createMrReader({ transport, cache, ttlMs: 10_000 });

    const mr1 = await reader.getMergeRequest('namespace/subgroup/repo', 7);
    expect(glabJson).toHaveBeenCalledTimes(1);
    const calledOpts = glabJson.mock.calls[0][0] as { endpoint: string };
    expect(calledOpts.endpoint).toBe('projects/namespace%2Fsubgroup%2Frepo/merge_requests/7');
    expect(calledOpts.endpoint).not.toContain('%252F');

    expect(mr1.sha).toBe('headsha001');
    expect(mr1.diff_refs?.base_sha).toBe('base001');
    expect(mr1.source_branch).toBe('feat/topic');
    expect(mr1.target_branch).toBe('main');
    expect(mr1.draft).toBe(true);
    expect(mr1.detailed_merge_status).toBe('mergeable');
    expect((mr1 as Record<string, unknown>).brand_new_api_field).toEqual({ nested: 123, list: [1, 2] });
    expect(hasCompleteDiffRefs(mr1)).toBe(true);

    // Cached hit: no second HTTP call.
    const mr2 = await reader.getMergeRequest('namespace/subgroup/repo', 7);
    expect(mr2.sha).toBe('headsha001');
    expect(glabJson).toHaveBeenCalledTimes(1);

    // TTL expiry triggers refetch.
    now.v += 10_001;
    await reader.getMergeRequest('namespace/subgroup/repo', 7);
    expect(glabJson).toHaveBeenCalledTimes(2);
  });

  it('merge_status compatibility never fabricates mergeable and listMrDiffs preserves collapsed/too_large flags', async () => {
    expect(resolveMergeStatus({ merge_status: 'can_be_merged' })).toBe('can_be_merged');
    expect(resolveMergeStatus({ merge_status: 'can_be_merged', detailed_merge_status: 'conflict' })).toBe('conflict');
    expect(resolveMergeStatus({})).toBeUndefined();

    async function* diffStream() {
      yield [
        { old_path: 'a.ts', new_path: 'a.ts', diff: '@@ -1 +1 @@', collapsed: true, too_large: false, extra_field: 'kept' },
        { old_path: 'big.ts', new_path: 'big.ts', diff: '', too_large: true },
      ];
      yield [
        { old_path: 'old.ts', new_path: 'renamed.ts', diff: 'rename', renamed_file: true, collapsed: false },
      ];
    }
    const transport: ForgeReadTransport = {
      glabJson: async () => ({}),
      glabPaginatedNdjson: () => diffStream(),
    };
    const reader = createMrReader({ transport });
    const diffs = await reader.listMrDiffs('ns/repo', 9);
    expect(diffs).toHaveLength(3);
    expect(diffs[0].collapsed).toBe(true);
    expect(diffs[0].too_large).toBe(false);
    expect((diffs[0] as Record<string, unknown>).extra_field).toBe('kept');
    expect(diffs[1].too_large).toBe(true);
    expect(diffs[1].diff).toBe('');
    expect(diffs[2].renamed_file).toBe(true);
  });

  it('missing diff_refs or base_sha never fabricates SHAs: triggers /versions fallback, throws IncompleteDiffRefsError when fallback lacks SHAs', async () => {
    // Case A: missing diff_refs -> /versions fallback provides real SHAs.
    const endpoints: string[] = [];
    const transportA: ForgeReadTransport = {
      glabJson: async (opts) => {
        endpoints.push(opts.endpoint);
        if (opts.endpoint.endsWith('/versions')) {
          return [{ base_commit_sha: 'v_base_1', start_commit_sha: 'v_start_1', head_commit_sha: 'v_head_1', unknown_version_field: 1 }];
        }
        return sampleMr({ diff_refs: null });
      },
      glabPaginatedNdjson: () => (async function* () {})(),
    };
    const readerA = createMrReader({ transport: transportA });
    const fetched = await readerA.getMergeRequest('group/repo', 7);
    expect(fetched.diff_refs).toBeNull();
    expect(hasCompleteDiffRefs(fetched)).toBe(false);

    const refsA = await readerA.getDiffRefsWithFallback('group/repo', 7);
    expect(refsA).toEqual({ baseSha: 'v_base_1', headSha: 'v_head_1', startSha: 'v_start_1', source: 'versions_fallback' });
    expect(endpoints.some((e) => e === 'projects/group%2Frepo/merge_requests/7/versions')).toBe(true);

    // Case B: missing base_sha and empty fallback -> IncompleteDiffRefsError, never fake SHA.
    const transportB: ForgeReadTransport = {
      glabJson: async (opts) => (opts.endpoint.endsWith('/versions')
        ? [{ base_commit_sha: '', head_commit_sha: '' }]
        : sampleMr({ diff_refs: { head_sha: 'only-head' } })),
      glabPaginatedNdjson: () => (async function* () {})(),
    };
    const readerB = createMrReader({ transport: transportB });
    await expect(readerB.getDiffRefsWithFallback('group/repo', 7)).rejects.toBeInstanceOf(IncompleteDiffRefsError);
  });
});

describe('M4-GLB-02 pipelines by sha and full jobs pagination', () => {
  it('listPipelinesBySha filters exact sha even when API returns stale/wrong-sha pipelines', async () => {
    const glabJson = vi.fn(async () => [
      { id: 22, sha: 'target-head', status: 'running', ref: 'feat/x' },
      { id: 19, sha: 'old-head', status: 'success', ref: 'feat/x' },
      { id: 20, sha: 'target-head', status: 'success', ref: 'feat/x' },
    ]);
    const transport: ForgeReadTransport = {
      glabJson,
      glabPaginatedNdjson: () => (async function* () {})(),
    };
    const reader = createCiReader({ transport });
    const pipelines = await reader.listPipelinesBySha('ns/repo', 'target-head', 'feat/x');
    expect(pipelines).toHaveLength(2);
    expect(pipelines.every((p) => p.sha === 'target-head')).toBe(true);
    expect(pipelines[0].id).toBe(22);
    expect(glabJson.mock.calls[0][0]).toMatchObject({ method: 'GET', query: { sha: 'target-head', ref: 'feat/x', per_page: 100 } });

    // Lagging head_pipeline / API returning only old sha green pipeline -> empty, never pass for new head.
    const lagging = createCiReader({ transport: { ...transport, glabJson: async () => [{ id: 19, sha: 'old-head', status: 'success' }] } });
    expect(await lagging.listPipelinesBySha('ns/repo', 'target-head')).toEqual([]);
    await expect(reader.listPipelinesBySha('ns/repo', '')).rejects.toThrow(/non-empty exact sha/);
  });

  it('listPipelineJobs pulls 3 pages completely with zero omissions or duplicates', async () => {
    const makeJobs = (start: number, end: number) =>
      Array.from({ length: end - start + 1 }, (_, i) => ({
        id: start + i, name: `job-${start + i}`, status: 'passed', allow_failure: false, extra_unknown: `x${start + i}`,
      }));
    const pages = [makeJobs(1, 40), makeJobs(41, 80), makeJobs(81, 100)];

    const transportArrays: ForgeReadTransport = {
      glabJson: async () => ({}),
      glabPaginatedNdjson: () => (async function* () {
        for (const p of pages) yield p as unknown as Record<string, unknown>;
      })(),
    };
    const reader = createCiReader({ transport: transportArrays });
    const jobs = await reader.listPipelineJobs('ns/repo', 555);
    expect(jobs).toHaveLength(100);
    expect(new Set(jobs.map((j) => j.id)).size).toBe(100);
    expect(jobs.map((j) => j.id)).toEqual(Array.from({ length: 100 }, (_, i) => i + 1));
    expect((jobs[0] as Record<string, unknown>).extra_unknown).toBe('x1');
  });
});

describe('M4-GLB-02 end-to-end with real GlabRunner, fake-glab and real sqlite forge_cache', () => {
  it('real GlabRunner -> MR read -> forge_cache sqlite cache hit avoids subprocess, fresh refetch updates cache, real NDJSON jobs stream', async () => {
    const dir = makeTmp();
    const logFile = path.join(dir, 'glab-calls.jsonl');
    const scenarioFile = path.join(dir, 'scenario.json');
    const jobsList = Array.from({ length: 65 }, (_, i) => ({ id: i + 1, name: `j${i + 1}`, status: 'passed' }));

    const runner = new GlabRunner({
      glabBin: process.execPath,
      argsPrefix: [fakeGlabPath],
      envExtra: { FAKE_GLAB_LOG: logFile, FAKE_GLAB_SCENARIO_FILE: scenarioFile },
      ratePerSecond: 10_000,
    });
    fs.writeFileSync(scenarioFile, JSON.stringify({
      steps: [
        { json: sampleMr({ sha: 'sha_v1', title: 'v1' }) },
        { json: sampleMr({ sha: 'sha_v2', title: 'v2' }) },
        { ndjson: jobsList },
      ],
      repeatLast: true,
    }));

    const { db } = openForgeDb();
    const cache = new ForgeCacheRepo(db);
    const mrReader = createMrReader({ runner, cache, ttlMs: 60_000 });
    const ciReader = createCiReader({ runner });

    const m1 = await mrReader.getMergeRequest('ns/sub/repo', 7);
    expect(m1.sha).toBe('sha_v1');
    const countCalls = () => fs.readFileSync(logFile, 'utf8').split('\n').filter((l) => l.includes('"kind":"start"')).length;
    expect(countCalls()).toBe(1);

    const mCached = await mrReader.getMergeRequest('ns/sub/repo', 7);
    expect(mCached.sha).toBe('sha_v1');
    expect(countCalls()).toBe(1); // served from forge_cache, no second process

    const m2 = await mrReader.getMergeRequest('ns/sub/repo', 7, { fresh: true });
    expect(m2.sha).toBe('sha_v2');
    expect(countCalls()).toBe(2);

    const jobs = await ciReader.listPipelineJobs('ns/sub/repo', 900);
    expect(jobs).toHaveLength(65);
    expect(jobs[0].name).toBe('j1');
    expect(jobs[64].id).toBe(65);
    const lines = fs.readFileSync(logFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l) as { kind: string; argv?: string[] });
    const starts = lines.filter((l) => l.kind === 'start');
    expect(starts).toHaveLength(3);
    expect(starts[2].argv).toContain('--paginate');
    expect(starts[2].argv).toContain('ndjson');
  });
});
