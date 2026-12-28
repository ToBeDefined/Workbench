import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import type { DatabaseSync } from 'node:sqlite';
import { openDatabase, closeDatabase } from '../src/db.js';
import { runMigrations } from '../src/migrate.js';
import { inTransaction } from '../src/tx.js';
import {
  CLAIM_PENDING_SQL,
  CLAIM_EXPIRED_LEASED_SQL,
  enqueueOutbox,
  claimOutbox,
  completeOutbox,
  failOutbox,
  heartbeatOutbox,
  releaseOutbox,
} from '../src/outbox.js';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

function openTestDb(p: string): DatabaseSync {
  const db = openDatabase(p);
  dbs.push(db);
  runMigrations(db, { upToVersion: 1 });
  return db;
}

afterEach(() => {
  while (dbs.length) {
    try {
      closeDatabase(dbs.pop()!);
    } catch {}
  }
  while (dirs.length) {
    const d = dirs.pop()!;
    if (d.startsWith(os.tmpdir())) fs.rmSync(d, { recursive: true, force: true });
  }
});

describe('claimOutbox SQL shape & concurrency safety', () => {
  it('source keeps pending and expired-leased queries separate without OR merge', () => {
    const src = fs.readFileSync(path.join(process.cwd(), 'packages/storage/src/outbox.ts'), 'utf8');
    expect(CLAIM_PENDING_SQL).toContain("status = 'pending'");
    expect(CLAIM_PENDING_SQL).not.toMatch(/\bOR\b/i);
    expect(CLAIM_EXPIRED_LEASED_SQL).toContain("status = 'leased'");
    expect(CLAIM_EXPIRED_LEASED_SQL).not.toMatch(/\bOR\b/i);
    expect(src).not.toMatch(/WHERE[^;`"]*status\s*=\s*'pending'[^;`"]*\bOR\b[^;`"]*status\s*=\s*'leased'/i);
    expect(src).not.toMatch(/WHERE[^;`"]*status\s*=\s*'leased'[^;`"]*\bOR\b[^;`"]*status\s*=\s*'pending'/i);
  });

  it('two concurrent workers on separate DB connections never claim the same outbox row', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-obx-cc-'));
    dirs.push(dir);
    const dbPath = path.join(dir, 'w.db');
    const seedDb = openTestDb(dbPath);
    for (let i = 0; i < 60; i++) {
      enqueueOutbox(seedDb, { lane: 'agent', kind: 'prompt', dedupeKey: `dk-cc-${i}`, payload: { i }, notBefore: 100 }, 100);
    }

    const dbA = openTestDb(dbPath);
    const dbB = openTestDb(dbPath);
    const idsA = new Set<string>();
    const idsB = new Set<string>();

    await Promise.all([
      (async () => {
        for (let r = 0; r < 12; r++) {
          const claimed = claimOutbox({ db: dbA, lane: 'agent', workerId: 'worker-A', limit: 5, leaseMs: 60_000, now: 1000 });
          for (const c of claimed) {
            expect(idsA.has(c.id)).toBe(false);
            idsA.add(c.id);
          }
          await new Promise((res) => setImmediate(res));
        }
      })(),
      (async () => {
        for (let r = 0; r < 12; r++) {
          const claimed = claimOutbox({ db: dbB, lane: 'agent', workerId: 'worker-B', limit: 5, leaseMs: 60_000, now: 1000 });
          for (const c of claimed) {
            expect(idsB.has(c.id)).toBe(false);
            idsB.add(c.id);
          }
          await new Promise((res) => setImmediate(res));
        }
      })(),
    ]);

    for (const id of idsA) expect(idsB.has(id)).toBe(false);
    expect(idsA.size + idsB.size).toBe(60);
    // Different lanes do not steal from each other (lane isolation)
    enqueueOutbox(seedDb, { lane: 'cancel', kind: 'abort', dedupeKey: 'dk-cancel-1', payload: {}, notBefore: 100 }, 100);
    const cancelClaim = claimOutbox({ db: dbA, lane: 'cancel', workerId: 'w-cancel', limit: 5, now: 1000 });
    expect(cancelClaim).toHaveLength(1);
    expect(cancelClaim[0].lane).toBe('cancel');
  });

  it('lane aggregate pending backlog metric is isolated and accurate', () => {
    const db = openTestDb(':memory:');
    for (let i = 0; i < 5; i++) enqueueOutbox(db, { lane: 'agent', kind: 'k', dedupeKey: `a${i}`, payload: {} }, 10);
    for (let i = 0; i < 2; i++) enqueueOutbox(db, { lane: 'cancel', kind: 'k', dedupeKey: `c${i}`, payload: {} }, 10);
    const a = claimOutbox({ db, lane: 'cancel', workerId: 'w', limit: 10, now: 20 });
    expect(a).toHaveLength(2); // cancel lane not blocked by agent backlog
  });
});

describe('lease completion fencing, backoff & bounded payloads', () => {
  it('rejects wrong leaseOwner, expired worker completion after re-claim, and preserves artifact links on done', () => {
    const db = openTestDb(':memory:');
    const sha = 'c'.repeat(64);
    db.prepare("INSERT INTO artifacts (sha256, bytes, mime_type, rel_path, created_at) VALUES (?, 10, 'text/plain', 'x', 1)").run(sha);
    enqueueOutbox(db, { lane: 'agent', kind: 'prompt', dedupeKey: 'dk-lease', payload: { hello: 1 }, artifactRefs: [sha], generation: 3 }, 1000);

    const first = claimOutbox({ db, lane: 'agent', workerId: 'w1', leaseMs: 50, now: 1000, limit: 5 });
    expect(first).toHaveLength(1);
    const id = first[0].id;

    expect(() => completeOutbox({ db, id, leaseOwner: 'wrong-worker', expectedGeneration: 3, now: 1010 })).toThrow(/STALE_GENERATION|lease/);
    expect(() => completeOutbox({ db, id, leaseOwner: 'w1', expectedGeneration: 99, now: 1010 })).toThrow(/generation/);

    // Lease expires at 1050, w2 reclaims at 1060
    const reclaimed = claimOutbox({ db, lane: 'agent', workerId: 'w2', leaseMs: 1000, now: 1060, limit: 5 });
    expect(reclaimed.map((r) => r.id)).toEqual([id]);
    expect(reclaimed[0].attempts).toBe(2);

    // Old w1 cannot complete after reclaim (owner changed)
    expect(() => completeOutbox({ db, id, leaseOwner: 'w1', expectedGeneration: 3, now: 1070 })).toThrow();

    const hb = heartbeatOutbox(db, id, 'w2', 2000, 1070);
    expect(hb.leaseExpiresAt).toBe(3070);

    const done = completeOutbox({ db, id, leaseOwner: 'w2', expectedGeneration: 3, now: 1080 });
    expect(done.status).toBe('done');
    // Links retained until retention TTL
    expect(db.prepare("SELECT count(*) AS c FROM artifact_links WHERE owner_kind='outbox' AND owner_id=?").get(id)).toEqual({ c: 1 });

    // releaseOutbox returns to pending for unclaimed items
    enqueueOutbox(db, { lane: 'agent', kind: 'k', dedupeKey: 'dk-rel', payload: {} }, 2000);
    const relItem = claimOutbox({ db, lane: 'agent', workerId: 'w1', now: 2000 })[0];
    const released = releaseOutbox(db, relItem.id, 'w1', 2001);
    expect(released.status).toBe('pending');
  });

  it('exponential retry backoff 1s->2s->... capped at 60s and non-retryable goes failed', () => {
    const db = openTestDb(':memory:');
    enqueueOutbox(db, { lane: 'agent', kind: 'k', dedupeKey: 'dk-bo', payload: {} }, 0);
    let now = 100_000;
    let expectedBackoff = 1000;
    for (let attempt = 1; attempt <= 8; attempt++) {
      const c = claimOutbox({ db, lane: 'agent', workerId: 'w', now, limit: 5 })[0];
      expect(c).toBeDefined();
      expect(c.attempts).toBe(attempt);
      const failed = failOutbox({ db, id: c.id, leaseOwner: 'w', now, error: 'transient', retryable: true });
      expect(failed.status).toBe('pending');
      expect(failed.notBefore - now).toBe(expectedBackoff);
      // Not claimable before not_before
      expect(claimOutbox({ db, lane: 'agent', workerId: 'w', now: now + expectedBackoff - 1, limit: 5 })).toHaveLength(0);
      now = failed.notBefore;
      expectedBackoff = Math.min(60_000, expectedBackoff * 2);
    }
    expect(expectedBackoff).toBe(60_000);

    enqueueOutbox(db, { lane: 'agent', kind: 'k', dedupeKey: 'dk-nr', payload: {} }, now);
    const nr = claimOutbox({ db, lane: 'agent', workerId: 'w', now, limit: 5 })[0];
    expect(failOutbox({ db, id: nr.id, leaseOwner: 'w', now, error: 'fatal', retryable: false }).status).toBe('failed');
  });

  it('rejects inline payload > 256 KiB', () => {
    const db = openTestDb(':memory:');
    expect(() => enqueueOutbox(db, { lane: 'agent', kind: 'k', dedupeKey: 'dk-big', payload: { blob: 'x'.repeat(300 * 1024) } })).toThrow(/FRAME_TOO_LARGE|256 KiB/);
  });

  it('20万行 done 历史下 claim 仍走部分索引 SEARCH 且延迟 < 0.5ms', { timeout: 90_000 }, () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-obx-bulk-'));
    dirs.push(dir);
    const db = openTestDb(path.join(dir, 'bulk.db'));

    const insertSql = `INSERT INTO outbox (id, lane, kind, generation, dedupe_key, payload_json, status, attempts, not_before, created_at, updated_at) VALUES (?, 'agent', 'prompt', 0, ?, '{}', 'done', 1, 1, 1, 1)`;
    inTransaction(db, () => {
      const stmt = db.prepare(insertSql);
      for (let i = 0; i < 200_000; i++) {
        stmt.run(`done_${i}`, `dk_done_${i}`);
      }
    });

    // 1 live pending row that will be claimed
    enqueueOutbox(db, { lane: 'agent', kind: 'k', dedupeKey: 'live-1', payload: { live: true } }, 10);

    for (const [sql, params] of [
      [CLAIM_PENDING_SQL, ['agent', Date.now(), 10]],
      [CLAIM_EXPIRED_LEASED_SQL, ['agent', Date.now(), 10]],
    ] as const) {
      const plan = db.prepare('EXPLAIN QUERY PLAN ' + sql).all(...params).map((r) => String((r as { detail: string }).detail)).join(' | ');
      expect(plan).toContain('SEARCH outbox USING INDEX outbox_live_');
      expect(plan).not.toContain('SCAN ');
    }

    const first = claimOutbox({ db, lane: 'agent', workerId: 'w-fast', now: Date.now(), limit: 10 });
    expect(first.map((r) => r.dedupeKey)).toEqual(['live-1']);

    const durations: number[] = [];
    for (let i = 0; i < 200; i++) {
      const t0 = performance.now();
      claimOutbox({ db, lane: 'agent', workerId: 'w-fast', now: Date.now(), limit: 10 });
      durations.push(performance.now() - t0);
    }
    durations.sort((a, b) => a - b);
    const mean = durations.reduce((a, b) => a + b, 0) / durations.length;
    const p95 = durations[Math.floor(durations.length * 0.95)];
    expect(p95).toBeLessThan(0.5);
    expect(mean).toBeLessThan(0.5);
  });
});
