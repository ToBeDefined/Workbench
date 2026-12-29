import { afterEach, describe, expect, it } from 'vitest';
import { DatabaseSync } from 'node:sqlite';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DistributedLeaseBroker } from '../src/distributed-leases/broker.js';
import { assertWriteAllowed, RunnerFenceGuard } from '../src/distributed-leases/fence-enforcer.js';
import { QuarantineManager, reduceQuarantine } from '../src/distributed-leases/quarantine.js';
import { placeRunner } from '../src/placement/policy.js';

const PREFIX = 'wb-dist-leases-';
const roots: string[] = [];
const openDbs: DatabaseSync[] = [];

function makeMigratedDb(): { db: DatabaseSync; dbPath: string } {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), PREFIX));
  roots.push(dir);
  const dbPath = path.join(dir, 'control.sqlite');
  const db = new DatabaseSync(dbPath);
  openDbs.push(db);
  db.exec('PRAGMA busy_timeout = 2000;');
  // Apply 001..005 migration SQL files without importing @wb/storage (boundary-clean).
  const migrationsDir = path.resolve(process.cwd(), 'packages/storage/migrations');
  const files = fs.readdirSync(migrationsDir).filter((f) => /^\d{3}_.*\.sql$/.test(f)).sort();
  for (const file of files) {
    const version = Number(file.slice(0, 3));
    if (version < 1 || version > 5) continue;
    db.exec(fs.readFileSync(path.join(migrationsDir, file), 'utf8'));
  }
  return { db, dbPath };
}

afterEach(() => {
  while (openDbs.length > 0) {
    try { openDbs.pop()!.close(); } catch { /* ignore */ }
  }
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (roots.length > 0) {
    const d = roots.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (path.dirname(real) === tmpReal && path.basename(real).startsWith(PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch { /* ignore */ }
  }
});

describe('DistributedLeaseBroker, FenceEnforcer and QuarantineManager', () => {
  it('allows at most one active lease among 50 concurrent acquires on same resourceKey', () => {
    const { db } = makeMigratedDb();
    let now = 10_000;
    const brokers = [0, 1, 2, 3, 4].map(() => new DistributedLeaseBroker(db, { now: () => now }));

    const results = Array.from({ length: 50 }, (_, i) => brokers[i % brokers.length].acquire({
      resourceKey: 'thread:123',
      holderPrincipal: `runner-${i}`,
      holderGeneration: 1,
      ttlMs: 30_000,
    }));

    const winners = results.filter((r) => r.acquired);
    expect(winners).toHaveLength(1);
    expect(winners[0].fencingToken).toBe(1);
    expect(db.prepare('SELECT COUNT(*) AS c FROM distributed_leases').get()).toMatchObject({ c: 1 });
    expect(brokers[0].listActive(now)).toHaveLength(1);

    // After winner TTL expires, B takes over with strictly incremented token = 2.
    now += 30_001;
    const bTakeover = brokers[1].acquire({ resourceKey: 'thread:123', holderPrincipal: 'runner-B', holderGeneration: 1, ttlMs: 30_000 });
    expect(bTakeover.acquired).toBe(true);
    expect(bTakeover.fencingToken).toBe(2);
    expect(brokers[0].listActive(now)).toHaveLength(1);
    expect(brokers[0].listActive(now)[0].holderPrincipal).toBe('runner-B');
  });

  it('never reuses fencing token after release and rejects stale token A after B takeover with STALE_GENERATION', () => {
    const { db } = makeMigratedDb();
    const now = 50_000;
    const broker = new DistributedLeaseBroker(db, { now: () => now });

    const a1 = broker.acquire({ resourceKey: 'ws:alpha', holderPrincipal: 'runner-A', holderGeneration: 1, ttlMs: 5000 });
    expect(a1.fencingToken).toBe(1);

    // Normal release then re-acquire: token must still increment (never reuse).
    const rel = broker.release({ resourceKey: 'ws:alpha', holderPrincipal: 'runner-A', holderGeneration: 1, fencingToken: 1 });
    expect(rel.ok).toBe(true);
    expect(rel.released).toBe(true);

    const b1 = broker.acquire({ resourceKey: 'ws:alpha', holderPrincipal: 'runner-B', holderGeneration: 1, ttlMs: 5000 });
    expect(b1.fencingToken).toBe(2);

    // A holds old token=1: 100 checks all return STALE_GENERATION.
    for (let i = 0; i < 100; i += 1) {
      const check = assertWriteAllowed({ lease: b1.lease, presentedToken: 1, holderPrincipal: 'runner-A', holderGeneration: 1, now });
      expect(check.ok).toBe(false);
      expect(check.code).toBe('STALE_GENERATION');
    }

    // B with correct token and generation passes.
    expect(assertWriteAllowed({ lease: b1.lease, presentedToken: 2, holderPrincipal: 'runner-B', holderGeneration: 1, now }).ok).toBe(true);

    // Simulated network partition: B expires -> C takes over token=3; A tries Runner-local guard + Control check.
    const future = now + 10_000;
    const cTake = broker.acquire({ resourceKey: 'ws:alpha', holderPrincipal: 'runner-C', holderGeneration: 1, ttlMs: 5000, now: future });
    expect(cTake.fencingToken).toBe(3);

    const runnerGuardA = new RunnerFenceGuard();
    runnerGuardA.restoreBindingLease('bind-A', 1);
    runnerGuardA.handleLeaseRevoked('bind-A', 3);
    expect(runnerGuardA.assertLocalWriteAllowed('bind-A', 1).ok).toBe(false);
    expect(runnerGuardA.assertLocalWriteAllowed('bind-A', 1).code).toBe('STALE_GENERATION');
  });

  it('moves unreachable runner to quarantine: cancels queued, marks in-flight interrupted_unknown, no kill/wipe effects', () => {
    let now = 1000;
    const qm = new QuarantineManager({ now: () => now });

    qm.reportHeartbeatDelayed('runner-1');
    expect(qm.getState('runner-1').status).toBe('healthy');
    qm.reportHeartbeatDelayed('runner-1');
    expect(qm.getState('runner-1').status).toBe('suspect');

    now += 60_000;
    const q = qm.quarantine('runner-1', 'heartbeat_lost_beyond_ttl');
    expect(q.status).toBe('quarantined');
    expect(qm.getState('runner-1').reason).toBe('heartbeat_lost_beyond_ttl');
    expect(qm.canAssignNewWork('runner-1')).toBe(false);

    // Placement hard filter excludes quarantined runner.
    const placement = placeRunner({
      requirement: { os: 'darwin', platforms: ['ios'] },
      runners: [{ runnerId: 'runner-1', status: 'quarantined', labels: { os: 'darwin', platforms: ['ios'] }, activeSlots: 0, maxConcurrentJobs: 2 }],
    });
    expect(placement.decision).toBe('queued');

    expect(qm.cancelledQueued).toEqual([{ runnerId: 'runner-1', reason: 'heartbeat_lost_beyond_ttl' }]);
    expect(qm.interruptedUnknown).toEqual([{ runnerId: 'runner-1', reason: 'heartbeat_lost_beyond_ttl', status: 'interrupted_unknown' }]);
    expect(qm.auditLog.some((a) => a.reason === 'heartbeat_lost_beyond_ttl')).toBe(true);

    // Effects must never include kill/wipe/erase.
    const allEffects = q.effects.map((e) => e.type).join(' ');
    expect(allEffects).not.toMatch(/kill|wipe|erase|destroy/i);

    // quarantine(reason) idempotent on repeat without duplicating side-effect records.
    const beforeCounts = qm.interruptedUnknown.length;
    qm.quarantine('runner-1', 'duplicate');
    expect(qm.interruptedUnknown).toHaveLength(beforeCounts);

    // Explicit reconcile flow: quarantined -> draining_recover -> online.
    qm.reconcile('runner-1');
    expect(qm.getState('runner-1').status).toBe('draining_recover');
    qm.completeReconcile('runner-1');
    expect(qm.getState('runner-1').status).toBe('online');
    expect(qm.canAssignNewWork('runner-1')).toBe(true);

    // Pure reducer cross-check from strings.
    const s1 = reduceQuarantine('online', { type: 'generation_mismatch', reason: 'gen changed' });
    expect(s1.status).toBe('quarantined');
    expect(s1.effects.every((e) => !/kill|wipe/i.test(e.type))).toBe(true);
  });

  it('rejects renew with wrong holderGeneration or mismatched fencing token', () => {
    const { db } = makeMigratedDb();
    const now = 5000;
    const broker = new DistributedLeaseBroker(db, { now: () => now });

    const a = broker.acquire({ resourceKey: 'task:9', holderPrincipal: 'principal-1', holderGeneration: 7, ttlMs: 10_000 });
    expect(a.ok).toBe(true);

    // Wrong holderGeneration (old process generation after restart).
    const wrongGen = broker.renew({ resourceKey: 'task:9', holderPrincipal: 'principal-1', holderGeneration: 6, fencingToken: a.fencingToken });
    expect(wrongGen.ok).toBe(false);
    expect(wrongGen.renewed).toBe(false);
    expect(wrongGen.code).toBe('STALE_GENERATION');

    const wrongToken = broker.renew({ resourceKey: 'task:9', holderPrincipal: 'principal-1', holderGeneration: 7, fencingToken: 999 });
    expect(wrongToken.ok).toBe(false);

    const rightRenew = broker.renew({ resourceKey: 'task:9', holderPrincipal: 'principal-1', holderGeneration: 7, fencingToken: a.fencingToken, ttlMs: 20_000 });
    expect(rightRenew.ok).toBe(true);
    expect(rightRenew.expiresAt).toBe(now + 20_000);
  });
});
