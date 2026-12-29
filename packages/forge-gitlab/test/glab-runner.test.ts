import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import {
  GlabRunner,
  GlabRateLimitError,
  GlabHttpError,
  GlabPaginationLimitError,
  UnknownMutationOutcomeError,
  setDefaultGlabRunnerForTests,
  glabJson as topGlabJson,
  glabPaginatedNdjson as topGlabPaginated,
  glabUpload as topGlabUpload,
} from '../src/glab-runner.js';
import { buildRawFieldArgs, encodeProjectPath, buildProjectEndpoint } from '../src/fields.js';

const TMP_PREFIX = 'wb-glb1-test-';
const fakeGlabPath = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', 'test-fixtures', 'fake-glab.mjs');
const tmpDirs: string[] = [];

afterEach(() => {
  setDefaultGlabRunnerForTests(undefined);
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
  expect(d.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  tmpDirs.push(d);
  return d;
}

interface LogEntry {
  seq: number;
  pid: number;
  argv: string[];
  stdin: string;
  startAt: number;
  endAt?: number;
  env: Record<string, string | null>;
}

function makeHarness(opts: { envExtra?: Record<string, string>; runnerOpts?: Record<string, unknown>; initialSteps?: unknown[] } = {}) {
  const dir = makeTmp();
  const logFile = path.join(dir, 'calls.jsonl');
  const scenarioFile = path.join(dir, 'scenario.json');
  fs.writeFileSync(scenarioFile, JSON.stringify({ steps: opts.initialSteps ?? [{ json: { ok: true } }], repeatLast: true }));
  const sleeps: number[] = [];
  let nowMs = 1_000_000;

  const writeScenario = (steps: unknown[], repeatLast = true) => {
    fs.writeFileSync(scenarioFile, JSON.stringify({ steps, repeatLast }));
  };

  const runner = new GlabRunner({
    glabBin: process.execPath,
    argsPrefix: [fakeGlabPath],
    envExtra: {
      FAKE_GLAB_LOG: logFile,
      FAKE_GLAB_SCENARIO_FILE: scenarioFile,
      ...opts.envExtra,
    },
    ratePerSecond: 100_000,
    nowFn: () => nowMs,
    sleepFn: async (ms: number) => { sleeps.push(ms); nowMs += ms; },
    randomFn: () => 0.5,
    ...opts.runnerOpts,
  });

  const readCalls = (): LogEntry[] => {
    if (!fs.existsSync(logFile)) return [];
    const raw = fs.readFileSync(logFile, 'utf8').trim().split('\n').filter(Boolean).map((l) => JSON.parse(l) as Record<string, unknown>);
    const endByPid = new Map<number, number>();
    for (const r of raw) if (r.kind === 'end') endByPid.set(Number(r.pid), Number(r.at));
    return raw
      .filter((r) => r.kind === 'start')
      .sort((a, b) => Number(a.seq) - Number(b.seq))
      .map((r) => {
        const entry: LogEntry = {
          seq: Number(r.seq),
          pid: Number(r.pid),
          argv: r.argv as string[],
          stdin: String(r.stdin),
          startAt: Number(r.at),
          env: r.env as Record<string, string | null>,
        };
        if (endByPid.has(Number(r.pid))) entry.endAt = endByPid.get(Number(r.pid))!;
        return entry;
      });
  };

  return { runner, readCalls, writeScenario, sleeps, dir };
}

describe('M4-GLB-01 fields.ts query encoding', () => {
  it('encodes project path with single %2F (no double encoding) and raw-field query scalars/arrays', () => {
    expect(encodeProjectPath('namespace/subgroup/repo')).toBe('namespace%2Fsubgroup%2Frepo');
    expect(encodeProjectPath('namespace%2Fsubgroup%2Frepo')).toBe('namespace%2Fsubgroup%2Frepo');
    expect(encodeProjectPath(12345)).toBe('12345');
    expect(buildProjectEndpoint('group/sub/proj', '/merge_requests')).toBe('projects/group%2Fsub%2Fproj/merge_requests');

    const args = buildRawFieldArgs({
      state: 'opened', perPage: 20, draftOnly: false, include: true, ids: [1, 2, 3], skip: undefined, nul: null,
    });
    expect(args).toEqual([
      '--raw-field', 'state=opened',
      '--raw-field', 'perPage=20',
      '--raw-field', 'draftOnly=false',
      '--raw-field', 'include=true',
      '--raw-field', 'ids[]=1',
      '--raw-field', 'ids[]=2',
      '--raw-field', 'ids[]=3',
    ]);
    expect(() => buildRawFieldArgs({ 'position[base_sha]': 'abc' })).toThrow(/brackets|parentheses/i);
    expect(() => buildRawFieldArgs({ 'filter[scope]': 'x' })).toThrow();
    expect(() => buildRawFieldArgs({ 'a(b)': '1' })).toThrow();
  });
});

describe('M4-GLB-01 glabJson argv/stdin semantics', () => {
  it('POST passes explicit --method POST, --raw-field query (no -F / --field), JSON body via stdin with --input -, fixed env and strips GLAB_DEBUG_HTTP', async () => {
    const h = makeHarness({
      initialSteps: [{ json: { id: 42, iid: 7, state: 'opened' } }],
      envExtra: { GLAB_DEBUG_HTTP: '1' },
    });
    const res = await h.runner.glabJson<{ id: number; iid: number }>({
      method: 'POST',
      endpoint: 'projects/123/merge_requests',
      query: { foo: 'bar', ids: [10, 20] },
      bodyJson: { title: 'Draft: feature', draft: true, labels: ['ui', 'ios'] },
    });
    expect(res).toEqual({ id: 42, iid: 7, state: 'opened' });

    const calls = h.readCalls();
    expect(calls).toHaveLength(1);
    expect(calls[0].argv).toEqual([
      'api', 'projects/123/merge_requests',
      '--method', 'POST',
      '--raw-field', 'foo=bar',
      '--raw-field', 'ids[]=10',
      '--raw-field', 'ids[]=20',
      '--input', '-',
    ]);
    expect(JSON.parse(calls[0].stdin)).toEqual({ title: 'Draft: feature', draft: true, labels: ['ui', 'ios'] });
    expect(calls[0].argv).not.toContain('--field');
    expect(calls[0].argv).not.toContain('-F');
    expect(calls[0].env.GIT_TERMINAL_PROMPT).toBe('0');
    expect(calls[0].env.GLAB_CHECK_UPDATE).toBe('0');
    expect(calls[0].env.NO_COLOR).toBe('1');
    expect(calls[0].env.GLAB_DEBUG_HTTP).toBeNull();
  });

  it('GET uses --raw-field query without --input; nested bracket query key rejected before spawning glab', async () => {
    const h = makeHarness({ initialSteps: [{ json: [{ id: 1 }] }] });
    const r = await h.runner.glabJson<unknown[]>({ method: 'GET', endpoint: 'projects/1/merge_requests', query: { state: 'opened', labels: ['a', 'b'] } });
    expect(r).toEqual([{ id: 1 }]);
    const c = h.readCalls()[0];
    expect(c.argv).toEqual([
      'api', 'projects/1/merge_requests', '--method', 'GET',
      '--raw-field', 'state=opened',
      '--raw-field', 'labels[]=a',
      '--raw-field', 'labels[]=b',
    ]);
    expect(c.stdin).toBe('');

    await expect(h.runner.glabJson({ method: 'GET', endpoint: 'projects/1/x', query: { 'filter[a]': '1' } })).rejects.toThrow(/brackets/i);
    expect(h.readCalls()).toHaveLength(1);
  });

  it('glabUpload uses only --form file=@... (no --field/--raw-field/--input/-F) and extracts JSON response', async () => {
    const h = makeHarness({
      initialSteps: [{ json: { alt: 'diagram.png', url: '/uploads/abcd/diagram.png', markdown: '![diagram](/uploads/abcd/diagram.png)' } }],
    });
    const filePath = path.join(h.dir, 'diagram.png');
    fs.writeFileSync(filePath, Buffer.from('fake-png-bytes'));

    const res = await h.runner.glabUpload<{ markdown: string }>({ projectPath: 'ns/sub/repo', filePath, hostname: 'gitlab.example.com' });
    expect(res.markdown).toContain('/uploads/abcd/diagram.png');

    const argv = h.readCalls()[0].argv;
    expect(argv[0]).toBe('api');
    expect(argv).toContain('projects/ns%2Fsub%2Frepo/uploads');
    expect(argv).toContain('--form');
    expect(argv[argv.indexOf('--form') + 1]).toBe(`file=@${filePath}`);
    expect(argv).toContain('--method');
    expect(argv[argv.indexOf('--method') + 1]).toBe('POST');
    expect(argv).toContain('gitlab.example.com');
    for (const forbidden of ['--field', '-F', '--raw-field', '-f', '--input']) {
      expect(argv).not.toContain(forbidden);
    }
  });
});

describe('M4-GLB-01 mutation retry safety and GET rate-limit backoff', () => {
  it('POST timeout after stdin body delivered -> UnknownMutationOutcomeError with exactly 1 invocation', async () => {
    const h = makeHarness({
      initialSteps: [{ hangMs: 15_000, exitAfterHang: 0 }],
      runnerOpts: { maxGetTimeoutRetries: 0 },
    });
    await expect(
      h.runner.glabJson({ method: 'POST', endpoint: 'projects/1/merge_requests', bodyJson: { title: 'never dup' }, timeoutMs: 200 }),
    ).rejects.toBeInstanceOf(UnknownMutationOutcomeError);

    const calls = h.readCalls();
    expect(calls).toHaveLength(1);
    expect(JSON.parse(calls[0].stdin)).toEqual({ title: 'never dup' });

    try {
      await h.runner.glabJson({ method: 'POST', endpoint: 'projects/1/merge_requests', bodyJson: { title: 'never dup' }, timeoutMs: 150 });
      throw new Error('should have thrown');
    } catch (e) {
      const err = e as UnknownMutationOutcomeError;
      expect(err).toBeInstanceOf(UnknownMutationOutcomeError);
      expect(err.suggestedCheck.length).toBeGreaterThan(10);
      expect(err.code).toBe('UNKNOWN_MUTATION_OUTCOME');
      expect(err.retryable).toBe(false);
    }
    expect(h.readCalls()).toHaveLength(2);
  });

  it('POST connection reset after write and PUT 500 -> UnknownMutationOutcomeError with no retry; POST 422 -> GlabHttpError', async () => {
    const h1 = makeHarness({ initialSteps: [{ exitCode: 56, stderr: 'curl: (56) Recv failure: Connection reset by peer\n' }] });
    await expect(h1.runner.glabJson({ method: 'POST', endpoint: 'projects/1/notes', bodyJson: { body: 'x' } })).rejects.toBeInstanceOf(UnknownMutationOutcomeError);
    expect(h1.readCalls()).toHaveLength(1);

    const h2 = makeHarness({ initialSteps: [{ statusCode: 500 }] });
    await expect(h2.runner.glabJson({ method: 'PUT', endpoint: 'projects/1/merge_requests/2', bodyJson: { title: 'y' } })).rejects.toBeInstanceOf(UnknownMutationOutcomeError);
    expect(h2.readCalls()).toHaveLength(1);

    const h3 = makeHarness({ initialSteps: [{ statusCode: 422, stderr: 'validation failed: title is missing\n' }] });
    await expect(h3.runner.glabJson({ method: 'POST', endpoint: 'projects/1/merge_requests', bodyJson: {} })).rejects.toBeInstanceOf(GlabHttpError);
    expect(h3.readCalls()).toHaveLength(1);
  });

  it('GET 429 with Retry-After=1 retries with jittered backoff and succeeds; persistent 429 stops after max retries', async () => {
    const h = makeHarness({
      initialSteps: [
        { statusCode: 429, retryAfter: '1' },
        { statusCode: 429, retryAfter: '1' },
        { json: { ok: true, attempt: 3 } },
      ],
    });
    const res = await h.runner.glabJson<{ ok: boolean }>({ method: 'GET', endpoint: 'projects/1/merge_requests' });
    expect(res.ok).toBe(true);
    expect(h.readCalls()).toHaveLength(3);
    expect(h.sleeps).toEqual([1000, 1000]);

    const h2 = makeHarness({ initialSteps: [{ statusCode: 429, retryAfter: '1' }] });
    await expect(h2.runner.glabJson({ method: 'GET', endpoint: 'projects/1/merge_requests' })).rejects.toBeInstanceOf(GlabRateLimitError);
    // Initial attempt + 3 retries = 4 invocations.
    expect(h2.readCalls()).toHaveLength(4);
    expect(h2.sleeps).toHaveLength(3);
  });

  it('POST 429 never retries (throws rate limit immediately after 1 call)', async () => {
    const h = makeHarness({ initialSteps: [{ statusCode: 429, retryAfter: '5' }] });
    await expect(h.runner.glabJson({ method: 'POST', endpoint: 'projects/1/merge_requests', bodyJson: { title: 'x' } })).rejects.toBeInstanceOf(GlabRateLimitError);
    expect(h.readCalls()).toHaveLength(1);
    expect(h.sleeps).toEqual([]);
  });
});

describe('M4-GLB-01 token redaction, pagination limits, concurrency and top-level exports', () => {
  it('redacts glpat tokens, env GITLAB_TOKEN value and PRIVATE-TOKEN headers in message/stderr/argv/details', async () => {
    const token = 'secret-ci-token-777777888888';
    const glpat = 'glpat-AbCdEfGh12345678';
    const headerVal = 'rawPrivateHeaderValue12345';
    const h = makeHarness({
      envExtra: { GITLAB_TOKEN: token },
      initialSteps: [{
        statusCode: 401,
        stderr: `glab: HTTP 401 Unauthorized; auth header PRIVATE-TOKEN: ${headerVal}; env token ${token}; glpat ${glpat}\n`,
      }],
    });
    let caught: unknown;
    try {
      await h.runner.glabJson({ method: 'GET', endpoint: 'projects/1/user' });
    } catch (e) {
      caught = e;
    }
    expect(caught).toBeInstanceOf(GlabHttpError);
    const serialized = JSON.stringify({
      message: (caught as Error).message,
      stderr: (caught as GlabHttpError).stderr,
      stdout: (caught as GlabHttpError).stdout,
      argv: (caught as GlabHttpError).argv,
      details: (caught as GlabHttpError).details,
    });
    for (const secret of [token, glpat, headerVal]) {
      expect(serialized.includes(secret)).toBe(false);
    }
    expect(serialized).toContain('<redacted>');
  });

  it('glabPaginatedNdjson streams NDJSON objects and enforces maxObjects, maxTotalBytes and maxDurationMs hard limits', async () => {
    const h = makeHarness({ initialSteps: [{ ndjson: [{ i: 1 }, { i: 2 }, { i: 3 }, { i: 4 }] }] });
    const all: number[] = [];
    for await (const item of h.runner.glabPaginatedNdjson({ endpoint: 'projects/1/merge_requests' })) {
      all.push((item as { i: number }).i);
    }
    expect(all).toEqual([1, 2, 3, 4]);
    const pagArgv = h.readCalls()[0].argv;
    expect(pagArgv).toContain('--paginate');
    expect(pagArgv).toContain('--output');
    expect(pagArgv[pagArgv.indexOf('--output') + 1]).toBe('ndjson');

    // maxObjects = 3 -> yields 3 then aborts with GlabPaginationLimitError (process killed, no hang).
    const hObj = makeHarness({ initialSteps: [{ ndjson: [{ i: 1 }, { i: 2 }, { i: 3 }, { i: 4 }, { i: 5 }] }] });
    const got: number[] = [];
    let objErr: unknown;
    try {
      for await (const item of hObj.runner.glabPaginatedNdjson({ endpoint: 'items', maxObjects: 3 })) {
        got.push((item as { i: number }).i);
      }
    } catch (e) { objErr = e; }
    expect(got).toEqual([1, 2, 3]);
    expect(objErr).toBeInstanceOf(GlabPaginationLimitError);

    // maxTotalBytes small.
    const hBytes = makeHarness({ initialSteps: [{ ndjson: [{ big: 'x'.repeat(2000) }, { big: 'y'.repeat(2000) }] }] });
    await expect((async () => {
      for await (const _item of hBytes.runner.glabPaginatedNdjson({ endpoint: 'items', maxTotalBytes: 500 })) { /* consume */ }
    })()).rejects.toBeInstanceOf(GlabPaginationLimitError);

    // maxDurationMs small with hanging child.
    const hTime = makeHarness({ initialSteps: [{ hangMs: 10_000 }] });
    await expect((async () => {
      for await (const _item of hTime.runner.glabPaginatedNdjson({ endpoint: 'slow', maxDurationMs: 200 })) { /* consume */ }
    })()).rejects.toBeInstanceOf(GlabPaginationLimitError);
  }, 30_000);

  it('enforces per-hostname maxConcurrent=4 and token bucket refill with sleep', async () => {
    const h = makeHarness({
      initialSteps: [{ delayBeforeRespondMs: 90, json: { ok: true } }],
      runnerOpts: { maxConcurrent: 4, ratePerSecond: 10_000 },
    });
    await Promise.all(Array.from({ length: 12 }, (_, i) => h.runner.glabJson({ method: 'GET', endpoint: `projects/1/jobs/${i}` })));
    const calls = h.readCalls();
    expect(calls).toHaveLength(12);
    const withEnd = calls.map((c) => ({ ...c, endAt: c.endAt ?? c.startAt }));
    const events = withEnd.flatMap((c) => [{ t: c.startAt, d: 1 }, { t: c.endAt, d: -1 }]).sort((a, b) => (a.t - b.t) || (a.d - b.d));
    let running = 0;
    let maxRunning = 0;
    for (const ev of events) {
      running += ev.d;
      maxRunning = Math.max(maxRunning, running);
    }
    expect(maxRunning).toBeLessThanOrEqual(4);
    expect(maxRunning).toBeGreaterThanOrEqual(2);

    // Token bucket at 2 rps with initial burst 2: 5 calls must trigger refill sleeps.
    let tNow = 2_000_000;
    const bucketSleeps: number[] = [];
    const h2 = makeHarness({
      initialSteps: [{ json: { ok: 1 } }],
      runnerOpts: {
        ratePerSecond: 2,
        nowFn: () => tNow,
        sleepFn: async (ms: number) => { bucketSleeps.push(ms); tNow += ms; },
      },
    });
    for (let i = 0; i < 5; i++) await h2.runner.glabJson({ method: 'GET', endpoint: `rl/${i}` });
    expect(bucketSleeps.length).toBeGreaterThan(0);
  }, 30_000);

  it('top-level named functions glabJson / glabPaginatedNdjson / glabUpload work through default runner binding', async () => {
    const h = makeHarness({
      initialSteps: [
        { json: { ok: true, from: 'top-glabJson' } },
        { ndjson: [{ a: 1 }, { a: 2 }] },
        { json: { markdown: 'md-ok' } },
      ],
    });
    setDefaultGlabRunnerForTests(h.runner);
    const a = await topGlabJson<{ from: string }>({ method: 'GET', endpoint: 'x' });
    expect(a.from).toBe('top-glabJson');

    const items: unknown[] = [];
    for await (const row of topGlabPaginated({ endpoint: 'y' })) items.push(row);
    expect(items).toHaveLength(2);

    const file = path.join(h.dir, 'u.txt');
    fs.writeFileSync(file, 'hello');
    const up = await topGlabUpload<{ markdown: string }>({ projectPath: 1, filePath: file });
    expect(up.markdown).toBe('md-ok');
  });
});
