import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { ForkSessionEngine, computeForkPrefixSlice, createSqliteForkStore } from '../src/fork.js';
import type { SqliteForkDbLike } from '../src/fork.js';
import { FacadeSessionsManager } from '../src/sessions.js';
import type { FacadeCorePort, OpenOrAttachInputLike } from '../src/sessions.js';
import type { DomainEventLike } from '../src/session-map.js';

const tempDirs: string[] = [];
const dbs: DatabaseSync[] = [];

function openMigratedDb(file: string): DatabaseSync {
  const db = new DatabaseSync(file);
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec('PRAGMA busy_timeout = 2000;');
  const sql001 = fs.readFileSync(path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../../packages/storage/migrations/001_core.sql'), 'utf8');
  db.exec(sql001);
  dbs.push(db);
  return db;
}

function mapRow(r: Record<string, unknown>): DomainEventLike {
  return {
    eventId: String(r.event_id),
    seq: Number(r.seq),
    epoch: String(r.epoch),
    type: String(r.type),
    threadId: String(r.thread_id),
    occurredAt: Number(r.occurred_at),
    payload: JSON.parse(String(r.payload_json ?? '{}')) as Record<string, unknown>,
  };
}

class SqlBackedCore implements FacadeCorePort {
  constructor(readonly db: DatabaseSync) {}

  openOrAttach(input: OpenOrAttachInputLike) {
    const now = Date.now();
    const threadId = input.threadId ?? `thr_${Math.random().toString(36).slice(2, 10)}`;
    this.db.prepare('INSERT OR IGNORE INTO threads (id, task_id, title, parent_thread_id, created_at, updated_at) VALUES (?, NULL, ?, NULL, ?, ?)').run(threadId, threadId, now, now);
    const bindingId = `bind_${threadId}`;
    return Promise.resolve({ threadId, bindingId, driverKind: input.driverKind, status: 'active' });
  }

  acquireInteractiveLease() {
    return { ok: true, lease: { fencingToken: 1 } };
  }

  controllerLeases = { release: () => true };

  getThreadHeadSeq(threadId: string): number {
    const r = this.db.prepare('SELECT COALESCE(MAX(seq), 0) AS m FROM events WHERE thread_id = ?').get(threadId) as { m: number };
    return r.m;
  }

  getThreadEvents(input: { threadId: string; afterSeq?: number; beforeSeq?: number; limit?: number }) {
    const after = input.afterSeq ?? 0;
    const limit = Math.min(500, input.limit ?? 100);
    const params: Array<string | number> = [input.threadId, after];
    let sql = 'SELECT * FROM events WHERE thread_id = ? AND seq > ?';
    if (input.beforeSeq !== undefined) {
      sql += ' AND seq < ?';
      params.push(input.beforeSeq);
    }
    sql += ' ORDER BY seq ASC LIMIT ?';
    params.push(limit + 1);
    const rows = this.db.prepare(sql).all(...params) as Array<Record<string, unknown>>;
    const hasMore = rows.length > limit;
    const slice = hasMore ? rows.slice(0, limit) : rows;
    const events = slice.map(mapRow);
    return { events, nextAfterSeq: events.length ? Number(events[events.length - 1]!.seq) : after, hasMore };
  }

  subscribeThreadEvents(): AsyncIterable<DomainEventLike> {
    return { [Symbol.asyncIterator]() { return { async next() { return new Promise<IteratorResult<DomainEventLike>>(() => undefined); } }; } };
  }

  listThreadsInfo() {
    const threads = this.db.prepare('SELECT * FROM threads ORDER BY updated_at DESC LIMIT 500').all() as Array<Record<string, unknown>>;
    return {
      threads: threads.map((r) => ({ id: String(r.id), title: (r.title as string | null) ?? null, parentThreadId: (r.parent_thread_id as string | null) ?? null, createdAt: Number(r.created_at), updatedAt: Number(r.updated_at) })) as Array<Record<string, unknown>>,
      bindings: [] as Array<Record<string, unknown>>,
    };
  }
}

function insertParentEvent(db: DatabaseSync, threadId: string, type: string, payload: Record<string, unknown>, seqNum: number): void {
  db.prepare('INSERT INTO events (event_id, epoch, thread_id, type, schema_version, dedupe_key, occurred_at, payload_json) VALUES (?, ?, ?, ?, 1, ?, ?, ?)').run(
    `ev-${threadId}-${seqNum}`,
    'epoch-1',
    threadId,
    type,
    `dk-${threadId}-${seqNum}`,
    1_700_000_000_000 + seqNum,
    JSON.stringify(payload)
  );
}

afterEach(() => {
  while (dbs.length) {
    try { dbs.pop()!.close(); } catch { /* ignore */ }
  }
  while (tempDirs.length) {
    const d = tempDirs.pop()!;
    if (d.startsWith(os.tmpdir()) && path.basename(d).startsWith('wb-fork-')) {
      fs.rmSync(d, { recursive: true, force: true });
    }
  }
});

describe('M2-FAC-04 session/fork cut persistence & Tern immediate session/load', () => {
  it('persists child thread + cut prefix before returning sessionId, and session/load immediately replays exact cut including original user message', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-fork-'));
    tempDirs.push(dir);
    const file = path.join(dir, 'fork.db');
    const db = openMigratedDb(file);

    const parentId = 'thr_parent';
    const now = 1_700_000_000_000;
    db.prepare('INSERT INTO threads (id, task_id, title, parent_thread_id, created_at, updated_at) VALUES (?, NULL, ?, NULL, ?, ?)').run(parentId, 'Parent', now, now);

    insertParentEvent(db, parentId, 'prompt_sent', { messageId: 'msg-user-1', text: 'Original user question' }, 1);
    insertParentEvent(db, parentId, 'message_completed', { messageId: 'msg-a1', role: 'assistant', text: 'Answer part A' }, 2);
    insertParentEvent(db, parentId, 'message_completed', { messageId: 'msg-a2', role: 'assistant', text: 'Cut-point answer text' }, 3);
    insertParentEvent(db, parentId, 'turn_completed', { stopReason: 'end_turn' }, 4);
    insertParentEvent(db, parentId, 'prompt_sent', { messageId: 'msg-user-2', text: 'Second user AFTER cut' }, 5);
    insertParentEvent(db, parentId, 'message_completed', { messageId: 'msg-a3', role: 'assistant', text: 'Second answer AFTER cut' }, 6);

    const core = new SqlBackedCore(db);
    const engine2 = new ForkSessionEngine({
      core,
      store: createSqliteForkStore(db as unknown as SqliteForkDbLike),
      idGen: () => 's_child_cut',
      defaultDriverKind: 'omp-rpc',
    });
    const fork2 = await engine2.handleFork('conn-1', {
      sessionId: parentId,
      cwd: '/repo/fork',
      mcpServers: [],
      _meta: { jetbrains: { air: { fork: { messageId: 'msg-a2', occurrence: 1 } } } },
    });
    expect(fork2).toEqual({ sessionId: 's_child_cut' });

    // Independent SQLite connection verifies COMMITTED child Thread and ledger prefix BEFORE handleFork returned
    const verifyDb = new DatabaseSync(file);
    try {
      verifyDb.exec('PRAGMA foreign_keys = ON;');
      const childThread = verifyDb.prepare('SELECT id, parent_thread_id FROM threads WHERE id = ?').get('s_child_cut') as { id: string; parent_thread_id: string } | undefined;
      expect(childThread?.parent_thread_id).toBe(parentId);
      const cnt = verifyDb.prepare('SELECT count(*) AS c FROM events WHERE thread_id = ?').get('s_child_cut') as { c: number };
      // 3 prefix events committed before fork returned (openOrAttach may add none in fake core)
      expect(cnt.c).toBe(3);
      const metaRow = verifyDb.prepare('SELECT value_json FROM meta WHERE key = ?').get('thread_fork:s_child_cut') as { value_json: string };
      expect(JSON.parse(metaRow.value_json)).toMatchObject({ forkedFromThreadId: parentId, cutMessageId: 'msg-a2' });
    } finally {
      verifyDb.close();
    }

    // Simulate Tern immediately calling session/load(s_child_cut)
    const frames: Array<{ sessionId: string; update: Record<string, unknown> }> = [];
    const sessions = new FacadeSessionsManager({
      core,
      emitNotification: (_c, method, params) => {
        if (method === 'session/update') frames.push(params as { sessionId: string; update: Record<string, unknown> });
      },
      defaultDriverKind: 'omp-rpc',
    });
    try {
      const loadOut = await sessions.handleSessionRpc('conn-1', 'session/load', { sessionId: 's_child_cut', cwd: '/repo/fork', mcpServers: [] });
      await loadOut.afterResponseSent();
    } finally {
      sessions.dispose();
    }

    const texts = frames.map((f) => {
      const c = f.update.content as { text?: string } | undefined;
      return c?.text ?? '';
    }).filter(Boolean);
    expect(texts).toEqual(['Original user question', 'Answer part A', 'Cut-point answer text']);
    expect(texts.join(' ')).not.toContain('AFTER cut');
    expect(frames.some((f) => f.update.sessionUpdate === 'user_message_chunk')).toBe(true);
  });

  it('computeForkPrefixSlice handles occurrence, fallback last turn, and pure fork rollback on duplicate child PK', () => {
    const hist = [
      { type: 'prompt_sent', eventId: 'e1', payload: { messageId: 'u1' } },
      { type: 'message_completed', eventId: 'e2', payload: { messageId: 'm1' } },
      { type: 'turn_completed', eventId: 'e3', payload: {} },
      { type: 'prompt_sent', eventId: 'e4', payload: { messageId: 'u2' } },
      { type: 'message_completed', eventId: 'e5', payload: { messageId: 'm2' } },
    ] as DomainEventLike[];
    expect(computeForkPrefixSlice(hist, { messageId: 'm1' }).map((e) => e.eventId)).toEqual(['e1', 'e2']);
    expect(computeForkPrefixSlice(hist, { messageId: 'u2' }).map((e) => e.eventId)).toEqual(['e1', 'e2', 'e3', 'e4']);
    expect(computeForkPrefixSlice(hist, { messageId: 'missing' }).map((e) => e.eventId)).toEqual(['e1', 'e2', 'e3']);

    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-fork-rb-'));
    tempDirs.push(dir);
    const db = openMigratedDb(path.join(dir, 'rb.db'));
    const store = createSqliteForkStore(db as unknown as SqliteForkDbLike);
    const base = {
      parentThreadId: 'p1', title: 'F', cwd: '/tmp', driverKind: 'omp-rpc', cutMessageId: null, strategy: 'portable_context', now: 1000,
    };
    store.persistForkedThreadWithPrefix({ ...base, childThreadId: 'dup-child', prefixEvents: [{ type: 'prompt_sent', payload: { text: 'one' } }] });
    expect(() => store.persistForkedThreadWithPrefix({ ...base, childThreadId: 'dup-child', prefixEvents: [{ type: 'prompt_sent', payload: { text: 'two' } }, { type: 'prompt_sent', payload: { text: 'three' } }] })).toThrow();
    const cnt = db.prepare("SELECT count(*) AS c FROM events WHERE thread_id = 'dup-child'").get() as { c: number };
    expect(cnt.c).toBe(1);
  });
});
