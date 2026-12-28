import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import type { DatabaseSync } from 'node:sqlite';
import { openDatabase, closeDatabase } from '../src/db.js';
import { runMigrations } from '../src/migrate.js';
import { EventStore, PAGE_EVENTS_BY_THREAD_SQL } from '../src/event-store.js';
import { CLAIM_PENDING_SQL, CLAIM_EXPIRED_LEASED_SQL, claimOutbox } from '../src/outbox.js';
import { ERROR_CODES, DomainErrorSchema } from '@wb/contracts/errors';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

function tempDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-es-test-'));
  dirs.push(d);
  return d;
}

function makeStore(dbPath: string, opts?: ConstructorParameters<typeof EventStore>[1]) {
  const db = openDatabase(dbPath);
  dbs.push(db);
  runMigrations(db);
  return { db, store: new EventStore(db, { epoch: 'ep-test-1', ...opts }) };
}

function seedArtifact(db: DatabaseSync, sha: string) {
  db.prepare('INSERT OR IGNORE INTO artifacts (sha256, bytes, mime_type, rel_path, created_at) VALUES (?, ?, ?, ?, ?)').run(
    sha,
    100,
    'text/plain',
    `artifacts/${sha.slice(0, 2)}/bb/${sha}`,
    Date.now()
  );
}

afterEach(() => {
  while (dbs.length) {
    try {
      closeDatabase(dbs.pop()!);
    } catch {}
  }
  while (dirs.length) {
    const d = dirs.pop()!;
    if (d.startsWith(os.tmpdir()) && path.basename(d).startsWith('wb-es-test-')) {
      fs.rmSync(d, { recursive: true, force: true });
    }
  }
});

describe('commitCommand atomicity & idempotency', () => {
  it('100 concurrent Promise.all submissions with same commandId produce 1 batch and identical result', async () => {
    const { db, store } = makeStore(path.join(tempDir(), 'c.db'));
    const calls = Array.from({ length: 100 }, () =>
      Promise.resolve().then(() =>
        store.commitCommand({
          commandId: 'cmd-dedupe-100',
          principalId: 'user-a',
          payloadHash: 'hash-abc',
          events: [{ type: 'task_created', threadId: 'thr-1', payload: { title: 'hello' } }],
          outboxEffects: [{ lane: 'agent', kind: 'prompt', dedupeKey: 'obx-dk-dedupe-100', payload: { p: 1 } }],
          applyProjection: (tx) => {
            tx.prepare("INSERT INTO meta (key, value_json) VALUES ('proj_counter', '1') ON CONFLICT(key) DO UPDATE SET value_json = CAST(CAST(value_json AS INTEGER) + 1 AS TEXT)").run();
            return { value: 'computed-once', count: 1 };
          },
        })
      )
    );
    const results = await Promise.all(calls);
    const nonReplayed = results.filter((r) => !r.replayed);
    expect(nonReplayed).toHaveLength(1);
    expect(results.filter((r) => r.replayed)).toHaveLength(99);
    for (const r of results) expect(r.result).toEqual(results[0].result);

    expect((db.prepare("SELECT count(*) AS c FROM events WHERE event_id IN (SELECT event_id FROM events WHERE thread_id='thr-1')").get() as { c: number }).c).toBe(1);
    expect((db.prepare('SELECT count(*) AS c FROM outbox WHERE dedupe_key = ?').get('obx-dk-dedupe-100') as { c: number }).c).toBe(1);
    expect((db.prepare("SELECT count(*) AS c FROM command_receipts WHERE command_id='cmd-dedupe-100'").get() as { c: number }).c).toBe(1);
    expect(db.prepare("SELECT value_json FROM meta WHERE key='proj_counter'").get()).toEqual({ value_json: '1' });

    // Same commandId with different payloadHash -> IDEMPOTENCY_CONFLICT
    let errCaught: unknown;
    try {
      store.commitCommand({ commandId: 'cmd-dedupe-100', principalId: 'user-a', payloadHash: 'different-hash' });
    } catch (e) {
      errCaught = e;
    }
    expect(errCaught).toMatchObject({ code: ERROR_CODES.IDEMPOTENCY_CONFLICT });
  });

  it('rolls back events, outbox, receipt, inbox and artifact_links when projection throws', () => {
    const { db, store } = makeStore(path.join(tempDir(), 'rb.db'));
    const shaA = 'a'.repeat(64);
    const shaB = 'b'.repeat(64);
    seedArtifact(db, shaA);
    seedArtifact(db, shaB);

    // Positive case: links committed atomically
    const okRes = store.commitCommand({
      commandId: 'cmd-links-ok',
      principalId: 'p',
      payloadHash: 'h1',
      events: [{ type: 'task_created', threadId: 'thr-l', payload: { title: 't' }, artifactRefs: [shaA] }],
      outboxEffects: [{ lane: 'agent', kind: 'prompt', dedupeKey: 'dk-l-ok', payload: { x: 1 }, artifactRefs: [shaB] }],
      applyProjection: () => ({ done: true }),
    });
    expect(okRes.events).toHaveLength(1);
    const evId = okRes.events[0].eventId;
    const evLinks = db.prepare("SELECT sha256 FROM artifact_links WHERE owner_kind='event' AND owner_id=?").all(evId) as Array<{ sha256: string }>;
    expect(evLinks.map((r) => r.sha256)).toEqual([shaA]);
    const obRow = db.prepare('SELECT id FROM outbox WHERE dedupe_key=?').get('dk-l-ok') as { id: string };
    expect(db.prepare("SELECT count(*) AS c FROM artifact_links WHERE owner_kind='outbox' AND owner_id=?").get(obRow.id)).toEqual({ c: 1 });

    const beforeCounts = {
      events: (db.prepare('SELECT count(*) AS c FROM events').get() as { c: number }).c,
      outbox: (db.prepare('SELECT count(*) AS c FROM outbox').get() as { c: number }).c,
      receipts: (db.prepare('SELECT count(*) AS c FROM command_receipts').get() as { c: number }).c,
      links: (db.prepare('SELECT count(*) AS c FROM artifact_links').get() as { c: number }).c,
      inbox: (db.prepare('SELECT count(*) AS c FROM inbox_dedup').get() as { c: number }).c,
    };

    expect(() =>
      store.commitCommand({
        commandId: 'cmd-will-rollback',
        principalId: 'p',
        payloadHash: 'h2',
        inboxKey: { source: 'webhook', externalId: 'hook-rollback-1' },
        events: [{ type: 'task_created', threadId: 'thr-l', payload: { title: 'will fail' }, artifactRefs: [shaA] }],
        outboxEffects: [{ lane: 'agent', kind: 'prompt', dedupeKey: 'dk-l-rb', payload: { y: 2 }, artifactRefs: [shaB] }],
        applyProjection: () => {
          throw new Error('projection deliberately failed');
        },
      })
    ).toThrow(/projection deliberately failed/);

    expect({
      events: (db.prepare('SELECT count(*) AS c FROM events').get() as { c: number }).c,
      outbox: (db.prepare('SELECT count(*) AS c FROM outbox').get() as { c: number }).c,
      receipts: (db.prepare('SELECT count(*) AS c FROM command_receipts').get() as { c: number }).c,
      links: (db.prepare('SELECT count(*) AS c FROM artifact_links').get() as { c: number }).c,
      inbox: (db.prepare('SELECT count(*) AS c FROM inbox_dedup').get() as { c: number }).c,
    }).toEqual(beforeCounts);

    // inbox dedup standalone works and commitCommand rolls back inbox on failure (so retry succeeds cleanly)
    expect(db.prepare("SELECT count(*) AS c FROM inbox_dedup WHERE external_id='hook-rollback-1'").get()).toEqual({ c: 0 });
  });

  it('inboxKey duplicate does not re-apply side effects', () => {
    const { db, store } = makeStore(path.join(tempDir(), 'inbox.db'));
    const a = store.commitCommand({
      commandId: 'cmd-in-1',
      principalId: 'p',
      payloadHash: 'hp1',
      inboxKey: { source: 'gh', externalId: 'delivery-123' },
      events: [{ type: 'task_created', payload: { n: 1 } }],
      result: { ok: 1 },
    });
    expect(a.replayed).toBe(false);
    const b = store.commitCommand({
      commandId: 'cmd-in-2-different',
      principalId: 'p',
      payloadHash: 'hp2',
      inboxKey: { source: 'gh', externalId: 'delivery-123' },
      events: [{ type: 'task_created', payload: { n: 2 } }],
      result: { ok: 2 },
    });
    expect(b.replayed).toBe(true);
    expect((db.prepare('SELECT count(*) AS c FROM events').get() as { c: number }).c).toBe(1);
  });
});

describe('FTS rowid alignment, pageEvents byte budget & oldest_available_seq', () => {
  it('FTS rowid equals events.seq and only searchable whitelisted body is indexed', () => {
    const { db, store } = makeStore(path.join(tempDir(), 'fts.db'));
    const ev = store.appendEvent({
      type: 'task_created',
      threadId: 'thr-fts',
      ftsText: 'visible summary markeralpha',
      payload: { secretBodyField: 'hiddenbodywordz', token: 'sk-shouldnotappear123456' },
    });
    const ftsRow = db.prepare('SELECT rowid, body FROM events_fts WHERE event_id = ?').get(ev.eventId) as { rowid: number; body: string };
    expect(Number(ftsRow.rowid)).toBe(ev.seq!);
    expect(ftsRow.body).toContain('markeralpha');
    expect(ftsRow.body).not.toContain('hiddenbodywordz');
    expect(ftsRow.body).not.toContain('sk-');
    expect(store.searchFts('markeralpha')).toHaveLength(1);
    expect(store.searchFts('hiddenbodywordz')).toHaveLength(0);

    // Source has no manual FTS DELETE (deletion owned by events_fts_ad trigger)
    const srcText = fs.readFileSync(path.join(process.cwd(), 'packages/storage/src/event-store.ts'), 'utf8');
    expect(srcText).not.toMatch(/DELETE\s+FROM\s+events_fts/i);
    db.prepare('DELETE FROM events WHERE seq = ?').run(ev.seq!);
    expect(db.prepare('SELECT count(*) AS c FROM events_fts WHERE rowid = ?').get(ev.seq!)).toEqual({ c: 0 });
  });

  it('pageEvents honors row & byte budget and oldest_available_seq watermark with VERSION_CONFLICT', () => {
    const { store } = makeStore(path.join(tempDir(), 'page.db'));
    const bigText = 'x'.repeat(5000);
    for (let i = 0; i < 20; i++) {
      store.appendEvent({ type: 'task_created', threadId: 'thr-pg', payload: { idx: i, blob: bigText } });
    }
    const page1 = store.pageEvents({ threadId: 'thr-pg', afterSeq: 0, limit: 100, byteBudget: 30_000 });
    expect(page1.events.length).toBeGreaterThan(0);
    expect(page1.events.length).toBeLessThan(20);
    const totalBytes = page1.events.reduce((acc, e) => acc + JSON.stringify(e).length, 0);
    expect(totalBytes).toBeLessThan(30_000);

    let cursor = 0;
    const seenIds: string[] = [];
    while (true) {
      const p = store.pageEvents({ threadId: 'thr-pg', afterSeq: cursor, limit: 100, byteBudget: 30_000 });
      for (const e of p.events) seenIds.push(e.eventId);
      if (p.events.length === 0 || p.nextCursor === cursor) break;
      cursor = p.nextCursor;
      if (!p.hasMore) break;
    }
    expect(seenIds).toHaveLength(20);
    expect(new Set(seenIds).size).toBe(20);

    const oldestRow = store.pageEvents({ threadId: 'thr-pg', afterSeq: 0, limit: 1 }).oldestAvailableSeq;
    expect(oldestRow).toBe(1);
    store.advanceOldestAvailableSeq(10);
    expect(store.getOldestAvailableSeq()).toBe(10);
    expect(store.advanceOldestAvailableSeq(5)).toBe(10); // monotonic non-decreasing

    let caught: unknown;
    try {
      store.pageEvents({ threadId: 'thr-pg', afterSeq: 5 });
    } catch (e) {
      caught = e;
    }
    expect(DomainErrorSchema.safeParse(caught).success).toBe(true);
    const de = caught as { code: string; reasonCode?: string; details?: Record<string, unknown> };
    expect(de.code).toBe(ERROR_CODES.VERSION_CONFLICT);
    expect(de.reasonCode).toBe('history_archived');
    expect(de.details?.oldestAvailableSeq).toBe(10);
    expect(de.details?.currentEpoch).toBe('ep-test-1');

    // Boundary afterSeq === oldestAvailableSeq - 1 is valid
    expect(store.pageEvents({ threadId: 'thr-pg', afterSeq: 9 }).events.length).toBeGreaterThan(0);
  });
});

describe('EXPLAIN QUERY PLAN zero SCAN on hot paths & kill -9 crash recovery', () => {
  it('all hot SQL plans use SEARCH indexes and FTS MATCH uses M constraint (real 001_core.sql)', () => {
    const db = openDatabase(':memory:');
    runMigrations(db, { upToVersion: 1 });
    dbs.push(db);

    const planOf = (sql: string, params: unknown[] = []) =>
      db.prepare('EXPLAIN QUERY PLAN ' + sql).all(...(params as never[])).map((r) => String((r as { detail: string }).detail)).join(' | ');

    const cases: Array<[string, string, string[], string[]]> = [
      ['pageEvents by thread', PAGE_EVENTS_BY_THREAD_SQL, ['thread_id=?'], ['SCAN events']],
      ['outbox fresh claim', CLAIM_PENDING_SQL, ['lane=?'], ['SCAN outbox']],
      ['outbox expired lease claim', CLAIM_EXPIRED_LEASED_SQL, ['lane=?'], ['SCAN outbox']],
      ['outbox by id', 'SELECT * FROM outbox WHERE id = ?', [], ['SCAN outbox']],
      ['outbox pending by lane count', "SELECT count(*) AS c FROM outbox WHERE lane = ? AND status = 'pending'", ['lane=?'], ['SCAN outbox']],
      ['receipt by command_id', 'SELECT * FROM command_receipts WHERE command_id = ?', [], ['SCAN command_receipts']],
      ['inbox by PK', 'SELECT 1 FROM inbox_dedup WHERE source = ? AND external_id = ?', [], ['SCAN inbox_dedup']],
    ];
    for (const [label, sql, mustInclude, forbidden] of cases) {
      const plan = planOf(sql, Array.from({ length: (sql.match(/\?/g) || []).length }, () => 1));
      expect(plan, `${label} plan: ${plan}`).toContain('SEARCH');
      for (const inc of mustInclude) expect(plan).toContain(inc);
      for (const f of forbidden) expect(plan).not.toContain(f);
    }
    const ftsPlan = planOf('SELECT rowid FROM events_fts WHERE events_fts MATCH ? LIMIT ?');
    expect(ftsPlan).toContain('VIRTUAL TABLE INDEX');
    expect(ftsPlan).toContain(':M');
  });

  it('kill -9 child mid-transaction leaves no half-commit and expired leased outbox safely reclaimed', () => {
    const dir = tempDir();
    const dbPath = path.join(dir, 'crash.db');
    {
      const db = openDatabase(dbPath);
      runMigrations(db);
      closeDatabase(db);
    }

    const childScript = `
      const { DatabaseSync } = require('node:sqlite');
      const db = new DatabaseSync(process.argv[1]);
      db.exec('PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;');
      db.exec('BEGIN IMMEDIATE');
      db.prepare("INSERT INTO meta (key, value_json) VALUES ('committed_before_crash', '\\"yes\\"')").run();
      db.prepare("INSERT INTO outbox (id, lane, kind, generation, dedupe_key, payload_json, status, lease_owner, lease_expires_at, attempts, not_before, created_at, updated_at) VALUES ('obx-crash-1', 'agent', 'prompt', 0, 'dk-crash-1', '{}', 'leased', 'dead-worker', 1, 1, 1, 1, 1)").run();
      db.exec('COMMIT');
      db.exec('BEGIN IMMEDIATE');
      db.prepare("INSERT INTO meta (key, value_json) VALUES ('uncommitted_lost', '\\"no\\"')").run();
      process.kill(process.pid, 'SIGKILL');
    `;
    const child = spawnSync(process.execPath, ['-e', childScript, dbPath], { encoding: 'utf8' });
    expect(child.signal).toBe('SIGKILL');

    const db = openDatabase(dbPath);
    dbs.push(db);
    runMigrations(db);
    expect(db.prepare('PRAGMA quick_check;').get()).toEqual({ quick_check: 'ok' });
    expect(db.prepare("SELECT value_json FROM meta WHERE key='committed_before_crash'").get()).toEqual({ value_json: '"yes"' });
    expect(db.prepare("SELECT value_json FROM meta WHERE key='uncommitted_lost'").get()).toBeUndefined();

    // Reap expired leased item via Outbox claim
    const claimed = claimOutbox({ db, lane: 'agent', workerId: 'recovery-worker', limit: 10, leaseMs: 30_000, now: Date.now() });
    expect(claimed.map((r) => r.id)).toContain('obx-crash-1');
    const re = claimed.find((r) => r.id === 'obx-crash-1')!;
    expect(re.leaseOwner).toBe('recovery-worker');
    expect(re.attempts).toBe(2);
  });
});
