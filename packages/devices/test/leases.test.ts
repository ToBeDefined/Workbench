import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { DeviceBroker, DeviceLeaseError } from '../src/leases.js';
import { DeviceLeaseReconciler } from '../src/reconciler.js';
import { FairTicketQueue } from '../src/scheduler.js';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const MIGRATIONS_DIR = path.resolve(HERE, '..', '..', 'storage', 'migrations');

const dbs: DatabaseSync[] = [];
const dirs: string[] = [];

afterEach(() => {
  while (dbs.length) {
    try { dbs.pop()!.close(); } catch { /* closed */ }
  }
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-lease-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

function makeDb(): DatabaseSync {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-lease-'));
  dirs.push(dir);
  const db = new DatabaseSync(path.join(dir, 'leases.db'));
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '001_core.sql'), 'utf8'));
  db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '003_workflow_verification.sql'), 'utf8'));
  const now = 1_700_000_000_000;
  const ids = ['taskA', 'taskB', 't1', 't2', 't-low', 't-high', 'taskLive', 'taskDead'];
  for (let i = 0; i < 60; i++) ids.push('task_' + i);
  for (const id of ids) {
    db.prepare('INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)')
      .run(id, 'fixture ' + id, 'obj', 'running', 'standard', '{}', '{}', now, now);
  }
  dbs.push(db);
  return db;
}

function seedDevice(db: DatabaseSync, id: string, opts: { platform?: string; kind?: string; nativeId?: string; name?: string; owned?: number; poolId?: string; state?: string; osVersion?: string } = {}) {
  const now = 1_700_000_000_000;
  const platform = opts.platform ?? 'ios';
  db.prepare(
    `INSERT INTO devices (id, platform, kind, native_id, name, os_version, owned_by_workbench, pool_id, state, created_at, updated_at)
     VALUES (?,?,?,?,?,?,?,?,?,?,?)`,
  ).run(
    id,
    platform,
    opts.kind ?? 'simulator',
    opts.nativeId ?? 'UDID-' + id,
    opts.name ?? 'WB-' + id,
    opts.osVersion ?? '18.0',
    opts.owned ?? 1,
    opts.poolId ?? 'default',
    opts.state ?? 'clean',
    now,
    now,
  );
}

describe('DeviceBroker atomic lease & 50 concurrent acquires', () => {
  it('50 concurrent acquires on single device yield exactly 1 holder (single broker and multi-instance)', async () => {
    const db = makeDb();
    seedDevice(db, 'dev1');
    const broker = new DeviceBroker(db, { defaultWaitTimeoutMs: 120, now: () => Date.now() });

    const results = await Promise.allSettled(
      Array.from({ length: 50 }, (_, i) =>
        broker.acquire({
          requirement: { platform: 'ios', allowOwnedOnly: true },
          owner: { taskId: 'task_' + i, runnerId: 'runner_' + i },
          waitTimeoutMs: 150,
        }),
      ),
    );
    const fulfilled = results.filter((r) => r.status === 'fulfilled');
    const rejected = results.filter((r) => r.status === 'rejected');
    expect(fulfilled.length).toBe(1);
    expect(rejected.length).toBe(49);
    for (const r of rejected) {
      if (r.status === 'rejected') expect((r.reason as { code?: string }).code).toBe('DEVICE_BUSY');
    }
    expect(broker.activeLeaseCount()).toBe(1);

    // Two independent broker instances sharing the same SQLite file also never double-lease.
    const broker2 = new DeviceBroker(db, { defaultWaitTimeoutMs: 0 });
    const other = await Promise.allSettled([
      broker2.acquire({ requirement: { platform: 'ios' }, noWait: true }),
      broker2.acquire({ requirement: { platform: 'ios' }, noWait: true }),
    ]);
    expect(other.every((r) => r.status === 'rejected')).toBe(true);
    expect(broker.activeLeaseCount()).toBe(1);
  });

  it('partial unique index prevents duplicate active rows even via raw SQL insert race', () => {
    const db = makeDb();
    seedDevice(db, 'dev1');
    db.prepare("INSERT INTO device_leases (lease_id, device_id, fencing_token, state, acquired_at, heartbeat_at, expires_at) VALUES ('raw1', 'dev1', 1, 'active', 1, 1, 9999999999999)").run();
    expect(() =>
      db.prepare("INSERT INTO device_leases (lease_id, device_id, fencing_token, state, acquired_at, heartbeat_at, expires_at) VALUES ('raw2', 'dev1', 2, 'releasing', 2, 2, 9999999999999)").run(),
    ).toThrow();
  });
});

describe('fencing tokens: stale heartbeat/release never affect new holder', () => {
  it('increments per-device fencing token and rejects old fencingToken heartbeat/release', async () => {
    const db = makeDb();
    seedDevice(db, 'dev1');
    let now = 10_000;
    const broker = new DeviceBroker(db, { now: () => now });

    const leaseA = await broker.acquire({ requirement: { platform: 'ios' }, owner: { taskId: 'taskA' }, ttlMs: 1000, noWait: true });
    expect(leaseA.fencingToken).toBe(1);
    expect(leaseA.nativeId).toBe('UDID-dev1');
    expect(leaseA.ownedByWorkbench).toBe(true);
    expect(leaseA.cleanupPolicy).toBe('L1');

    // Advance past expiry, mark A released via reconciler, then acquire lease B with token 2.
    now += 2000;
    const rec = new DeviceLeaseReconciler(db, broker, {
      now: () => now,
      isOwnerProcessAlive: () => false,
      cleanupAndFinalize: async () => 'clean',
    });
    const recRes = await rec.reconcile();
    expect(recRes.released).toContain(leaseA.leaseId);

    const leaseB = await broker.acquire({ requirement: { platform: 'ios' }, owner: { taskId: 'taskB' }, ttlMs: 60_000, noWait: true });
    expect(leaseB.leaseId).not.toBe(leaseA.leaseId);
    expect(leaseB.fencingToken).toBeGreaterThan(leaseA.fencingToken);
    expect(leaseB.fencingToken).toBe(2);

    // Old holder heartbeats with leaseA -> rejected and B unchanged.
    await expect(broker.heartbeat(leaseA.leaseId, leaseA.fencingToken)).rejects.toThrow(DeviceLeaseError);
    // Stale fencingToken passed against new leaseB -> rejected and B unchanged.
    await expect(broker.heartbeat(leaseB.leaseId, leaseA.fencingToken)).rejects.toThrow(DeviceLeaseError);
    await expect(broker.release(leaseB.leaseId, { fencingToken: leaseA.fencingToken, finalState: 'dirty' })).rejects.toThrow(DeviceLeaseError);
    // Old leaseId release call (already released) is idempotent no-op and leaves B active.
    const oldRel = await broker.release(leaseA.leaseId, { finalState: 'dirty' });
    expect(oldRel.status).toBe('released');

    const stillB = await broker.heartbeat(leaseB.leaseId, leaseB.fencingToken);
    expect(stillB.status).toBe('active');
    expect(stillB.fencingToken).toBe(leaseB.fencingToken);
    const rowB = db.prepare('SELECT state, fencing_token FROM device_leases WHERE lease_id = ?').get(leaseB.leaseId) as { state: string; fencing_token: number };
    expect(rowB.state).toBe('active');
    expect(rowB.fencing_token).toBe(leaseB.fencingToken);
    expect((db.prepare('SELECT state FROM devices WHERE id = ?').get('dev1') as { state: string }).state).not.toBe('dirty');
  });
});

describe('queue wakeup on release and quarantine exclusion', () => {
  it('release wakes higher-priority queued waiter first and lower-priority FIFO after next release', async () => {
    const db = makeDb();
    seedDevice(db, 'devA');
    seedDevice(db, 'devB');
    const broker = new DeviceBroker(db);
    const firstA = await broker.acquire({ requirement: { platform: 'ios' }, owner: { taskId: 't1' }, ttlMs: 10_000, noWait: true });
    const firstB = await broker.acquire({ requirement: { platform: 'ios' }, owner: { taskId: 't2' }, ttlMs: 10_000, noWait: true });
    expect(firstA.leaseId).not.toBe(firstB.leaseId);

    const wakeOrder: string[] = [];
    const pLow = broker.acquire({ requirement: { platform: 'ios' }, owner: { taskId: 't-low' }, priority: 1, waitTimeoutMs: 3000 }).then((l) => { wakeOrder.push('low'); return l; });
    const pHigh = broker.acquire({ requirement: { platform: 'ios' }, owner: { taskId: 't-high' }, priority: 10, waitTimeoutMs: 3000 }).then((l) => { wakeOrder.push('high'); return l; });

    await new Promise((r) => setTimeout(r, 20));
    expect(broker.getQueueDepth()).toBe(2);

    await broker.release(firstA.leaseId, { finalState: 'clean' });
    const highLease = await pHigh;
    expect(wakeOrder).toEqual(['high']);
    expect(broker.getQueueDepth()).toBe(1);

    await broker.release(firstB.leaseId, { finalState: 'clean' });
    const lowLease = await pLow;
    expect(wakeOrder).toEqual(['high', 'low']);
    expect(highLease.leaseId).not.toBe(lowLease.leaseId);
    expect(lowLease.deviceId).not.toBe(highLease.deviceId);
  });
});

describe('quarantined devices never allocated even when idle', () => {
  it('quarantine marks device quarantined and excludes it from acquire until explicit health recovery', async () => {
    const db = makeDb();
    seedDevice(db, 'q1');
    const broker = new DeviceBroker(db, { defaultWaitTimeoutMs: 80 });

    broker.quarantine('q1', 'boot loop observed');
    expect((db.prepare('SELECT state FROM devices WHERE id = ?').get('q1') as { state: string }).state).toBe('quarantined');
    const res = await Promise.allSettled([
      broker.acquire({ requirement: { platform: 'ios', allowOwnedOnly: false }, noWait: true }),
      broker.acquire({ requirement: { platform: 'ios', allowOwnedOnly: false }, waitTimeoutMs: 80 }),
    ]);
    expect(res.every((r) => r.status === 'rejected')).toBe(true);

    // Inventory upsert with clean should not be relied upon for recovery: broker recover API restores explicitly.
    broker.recoverFromQuarantine('q1');
    const lease = await broker.acquire({ requirement: { platform: 'ios' }, noWait: true });
    expect(lease.deviceId).toBe('q1');
  });

  it('quarantine on actively leased device stops its heartbeat and hands lease to releasing', async () => {
    const db = makeDb();
    seedDevice(db, 'q2');
    const broker = new DeviceBroker(db);
    const l = await broker.acquire({ requirement: { platform: 'ios' }, ttlMs: 30_000, noWait: true });
    broker.quarantine('q2', 'sim crashed repeatedly');
    await expect(broker.heartbeat(l.leaseId, l.fencingToken)).rejects.toThrow();
    const row = db.prepare('SELECT state FROM device_leases WHERE lease_id = ?').get(l.leaseId) as { state: string };
    expect(row.state).toBe('releasing');
  });
});

describe('reconciler never wipes active referenced owners blindly and fair queue orders by priority/FIFO', () => {
  it('reconcile defers when owner process and active job still reference lease, and cleans dead unreferenced owner via callback', async () => {
    const db2 = makeDb();
    seedDevice(db2, 'liveDev', { poolId: 'p-live' });
    seedDevice(db2, 'deadDev', { poolId: 'p-dead' });
    let clock = 100_000;
    const b2 = new DeviceBroker(db2, { now: () => clock });
    const lA = await b2.acquire({ requirement: { platform: 'ios', poolId: 'p-live' }, owner: { taskId: 'taskLive', ownerPid: 2222 }, ttlMs: 1000, noWait: true });
    const lB = await b2.acquire({ requirement: { platform: 'ios', poolId: 'p-dead' }, owner: { taskId: 'taskDead', ownerPid: 3333 }, ttlMs: 1000, noWait: true });

    clock += 5000; // both leases expired by TTL
    const cleaned: string[] = [];
    const rec = new DeviceLeaseReconciler(db2, b2, {
      now: () => clock,
      isOwnerProcessAlive: (pid) => pid === 2222,
      isReferencedByActiveJob: (lease) => lease.taskId === 'taskLive',
      cleanupAndFinalize: async (lease) => { cleaned.push(lease.leaseId); return 'clean'; },
    });
    const r = await rec.reconcile();
    expect(r.deferred.map((d) => d.leaseId)).toContain(lA.leaseId);
    expect(cleaned).toEqual([lB.leaseId]);
    expect(r.released).toEqual([lB.leaseId]);

    // Live owner's device was never touched and its lease remains active (not stolen).
    expect((db2.prepare('SELECT state FROM device_leases WHERE lease_id = ?').get(lA.leaseId) as { state: string }).state).toBe('active');
    // Live owner can still heartbeat.
    const hb = await b2.heartbeat(lA.leaseId, lA.fencingToken);
    expect(hb.expiresAt).toBeGreaterThan(clock);
  });

  it('FairTicketQueue orders by priority desc then seq asc', async () => {
    const q = new FairTicketQueue<string, string>();
    const order: string[] = [];
    const t1 = q.enqueue({ ticketId: 'a', priority: 1, requirement: 'x' }, async () => 'ok');
    const t2 = q.enqueue({ ticketId: 'b', priority: 5, requirement: 'x' }, async () => 'ok');
    const t3 = q.enqueue({ ticketId: 'c', priority: 1, requirement: 'x' }, async () => 'ok');
    void t1; void t2; void t3;
    expect(q.orderedTicketIds()).toEqual(['b', 'a', 'c']);
    void order;
  });
});
