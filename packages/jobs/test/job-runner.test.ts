import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { JobRunner } from '../src/runner.js';
import { CommandOutputHub, type JobOutputBatch } from '../src/output-hub.js';
import { isGroupAlive, waitForGroupGone } from '../src/process-group.js';

const dirs: string[] = [];
const jobsCleanupPids: number[] = [];

function tempDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-job-test-'));
  dirs.push(d);
  return d;
}

afterEach(async () => {
  for (const pgid of jobsCleanupPids.splice(0)) {
    try {
      process.kill(-pgid, 'SIGKILL');
    } catch {}
  }
  while (dirs.length) {
    const d = dirs.pop()!;
    if (d.startsWith(os.tmpdir())) fs.rmSync(d, { recursive: true, force: true });
  }
});

describe('JobRunner process group timeout & cancel', () => {
  it('kills the whole process group on timeout for `sleep 30 & wait`', async () => {
    const dir = tempDir();
    const runner = new JobRunner({ spoolDir: path.join(dir, 'spool'), killGraceMs: 300 });
    const h = runner.start({
      id: 'job_timeout_group',
      kind: 'test',
      argv: ['/bin/sh', '-c', 'sleep 30 & wait'],
      cwd: dir,
      timeoutMs: 350,
    });

    const result = await h.done;
    if (result.pgid > 0) jobsCleanupPids.push(result.pgid);

    expect(result.timedOut).toBe(true);
    expect(result.status).toBe('timed_out');
    expect(result.durationMs).toBeLessThan(10_000);
    expect(result.exitCode === 0 ? false : true).toBe(true);

    const gone = await waitForGroupGone(result.pgid, 2000);
    expect(gone).toBe(true);
    expect(isGroupAlive(result.pgid)).toBe(false);

    // Cancelling an already-finished job is idempotent and non-destructive
    await h.cancel('late cancel');
    await h.cancel('late cancel 2');
    expect(await h.done).toEqual(result);
  });

  it('cancel() resolves only after old process group has exited', async () => {
    const dir = tempDir();
    const runner = new JobRunner({ spoolDir: path.join(dir, 'spool'), killGraceMs: 200 });
    const h = runner.start({
      id: 'job_explicit_cancel',
      kind: 'test',
      argv: [process.execPath, '-e', 'console.log("ready"); setInterval(() => {}, 500);'],
      cwd: dir,
      timeoutMs: 30_000,
    });

    const t0 = Date.now();
    await h.cancel('user requested cancel');
    const result = await h.done;
    jobsCleanupPids.push(result.pgid);

    expect(result.status).toBe('cancelled');
    expect(result.cancelled).toBe(true);
    expect(Date.now() - t0).toBeLessThan(5000);
    expect(await waitForGroupGone(result.pgid, 2000)).toBe(true);
  });

  it('strips ambient secrets from child env unless explicitly provided', async () => {
    const dir = tempDir();
    const prev = process.env.OPENAI_API_KEY;
    process.env.OPENAI_API_KEY = 'sk-test-ambient-should-strip';
    try {
      const runner = new JobRunner({ spoolDir: path.join(dir, 'spool') });
      const r = await runner.start({
        id: 'job_env_strip',
        kind: 'test',
        argv: [process.execPath, '-e', 'process.stdout.write(String(process.env.OPENAI_API_KEY || "ABSENT"))'],
        cwd: dir,
        timeoutMs: 10_000,
      }).done;
      expect(r.status).toBe('succeeded');
      expect(r.tail.stdout).toBe('ABSENT');
    } finally {
      if (prev === undefined) delete process.env.OPENAI_API_KEY;
      else process.env.OPENAI_API_KEY = prev;
    }
  });
});

describe('50MB output bounded memory and exit code fidelity', () => {
  it('writes 50MB stdout to spool with exact byte/sha256 accounting and bounded memory', async () => {
    const dir = tempDir();
    const runner = new JobRunner({ spoolDir: path.join(dir, 'spool') });
    // 800 chunks * 64KB = 50 MiB (52,428,800 bytes)
    const script = `
      const b = Buffer.alloc(65536, 97);
      let i = 0;
      function writeMore() {
        while (i < 800) {
          if (!process.stdout.write(b)) { process.stdout.once('drain', writeMore); i++; return; }
          i++;
        }
        process.exit(7);
      }
      writeMore();
    `;

    if (global.gc) global.gc();
    const rssBefore = process.memoryUsage().rss;
    let peakRss = rssBefore;

    const handle = runner.start({
      id: 'job_50mb',
      kind: 'bench',
      argv: [process.execPath, '-e', script],
      cwd: dir,
      timeoutMs: 30_000,
      maxInlineBytes: 4096,
    });

    const sampler = setInterval(() => {
      const cur = process.memoryUsage().rss;
      if (cur > peakRss) peakRss = cur;
    }, 20);
    const res = await handle.done;
    clearInterval(sampler);

    expect(res.exitCode).toBe(7);
    expect(res.status).toBe('failed');
    expect(res.tail.stdoutBytes).toBe(50 * 1024 * 1024);
    expect(res.tail.truncated).toBe(true);
    expect(res.tail.stdout.length).toBeLessThanOrEqual(4096);

    const stat = fs.statSync(res.spoolPaths.stdout);
    expect(stat.size).toBe(50 * 1024 * 1024);
    const onDisk = fs.readFileSync(res.spoolPaths.stdout);
    expect(onDisk.length).toBe(50 * 1024 * 1024);
    expect(res.stdoutSha256).toHaveLength(64);
    // In-memory RSS growth far below 50MB*2 buffering (bounded by ~150MB conservative ceiling incl test readFile)
    const rssGrowthMb = (peakRss - rssBefore) / (1024 * 1024);
    expect(rssGrowthMb).toBeLessThan(120);
  }, 30_000);
});

describe('CommandOutputHub slow subscriber gap & non-blocking job completion', () => {
  it('slow subscriber receives gap=true without blocking Job done; unsubscribed hub buffers nothing', async () => {
    const dir = tempDir();
    const hub = new CommandOutputHub({ flushIntervalMs: 15, maxQueuedBatchesPerSubscriber: 2 });
    const runner = new JobRunner({ spoolDir: path.join(dir, 'spool'), hub });

    // Job publishing directly into hub while slow subscriber is blocked
    hub.publish('no_sub_job', 'unused payload for nobody');
    expect(hub.metrics('no_sub_job').coalescedBytes).toBe(0);
    expect(hub.metrics('no_sub_job').subscribers).toBe(0);

    let releaseGate!: () => void;
    const gate = new Promise<void>((resolve) => {
      releaseGate = resolve;
    });
    const receivedBySlow: JobOutputBatch[] = [];
    const receivedByFast: JobOutputBatch[] = [];
    let slowCalls = 0;

    hub.subscribe('shared-job', async (batch) => {
      slowCalls++;
      receivedBySlow.push(batch);
      if (slowCalls === 1) await gate; // block first delivery until we choose to release
    });
    hub.subscribe('shared-job', (batch) => {
      receivedByFast.push(batch);
    });

    // Emit enough bursts & flushes to overflow slow subscriber queue (maxQueue=2)
    for (let i = 0; i < 30; i++) {
      hub.publish('shared-job', `chunk-${i}-${'x'.repeat(64)}\n`, 'stdout');
      hub.flushNow('shared-job', false);
      await new Promise((r) => setTimeout(r, 5));
    }

    // Run a real fast job that doesn't care about slow subscriber and finishes on its own
    const jobDoneStart = Date.now();
    const jobRes = await runner.start({
      id: 'shared-job',
      kind: 'test',
      argv: [process.execPath, '-e', 'console.log("independent job done");'],
      cwd: dir,
      timeoutMs: 10_000,
    }).done;

    expect(jobRes.status).toBe('succeeded');
    expect(Date.now() - jobDoneStart).toBeLessThan(5000);
    // Slow gate still not released -> job finished without waiting for slow subscriber!
    expect(receivedByFast.length).toBeGreaterThan(0);

    // Now release slow gate and let hub drain queued deliveries
    releaseGate();
    await hub.complete('shared-job');

    expect(receivedBySlow.some((b) => b.gap === true)).toBe(true);
    expect(receivedBySlow.some((b) => b.gap === true && b.droppedBatches > 0)).toBe(true);
    expect(hub.subscriberCount('shared-job')).toBe(0);
  });
});
