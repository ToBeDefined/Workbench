import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase, type WorkbenchDb } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { LeaseCoordinator, type LeaseHandle } from '@wb/workspace/pool/lease-coordinator';
import {
  tryAcquireHostLocks,
  closeAllHostLockConnections,
  hostLockFilePath,
  liveHostLockConnectionCount,
} from '@wb/workspace/pool/host-lock';

const cleanups: Array<() => void> = [];

afterEach(() => {
  closeAllHostLockConnections();
  while (cleanups.length) {
    try { cleanups.pop()!(); } catch {}
  }
});

function makeRoot(prefix: string): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  cleanups.push(() => { try { fs.rmSync(d, { recursive: true, force: true }); } catch {} });
  return d;
}

function insertTask(db: WorkbenchDb, id: string): void {
  const now = Date.now();
  db.prepare('INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)')
    .run(id, id, 'objective', 'pending', 'A2', '{}', '{}', now, now);
}

function openMigratedDb(filePath: string): WorkbenchDb {
  const db = openDatabase(filePath);
  runMigrations(db, { upToVersion: 1, now: () => Date.now() });
  return db;
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

describe('LeaseCoordinator path overlap, host locks, cross-DB mutex and crash recovery', () => {
  it('FutuClient1 and FutuClient10 do not block each other, while /Git and /Git/FutuClient2 mutually exclude with path_overlap', async () => {
    const root = makeRoot('wb-lc-path-');
    fs.mkdirSync(path.join(root, 'Git', 'FutuClient1'), { recursive: true });
    fs.mkdirSync(path.join(root, 'Git', 'FutuClient10'), { recursive: true });
    fs.mkdirSync(path.join(root, 'Git', 'FutuClient2'), { recursive: true });
    const hostLockDir = path.join(root, 'host-locks');
    const db1 = openMigratedDb(path.join(root, 'state1', 'db.sqlite'));
    const db2 = openMigratedDb(path.join(root, 'state2', 'db.sqlite'));
    cleanups.push(() => { closeDatabase(db1); closeDatabase(db2); });
    for (const t of ['t1', 't2', 't3']) { insertTask(db1, t); insertTask(db2, t); }

    const coord1 = new LeaseCoordinator({ db: db1, hostLockDir });
    const coord2 = new LeaseCoordinator({ db: db2, hostLockDir });

    // Hold FutuClient1; FutuClient10 must succeed concurrently (component boundary, prefix not ancestor)
    const hFc1 = await coord1.acquire([{ resourceKey: 'path:FutuClient1', kind: 'dir-slot', canonicalPath: path.join(root, 'Git', 'FutuClient1') }], { ownerTaskId: 't1', runnerId: 'r1' });
    const hFc10 = await coord2.acquire([{ resourceKey: 'path:FutuClient10', kind: 'dir-slot', canonicalPath: path.join(root, 'Git', 'FutuClient10') }], { ownerTaskId: 't2', runnerId: 'r1' });
    expect(hFc1.length).toBe(1);
    expect(hFc10.length).toBe(1);

    // Hold FutuClient2 then request /Git in-place -> path_overlap rejection, and failed tx rolls back rows and host locks
    const hFc2 = await coord1.acquire([{ resourceKey: 'path:FutuClient2', kind: 'dir-slot', canonicalPath: path.join(root, 'Git', 'FutuClient2') }], { ownerTaskId: 't1', runnerId: 'r1' });
    await expect(coord2.acquire([{ resourceKey: 'inplace:Git', kind: 'in-place', canonicalPath: path.join(root, 'Git') }], { ownerTaskId: 't3', runnerId: 'r2' }))
      .rejects.toMatchObject({ code: 'WORKTREE_BUSY', domainCode: 'WORKTREE_BUSY', reasonCode: 'path_overlap' });

    // Reverse direction: hold in-place /Git? Already failed insert must not exist -> check no partial row for inplace:Git inserted
    const partialRow = db2.prepare('SELECT COUNT(*) AS n FROM resource_leases WHERE resource_key = ?').get('inplace:Git') as { n: number };
    expect(partialRow.n).toBe(0);

    // Release hFc2 and immediately acquire child from coord2 -> succeeds proving host locks rolled back cleanly on failure
    await coord1.releaseMany(hFc2);
    const hChildAfter = await coord2.acquire([{ resourceKey: 'path:FutuClient2-b', kind: 'dir-slot', canonicalPath: path.join(root, 'Git', 'FutuClient2') }], { ownerTaskId: 't3', runnerId: 'r2' });
    await coord2.releaseMany(hChildAfter);
    await coord1.releaseMany(hFc1);
    await coord2.releaseMany(hFc10);
    expect(liveHostLockConnectionCount()).toBe(0);
  });

  it('two separate main DBs sharing hostLockDir on same canonicalPath: concurrent 20 acquires have exactly 1 winner', async () => {
    const root = makeRoot('wb-lc-xdb-');
    const realPath = path.join(root, 'shared-slot-dir');
    fs.mkdirSync(realPath, { recursive: true });
    const hostLockDir = path.join(root, 'host-locks');
    const db1 = openMigratedDb(path.join(root, 'db1', 'main.sqlite'));
    const db2 = openMigratedDb(path.join(root, 'db2', 'main.sqlite'));
    cleanups.push(() => { closeDatabase(db1); closeDatabase(db2); });
    insertTask(db1, 'shared-task');
    insertTask(db2, 'shared-task');

    const coordinators = Array.from({ length: 20 }, (_, i) => new LeaseCoordinator({ db: i % 2 === 0 ? db1 : db2, hostLockDir }));

    const results = await Promise.all(coordinators.map((c) =>
      c.acquire([{ resourceKey: 'custom-shared-key', kind: 'custom', canonicalPath: realPath }], { ownerTaskId: 'shared-task', runnerId: 'r' })
        .then((handles) => ({ ok: true as const, handles }), (err: unknown) => ({ ok: false as const, err })),
    ));
    const winners = results.filter((r) => r.ok);
    const losers = results.filter((r) => !r.ok);
    expect(winners.length).toBe(1);
    expect(losers.length).toBe(19);
    for (const l of losers) {
      const err = (l as { err: unknown }).err as { code?: string };
      expect(err.code).toBe('WORKTREE_BUSY');
    }

    // While winner still held, another attempt must still fail (true lock retention, not accidental release)
    await expect(coordinators[1]!.acquire([{ resourceKey: 'custom-shared-key', kind: 'custom' }], { ownerTaskId: 'shared-task', runnerId: 'r2' }))
      .rejects.toMatchObject({ code: 'WORKTREE_BUSY' });

    const winnerHandles = (winners[0] as { handles: LeaseHandle[] }).handles;
    await winnerHandles[0]!.release();
    expect(liveHostLockConnectionCount()).toBe(0);

    // Lock sqlite file still exists on disk (never removed by coordinator/lock layer)
    const lockFile = hostLockFilePath(hostLockDir, 'custom-shared-key');
    expect(fs.existsSync(lockFile)).toBe(true);
  });

  it('child process holding host SQLite lock SIGKILLed -> new process acquires immediately without removing lock DB file', async () => {
    const root = makeRoot('wb-lc-sigkill-');
    const hostLockDir = path.join(root, 'host-locks');
    const resourceKey = 'child-crash-lock-resource';
    const lockFile = hostLockFilePath(hostLockDir, resourceKey);

    const first = tryAcquireHostLocks([resourceKey], { hostLockDir });
    expect(first.ok).toBe(true);
    if (first.ok) first.locks.release();
    expect(fs.existsSync(lockFile)).toBe(true);

    const childScript = `
import { DatabaseSync } from 'node:sqlite';
const file = process.argv[1];
const db = new DatabaseSync(file);
db.exec('PRAGMA busy_timeout = 0;');
db.exec('BEGIN IMMEDIATE;');
process.stdout.write('LOCKED\\n');
setInterval(() => {}, 10000);
`;
    const child = spawn(process.execPath, ['--input-type=module', '-e', childScript, lockFile], {
      stdio: ['pipe', 'pipe', 'pipe'],
      env: { PATH: process.env.PATH || '/usr/bin:/bin', HOME: root },
    });
    let outBuf = '';
    child.stdout!.on('data', (d) => { outBuf += d.toString('utf8'); });
    await new Promise<void>((resolve, reject) => {
      const t = setTimeout(() => reject(new Error('child did not acquire lock in 5s: ' + outBuf)), 5000);
      child.stdout!.on('data', () => {
        if (outBuf.includes('LOCKED')) { clearTimeout(t); resolve(); }
      });
    });

    // Parent cannot acquire while child holds it
    const busyTry = tryAcquireHostLocks([resourceKey], { hostLockDir });
    expect(busyTry.ok).toBe(false);
    expect(liveHostLockConnectionCount()).toBe(0);

    const exitPromise = new Promise((resolve) => child.once('exit', resolve));
    child.kill('SIGKILL');
    await exitPromise;

    // OS closed fds on SIGKILL -> parent immediately acquires WITHOUT removing lock DB file
    const afterKill = tryAcquireHostLocks([resourceKey], { hostLockDir });
    expect(afterKill.ok).toBe(true);
    if (afterKill.ok) afterKill.locks.release();
    expect(liveHostLockConnectionCount()).toBe(0);
    expect(fs.existsSync(lockFile)).toBe(true);
  });

  it('50 concurrent AB-BA reverse-order multi-resource acquisitions complete without deadlock and max 1 holder per resource', async () => {
    const root = makeRoot('wb-lc-abba-');
    const hostLockDir = path.join(root, 'host-locks');
    const mainDbPath = path.join(root, 'main.sqlite');
    const dbA = openMigratedDb(mainDbPath);
    const dbB = openMigratedDb(mainDbPath);
    cleanups.push(() => { closeDatabase(dbA); closeDatabase(dbB); });
    insertTask(dbA, 'abba-task');
    insertTask(dbB, 'abba-task');

    const coordA = new LeaseCoordinator({ db: dbA, hostLockDir });
    const coordB = new LeaseCoordinator({ db: dbB, hostLockDir });

    const activeHolders = new Map<string, number>([['res-A', 0], ['res-B', 0]]);
    let maxObserved = 0;

    const runOne = async (idx: number) => {
      const coord = idx % 2 === 0 ? coordA : coordB;
      const reqs = idx % 2 === 0
        ? [{ resourceKey: 'res-A', kind: 'custom' as const }, { resourceKey: 'res-B', kind: 'custom' as const }]
        : [{ resourceKey: 'res-B', kind: 'custom' as const }, { resourceKey: 'res-A', kind: 'custom' as const }];

      let handles: LeaseHandle[] | null = null;
      for (let attempt = 0; attempt < 500; attempt++) {
        try {
          handles = await coord.acquire(reqs, { ownerTaskId: 'abba-task', runnerId: idx % 2 === 0 ? 'rA' : 'rB' });
          break;
        } catch (err) {
          if ((err as { code?: string }).code !== 'WORKTREE_BUSY') throw err;
          await sleep(1 + ((idx * 7 + attempt * 13) % 9));
        }
      }
      if (!handles) throw new Error(`task ${idx} failed to acquire within retry budget`);
      try {
        for (const h of handles) {
          await h.assertValid();
          const next = (activeHolders.get(h.resourceKey) || 0) + 1;
          activeHolders.set(h.resourceKey, next);
          maxObserved = Math.max(maxObserved, next);
          expect(next).toBeLessThanOrEqual(1);
        }
        await sleep(2);
      } finally {
        for (const h of handles) activeHolders.set(h.resourceKey, (activeHolders.get(h.resourceKey) || 1) - 1);
        await coord.releaseMany(handles);
      }
    };

    await Promise.all(Array.from({ length: 50 }, (_, i) => runOne(i)));
    expect(activeHolders.get('res-A')).toBe(0);
    expect(activeHolders.get('res-B')).toBe(0);
    expect(maxObserved).toBe(1);
    expect(liveHostLockConnectionCount()).toBe(0);
  }, 25_000);

  it('fencingToken increases monotonically across release/reacquire, stale assertValid rejected, TTL never preempts live lease', async () => {
    const root = makeRoot('wb-lc-fence-');
    const hostLockDir = path.join(root, 'host-locks');
    const db = openMigratedDb(path.join(root, 'main.sqlite'));
    cleanups.push(() => { closeDatabase(db); });
    insertTask(db, 't-fence');

    let nowVal = 100_000;
    const coord = new LeaseCoordinator({ db, hostLockDir, now: () => nowVal });
    const h1 = (await coord.acquire([{ resourceKey: 'mono-key', kind: 'custom' }], { ownerTaskId: 't-fence', runnerId: 'r1' }))[0]!;
    const t1 = h1.fencingToken;
    expect(t1).toBeGreaterThanOrEqual(1);
    await h1.assertValid();

    // Simulate TTL expiry via heartbeat age — must NOT be stolen/preempted while lease unreleased
    nowVal += 10 * 60_000;
    db.prepare('UPDATE resource_leases SET heartbeat_at = ? WHERE id = ?').run(nowVal - 10 * 60_000, h1.id);
    await expect(coord.acquire([{ resourceKey: 'mono-key', kind: 'custom' }], { ownerTaskId: 't-fence', runnerId: 'r2' }))
      .rejects.toMatchObject({ code: 'WORKTREE_BUSY' });

    await coord.heartbeat(h1.id);
    const hbRow = db.prepare('SELECT heartbeat_at FROM resource_leases WHERE id = ?').get(h1.id) as { heartbeat_at: number };
    expect(hbRow.heartbeat_at).toBe(nowVal);
    await h1.assertValid();

    await h1.release();
    const h2 = (await coord.acquire([{ resourceKey: 'mono-key', kind: 'custom' }], { ownerTaskId: 't-fence', runnerId: 'r1' }))[0]!;
    expect(h2.fencingToken).toBeGreaterThan(t1);
    await expect(h1.assertValid()).rejects.toMatchObject({ code: 'STALE_GENERATION', reasonCode: 'fencing_token_mismatch' });
    await h2.assertValid();

    // Direct fencing token tamper in DB also caught
    db.prepare('UPDATE resource_leases SET fencing_token = fencing_token + 10 WHERE id = ?').run(h2.id);
    await expect(h2.assertValid()).rejects.toMatchObject({ code: 'STALE_GENERATION', reasonCode: 'fencing_token_mismatch' });
    // restore for clean release? release uses handle token CAS in WHERE so restore DB token first
    db.prepare('UPDATE resource_leases SET fencing_token = ? WHERE id = ?').run(h2.fencingToken, h2.id);
    await h2.release();
    expect(liveHostLockConnectionCount()).toBe(0);
  });

  it('releasePathMutexOnly keeps sibling handles in same batch active; probeActivePathLeases reports holder summary', async () => {
    const root = makeRoot('wb-lc-partial-');
    const slotDir = path.join(root, 'slot-1');
    const subDir = path.join(slotDir, 'inner');
    fs.mkdirSync(subDir, { recursive: true });
    const hostLockDir = path.join(root, 'host-locks');
    const db = openMigratedDb(path.join(root, 'main.sqlite'));
    cleanups.push(() => { closeDatabase(db); });
    insertTask(db, 'owner-A');

    const coord = new LeaseCoordinator({ db, hostLockDir });
    const handles = await coord.acquire([
      { resourceKey: 'dir-slot-1', kind: 'dir-slot', canonicalPath: slotDir },
      { resourceKey: 'build-semaphore-1', kind: 'build-permit' },
    ], { ownerTaskId: 'owner-A', runnerId: 'r1' });

    const hPath = handles.find((h) => h.kind === 'dir-slot')!;
    const hSem = handles.find((h) => h.kind === 'build-permit')!;

    const probes = coord.probeActivePathLeases([subDir]);
    expect(probes.length).toBeGreaterThanOrEqual(1);
    expect(probes[0]!.ownerTaskId).toBe('owner-A');
    expect(probes[0]!.overlappingWithPath).toBe(fs.realpathSync(subDir));

    await hPath.markReleasing();
    await expect(hPath.assertValid()).resolves.toBeUndefined();
    await coord.releasePathMutexOnly([hPath]);
    await expect(hPath.assertValid()).rejects.toMatchObject({ code: 'STALE_GENERATION' });

    // Sibling non-path handle still valid and still protected by host lock
    await hSem.assertValid();
    await expect(coord.acquire([{ resourceKey: 'build-semaphore-1', kind: 'build-permit' }], { ownerTaskId: 'owner-A', runnerId: 'r2' }))
      .rejects.toMatchObject({ code: 'WORKTREE_BUSY' });
    await hSem.release();
    expect(liveHostLockConnectionCount()).toBe(0);
  });
});
