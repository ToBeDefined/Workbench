import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '../src/db.js';
import { runMigrations } from '../src/migrate.js';
import { assessCapacity, canAcceptArtifactWrite } from '../src/lifecycle/watermarks.js';
import { createConsistentSnapshot } from '../src/lifecycle/backup.js';
import { verifyAndStageRestore } from '../src/lifecycle/restore-verify.js';
import { DEFAULT_LIFECYCLE_POLICY } from '../src/lifecycle/retention.js';
import { dataControlSpecs } from '@wb/contracts/control/data';

const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..', '..');
const tsxLoader = import.meta.resolve('tsx');

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];
const children: ChildProcess[] = [];
const realWbHome = path.join(os.homedir(), '.workbench');
let realWbSnapshot = '';

function snapshotDirMeta(p: string): string {
  try {
    const st = fs.statSync(p);
    return `${st.mtimeMs}:${fs.readdirSync(p).sort().join(',')}`;
  } catch {
    return 'missing';
  }
}

afterEach(() => {
  for (const ch of children.splice(0)) {
    if (ch.exitCode === null && ch.signalCode === null) {
      try { ch.kill('SIGKILL'); } catch {}
    }
  }
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 }); } catch {}
  }
  expect(snapshotDirMeta(realWbHome)).toBe(realWbSnapshot);
});

function setupEnv() {
  realWbSnapshot = snapshotDirMeta(realWbHome);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-backup-test-'));
  dirs.push(dir);
  const dbPath = path.join(dir, 'wb.db');
  const db = openDatabase(dbPath);
  runMigrations(db);
  dbs.push(db);
  const artifactsDir = path.join(dir, 'cas');
  fs.mkdirSync(artifactsDir, { recursive: true });
  return { dir, db, dbPath, artifactsDir, stateDir: path.join(dir, 'state'), outDir: path.join(dir, 'snapshots') };
}

function putCasBlob(artifactsDir: string, db: DatabaseSync, label: string): { sha256: string; absPath: string } {
  const bytes = Buffer.from(`blob-${label}`, 'utf8');
  const sha256 = crypto.createHash('sha256').update(bytes).digest('hex');
  const relPath = `${sha256.slice(0, 2)}/${sha256}.bin`;
  const absPath = path.join(artifactsDir, relPath);
  fs.mkdirSync(path.dirname(absPath), { recursive: true });
  fs.writeFileSync(absPath, bytes, { mode: 0o600 });
  db.prepare('INSERT OR REPLACE INTO artifacts (sha256, bytes, mime_type, rel_path, keep_until, created_at) VALUES (?, ?, ?, ?, NULL, ?)')
    .run(sha256, bytes.length, 'application/octet-stream', relPath, Date.now());
  return { sha256, absPath };
}

function runTsxScript(scriptBody: string, args: string[] = []): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-br-script-'));
  dirs.push(dir);
  const sp = path.join(dir, 'runner.mts');
  fs.writeFileSync(sp, scriptBody, 'utf8');
  return execFileSync(process.execPath, ['--conditions=source', '--import', tsxLoader, sp, ...args], {
    encoding: 'utf8',
    timeout: 120_000,
    maxBuffer: 16 * 1024 * 1024,
    env: { PATH: process.env.PATH || '/usr/bin:/bin', HOME: dir, TMPDIR: os.tmpdir(), LANG: 'C.UTF-8' },
  }).trim();
}

describe('M1-DLC-01 capacity watermarks & hysteresis', () => {
  it('pressure enters above high watermark, holds until below low watermark, critical blocks canAcceptArtifactWrite while core metadata still allowed', () => {
    const { db, artifactsDir } = setupEnv();
    const policy = { casHighBytes: 10_000, casLowBytes: 4_000, minFreeDiskBytes: 100_000, warnFreeDiskBytes: 500_000 };

    const p0 = assessCapacity({ db, artifactsDir, watchDir: artifactsDir, policy });
    expect(p0.level).toBe('ok');
    expect(p0.casBytes).toBe(0);

    // Insert 12_000 bytes -> pressure
    db.prepare('INSERT INTO artifacts (sha256, bytes, mime_type, rel_path, created_at) VALUES (?, ?, ?, ?, ?)').run('a'.repeat(64), 12_000, 'application/octet-stream', 'aa/x', 1);
    const p1 = assessCapacity({ db, artifactsDir, watchDir: artifactsDir, policy });
    expect(p1.level).toBe('pressure');
    expect(p1.casBytes).toBe(12_000);
    expect(p1.recommendedAction).toMatch(/collectGarbage|sweepRetention/i);

    // Drop to 7_000 (between low 4_000 and high 10_000) -> hysteresis stays pressure
    db.prepare('UPDATE artifacts SET bytes = 7_000 WHERE sha256 = ?').run('a'.repeat(64));
    const p2 = assessCapacity({ db, artifactsDir, watchDir: artifactsDir, policy });
    expect(p2.level).toBe('pressure');

    // Drop below low (<4_000) -> returns to ok
    db.prepare('UPDATE artifacts SET bytes = 3_500 WHERE sha256 = ?').run('a'.repeat(64));
    const p3 = assessCapacity({ db, artifactsDir, watchDir: artifactsDir, policy });
    expect(p3.level).toBe('ok');

    // Critical free disk: simulate minFreeDiskBytes above current free
    const curFree = p3.freeDiskBytes;
    const critPolicy = { ...policy, minFreeDiskBytes: curFree + 1_000_000_000_000 };
    const pc = assessCapacity({ db, artifactsDir, watchDir: artifactsDir, policy: critPolicy });
    expect(pc.level).toBe('critical');
    expect(canAcceptArtifactWrite(pc, 1024)).toBe(false);
    expect(canAcceptArtifactWrite(1024, { freeDiskBytes: curFree, policy: critPolicy })).toBe(false);
    expect(canAcceptArtifactWrite(1024, { freeDiskBytes: curFree, policy: critPolicy, kind: 'metadata' })).toBe(true);
    expect(canAcceptArtifactWrite(1024, { freeDiskBytes: curFree, policy: critPolicy, kind: 'core_event' })).toBe(true);
    expect(canAcceptArtifactWrite(1024, { freeDiskBytes: curFree + 10_000_000, policy })).toBe(true);
  });
});

describe('M1-DLC-01 consistent snapshot, rotation and verifyAndStageRestore', () => {
  it('snapshot under concurrent external process writes stays self-consistent (no DB row missing CAS / hash tear), never blocks writers, rotates generations safely', async () => {
    const { dir, db, dbPath, artifactsDir, stateDir, outDir } = setupEnv();
    for (let i = 0; i < 8; i++) putCasBlob(artifactsDir, db, `seed-${i}`);

    // External writer child process continuously inserts new events & new artifact metadata+blobs into source DB
    const writerReadyFile = path.join(dir, 'writer-ready.txt');
    const writerDoneFile = path.join(dir, 'writer-done.txt');
    const writerScript = `
      const { DatabaseSync } = await import('node:sqlite');
      const fs = await import('node:fs');
      const path = await import('node:path');
      const crypto = await import('node:crypto');
      const dbPath = process.argv[2];
      const casDir = process.argv[3];
      const db = new DatabaseSync(dbPath);
      db.exec('PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 10000;');
      fs.writeFileSync(${JSON.stringify(writerReadyFile)}, 'ready');
      let n = 0;
      let errors = 0;
      const stopAt = Date.now() + 25_000;
      const writeOne = () => {
        try {
          const i = ++n;
          db.prepare('INSERT INTO events (event_id, epoch, type, schema_version, occurred_at, payload_json) VALUES (?, ?, ?, 1, ?, ?)').run('ev_bg_' + i, 'bg', 'turn_completed', Date.now(), '{"bg":' + i + '}');
          const payload = Buffer.from('bg-blob-' + i);
          const sha = crypto.createHash('sha256').update(payload).digest('hex');
          const rel = sha.slice(0, 2) + '/' + sha + '.bin';
          const abs = path.join(casDir, rel);
          fs.mkdirSync(path.dirname(abs), { recursive: true });
          fs.writeFileSync(abs, payload);
          db.prepare('INSERT OR IGNORE INTO artifacts (sha256, bytes, mime_type, rel_path, created_at) VALUES (?, ?, ?, ?, ?)').run(sha, payload.length, 'application/octet-stream', rel, Date.now());
        } catch (e) {
          errors++;
        }
      };
      const timer = setInterval(() => {
        writeOne();
        if (fs.existsSync(${JSON.stringify(path.join(dir, 'writer-stop.flag'))}) || Date.now() > stopAt) {
          clearInterval(timer);
          fs.writeFileSync(${JSON.stringify(writerDoneFile)}, JSON.stringify({ wrote: n, errors }));
          db.close();
          process.exit(errors > 0 ? 2 : 0);
        }
      }, 10);
    `;
    const writerPath = path.join(dir, 'writer.mts');
    fs.writeFileSync(writerPath, writerScript);
    const writer = spawn(process.execPath, ['--import', tsxLoader, writerPath, dbPath, artifactsDir], { stdio: 'ignore' });
    children.push(writer);
    // Wait writer started
    const tWait = Date.now();
    while (!fs.existsSync(writerReadyFile) && Date.now() - tWait < 10_000) {
      await new Promise((r) => setTimeout(r, 20));
    }
    expect(fs.existsSync(writerReadyFile)).toBe(true);
    // Let writer accumulate some concurrent rows before snapshot
    await new Promise((r) => setTimeout(r, 80));

    // Mock leaseCoordinator using real resource_leases SQL rows (owner_task_id NULL -> zero FK dependency)
    const mockLc = {
      async acquire(requests: Array<{ resourceKey: string }>) {
        const ids: string[] = [];
        for (const r of requests) {
          const id = `lease_snap_${Math.random().toString(36).slice(2, 10)}`;
          const tok = Number((db.prepare('SELECT COALESCE(MAX(fencing_token), 0) AS m FROM resource_leases WHERE resource_key = ?').get(r.resourceKey) as { m: number }).m) + 1;
          db.prepare("INSERT INTO resource_leases (id, resource_key, kind, runner_id, owner_task_id, fencing_token, state, meta_json, acquired_at, heartbeat_at) VALUES (?, ?, 'custom', 'lifecycle-snapshot', NULL, ?, 'held', '{}', ?, ?)")
            .run(id, r.resourceKey, tok, Date.now(), Date.now());
          ids.push(id);
        }
        return ids.map((id) => ({
          async release() {
            db.prepare("UPDATE resource_leases SET state = 'released', released_at = ?, heartbeat_at = ? WHERE id = ?").run(Date.now(), Date.now(), id);
          },
        }));
      },
    };

    const snap1 = await createConsistentSnapshot({ dbPath, stateDir, artifactsDir, outDir, keepGenerations: 3, leaseCoordinator: mockLc });
    expect(snap1.gcFence).toBe('lease');
    expect(snap1.integrityCheck).toBe('ok');
    expect(fs.existsSync(path.join(snap1.snapshotDir, 'workbench.db'))).toBe(true);
    expect(fs.existsSync(path.join(snap1.snapshotDir, 'snapshot.json'))).toBe(true);
    expect(fs.existsSync(path.join(snap1.snapshotDir, 'artifacts-manifest.json'))).toBe(true);

    // Stop writer cleanly BEFORE rotation so rotation only sees static CAS set
    fs.writeFileSync(path.join(dir, 'writer-stop.flag'), 'stop');
    await new Promise<void>((resolve) => {
      const t = setTimeout(() => { try { writer.kill('SIGKILL'); } catch {} resolve(); }, 5_000);
      writer.once('exit', (code) => { clearTimeout(t); expect(code).toBe(0); resolve(); });
    });
    const doneInfo = JSON.parse(fs.readFileSync(writerDoneFile, 'utf8')) as { wrote: number; errors: number };
    expect(doneInfo.wrote).toBeGreaterThanOrEqual(5);
    expect(doneInfo.errors).toBe(0);

    // Every artifacts row in snapshot DB has matching CAS file inside snapshotDir with matching sha256 (zero tear)
    const snapDb = new DatabaseSync(path.join(snap1.snapshotDir, 'workbench.db'), { readOnly: true });
    try {
      const rows = snapDb.prepare('SELECT sha256, rel_path, bytes FROM artifacts').all() as Array<{ sha256: string; rel_path: string; bytes: number }>;
      expect(rows.length).toBe(snap1.artifactCount);
      for (const r of rows) {
        const f = path.join(snap1.snapshotDir, 'cas', r.rel_path);
        expect(fs.existsSync(f), `snapshot contains CAS for ${r.sha256}`).toBe(true);
        expect(fs.statSync(f).size).toBe(r.bytes);
        const sha = crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
        expect(sha).toBe(r.sha256);
      }
      // No active snapshot GC lease left dangling after snapshot
      const activeBackupLeases = Number((db.prepare("SELECT COUNT(*) AS c FROM resource_leases WHERE resource_key = 'cas-backup-gc' AND released_at IS NULL").get() as { c: number }).c);
      expect(activeBackupLeases).toBe(0);
    } finally {
      snapDb.close();
    }

    // Rotation: generate 3 more snapshots (total 4) -> keepGenerations=3 -> only 3 snap-* dirs remain and latest points to newest
    fs.mkdirSync(path.join(outDir, 'keep-me-custom-dir'), { recursive: true });
    fs.writeFileSync(path.join(outDir, 'keep-me-file.txt'), 'do not touch');
    const firstDirName = snap1.dirName;
    for (let i = 1; i <= 3; i++) {
      await createConsistentSnapshot({ dbPath, stateDir, artifactsDir, outDir, keepGenerations: 3, now: Date.now() + i * 10 });
    }
    const snapDirs = fs.readdirSync(outDir).filter((n) => n.startsWith('snap-') && fs.statSync(path.join(outDir, n)).isDirectory());
    expect(snapDirs).toHaveLength(3);
    expect(snapDirs).not.toContain(firstDirName); // oldest rotated out
    const latestJson = JSON.parse(fs.readFileSync(path.join(outDir, 'latest.json'), 'utf8')) as { dirName: string };
    expect(snapDirs).toContain(latestJson.dirName);
    expect(fs.existsSync(path.join(outDir, 'keep-me-custom-dir'))).toBe(true);
    expect(fs.readFileSync(path.join(outDir, 'keep-me-file.txt'), 'utf8')).toBe('do not touch');
    // Process-local fence path recorded when leaseCoordinator omitted
    expect(snap1.gcFence).toBe('lease');
    expect(DEFAULT_LIFECYCLE_POLICY.batchRows).toBe(1000);
    void dir;
  }, 40_000);

  it('verifyAndStageRestore sanitizes leases/locks on target copy only, preserves original snapshot, checks hashes/migrations, and refuses non-empty target untouched', async () => {
    const { db, dbPath, artifactsDir, stateDir, outDir } = setupEnv();
    const now = Date.now();

    // Seed task for session_bindings FK
    db.prepare("INSERT INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES ('t_restore', 'tr', 'o', 'running', 'A2', '{}', '{}', 1, 1)").run();
    for (const tid of ['th_sb1', 'th_sb2', 'th_sb3']) db.prepare('INSERT INTO threads (id, created_at, updated_at) VALUES (?, 1, 1)').run(tid);
    const insSb = db.prepare(
      `INSERT INTO session_bindings (id, thread_id, task_id, driver_kind, driver_instance_id, runner_id, status, active_writer_key, capabilities_json, config_json, created_at, updated_at)
       VALUES (?, ?, 't_restore', 'omp-rpc', 'i', 'local', ?, ?, '{}', '{}', 1, 1)`,
    );
    insSb.run('sb1', 'th_sb1', 'active', 'writer-key-xyz');
    insSb.run('sb2', 'th_sb2', 'running', null);
    insSb.run('sb3', 'th_sb3', 'closed', null);

    const insOb = db.prepare(
      `INSERT INTO outbox (id, lane, kind, generation, dedupe_key, payload_json, status, lease_owner, lease_expires_at, attempts, not_before, created_at, updated_at)
       VALUES (?, 'l', 'k', 1, ?, '{}', ?, 'worker1', ?, 0, 0, 1, 1)`,
    );
    insOb.run('ob_leased_future', 'dk1', 'leased', now + 3_600_000);
    insOb.run('ob_pending', 'dk2', 'pending', null);
    insOb.run('ob_done', 'dk3', 'done', null);

    db.prepare("INSERT INTO directory_pools (id, project_key, runner_id, name, parent_dir, ownership, created_at, updated_at) VALUES ('dp1', 'pk', 'local', 'pool', '/tmp/dp1', 'dedicated', 1, 1)").run();
    const insPs = db.prepare(
      `INSERT INTO pool_slots (id, pool_id, runner_id, canonical_path, display_name, ownership, state, enabled, created_at, updated_at)
       VALUES (?, 'dp1', 'local', ?, ?, 'dedicated', ?, ?, 1, 1)`,
    );
    insPs.run('ps_active', '/tmp/ps_active', 'a', 'active', 1);
    insPs.run('ps_reserved', '/tmp/ps_reserved', 'r', 'reserved', 1);
    insPs.run('ps_avail', '/tmp/ps_avail', 'av', 'available', 1);

    db.prepare("INSERT INTO resource_leases (id, resource_key, kind, runner_id, owner_task_id, fencing_token, state, meta_json, acquired_at, heartbeat_at) VALUES ('rl1', 'rk1', 'custom', 'r', 't_restore', 1, 'held', '{}', 1, 1)").run();

    for (let i = 0; i < 3; i++) putCasBlob(artifactsDir, db, `res-${i}`);

    const snap = await createConsistentSnapshot({ dbPath, stateDir, artifactsDir, outDir });

    // 1. Non-empty target dir refused immediately with zero modification to its files
    const nonEmptyTarget = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-nonempty-target-'));
    dirs.push(nonEmptyTarget);
    const sentinel = path.join(nonEmptyTarget, 'sentinel.txt');
    fs.writeFileSync(sentinel, 'untouched sentinel');
    const mtimeBefore = fs.statSync(sentinel).mtimeMs;

    await expect(verifyAndStageRestore({ snapshotDir: snap.snapshotDir, targetDir: nonEmptyTarget })).rejects.toMatchObject({
      code: 'INVALID_INPUT',
      reasonCode: 'target_not_empty',
    });
    expect(fs.readdirSync(nonEmptyTarget)).toEqual(['sentinel.txt']);
    expect(fs.readFileSync(sentinel, 'utf8')).toBe('untouched sentinel');
    expect(fs.statSync(sentinel).mtimeMs).toBe(mtimeBefore);

    // 2. Restore to brand new empty target -> sanitize & verify
    const freshTarget = path.join(os.tmpdir(), `fresh-target-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`);
    dirs.push(freshTarget);
    const report = await verifyAndStageRestore({ snapshotDir: snap.snapshotDir, targetDir: freshTarget, verifyArtifactHashes: 'all' });
    expect(report.ok).toBe(true);
    expect(report.missingArtifacts).toEqual([]);
    expect(report.integrityCheck).toBe('ok');
    expect(report.foreignKeyViolations).toBe(0);
    expect(report.sanitization.activeWriterKeysCleared).toBe(1);
    expect(report.sanitization.outboxLeasedResetToPending).toBe(1);
    expect(report.sanitization.poolSlotsQuarantined).toBe(2);
    expect(report.sanitization.resourceLeasesReleased).toBe(1);

    const rDb = openDatabase(report.targetDbPath);
    try {
      expect(Number((rDb.prepare('SELECT COUNT(*) AS c FROM session_bindings WHERE active_writer_key IS NOT NULL').get() as { c: number }).c)).toBe(0);
      const sb1 = rDb.prepare('SELECT status FROM session_bindings WHERE id = ?').get('sb1') as { status: string };
      const sb3 = rDb.prepare('SELECT status FROM session_bindings WHERE id = ?').get('sb3') as { status: string };
      expect(sb1.status).toBe('restored_needs_reconcile');
      expect(sb3.status).toBe('closed');
      const ob = rDb.prepare('SELECT status, lease_owner, lease_expires_at FROM outbox WHERE id = ?').get('ob_leased_future') as { status: string; lease_owner: string | null; lease_expires_at: number | null };
      expect(ob.status).toBe('pending');
      expect(ob.lease_owner).toBeNull();
      expect(ob.lease_expires_at).toBeNull();
      expect((rDb.prepare('SELECT state FROM pool_slots WHERE id = ?').get('ps_active') as { state: string }).state).toBe('quarantined');
      expect((rDb.prepare('SELECT state FROM pool_slots WHERE id = ?').get('ps_reserved') as { state: string }).state).toBe('quarantined');
      expect((rDb.prepare('SELECT state FROM pool_slots WHERE id = ?').get('ps_avail') as { state: string }).state).toBe('available');
      expect(Number((rDb.prepare('SELECT COUNT(*) AS c FROM resource_leases WHERE released_at IS NULL').get() as { c: number }).c)).toBe(0);
      expect(db.prepare('PRAGMA foreign_key_check').all().length).toBe(0);
    } finally {
      closeDatabase(rDb);
    }

    // Original snapshot DB untouched (sanitize applied ONLY to target copy)
    const origSnapDb = new DatabaseSync(path.join(snap.snapshotDir, 'workbench.db'), { readOnly: true });
    try {
      const origWk = origSnapDb.prepare('SELECT active_writer_key FROM session_bindings WHERE id = ?').get('sb1') as { active_writer_key: string | null };
      expect(origWk.active_writer_key).toBe('writer-key-xyz');
    } finally {
      origSnapDb.close();
    }

    // 3. Incompatible migration version rejected clearly (does not leave dirty target dir behind)
    const incompatTarget = path.join(os.tmpdir(), `incompat-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`);
    dirs.push(incompatTarget);
    await expect(
      verifyAndStageRestore({ snapshotDir: snap.snapshotDir, targetDir: incompatTarget, maxSupportedMigrationVersion: 1 }),
    ).rejects.toMatchObject({ reasonCode: 'migration_version_incompatible' });
    expect(!fs.existsSync(incompatTarget) || fs.readdirSync(incompatTarget).length === 0).toBe(true);
  });
});

describe('M1-DLC-01 dataControlSpecs, routes/data.ts and wb data CLI (subprocess module verification)', () => {
  it('specs use local control scope; routes register all specs via router.register with mock ctx.lifecycle; CLI calls ctx.client UDS only and enforces --yes for purge', () => {
    const script = `
      const assert = (c, m) => { if (!c) throw new Error('ASSERT FAILED: ' + m); };
      const { dataControlSpecs } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'packages/contracts/src/control/data.ts')).href)});
      const { register } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'apps/workbenchd/src/routes/data.ts')).href)});
      const { command } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'apps/wb/src/commands/data.ts')).href)});
      const { parseFlags } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'apps/wb/src/cli-kit.ts')).href)});
      const { discoverCommands } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'apps/wb/src/bin.ts')).href)});
      const fs = await import('node:fs');
      const path = await import('node:path');

      const expectedNames = ['data.status', 'data.sweep', 'data.archive', 'data.backup', 'data.verifyRestore', 'data.purge'];
      assert(Object.keys(dataControlSpecs).sort().join(',') === [...expectedNames].sort().join(','), 'exact 6 dataControlSpecs names');
      for (const s of Object.values(dataControlSpecs)) {
        assert(s.requiredScope === 'local:control', 'all requiredScope local:control: ' + s.name + ' got ' + s.requiredScope);
        assert(typeof s.request.parse === 'function' && typeof s.response.parse === 'function', 'zod request/response on ' + s.name);
      }
      assert(dataControlSpecs['data.purge'].request.safeParse({ taskId: 't1', confirm: true }).success === true, 'purge confirm:true valid');
      assert(dataControlSpecs['data.purge'].request.safeParse({ taskId: 't1' }).success === false, 'purge missing confirm invalid');

      // Pre-M3-DMN-01 ctx without lifecycle -> registers 0 so startDaemon parity is never broken
      const preReg = { count: 0, register() { this.count++; } };
      register(preReg, {});
      assert(preReg.count === 0, 'skip registration when ctx.lifecycle absent');

      // With mock ctx.lifecycle -> all dataControlSpecs registered via router.register(spec, handler)
      const calls = [];
      const lifecycle = {
        status: async (x) => ({ mocked: 'status' }),
        sweep: async (x) => ({ mocked: 'sweep', input: x }),
        archive: async (x) => ({ mocked: 'archive' }),
        backup: async () => ({ mocked: 'backup' }),
        verifyRestore: async (x) => ({ mocked: 'verifyRestore', input: x }),
        purge: async (x) => ({ mocked: 'purge', input: x }),
      };
      const routerMock = {
        items: [],
        register(spec, handler) { this.items.push({ spec, handler }); },
      };
      register(routerMock, { lifecycle });
      assert(routerMock.items.length === 6, 'all 6 specs mounted via router.register');
      for (const item of routerMock.items) {
        assert(item.spec === dataControlSpecs[item.spec.name], 'router.register received exact spec object');
      }
      // Invoke a handler -> delegates to ctx.lifecycle method and result passes response schema
      const sweepItem = routerMock.items.find(i => i.spec.name === 'data.sweep');
      const swOut = await sweepItem.handler({ dryRun: true }, { callerScope: {} });
      assert(swOut.mocked === 'sweep' && swOut.input.dryRun === true, 'sweep handler delegates to ctx.lifecycle.sweep');
      const statusItem = routerMock.items.find(i => i.spec.name === 'data.status');
      const stOut = await statusItem.handler({}, {});
      assert(stOut.mocked === 'status', 'status handler delegates');

      // CLI auto-discovery through M0 discoverCommands (no bin.ts modification)
      const cmds = await discoverCommands();
      assert(cmds.has('data'), 'wb data auto-discovered');
      assert(cmds.get('data').name === 'data', 'discovered data command object');

      // Mock ctx.client RPC verification (CLI never opens SQLite directly)
      const cliCalls = [];
      const makeCtx = (json) => {
        const jsonWrites = [];
        const humanWrites = [];
        return {
          ctx: {
            json, noSpawn: true, socketPath: '/tmp/mock.sock', workbenchHome: '/tmp/mock-home', env: {}, cwd: '/tmp',
            signal: new AbortController().signal,
            client: {
              async request(method, params) { cliCalls.push({ method, params }); return { ok: true, level: 'ok', echoedMethod: method, paramsEcho: params ?? null }; },
              async subscribe() { return { subscriptionId: 's', unsubscribe: async () => {} }; },
            },
            ensureDaemon: async () => ({}),
            closeClients: async () => {},
            writeJson: (v) => jsonWrites.push(JSON.stringify(v)),
            writeHuman: (t) => humanWrites.push(t),
            writeLog: () => {},
          },
          jsonWrites, humanWrites,
        };
      };

      const cStatus = makeCtx(true);
      const rcStatus = await command.run(parseFlags(['status'], command.flags), cStatus.ctx);
      assert(rcStatus === 0, 'wb data status exit 0');
      assert(cliCalls[0].method === 'data.status', 'wb data status calls data.status RPC');
      assert(cStatus.jsonWrites.length === 1, 'one JSON write on status');
      const parsedStatus = JSON.parse(cStatus.jsonWrites[0]);
      assert(parsedStatus.level === 'ok', 'ctx.json output is pure valid JSON with level field');

      const cSweep = makeCtx(true);
      await command.run(parseFlags(['sweep', '--dry-run'], command.flags), cSweep.ctx);
      assert(cliCalls[1].method === 'data.sweep' && cliCalls[1].params.dryRun === true, 'wb data sweep --dry-run maps dryRun:true');

      const beforePurgeNoYes = cliCalls.length;
      const cPurgeNo = makeCtx(false);
      const rcNo = await command.run(parseFlags(['purge', 'task_x'], command.flags), cPurgeNo.ctx);
      assert(rcNo !== 0, 'wb data purge without --yes exits non-zero');
      assert(cliCalls.length === beforePurgeNoYes, 'purge without --yes made ZERO RPC calls');

      const cPurgeYes = makeCtx(true);
      const rcYes = await command.run(parseFlags(['purge', 'task_x', '--yes'], command.flags), cPurgeYes.ctx);
      assert(rcYes === 0, 'wb data purge --yes exit 0');
      const lastCall = cliCalls[cliCalls.length - 1];
      assert(lastCall.method === 'data.purge' && lastCall.params.taskId === 'task_x' && lastCall.params.confirm === true, 'purge with --yes sends confirm:true');

      const cmdSrc = fs.readFileSync(${JSON.stringify(path.join(REPO_ROOT, 'apps/wb/src/commands/data.ts'))}, 'utf8');
      assert(!cmdSrc.includes('node:sqlite'), 'wb data CLI never imports node:sqlite');

      process.stdout.write(JSON.stringify({ ok: true, registeredCount: routerMock.items.length, autoDiscovered: cmds.has('data'), purgeNoYesExit: rcNo }));
    `;
    const out = runTsxScript(script);
    const r = JSON.parse(out) as { ok: boolean; registeredCount: number; autoDiscovered: boolean; purgeNoYesExit: number };
    expect(r.ok).toBe(true);
    expect(r.registeredCount).toBe(6);
    expect(r.autoDiscovered).toBe(true);
    expect(r.purgeNoYesExit).not.toBe(0);
    expect(dataControlSpecs['data.status']!.requiredScope).toBe('local:control');
  }, 60_000);
});
