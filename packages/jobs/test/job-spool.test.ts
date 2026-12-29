import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawn, execFileSync } from 'node:child_process';
import { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { JobRunner, readProcessStartToken, verifyProcessStartToken, signalProcessIfStartTokenMatches } from '../src/runner.js';
import { SpoolStreamWriter, SpoolWriter } from '../src/spool-writer.js';
import type { SpoolCasSink } from '../src/spool-writer.js';
import { ThrottledOutputHub } from '../src/throttled-hub.js';
import type { ThrottledOutputBatch } from '../src/throttled-hub.js';
import { TreeTracker } from '../src/tree-tracker.js';

const tempDirs: string[] = [];
const cleanupPgids: number[] = [];
const dbs: DatabaseSync[] = [];
const hubs: ThrottledOutputHub[] = [];

afterEach(async () => {
  for (const h of hubs.splice(0)) h.dispose();
  while (dbs.length > 0) {
    try { dbs.pop()!.close(); } catch { /* already closed */ }
  }
  for (const pgid of cleanupPgids.splice(0)) {
    try { process.kill(-pgid, 'SIGKILL'); } catch { /* gone */ }
  }
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (tempDirs.length > 0) {
    const d = tempDirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-job-spool-')) {
      fs.rmSync(real, { recursive: true, force: true });
    }
  }
});

function tempDir(): string {
  const raw = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-job-spool-'));
  tempDirs.push(raw);
  return raw;
}

function makeFsCasSink(casRoot: string): { sink: SpoolCasSink; hashes: Set<string>; readBackSha: (sha: string) => Promise<string> } {
  fs.mkdirSync(casRoot, { recursive: true, mode: 0o700 });
  const hashes = new Set<string>();
  const sink: SpoolCasSink = {
    async putStream(source, _opts) {
      const tmp = path.join(casRoot, `.tmp-${crypto.randomUUID()}`);
      const fd = fs.openSync(tmp, 'wx', 0o600);
      const hash = crypto.createHash('sha256');
      let bytes = 0;
      try {
        for await (const chunk of source as AsyncIterable<Uint8Array | string>) {
          const b = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk as Uint8Array);
          hash.update(b);
          bytes += b.length;
          fs.writeSync(fd, b);
        }
        fs.closeSync(fd);
      } catch (e) {
        try { fs.closeSync(fd); } catch { /* ignore */ }
        try { fs.unlinkSync(tmp); } catch { /* ignore */ }
        throw e;
      }
      const sha = hash.digest('hex');
      const dst = path.join(casRoot, sha);
      if (fs.existsSync(dst)) fs.unlinkSync(tmp);
      else fs.renameSync(tmp, dst);
      hashes.add(sha);
      return { sha256: sha, bytes };
    },
  };
  const readBackSha = (sha: string): Promise<string> =>
    new Promise((resolve, reject) => {
      const s = fs.createReadStream(path.join(casRoot, sha), { highWaterMark: 64 * 1024 });
      const h = crypto.createHash('sha256');
      s.on('data', (c) => h.update(c));
      s.once('error', reject);
      s.once('end', () => resolve(h.digest('hex')));
    });
  return { sink, hashes, readBackSha };
}

function sha256OfFile(filePath: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const s = fs.createReadStream(filePath, { highWaterMark: 64 * 1024 });
    const h = crypto.createHash('sha256');
    s.on('data', (c) => h.update(c));
    s.once('error', reject);
    s.once('end', () => resolve(h.digest('hex')));
  });
}

describe('SpoolStreamWriter & SpoolWriter', () => {
  it('writes bounded head/tail windows, exact byte count and sha256, then streams into CAS', async () => {
    const dir = tempDir();
    const { sink } = makeFsCasSink(path.join(dir, 'cas'));
    const w = new SpoolStreamWriter(path.join(dir, 'out.log'), { headWindowBytes: 1024, tailWindowBytes: 2048 });
    const chunk = Buffer.from('abcdefghij'.repeat(100), 'utf8'); // 1000 bytes
    for (let i = 0; i < 20; i++) w.write(chunk); // 20,000 bytes
    const sum = await w.uploadToCas(sink);
    expect(sum.bytes).toBe(20_000);
    expect(sum.truncated).toBe(true);
    expect(sum.casSha256).toBe(sum.sha256);
    expect(sum.casBytes).toBe(20_000);
    expect(w.headBuffer().toString('utf8')).toBe('abcdefghij'.repeat(102) + 'abcd');

    const win = SpoolStreamWriter.readHeadTailWindow(sum.path, 512);
    expect(win.head.length).toBe(512);
    expect(win.tail.length).toBe(512);
    expect(win.head.toString('utf8')).toBe('abcdefghij'.repeat(51) + 'ab');
    expect(win.truncated).toBe(true);

    const dual = new SpoolWriter({ stdoutPath: path.join(dir, 'd.out'), stderrPath: path.join(dir, 'd.err') });
    dual.writeStdout('hello out');
    dual.writeStderr('hello err');
    const dres = await dual.uploadToCas(sink);
    expect(dres.stdout.casSha256).toBe(dres.stdout.sha256);
    expect(dres.stderr.casSha256).toBe(dres.stderr.sha256);
  });
});

describe('ThrottledOutputHub (40ms default window, latest ring, non-blocking)', () => {
  it('coalesces bursts inside the default 40ms window and preserves fast subscriber stream order', async () => {
    const hub = new ThrottledOutputHub();
    hubs.push(hub);
    const batches: ThrottledOutputBatch[] = [];
    hub.subscribe('j1', (b) => { batches.push(b); });
    for (let i = 0; i < 50; i++) hub.publish('j1', `part${i}|`, 'stdout');
    expect(batches.length).toBe(0);
    await new Promise((r) => setTimeout(r, 90));
    expect(batches.length).toBeLessThan(50);
    expect(batches.map((b) => b.text).join('')).toBe(Array.from({ length: 50 }, (_, i) => `part${i}|`).join(''));
  });

  it('slow subscriber only keeps latest bounded window with droppedBytes/gap and never blocks publisher or complete()', async () => {
    const hub = new ThrottledOutputHub({ throttleMs: 10, maxSubscriberPendingBytes: 4096 });
    hubs.push(hub);
    let releaseFirst!: () => void;
    const firstGate = new Promise<void>((r) => { releaseFirst = r; });
    let calls = 0;
    const batches: ThrottledOutputBatch[] = [];
    hub.subscribe('slowjob', async (b) => {
      calls += 1;
      batches.push(b);
      if (calls === 1) await firstGate;
    });

    const t0 = Date.now();
    for (let i = 0; i < 400; i++) {
      hub.publish('slowjob', `line-${i}-` + 'x'.repeat(400) + '\n', 'stdout');
      hub.flushNow('slowjob', false);
      await new Promise((r) => setTimeout(r, 2));
    }
    expect(Date.now() - t0).toBeLessThan(3000);
    const m = hub.metrics('slowjob');
    expect(m.subscribers).toBe(1);
    expect(m.droppedBytes).toBeGreaterThan(0);

    await hub.complete('slowjob');
    expect(hub.subscriberCount('slowjob')).toBe(0);
    releaseFirst();
    await new Promise((r) => setTimeout(r, 30));
    expect(batches.length).toBeGreaterThanOrEqual(1);
  });

  it('JobRunner with blocked slow ThrottledOutputHub keeps draining child stdout without deadlock', async () => {
    const dir = tempDir();
    const hub = new ThrottledOutputHub({ throttleMs: 10, maxSubscriberPendingBytes: 8192 });
    hubs.push(hub);
    let release!: () => void;
    const gate = new Promise<void>((r) => { release = r; });
    let first = true;
    hub.subscribe('throttle-job', async () => {
      if (first) { first = false; await gate; }
    });

    const runner = new JobRunner({ spoolDir: path.join(dir, 'spool'), hub: hub as never, killGraceMs: 200 });
    const res = await runner.start({
      id: 'throttle-job',
      kind: 'test',
      argv: [process.execPath, '-e', 'process.stdout.write(Buffer.alloc(4 * 1024 * 1024, 65));'],
      cwd: dir,
      timeoutMs: 10_000,
    }).done;
    release();
    expect(res.status).toBe('succeeded');
    expect(res.stdoutBytes).toBe(4 * 1024 * 1024);
    expect(fs.statSync(res.spoolPaths.stdout).size).toBe(4 * 1024 * 1024);
  });
});

describe('process_start_token PID reuse protection & ManagedProcessPort', () => {
  it('reads real POSIX process start token and refuses to signal PID when token mismatches', async () => {
    const dir = tempDir();
    const victim = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000);'], { cwd: dir, stdio: 'ignore' });
    try {
      await new Promise((r) => setTimeout(r, 200));
      const pid = victim.pid!;
      const token = readProcessStartToken(pid);
      expect(token).toBeTruthy();
      expect(verifyProcessStartToken(pid, token!)).toBe(true);
      expect(verifyProcessStartToken(pid, `${pid}:Mon Jan  1 00:00:00 2001`)).toBe(false);

      const fakeOldToken = `${pid}:Mon Jan  1 00:00:00 2001`;
      const r1 = signalProcessIfStartTokenMatches({ pid, pgid: pid, processStartToken: fakeOldToken, signal: 'SIGKILL' });
      expect(r1.signalled).toBe(false);
      expect(r1.reason).toBe('start_token_mismatch');

      const runner = new JobRunner({ spoolDir: path.join(dir, 'spool') });
      const r2 = runner.killByPidWithToken({ pid, pgid: pid, processStartToken: fakeOldToken, signal: 'SIGKILL' });
      expect(r2.signalled).toBe(false);
      expect(victim.exitCode).toBeNull();
      expect(() => process.kill(pid, 0)).not.toThrow();
    } finally {
      if (victim.exitCode === null) victim.kill('SIGKILL');
    }
  });

  it('ManagedProcessPort callbacks persist process_start_token to managed_processes without importing storage', async () => {
    const dir = tempDir();
    const db = new DatabaseSync(path.join(dir, 'jobs.db'));
    dbs.push(db);
    db.exec(`CREATE TABLE managed_processes (
      id TEXT PRIMARY KEY, pid INTEGER NOT NULL, pgid INTEGER NOT NULL, process_start_token TEXT NOT NULL,
      kind TEXT NOT NULL, cwd TEXT NOT NULL, argv_json TEXT NOT NULL,
      owner_task_id TEXT, owner_job_id TEXT, owner_binding_id TEXT,
      status TEXT NOT NULL, created_at INTEGER NOT NULL, ended_at INTEGER
    );`);
    const ins = db.prepare('INSERT INTO managed_processes (id, pid, pgid, process_start_token, kind, cwd, argv_json, owner_task_id, owner_job_id, status, created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)');
    const upd = db.prepare('UPDATE managed_processes SET status=?, ended_at=? WHERE id=?');

    const runner = new JobRunner({
      spoolDir: path.join(dir, 'spool'),
      managedProcesses: {
        register: (rec) => {
          ins.run(rec.id, rec.pid, rec.pgid, rec.processStartToken, rec.kind, rec.cwd, JSON.stringify(rec.argv), rec.ownerTaskId ?? null, rec.ownerJobId, rec.status, rec.startedAt);
        },
        markExited: (id, info) => {
          upd.run(info.status, info.endedAt, id);
        },
      },
    });
    const res = await runner.start({
      id: 'mp-job-1',
      kind: 'unit-test',
      argv: ['/bin/sh', '-c', 'echo managed-ok'],
      cwd: dir,
      timeoutMs: 5000,
      ownerTaskId: 'task_1',
    }).done;
    expect(res.status).toBe('succeeded');
    await new Promise((r) => setTimeout(r, 50));
    const rows = db.prepare('SELECT * FROM managed_processes').all() as Array<{ id: string; process_start_token: string; ended_at: number | null; status: string; owner_task_id: string }>;
    expect(rows.length).toBe(1);
    expect(rows[0].process_start_token.length).toBeGreaterThan(5);
    expect(rows[0].owner_task_id).toBe('task_1');
    expect(rows[0].ended_at).not.toBeNull();
  });
});

describe('TreeTracker metadata snapshots around jobs', () => {
  it('detects working tree changes without computing full git tree OID and skips when unchanged', async () => {
    const dir = tempDir();
    execFileSync('git', ['init', '-q', dir]);
    execFileSync('git', ['-C', dir, 'config', 'user.email', 't@t'], { stdio: 'ignore' });
    execFileSync('git', ['-C', dir, 'config', 'user.name', 't'], { stdio: 'ignore' });
    const repoDir = path.join(dir, 'repo');
    fs.mkdirSync(repoDir);
    execFileSync('git', ['init', '-q', repoDir]);
    execFileSync('git', ['-C', repoDir, 'config', 'user.email', 't@t'], { stdio: 'ignore' });
    execFileSync('git', ['-C', repoDir, 'config', 'user.name', 't'], { stdio: 'ignore' });
    fs.writeFileSync(path.join(repoDir, 'a.txt'), 'one\n');
    execFileSync('git', ['-C', repoDir, 'add', 'a.txt'], { stdio: 'ignore' });
    execFileSync('git', ['-C', repoDir, 'commit', '-qm', 'init'], { stdio: 'ignore' });

    const tracker = new TreeTracker();
    const before = tracker.before(repoDir);
    const runner = new JobRunner({ spoolDir: path.join(dir, 'spool-outside') });
    const res1 = await runner.start({ id: 'noop-job', kind: 'test', argv: ['/bin/sh', '-c', 'true'], cwd: repoDir, timeoutMs: 5000 }).done;
    expect(res1.status).toBe('succeeded');
    const same = tracker.after(before, repoDir);
    expect(same.changed).toBe(false);
    expect(same.shouldRecomputeTreeHash).toBe(false);

    await runner.start({ id: 'mutate-job', kind: 'test', argv: ['/bin/sh', '-c', 'printf changed >> a.txt; echo untracked > new.txt'], cwd: repoDir, timeoutMs: 5000 }).done;
    const diff = tracker.after(before, repoDir);
    expect(diff.changed).toBe(true);
    expect(diff.shouldRecomputeTreeHash).toBe(true);
    expect(fs.existsSync(path.join(repoDir, '.git', 'index.lock'))).toBe(false);
  });
});

describe('JobRunner 200MB spool streaming, CAS integrity and cancel handle closure', () => {
  it('streams 200MB stdout with main-process heap growth <20MB and CAS full readback', async () => {
    const dir = tempDir();
    const { sink, readBackSha } = makeFsCasSink(path.join(dir, 'cas'));
    const runner = new JobRunner({ spoolDir: path.join(dir, 'spool'), cas: sink });

    const script = `
      const total = 200 * 1024 * 1024;
      const chunk = Buffer.alloc(65536);
      for (let i = 0; i < chunk.length; i++) chunk[i] = 97 + (i % 23);
      let written = 0;
      function pump() {
        while (written < total) {
          const ok = process.stdout.write(chunk);
          written += chunk.length;
          if (!ok) { process.stdout.once('drain', pump); return; }
        }
      }
      pump();
    `;

    const gc = (globalThis as { gc?: () => void }).gc;
    if (gc) gc();
    const heapBefore = process.memoryUsage().heapUsed;
    let peakHeap = heapBefore;

    const handle = runner.start({
      id: 'job_200mb',
      kind: 'bench',
      argv: [process.execPath, '-e', script],
      cwd: dir,
      timeoutMs: 60_000,
      maxInlineBytes: 8192,
    });
    const sampler = setInterval(() => {
      const h = process.memoryUsage().heapUsed;
      if (h > peakHeap) peakHeap = h;
    }, 25);
    const res = await handle.done;
    clearInterval(sampler);
    if (gc) gc();
    const heapAfter = process.memoryUsage().heapUsed;

    expect(res.status).toBe('succeeded');
    expect(res.exitCode).toBe(0);
    expect(res.stdoutBytes).toBe(200 * 1024 * 1024);
    expect(res.truncated).toBe(true);
    expect(res.headTailSummary.length).toBeLessThan(8192);
    expect(JSON.stringify(res).length).toBeLessThan(200_000);
    expect(res.stdoutSha256).toMatch(/^[0-9a-f]{64}$/);
    expect(res.casArtifacts?.stdout?.sha256).toBe(res.stdoutSha256);
    expect(res.casArtifacts?.stdout?.bytes).toBe(200 * 1024 * 1024);

    expect(fs.statSync(res.spoolPaths.stdout).size).toBe(200 * 1024 * 1024);
    expect(await sha256OfFile(res.spoolPaths.stdout)).toBe(res.stdoutSha256);
    expect(await readBackSha(res.stdoutSha256)).toBe(res.stdoutSha256);

    const deltaMb = (Math.max(heapAfter, peakHeap) - heapBefore) / (1024 * 1024);
    expect(deltaMb).toBeLessThan(20);
  }, 60_000);

  it('cancel closes all spool file descriptors and makes complete spool readable from CAS', async () => {
    const dir = tempDir();
    const { sink, readBackSha } = makeFsCasSink(path.join(dir, 'cas'));
    const runner = new JobRunner({ spoolDir: path.join(dir, 'spool'), cas: sink, killGraceMs: 200 });

    const handle = runner.start({
      id: 'job_cancel_cas',
      kind: 'test',
      argv: [process.execPath, '-e', 'const b=Buffer.alloc(32768, 98); const t=setInterval(()=>{process.stdout.write(b)},5); process.stdout.write(b);'],
      cwd: dir,
      timeoutMs: 20_000,
    });

    await new Promise((r) => setTimeout(r, 180));
    await handle.cancel('cancel and verify CAS');
    const res = await handle.done;
    if (res.pgid > 0) cleanupPgids.push(res.pgid);

    expect(res.status).toBe('cancelled');
    expect(res.stdoutBytes).toBeGreaterThan(0);
    expect(res.casArtifacts?.stdout?.sha256).toBe(res.stdoutSha256);
    expect(await sha256OfFile(res.spoolPaths.stdout)).toBe(res.stdoutSha256);
    expect(await readBackSha(res.stdoutSha256)).toBe(res.stdoutSha256);
    // Files closed and rename/unlink-safe on POSIX.
    fs.renameSync(res.spoolPaths.stdout, res.spoolPaths.stdout + '.closed-check');
    fs.renameSync(res.spoolPaths.stdout + '.closed-check', res.spoolPaths.stdout);
  }, 30_000);
});
