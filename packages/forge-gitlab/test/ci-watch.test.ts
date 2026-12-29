import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { normalizeCiStatus, isInfraFailureReason } from '../src/ci-normalize.js';
import {
  CiPoller,
  FakeClock,
  evaluatePipelineGate,
  extractTraceTail,
  readFileTailSync,
} from '../src/ci-watch.js';

const TMP_PREFIX = 'wb-cir1-test-';
const tmpDirs: string[] = [];

afterEach(() => {
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    if (fs.existsSync(d)) {
      const real = fs.realpathSync(d);
      if (real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep) && path.basename(real).startsWith(TMP_PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    }
  }
});

describe('M4-CIR-01 CI normalization and gate evaluation', () => {
  it('normalizes GitLab statuses into contract enum with blocking flags and allow_failure handling', () => {
    expect(normalizeCiStatus('created')).toEqual({ normalized: 'queued', blocking: true });
    expect(normalizeCiStatus('pending')).toEqual({ normalized: 'queued', blocking: true });
    expect(normalizeCiStatus('preparing')).toEqual({ normalized: 'running', blocking: true });
    expect(normalizeCiStatus('scheduled')).toEqual({ normalized: 'queued', blocking: true });
    expect(normalizeCiStatus('running')).toEqual({ normalized: 'running', blocking: true });
    expect(normalizeCiStatus('success')).toEqual({ normalized: 'passed', blocking: false });
    expect(normalizeCiStatus('failed')).toEqual({ normalized: 'failed', blocking: true });
    expect(normalizeCiStatus('failed', { allowFailure: true })).toEqual({ normalized: 'failed', blocking: false });
    expect(normalizeCiStatus('canceled')).toEqual({ normalized: 'canceled', blocking: true });
    expect(normalizeCiStatus('skipped')).toEqual({ normalized: 'skipped', blocking: false });
    expect(normalizeCiStatus('manual')).toEqual({ normalized: 'manual_blocked', blocking: false });
    expect(normalizeCiStatus('manual', { required: true })).toEqual({ normalized: 'manual_blocked', blocking: true });
    expect(normalizeCiStatus('pending', { runnerAssigned: false })).toEqual({ normalized: 'infra_waiting', blocking: true });
    expect(normalizeCiStatus('stuck')).toEqual({ normalized: 'infra_waiting', blocking: true });
    expect(isInfraFailureReason('runner_system_failure')).toBe(true);
  });

  it('never passes an old successful pipeline when expectedHeadSha differs', () => {
    const verdict = evaluatePipelineGate({
      pipeline: { id: 11, sha: 'old-commit', status: 'success' },
      jobs: [{ id: 1, name: 'build', status: 'success' }],
      expectedHeadSha: 'new-commit',
    });
    expect(verdict.decision).toBe('stale_sha');
    expect(verdict.pass).toBe(false);
    expect(verdict.staleSha).toBe(true);
  });

  it('records allow_failure failures in nonBlockingFailures and optional manual jobs in unexecutedManualJobs', () => {
    const verdict = evaluatePipelineGate({
      pipeline: { id: 12, sha: 'head-1', status: 'success' },
      expectedHeadSha: 'head-1',
      requiredJobNames: ['build', 'test'],
      jobs: [
        { id: 1, name: 'build', status: 'success' },
        { id: 2, name: 'test', status: 'success' },
        { id: 3, name: 'lint-optional', status: 'failed', allow_failure: true },
        { id: 4, name: 'manual-deploy', status: 'manual' },
      ],
    });
    expect(verdict.decision).toBe('pass');
    expect(verdict.outcome).toBe('ci_green');
    expect(verdict.nonBlockingFailures).toHaveLength(1);
    expect(verdict.nonBlockingFailures[0].name).toBe('lint-optional');
    expect(verdict.unexecutedManualJobs.map((j) => j.name)).toEqual(['manual-deploy']);
    expect(verdict.unexecutedManualJobNames).toEqual(['manual-deploy']);
  });

  it('blocks required manual jobs and distinguishes code failures from infra failures and missing required jobs', () => {
    const manualReq = evaluatePipelineGate({
      pipeline: { id: 13, sha: 'h', status: 'manual' },
      expectedHeadSha: 'h',
      requiredJobNames: ['build', 'approve'],
      jobs: [
        { id: 1, name: 'build', status: 'success' },
        { id: 2, name: 'approve', status: 'manual' },
      ],
    });
    expect(manualReq.decision).toBe('pending');
    expect(manualReq.requiredManualPendingJobs.map((j) => j.name)).toEqual(['approve']);

    const codeFail = evaluatePipelineGate({
      pipeline: { id: 14, sha: 'h', status: 'failed' },
      expectedHeadSha: 'h',
      jobs: [{ id: 1, name: 'unit', status: 'failed', failure_reason: 'script_failure' }],
    });
    expect(codeFail.decision).toBe('fail');
    expect(codeFail.outcome).toBe('ci_code_fail');

    const infraFail = evaluatePipelineGate({
      pipeline: { id: 15, sha: 'h', status: 'failed' },
      expectedHeadSha: 'h',
      jobs: [{ id: 1, name: 'ios-build', status: 'failed', failure_reason: 'runner_system_failure' }],
    });
    expect(infraFail.decision).toBe('fail');
    expect(infraFail.outcome).toBe('ci_infra_fail');

    const missing = evaluatePipelineGate({
      pipeline: { id: 16, sha: 'h', status: 'running' },
      expectedHeadSha: 'h',
      requiredJobNames: ['build', 'ios-verify'],
      jobs: [{ id: 1, name: 'build', status: 'success' }],
    });
    expect(missing.decision).toBe('pending');
    expect(missing.missingRequiredJobs).toEqual(['ios-verify']);
  });
});

describe('M4-CIR-01 CiPoller with FakeClock', () => {
  it('polls stale head_pipeline cache as stale_sha/waiting and only settles green on exact headSha', async () => {
    const clock = new FakeClock(0);
    let currentPipeline: { id: number; sha: string; status: string } | null = { id: 1, sha: 'old-sha', status: 'success' };
    const poller = new CiPoller({
      expectedHeadSha: 'new-sha',
      nowFn: () => clock.now(),
      sleepFn: clock.sleep,
      fetchPipeline: async (sha) => {
        if (currentPipeline && currentPipeline.sha === sha) return currentPipeline;
        return currentPipeline;
      },
      fetchJobs: async () => [{ id: 10, name: 'test', status: 'success' }],
    });

    const r1 = await poller.tick();
    expect(r1.state).toBe('stale_sha');
    if (r1.state === 'stale_sha') {
      expect(r1.observedSha).toBe('old-sha');
      expect(r1.expectedHeadSha).toBe('new-sha');
      expect(r1.wakeAfterMs).toBe(30_000);
    }

    currentPipeline = null;
    const r2 = await poller.tick();
    expect(r2.state).toBe('waiting');
    if (r2.state === 'waiting') {
      expect(r2.reason).toBe('no_pipeline');
      expect(r2.wakeAfterMs).toBe(30_000);
    }

    currentPipeline = { id: 2, sha: 'new-sha', status: 'running' };
    const r3 = await poller.tick();
    expect(r3.state).toBe('waiting');
    if (r3.state === 'waiting') expect(r3.wakeAfterMs).toBe(20_000);

    currentPipeline = { id: 2, sha: 'new-sha', status: 'success' };
    const r4 = await poller.tick();
    expect(r4.state).toBe('settled');
    if (r4.state === 'settled') {
      expect(r4.outcome).toBe('ci_green');
      expect(r4.verdict).toBe('ci_green');
      expect(r4.failedJobIds).toEqual([]);
      expect(r4.pipelineSha).toBe('new-sha');
    }
    expect(clock.sleeps.length).toBe(0);
  });

  it('treats poll network timeouts as transient waiting with exponential backoff capped at 5min and never changes pipeline verdict', async () => {
    const clock = new FakeClock(1000);
    let failCount = 4;
    let timeoutMsCalls = 0;
    const poller = new CiPoller({
      expectedHeadSha: 'head-a',
      nowFn: () => clock.now(),
      sleepFn: clock.sleep,
      maxBackoffMs: 300_000,
      fetchPipeline: async () => {
        timeoutMsCalls += 1;
        if (failCount > 0) {
          failCount -= 1;
          throw new Error('glab api GET projects/1/pipelines timed out (ETIMEDOUT)');
        }
        return { id: 5, sha: 'head-a', status: 'running' };
      },
      fetchJobs: async () => [{ id: 1, name: 'build', status: 'running' }],
    });

    const intervals: number[] = [];
    for (let i = 0; i < 4; i += 1) {
      const r = await poller.tick();
      expect(r.state).toBe('waiting');
      if (r.state === 'waiting') {
        expect(r.reason).toBe('retrying_error');
        expect(r.consecutiveErrors).toBe(i + 1);
        intervals.push(r.wakeAfterMs);
        await clock.sleep(r.wakeAfterMs);
      }
    }
    expect(intervals[0]).toBe(60_000);
    expect(intervals[1]).toBe(120_000);
    expect(intervals[2]).toBe(240_000);
    expect(intervals[3]).toBe(300_000);

    const recovered = await poller.tick();
    expect(recovered.state).toBe('waiting');
    if (recovered.state === 'waiting') {
      expect(recovered.reason).toBe('running');
      expect(recovered.wakeAfterMs).toBe(20_000);
    }
    expect(timeoutMsCalls).toBe(5);
  });

  it('supports run() with injected sleepFn advancing FakeClock through backoff to settle failure with trace summary', async () => {
    const clock = new FakeClock();
    let polls = 0;
    const poller = new CiPoller({
      headSha: 'h-9',
      timeoutMs: 10 * 60_000,
      nowFn: () => clock.now(),
      sleepFn: clock.sleep,
      fetchPipeline: async () => {
        polls += 1;
        return polls < 3 ? { id: 77, sha: 'h-9', status: 'running' } : { id: 77, sha: 'h-9', status: 'failed' };
      },
      fetchJobs: async () => (polls < 3 ? [{ id: 1, name: 'test', status: 'running' }] : [{ id: 1, name: 'test', status: 'failed', failure_reason: 'script_failure' }]),
      fetchTraceText: async () => `${Array.from({ length: 200 }, (_, i) => `ok line ${i}`).join('\n')}\nFAIL src/x.test.ts AssertionError expected 1 got 2\n`,
    });
    const res = await poller.run({ maxTicks: 10 });
    expect(res.state).toBe('settled');
    if (res.state === 'settled') {
      expect(res.outcome).toBe('ci_code_fail');
      expect(res.failedJobIds).toEqual([1]);
      expect(res.traceSummary).toContain('AssertionError');
      expect(Buffer.byteLength(res.traceSummary ?? '', 'utf8')).toBeLessThanOrEqual(4096);
    }
    expect(clock.sleeps.length).toBe(2);
  });
});

describe('M4-CIR-01 trace tail extraction', () => {
  it('streams last N KB from large trace file and caps summary to <=4KB', () => {
    const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
    tmpDirs.push(d);
    const file = path.join(d, 'trace.log');
    const filler = 'normal log line without keywords padding padding padding\n';
    const big = filler.repeat(20_000) + 'Error: boom at end\n'.repeat(500);
    fs.writeFileSync(file, big);
    const total = Buffer.byteLength(big, 'utf8');
    const r = extractTraceTail({ traceFilePath: file, maxRawBytes: 64 * 1024, summaryMaxBytes: 4096 });
    expect(r.totalBytes).toBe(total);
    expect(r.truncated).toBe(true);
    expect(Buffer.byteLength(r.rawTail, 'utf8')).toBeLessThanOrEqual(64 * 1024);
    expect(r.summary).toContain('Error: boom at end');
    expect(Buffer.byteLength(r.summary, 'utf8')).toBeLessThanOrEqual(4096);
    const tailOnly = readFileTailSync(file, 128);
    expect(tailOnly.totalBytes).toBe(total);
    expect(tailOnly.text.endsWith('Error: boom at end\n')).toBe(true);
  });
});
