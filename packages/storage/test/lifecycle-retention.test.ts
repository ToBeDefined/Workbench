import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import zlib from 'node:zlib';
import { execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '../src/db.js';
import { runMigrations } from '../src/migrate.js';
import { inTransaction } from '../src/tx.js';
import { EventStore } from '../src/event-store.js';
import {
  DEFAULT_LIFECYCLE_POLICY,
  normalizeLifecyclePolicy,
  sweepRetention,
  archiveAndPruneEvents,
  getHotEventsOldestAvailableSeq,
  RETENTION_SQL,
} from '../src/lifecycle/retention.js';

const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..', '..');
const tsxLoader = import.meta.resolve('tsx');

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

afterEach(() => {
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 }); } catch {}
  }
});

function makeTmp(prefix = 'wb-lifecycle-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  dirs.push(d);
  return d;
}

function setupDb() {
  const dir = makeTmp();
  const dbPath = path.join(dir, 'wb.db');
  const db = openDatabase(dbPath);
  runMigrations(db);
  dbs.push(db);
  return { dir, db, dbPath };
}

function putCasBlob(casDir: string, db: DatabaseSync, label: string, createdAt = Date.now()): { sha256: string; absPath: string; relPath: string } {
  const bytes = Buffer.from(`cas-content-${label}`, 'utf8');
  const sha256 = crypto.createHash('sha256').update(bytes).digest('hex');
  const relPath = `${sha256.slice(0, 2)}/${sha256}.bin`;
  const absPath = path.join(casDir, relPath);
  fs.mkdirSync(path.dirname(absPath), { recursive: true });
  fs.writeFileSync(absPath, bytes, { mode: 0o600 });
  db.prepare('INSERT OR REPLACE INTO artifacts (sha256, bytes, mime_type, rel_path, keep_until, created_at) VALUES (?, ?, ?, ?, NULL, ?)')
    .run(sha256, bytes.length, 'application/octet-stream', relPath, createdAt);
  return { sha256, absPath, relPath };
}

function linkBlob(db: DatabaseSync, sha256: string, ownerKind: string, ownerId: string): void {
  inTransaction(db, () => {
    db.prepare('INSERT OR IGNORE INTO artifact_links (sha256, owner_kind, owner_id) VALUES (?, ?, ?)').run(sha256, ownerKind, ownerId);
  });
}

function insertOutboxRow(db: DatabaseSync, id: string, status: string, updatedAt: number, leaseExpiresAt: number | null = null): void {
  db.prepare(
    `INSERT INTO outbox (id, lane, kind, run_id, work_unit_id, generation, dedupe_key, payload_json, status, lease_owner, lease_expires_at, attempts, not_before, last_error, created_at, updated_at)
     VALUES (?, 'lane', 'prompt.deliver', NULL, NULL, 1, ?, '{}', ?, NULL, ?, 0, 0, NULL, ?, ?)`,
  ).run(id, `dk_${id}`, status, leaseExpiresAt, updatedAt, updatedAt);
}

function runTsxScript(scriptBody: string, args: string[] = []): string {
  const dir = makeTmp('wb-tsx-script-');
  const sp = path.join(dir, 'runner.mts');
  fs.writeFileSync(sp, scriptBody, 'utf8');
  return execFileSync(process.execPath, ['--conditions=source', '--import', tsxLoader, sp, ...args], {
    encoding: 'utf8',
    timeout: 90_000,
    maxBuffer: 16 * 1024 * 1024,
    env: {
      PATH: process.env.PATH || '/usr/bin:/bin',
      HOME: dir,
      TMPDIR: os.tmpdir(),
      LANG: 'C.UTF-8',
    },
  }).trim();
}

describe('M1-DLC-01 LifecyclePolicy & sweepRetention', () => {
  it('DEFAULT_LIFECYCLE_POLICY frozen values and inboxDedupTtlMs 7-day minimum guard', () => {
    expect(DEFAULT_LIFECYCLE_POLICY.outboxDoneTtlMs).toBe(7 * 86_400_000);
    expect(DEFAULT_LIFECYCLE_POLICY.outboxFailedTtlMs).toBe(14 * 86_400_000);
    expect(DEFAULT_LIFECYCLE_POLICY.inboxDedupTtlMs).toBe(30 * 86_400_000);
    expect(DEFAULT_LIFECYCLE_POLICY.commandReceiptTtlMs).toBe(30 * 86_400_000);
    expect(DEFAULT_LIFECYCLE_POLICY.hotEventsTtlMs).toBe(14 * 86_400_000);
    expect(DEFAULT_LIFECYCLE_POLICY.poolRollingTtlMs).toBe(7 * 86_400_000);
    expect(DEFAULT_LIFECYCLE_POLICY.poolRollingKeepCount).toBe(3);
    expect(DEFAULT_LIFECYCLE_POLICY.batchRows).toBe(1_000);
    expect(DEFAULT_LIFECYCLE_POLICY.hotEventsMaxBytes).toBe(3 * 1024 ** 3);
    expect(DEFAULT_LIFECYCLE_POLICY.hotEventsMaxRows).toBe(1_500_000);
    expect(Object.isFrozen(DEFAULT_LIFECYCLE_POLICY)).toBe(true);

    expect(() => normalizeLifecyclePolicy({ inboxDedupTtlMs: 6 * 86_400_000 })).toThrow(/7 days|inboxDedupTtlMs/i);
    try {
      normalizeLifecyclePolicy({ inboxDedupTtlMs: 1_000 });
      throw new Error('should have thrown');
    } catch (e) {
      expect((e as { code?: string }).code).toBe('INVALID_INPUT');
    }
    expect(normalizeLifecyclePolicy({ inboxDedupTtlMs: 7 * 86_400_000 }).inboxDedupTtlMs).toBe(7 * 86_400_000);
  });

  it('sweepRetention TTL & dryRun & non-terminal outbox protection, injected UnlinkOwnerPort, and real CAS GC link reachability', async () => {
    const { dir, db } = setupDb();
    const casDir = path.join(dir, 'cas');
    const now = Date.now();
    const day = 86_400_000;

    // Outbox rows:
    insertOutboxRow(db, 'ob_done_old', 'done', now - 8 * day);
    insertOutboxRow(db, 'ob_cancel_old', 'cancelled', now - 8 * day);
    insertOutboxRow(db, 'ob_failed_mid', 'failed', now - 8 * day); // failed TTL 14d -> keep
    insertOutboxRow(db, 'ob_failed_old', 'failed', now - 15 * day); // delete
    insertOutboxRow(db, 'ob_pending_old', 'pending', now - 60 * day); // non-terminal -> keep
    insertOutboxRow(db, 'ob_leased_old', 'leased', now - 60 * day, now + day); // leased unexpired -> keep
    insertOutboxRow(db, 'ob_done_lease_future', 'done', now - 8 * day, now + day); // unexpired lease -> keep

    // Blobs: b1 only linked to ob_done_old (will become unlinked -> GC reclaims); b2 linked to ob_done_old AND ob_pending_old (stays linked)
    const b1 = putCasBlob(casDir, db, 'blob1', now - 30 * day);
    const b2 = putCasBlob(casDir, db, 'blob2', now - 30 * day);
    linkBlob(db, b1.sha256, 'outbox', 'ob_done_old');
    linkBlob(db, b1.sha256, 'outbox', 'ob_failed_old'); // b1 linked to 2 cleaned outbox rows (tests all links removed)
    linkBlob(db, b2.sha256, 'outbox', 'ob_done_old');
    linkBlob(db, b2.sha256, 'outbox', 'ob_pending_old');

    const beforeOutboxRows = Number((db.prepare('SELECT COUNT(*) AS c FROM outbox').get() as { c: number }).c);
    const beforeLinks = Number((db.prepare('SELECT COUNT(*) AS c FROM artifact_links').get() as { c: number }).c);

    const dry = sweepRetention({ db, now, dryRun: true, policy: { batchRows: 2 } });
    expect(dry.dryRun).toBe(true);
    expect(dry.outbox.deletedCount).toBe(0);
    expect(dry.outbox.candidateCount).toBe(3);
    expect(Number((db.prepare('SELECT COUNT(*) AS c FROM outbox').get() as { c: number }).c)).toBe(beforeOutboxRows);
    expect(Number((db.prepare('SELECT COUNT(*) AS c FROM artifact_links').get() as { c: number }).c)).toBe(beforeLinks);

    // Real sweep with injected UnlinkOwnerPort spy (pure SQL implementation in test wrapper)
    const unlinkedCalls: string[] = [];
    const customUnlink = (tx: DatabaseSync, kind: string, id: string): number => {
      unlinkedCalls.push(`${kind}:${id}`);
      return Number(tx.prepare('DELETE FROM artifact_links WHERE owner_kind = ? AND owner_id = ?').run(kind, id).changes);
    };
    const real = sweepRetention({ db, now, policy: { batchRows: 2 }, unlinkOwnerInTx: customUnlink });
    expect(real.dryRun).toBe(false);
    expect(real.outbox.candidateCount).toBe(3);
    expect(real.outbox.deletedCount).toBe(3);
    expect(unlinkedCalls.filter((x) => x.startsWith('outbox:')).sort()).toEqual(['outbox:ob_cancel_old', 'outbox:ob_done_old', 'outbox:ob_failed_old']);
    expect(real.outbox.freedArtifactLinks).toBe(3); // b1 on ob_done_old + b2 on ob_done_old + b1 on ob_failed_old = 3 links

    const remainingIds = (db.prepare('SELECT id FROM outbox ORDER BY id').all() as Array<{ id: string }>).map((r) => r.id);
    expect(remainingIds.sort()).toEqual(['ob_done_lease_future', 'ob_failed_mid', 'ob_leased_old', 'ob_pending_old']);
    // Links of cleaned outbox removed; link for ob_pending_old on b2 remains
    expect(Number((db.prepare("SELECT COUNT(*) AS c FROM artifact_links WHERE owner_kind = 'outbox' AND owner_id IN ('ob_done_old','ob_failed_old')").get() as { c: number }).c)).toBe(0);
    expect(Number((db.prepare('SELECT COUNT(*) AS c FROM artifact_links WHERE sha256 = ?').get(b2.sha256) as { c: number }).c)).toBe(1);

    // Real GC from M0-ART-01 via subprocess (tests cannot import @wb/artifacts directly due to storage layering):
    // b1 has 0 links now -> GC reclaims blob file; b2 still linked -> survives GC.
    const gcOut = runTsxScript(
      `
      const dbPath = process.argv[2]!;
      const casDir = process.argv[3]!;
      const { openArtifactStore } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'packages/artifacts/src/cas.ts')).href)});
      const { DatabaseSync } = await import('node:sqlite');
      const db = new DatabaseSync(dbPath);
      db.exec('PRAGMA busy_timeout = 10000;');
      // OpenArtifactStore expects DatabaseSync instance on same file; use separate connection via openArtifactStore opts db cast
      const cas = await openArtifactStore({ casRoot: casDir, db: db as never });
      const res = await cas.collectGarbage({ graceMs: 0, now: ${now + 1_000_000_000} });
      db.close();
      process.stdout.write(JSON.stringify(res));
      `,
      [dbPathForTest(db), casDir],
    );
    const gcRes = JSON.parse(gcOut) as { deleted: number; deferred?: string };
    expect(gcRes.deferred).toBeUndefined();
    expect(fs.existsSync(b1.absPath)).toBe(false); // unlinked blob1 reclaimed by real GC
    expect(fs.existsSync(b2.absPath)).toBe(true); // still-linked blob2 survives GC
  });

  it('command_receipts TTL and non-terminal outbox skip, inbox_dedup TTL floor, EXPLAIN QUERY PLAN all hit indexes without table SCAN', () => {
    const { db } = setupDb();
    const now = Date.now();
    const day = 86_400_000;

    // Receipts
    const insR = db.prepare('INSERT INTO command_receipts (command_id, principal_id, payload_hash, status, result_json, created_at, updated_at) VALUES (?, ?, ?, ?, NULL, ?, ?)');
    insR.run('rcpt_ok', 'p', 'h', 'committed', now - 40 * day, now - 31 * day);
    insR.run('rcpt_with_open_ob', 'p', 'h', 'committed', now - 40 * day, now - 40 * day);
    insR.run('rcpt_received', 'p', 'h', 'received', now - 40 * day, now - 40 * day);
    insR.run('rcpt_failed_old', 'p', 'h', 'failed', now - 40 * day, now - 40 * day);
    insertOutboxRow(db, 'rcpt_with_open_ob', 'pending', now); // non-terminal outbox linked by id == command_id
    insertOutboxRow(db, 'rcpt_failed_old', 'done', now - 40 * day); // terminal outbox -> receipt cleanable (outbox itself also cleaned as old done)

    // Inbox dedup rows
    db.prepare('INSERT INTO inbox_dedup (source, external_id, received_at) VALUES (?, ?, ?)').run('s', 'old_31d', now - 31 * day);
    db.prepare('INSERT INTO inbox_dedup (source, external_id, received_at) VALUES (?, ?, ?)').run('s', 'mid_10d', now - 10 * day);

    // EXPLAIN checks on real DB
    const explainCases: Array<{ sql: string; params: Array<string | number>; expectedIndex: string }> = [
      { sql: RETENTION_SQL.outboxDoneCandidates, params: [now - day, now, 10], expectedIndex: 'outbox_status_updated' },
      { sql: RETENTION_SQL.outboxFailedCandidates, params: [now - day, now, 10], expectedIndex: 'outbox_status_updated' },
      { sql: RETENTION_SQL.inboxDedupByReceived, params: [now - day, 10], expectedIndex: 'inbox_dedup_received' },
      { sql: RETENTION_SQL.commandReceiptCandidates, params: [now - day, 10], expectedIndex: 'command_receipts_status_updated' },
    ];
    for (const c of explainCases) {
      const plan = db.prepare('EXPLAIN QUERY PLAN ' + c.sql).all(...c.params) as Array<{ detail: string }>;
      const details = plan.map((r) => String(r.detail));
      for (const d of details) {
        expect(d, `no full table SCAN in: ${d}`).not.toMatch(/\bSCAN\s+(outbox|inbox_dedup|command_receipts|o|artifact_links)\b/i);
      }
      expect(details.some((d) => d.includes(c.expectedIndex) && d.includes('INDEX'))).toBe(true);
    }

    // Delete & link SQL EXPLAIN checks (PK / index lookups)
    for (const [sql, params] of [
      ['DELETE FROM outbox WHERE id IN (?, ?) AND status IN (\'done\',\'failed\')', ['a', 'b']],
      ['DELETE FROM inbox_dedup WHERE rowid IN (?, ?)', [1, 2]],
      ['DELETE FROM command_receipts WHERE command_id IN (?, ?)', ['a', 'b']],
      ['DELETE FROM artifact_links WHERE owner_kind = ? AND owner_id IN (?, ?)', ['outbox', 'a', 'b']],
      ['DELETE FROM events WHERE seq >= ? AND seq < ?', [1, 5]],
    ] as Array<[string, Array<string | number>]>) {
      const plan = db.prepare('EXPLAIN QUERY PLAN ' + sql).all(...params) as Array<{ detail: string }>;
      const joined = plan.map((r) => r.detail).join(' | ');
      expect(joined).not.toMatch(/\bSCAN\b/i);
      expect(joined).toMatch(/USING .*INDEX|INTEGER PRIMARY KEY/);
    }

    const rep = sweepRetention({ db, now, policy: { batchRows: 1 } });
    expect(rep.commandReceipts.deletedCount).toBe(2); // rcpt_ok and rcpt_failed_old
    expect(rep.commandReceipts.skippedProtected).toBe(1); // rcpt_with_open_ob protected by non-terminal outbox
    expect(Number((db.prepare("SELECT COUNT(*) AS c FROM command_receipts WHERE command_id = 'rcpt_with_open_ob'").get() as { c: number }).c)).toBe(1);
    expect(Number((db.prepare("SELECT COUNT(*) AS c FROM command_receipts WHERE command_id = 'rcpt_received'").get() as { c: number }).c)).toBe(1);

    expect(rep.inboxDedup.deletedCount).toBe(1);
    const inboxIds = (db.prepare('SELECT external_id FROM inbox_dedup').all() as Array<{ external_id: string }>).map((r) => r.external_id);
    expect(inboxIds).toEqual(['mid_10d']);
  });

  it('pool rolling sweep rule inside storage matches pool broker enforcePoolBackupRetention behavior (subprocess cross-check)', () => {
    const script = `
      const { openDatabase } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'packages/storage/src/db.ts')).href)});
      const { runMigrations } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'packages/storage/src/migrate.ts')).href)});
      const { sweepRetention } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'packages/storage/src/lifecycle/retention.ts')).href)});
      const { enforcePoolBackupRetention } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'packages/workspace/src/pool/directory-pool-broker.ts')).href)});

      const fs = await import('node:fs');
      const os = await import('node:os');
      const pathMod = await import('node:path');
      const tmpRoot = fs.mkdtempSync(pathMod.join(os.tmpdir(), 'wb-twin-dbs-'));
      const mkDb = (label) => {
        const db = openDatabase(pathMod.join(tmpRoot, label + '.db'));
        runMigrations(db);
        db.prepare("INSERT INTO directory_pools (id, project_key, runner_id, name, parent_dir, ownership, created_at, updated_at) VALUES ('p1', 'k', 'r', 'n', ?, 'dedicated', 1, 1)").run('/tmp/p1-' + label);
        db.prepare("INSERT INTO pool_slots (id, pool_id, runner_id, canonical_path, display_name, ownership, state, enabled, created_at, updated_at) VALUES ('sl1', 'p1', 'r', ?, 's', 'dedicated', 'available', 1, 1, 1)").run('/tmp/sl1-' + label);
        return db;
      };
      const dbA = mkDb('wa');
      const dbB = mkDb('wb');
      const now = 1_000_000_000;
      const mkRows = (db, prefix) => {
        for (let i = 0; i < 5; i++) {
          const id = 'bk' + i;
          db.prepare("INSERT INTO pool_backups (id, pool_slot_id, task_id, lease_id, backup_kind, tier, manifest_json, keep_until, cleaned_at, created_at) VALUES (?, 'sl1', NULL, NULL, 'release', 'rolling', '{}', ?, NULL, ?)").run(prefix + '_' + id, now + i * 100 + 100_000, now + i * 100);
        }
        db.prepare("INSERT INTO pool_backups (id, pool_slot_id, task_id, lease_id, backup_kind, tier, manifest_json, keep_until, cleaned_at, created_at) VALUES ('pin1', 'sl1', NULL, NULL, 'manual', 'pinned', '{}', NULL, NULL, ?)").run(now + 500);
      };
      mkRows(dbA, 'same');
      mkRows(dbB, 'same');
      const keepCount = 2;
      const rA = sweepRetention({ db: dbA, now, policy: { poolRollingKeepCount: keepCount, hotEventsTtlMs: 999_999_999_999, outboxDoneTtlMs: 999_999_999_999, commandReceiptTtlMs: 999_999_999_999, inboxDedupTtlMs: 30 * 864e5, poolRollingTtlMs: 7 * 864e5 } });
      const rB = enforcePoolBackupRetention({ db: dbB, rollingKeepCount: keepCount, now });
      const aCleaned = rA.poolBackups.cleanedBackupIds.map(s => s.replace('same_', '')).sort();
      const bCleaned = rB.cleanedBackupIds.map(s => s.replace('same_', '')).sort();
      const linksA = dbA.prepare("SELECT COUNT(*) AS c FROM artifact_links WHERE owner_kind = 'pool_backup'").get().c;
      const pinKeptA = dbA.prepare("SELECT cleaned_at FROM pool_backups WHERE id = 'pin1'").get().cleaned_at;
      dbA.close(); dbB.close();
      fs.rmSync(tmpRoot, { recursive: true, force: true });
      process.stdout.write(JSON.stringify({ aCleaned, bCleaned, pinKeptA, linksA, poolDeletedA: rA.poolBackups.deletedCount, cleanCountB: rB.cleanedCount }));
    `;
    const out = runTsxScript(script);
    const r = JSON.parse(out) as { aCleaned: string[]; bCleaned: string[]; pinKeptA: number | null; poolDeletedA: number; cleanCountB: number };
    expect(r.aCleaned).toEqual(r.bCleaned);
    expect(r.aCleaned).toEqual(['bk0', 'bk1', 'bk2']); // 5 rolling keep 2 -> oldest 3 cleaned
    expect(r.poolDeletedA).toBe(3);
    expect(r.cleanCountB).toBe(3);
    expect(r.pinKeptA).toBeNull(); // pinned untouched
  });

  it('archiveAndPruneEvents keeps contiguous hot suffix with zero holes, respects context_boundary_seq, writes verifiable gzip+manifest, cleans FTS and event links via GC', async () => {
    const { dir, db } = setupDb();
    const casDir = path.join(dir, 'cas');
    const archiveDir = path.join(dir, 'archive');
    const now = Date.now();
    const oldMs = now - 30 * 86_400_000;

    db.prepare('INSERT INTO threads (id, created_at, updated_at) VALUES (?, 1, 1)').run('th_safe');
    db.prepare('INSERT INTO threads (id, created_at, updated_at) VALUES (?, 1, 1)').run('th_blocked');
    db.prepare("INSERT INTO thread_heads (thread_id, epoch, last_seq, context_boundary_seq, updated_at) VALUES ('th_safe', 'e', 0, 100, 1)").run();
    db.prepare("INSERT INTO thread_heads (thread_id, epoch, last_seq, context_boundary_seq, updated_at) VALUES ('th_blocked', 'e', 0, 0, 1)").run();

    // Use EventStore for proper events + FTS insertion, then override occurred_at deterministically via SQL
    const es = new EventStore(db, { epoch: 'test' });
    const e1 = es.appendEvent({ type: 'turn_completed', threadId: 'th_safe', occurredAt: oldMs, payload: { i: 1 } });
    const e2 = es.appendEvent({ type: 'turn_completed', threadId: 'th_safe', occurredAt: oldMs, payload: { i: 2 } });
    es.appendEvent({ type: 'turn_completed', threadId: 'th_safe', occurredAt: oldMs, payload: { i: 3 } });
    const e4 = es.appendEvent({ type: 'turn_completed', threadId: 'th_blocked', occurredAt: oldMs, payload: { i: 4 } }); // seq 4 boundary NOT crossed
    const e5 = es.appendEvent({ type: 'turn_completed', threadId: 'th_safe', occurredAt: oldMs, payload: { i: 5 } }); // seq 5 after unsafe seq 4

    // Link CAS blobs: blobA only to archived event e1 -> GC collects; blobB to archived e2 AND retained e5 -> survives GC
    const bA = putCasBlob(casDir, db, 'archA', now - 60 * 86_400_000);
    const bB = putCasBlob(casDir, db, 'archB', now - 60 * 86_400_000);
    linkBlob(db, bA.sha256, 'event', e1.eventId);
    linkBlob(db, bB.sha256, 'event', e2.eventId);
    linkBlob(db, bB.sha256, 'event', e5.eventId);

    const r1 = await archiveAndPruneEvents({ db, archiveDir, olderThanMs: 14 * 86_400_000, now });
    assertIsArchiveOk(r1);
    expect(r1.archived).toBe(3);
    expect(r1.count).toBe(3);
    expect(r1.fromSeq).toBe(1);
    expect(r1.toSeqExclusive).toBe(4); // events seq 1,2,3 archived; seq 4 (blocked boundary) kept

    // Hot events seq is a contiguous suffix with MIN(seq) === new oldest_available_seq and no holes
    const seqs = (db.prepare('SELECT seq FROM events ORDER BY seq ASC').all() as Array<{ seq: number }>).map((r) => Number(r.seq));
    expect(seqs).toEqual([4, 5]);
    expect(getHotEventsOldestAvailableSeq(db)).toBe(4);
    expect(getHotEventsOldestAvailableSeq(db)).toBe(Math.min(...seqs));
    for (let i = 1; i < seqs.length; i++) expect(seqs[i]).toBe(seqs[i - 1]! + 1);

    // Archive .jsonl.gz decompresses to exact rows and sha256 of gzip matches manifest
    expect(fs.existsSync(r1.filePath)).toBe(true);
    expect(path.basename(r1.filePath)).toBe('events-1-4.jsonl.gz');
    const manifest = JSON.parse(fs.readFileSync(r1.manifestPath, 'utf8')) as { fromSeq: number; toSeqExclusive: number; count: number; gzipSha256: string; uncompressedBytes: number };
    const gzBuf = fs.readFileSync(r1.filePath);
    expect(crypto.createHash('sha256').update(gzBuf).digest('hex')).toBe(manifest.gzipSha256);
    const rawUncompressed = zlib.gunzipSync(gzBuf);
    expect(rawUncompressed.length).toBe(manifest.uncompressedBytes);
    const lines = rawUncompressed.toString('utf8').trim().split('\n').map((l) => JSON.parse(l) as { seq: number });
    expect(lines.map((l) => l.seq)).toEqual([1, 2, 3]);
    expect(manifest.fromSeq).toBe(1);
    expect(manifest.toSeqExclusive).toBe(4);
    expect(manifest.count).toBe(3);

    // FTS rows for deleted events cleaned by trigger, retained rows still in FTS
    const ftsArchived = Number((db.prepare('SELECT COUNT(*) AS c FROM events_fts WHERE rowid < 4').get() as { c: number }).c);
    expect(ftsArchived).toBe(0);
    const ftsKept = Number((db.prepare('SELECT COUNT(*) AS c FROM events_fts WHERE rowid IN (4, 5)').get() as { c: number }).c);
    expect(ftsKept).toBe(2);

    // Event links for archived events removed
    const evLinksLeft = Number((db.prepare("SELECT COUNT(*) AS c FROM artifact_links WHERE owner_kind = 'event' AND owner_id IN (?, ?)").get(e1.eventId, e2.eventId) as { c: number }).c);
    expect(evLinksLeft).toBe(0);

    // Real GC: blobA (0 links now) collected; blobB (still linked to retained event e5) survives
    runTsxScript(
      `
      const { openArtifactStore } = await import(${JSON.stringify(pathToFileURL(path.join(REPO_ROOT, 'packages/artifacts/src/cas.ts')).href)});
      const { DatabaseSync } = await import('node:sqlite');
      const db = new DatabaseSync(process.argv[2]!);
      const cas = await openArtifactStore({ casRoot: process.argv[3]!, db: db as never });
      await cas.collectGarbage({ graceMs: 0, now: ${now + 2_000_000_000} });
      db.close();
      process.stdout.write('{}');
      `,
      [dbPathForTest(db), casDir],
    );
    expect(fs.existsSync(bA.absPath)).toBe(false);
    expect(fs.existsSync(bB.absPath)).toBe(true);

    // Second run immediately: seq 4 still boundary-blocked -> archived: 0 and hot rows untouched
    const r2 = await archiveAndPruneEvents({ db, archiveDir, olderThanMs: 14 * 86_400_000, now });
    expect('archived' in r2 && r2.archived).toBe(0);
    expect(getHotEventsOldestAvailableSeq(db)).toBe(4);
    expect(Number((db.prepare('SELECT COUNT(*) AS c FROM events').get() as { c: number }).c)).toBe(2);
    void e4;

    // Advance th_blocked context_boundary_seq -> old prefix now crossable (TTL path)
    db.prepare('UPDATE thread_heads SET context_boundary_seq = 100 WHERE thread_id = ?').run('th_blocked');
    // Size/row dual-trigger test on fresh events with NEW occurred_at (not older than TTL) and tiny hotEventsMaxRows
    es.appendEvent({ type: 'turn_completed', threadId: 'th_safe', occurredAt: now, payload: { i: 100 } });
    es.appendEvent({ type: 'turn_completed', threadId: 'th_safe', occurredAt: now, payload: { i: 101 } });
    db.prepare('UPDATE thread_heads SET context_boundary_seq = 1000 WHERE thread_id = ?').run('th_safe');
    const r3 = await archiveAndPruneEvents({
      db,
      archiveDir,
      olderThanMs: 14 * 86_400_000,
      now,
      policy: { hotEventsMaxRows: 1, hotEventsMaxBytes: Number.MAX_SAFE_INTEGER },
      maxBatchRows: 2,
    });
    assertIsArchiveOk(r3);
    expect(r3.archived).toBeGreaterThanOrEqual(2); // size trigger archives boundary-cleared prefix even without TTL age
    const seqsAfter = (db.prepare('SELECT seq FROM events ORDER BY seq').all() as Array<{ seq: number }>).map((r) => Number(r.seq));
    if (seqsAfter.length > 0) {
      expect(Math.min(...seqsAfter)).toBe(getHotEventsOldestAvailableSeq(db));
      for (let i = 1; i < seqsAfter.length; i++) expect(seqsAfter[i]).toBe(seqsAfter[i - 1]! + 1);
    } else {
      expect(getHotEventsOldestAvailableSeq(db)).toBeGreaterThanOrEqual(7);
    }
  });
});

function assertIsArchiveOk(r: unknown): asserts r is { archived: number; count: number; fromSeq: number; toSeqExclusive: number; filePath: string; manifestPath: string; files: Array<{ count: number }> } {
  if (!r || typeof (r as { archived?: unknown }).archived !== 'number') throw new Error(`expected archive result, got ${JSON.stringify(r)}`);
}

function dbPathForTest(db: DatabaseSync): string {
  const row = (db.prepare('PRAGMA database_list').all() as Array<{ name?: string; file?: string }>).find((r) => r.name === 'main');
  return String(row?.file ?? '');
}
