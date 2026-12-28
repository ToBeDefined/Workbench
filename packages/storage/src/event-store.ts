import type { DatabaseSync } from 'node:sqlite';
import { randomUUID } from 'node:crypto';
import { ERROR_CODES, makeDomainError } from '@wb/contracts/errors';
import type { DomainEvent } from '@wb/contracts/events';
import { SCHEMA_VERSION } from '@wb/contracts/version';
import { sanitizeErrorMessage } from '@wb/contracts/errors';
import { parseJson, stringifyJson } from './json.js';
import { inTransaction } from './tx.js';
import { prepared, runInTxOrJoin, upsertThreadHeadInTx, ensureThreadRowInTx, linkArtifactsInTxDefault } from './projections.js';
import {
  getReceipt,
  insertReceivedReceiptInTx,
  markReceiptCommittedInTx,
  readReceiptResult,
} from './receipts.js';
import { consumeInboxInTx } from './inbox.js';
import { enqueueOutboxInTx, type LinkArtifactsInTxFn, type OutboxEffectInput } from './outbox.js';

export const OLDEST_AVAILABLE_SEQ_META_KEY = 'storage.oldest_available_seq';
export const DEFAULT_PAGE_BYTE_BUDGET = 1024 * 1024;
export const MAX_FTS_BODY_CHARS = 1024;

export type ArtifactOwnerKind =
  | 'task'
  | 'work_unit'
  | 'event'
  | 'outbox'
  | 'job'
  | 'session_binding'
  | 'pool_backup'
  | 'workspace_set'
  | 'checkpoint';

export { linkArtifactsInTxDefault } from './projections.js';

export function configureFtsAutomerge(db: DatabaseSync): void {
  db.exec("INSERT INTO events_fts(events_fts, rank) VALUES('automerge', 2);");
}

export interface NewEventInput {
  eventId?: string;
  type: string;
  payload?: Record<string, unknown>;
  epoch?: string;
  threadId?: string;
  taskId?: string;
  runId?: string;
  workUnitId?: string;
  dedupeKey?: string;
  causationId?: string;
  treeHash?: string;
  occurredAt?: number;
  artifactRefs?: string[];
  ftsText?: string;
  _meta?: Record<string, unknown>;
}

export function buildFtsSummary(ev: Pick<NewEventInput, 'type' | 'ftsText' | 'payload'>): string {
  if (ev.ftsText !== undefined) {
    return sanitizeFtsBody(ev.ftsText);
  }
  const p = ev.payload ?? {};
  const parts: string[] = [ev.type];
  for (const key of ['title', 'summary', 'textPreview', 'subject', 'label']) {
    const v = p[key];
    if (typeof v === 'string' && v.length > 0) parts.push(v);
  }
  return sanitizeFtsBody(parts.join(' '));
}

function sanitizeFtsBody(text: string): string {
  const redacted = text
    .replace(/sk-[A-Za-z0-9_-]{6,}/g, '[REDACTED]')
    .replace(/glpat-[A-Za-z0-9_-]{6,}/g, '[REDACTED]')
    .replace(/Bearer\s+[A-Za-z0-9._~+/=-]{8,}/gi, '[REDACTED]')
    .replace(/[\u0000-\u001f]/g, ' ')
    .trim();
  return redacted.slice(0, MAX_FTS_BODY_CHARS);
}

interface RawEventRow {
  seq: number;
  event_id: string;
  epoch: string;
  thread_id: string | null;
  run_id: string | null;
  work_unit_id: string | null;
  type: string;
  schema_version: number;
  dedupe_key: string | null;
  causation_id: string | null;
  tree_hash: string | null;
  occurred_at: number;
  payload_json: string;
}

function rowToDomainEvent(r: RawEventRow): DomainEvent {
  const ev: Record<string, unknown> = {
    eventId: r.event_id,
    seq: r.seq,
    epoch: r.epoch,
    type: r.type,
    schemaVersion: r.schema_version,
    occurredAt: r.occurred_at,
    payload: parseJson<Record<string, unknown>>(r.payload_json),
  };
  if (r.thread_id !== null) ev.threadId = r.thread_id;
  if (r.run_id !== null) ev.runId = r.run_id;
  if (r.work_unit_id !== null) ev.workUnitId = r.work_unit_id;
  if (r.dedupe_key !== null) ev.dedupeKey = r.dedupe_key;
  if (r.causation_id !== null) ev.causationId = r.causation_id;
  if (r.tree_hash !== null) ev.treeHash = r.tree_hash;
  return ev as DomainEvent;
}

export interface CommitCommandInput<T = unknown> {
  commandId: string;
  principalId: string;
  payloadHash: string;
  events?: readonly NewEventInput[];
  applyProjection?: (tx: DatabaseSync) => T;
  result?: T;
  outboxEffects?: readonly OutboxEffectInput[];
  inboxKey?: { source: string; externalId: string } | string;
  now?: number;
}

export interface CommitCommandResult<T = unknown> {
  replayed: boolean;
  result: T;
  events: DomainEvent[];
}

export interface PageEventsQuery {
  threadId?: string;
  afterSeq: number;
  limit?: number;
  byteBudget?: number;
}

export interface PageEventsResult {
  events: DomainEvent[];
  nextCursor: number;
  hasMore: boolean;
  oldestAvailableSeq: number;
}

export const PAGE_EVENTS_BY_THREAD_SQL =
  'SELECT * FROM events WHERE thread_id = ? AND seq > ? ORDER BY seq ASC LIMIT ?';
export const PAGE_EVENTS_AFTER_SEQ_SQL =
  'SELECT * FROM events WHERE seq > ? ORDER BY seq ASC LIMIT ?';

export class EventStore {
  private readonly db: DatabaseSync;
  private readonly defaultEpoch: string;
  private readonly linkArtifacts: LinkArtifactsInTxFn;

  constructor(db: DatabaseSync, opts?: { epoch?: string; linkArtifactsInTx?: LinkArtifactsInTxFn }) {
    this.db = db;
    this.defaultEpoch = opts?.epoch ?? 'default-epoch';
    this.linkArtifacts = opts?.linkArtifactsInTx ?? linkArtifactsInTxDefault;
    configureFtsAutomerge(db);
    this.ensureOldestAvailableSeqInMeta();
  }

  private ensureOldestAvailableSeqInMeta(): void {
    this.db
      .prepare('INSERT OR IGNORE INTO meta (key, value_json) VALUES (?, ?)')
      .run(OLDEST_AVAILABLE_SEQ_META_KEY, stringifyJson(1));
  }

  getOldestAvailableSeq(): number {
    const row = this.db.prepare('SELECT value_json FROM meta WHERE key = ?').get(OLDEST_AVAILABLE_SEQ_META_KEY) as { value_json: string } | undefined;
    if (!row) return 1;
    return parseJson<number>(row.value_json);
  }

  advanceOldestAvailableSeq(oldestSeq: number): number {
    return runInTxOrJoin(this.db, () => {
      const current = this.getOldestAvailableSeq();
      const next = Math.max(current, Math.floor(oldestSeq));
      prepared(this.db, 'INSERT INTO meta (key, value_json) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json').run(
        OLDEST_AVAILABLE_SEQ_META_KEY,
        stringifyJson(next)
      );
      return next;
    });
  }

  appendEvent(input: NewEventInput): DomainEvent {
    return runInTxOrJoin(this.db, () => this.insertEventInTx(input));
  }

  insertEventInTx(input: NewEventInput): DomainEvent {
    const now = input.occurredAt ?? Date.now();
    const eventId = input.eventId ?? `evt_${randomUUID()}`;
    const epoch = input.epoch ?? this.defaultEpoch;
    const payload = input.payload ?? {};
    const payloadJson = stringifyJson(payload);
    if (input.threadId) ensureThreadRowInTx(this.db, input.threadId, now);

    const info = prepared(
      this.db,
      `INSERT INTO events (event_id, epoch, thread_id, run_id, work_unit_id, type, schema_version, dedupe_key, causation_id, tree_hash, occurred_at, payload_json)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`
    ).run(
      eventId,
      epoch,
      input.threadId ?? null,
      input.runId ?? null,
      input.workUnitId ?? null,
      input.type,
      SCHEMA_VERSION,
      input.dedupeKey ?? null,
      input.causationId ?? null,
      input.treeHash ?? null,
      now,
      payloadJson
    );

    const seq = Number(info.lastInsertRowid);
    prepared(this.db, 'INSERT INTO events_fts (rowid, event_id, thread_id, body) VALUES (?, ?, ?, ?)').run(
      seq,
      eventId,
      input.threadId ?? null,
      buildFtsSummary({ type: input.type, payload, ...(input.ftsText !== undefined ? { ftsText: input.ftsText } : {}) })
    );

    if (input.threadId) {
      upsertThreadHeadInTx(this.db, { threadId: input.threadId, epoch, seq, now });
    }

    if (input.artifactRefs && input.artifactRefs.length > 0) {
      this.linkArtifacts(this.db, input.artifactRefs, 'event', eventId);
    }

    const out: Record<string, unknown> = {
      eventId,
      seq,
      epoch,
      type: input.type,
      schemaVersion: SCHEMA_VERSION,
      occurredAt: now,
      payload,
    };
    if (input.threadId !== undefined) out.threadId = input.threadId;
    if (input.taskId !== undefined) out.taskId = input.taskId;
    if (input.runId !== undefined) out.runId = input.runId;
    if (input.workUnitId !== undefined) out.workUnitId = input.workUnitId;
    if (input.dedupeKey !== undefined) out.dedupeKey = input.dedupeKey;
    if (input.causationId !== undefined) out.causationId = input.causationId;
    if (input.treeHash !== undefined) out.treeHash = input.treeHash;
    return out as DomainEvent;
  }

  commitCommand<T = unknown>(input: CommitCommandInput<T>): CommitCommandResult<T> {
    return inTransaction(this.db, () => {
      const now = input.now ?? Date.now();
      const existing = getReceipt(this.db, input.commandId);
      if (existing) {
        if (existing.payloadHash !== input.payloadHash) {
          throw makeDomainError(ERROR_CODES.IDEMPOTENCY_CONFLICT, `commandId ${input.commandId} already committed with different payloadHash`, {
            reasonCode: 'command_payload_mismatch',
          });
        }
        if (existing.status === 'committed') {
          return { replayed: true, result: readReceiptResult<T>(existing) as T, events: [] };
        }
        throw makeDomainError(ERROR_CODES.INTERNAL_ERROR, `commandId ${input.commandId} exists in non-committed state '${existing.status}'`, {
          reasonCode: 'command_receipt_incomplete',
        });
      }

      if (input.inboxKey) {
        const source = typeof input.inboxKey === 'string' ? 'default' : input.inboxKey.source;
        const externalId = typeof input.inboxKey === 'string' ? input.inboxKey : input.inboxKey.externalId;
        const verdict = consumeInboxInTx(this.db, source, externalId, now);
        if (verdict === 'duplicate') {
          return { replayed: true, result: undefined as T, events: [] };
        }
      }

      insertReceivedReceiptInTx(this.db, { commandId: input.commandId, principalId: input.principalId, payloadHash: input.payloadHash, now });

      const insertedEvents: DomainEvent[] = [];
      for (const e of input.events ?? []) {
        insertedEvents.push(this.insertEventInTx({ ...e, occurredAt: e.occurredAt ?? now }));
      }

      for (const eff of input.outboxEffects ?? []) {
        enqueueOutboxInTx(this.db, eff, now, this.linkArtifacts);
      }

      let result: T;
      if (input.applyProjection) {
        const r = input.applyProjection(this.db);
        if (r !== null && typeof r === 'object' && typeof (r as { then?: unknown }).then === 'function') {
          throw new Error('commitCommand applyProjection must be synchronous (returned Promise)');
        }
        result = r;
      } else {
        result = input.result as T;
      }

      markReceiptCommittedInTx(this.db, input.commandId, result ?? null, now);
      return { replayed: false, result: result as T, events: insertedEvents };
    });
  }

  getEventById(eventId: string): DomainEvent | null {
    const r = this.db.prepare('SELECT * FROM events WHERE event_id = ?').get(eventId) as RawEventRow | undefined;
    return r ? rowToDomainEvent(r) : null;
  }

  pageEvents(query: PageEventsQuery): PageEventsResult {
    const limit = Math.min(1000, Math.max(1, Math.floor(query.limit ?? 200)));
    const byteBudget = Math.max(1, query.byteBudget ?? DEFAULT_PAGE_BYTE_BUDGET);
    const oldest = this.getOldestAvailableSeq();
    if (query.afterSeq < oldest - 1) {
      const threadEpoch = query.threadId
        ? ((this.db.prepare('SELECT epoch FROM thread_heads WHERE thread_id = ?').get(query.threadId) as { epoch: string } | undefined)?.epoch ?? this.defaultEpoch)
        : this.defaultEpoch;
      throw makeDomainError(ERROR_CODES.VERSION_CONFLICT, `afterSeq ${query.afterSeq} is before oldest available sequence ${oldest}`, {
        reasonCode: 'history_archived',
        details: { oldestAvailableSeq: oldest, currentEpoch: threadEpoch },
      });
    }

    const rows = query.threadId !== undefined
      ? (prepared(this.db, PAGE_EVENTS_BY_THREAD_SQL).all(query.threadId, query.afterSeq, limit) as unknown as RawEventRow[])
      : (prepared(this.db, PAGE_EVENTS_AFTER_SEQ_SQL).all(query.afterSeq, limit) as unknown as RawEventRow[]);

    const events: DomainEvent[] = [];
    let usedBytes = 0;
    let lastSeq = query.afterSeq;
    let consumed = 0;
    for (const r of rows) {
      const rowBytes = Buffer.byteLength(r.payload_json, 'utf8') + 160;
      if (events.length > 0 && usedBytes + rowBytes > byteBudget) break;
      if (events.length === 0 && rowBytes > byteBudget) break;
      usedBytes += rowBytes;
      lastSeq = r.seq;
      consumed++;
      events.push(rowToDomainEvent(r));
    }

    const hasMore = consumed < rows.length || (events.length === 0 && rows.length > 0) || rows.length === limit;
    return { events, nextCursor: lastSeq, hasMore, oldestAvailableSeq: oldest };
  }

  searchFts(query: string, limit = 20): Array<{ rowid: number; eventId: string }> {
    const rows = prepared(
      this.db,
      'SELECT rowid, event_id AS eventId FROM events_fts WHERE events_fts MATCH ? ORDER BY rowid ASC LIMIT ?'
    ).all(query, limit) as Array<{ rowid: number; eventId: string }>;
    return rows;
  }
}

export { rowToDomainEvent };
