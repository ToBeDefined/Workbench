import type { DatabaseSync } from 'node:sqlite';
import { randomUUID } from 'node:crypto';
import { openRunnerLocalDatabase } from './fence.js';

export const DEFAULT_SPOOL_MAX_BYTES = 50 * 1024 * 1024;
export const DEFAULT_SPOOL_MAX_ROWS = 50_000;
export const DEFAULT_SPOOL_CRITICAL_MAX_BYTES = 10 * 1024 * 1024;
export const DEFAULT_SPOOL_ACK_RETENTION_MS = 24 * 60 * 60 * 1000;

export interface SpoolAppendInput {
  eventId?: string | undefined;
  channel?: string | undefined;
  payload?: unknown;
  payloadJson?: string | undefined;
  critical?: boolean | undefined;
  createdAt?: number | undefined;
}

export interface SpoolAppendResult {
  accepted: boolean;
  seq?: number;
  eventId: string;
  reason?: string;
  alert?: string;
}

export interface SpooledEvent {
  seq: number;
  eventId: string;
  channel: string;
  payload: unknown;
  payloadJson: string;
  createdAt: number;
  ackedAt: number | null;
}

export interface EventSpoolOptions {
  maxBytes?: number | undefined;
  maxRows?: number | undefined;
  maxCriticalBytes?: number | undefined;
  ackRetentionMs?: number | undefined;
  onQuotaExceeded?: ((info: { reason: string; pendingBytes: number; pendingRows: number }) => void) | undefined;
  onSendAttempt?: ((events: SpooledEvent[]) => void | Promise<void>) | undefined;
}

export function ensureSpoolTable(db: DatabaseSync): void {
  db.exec(`
    CREATE TABLE IF NOT EXISTS runner_event_spool (
      seq INTEGER PRIMARY KEY AUTOINCREMENT,
      event_id TEXT UNIQUE,
      channel TEXT,
      payload_json TEXT,
      created_at INTEGER,
      acked_at INTEGER,
      priority TEXT NOT NULL DEFAULT 'telemetry'
    );
    CREATE INDEX IF NOT EXISTS idx_runner_event_spool_pending ON runner_event_spool(acked_at, seq);
  `);
}

export class EventSpool {
  readonly db: DatabaseSync;
  private readonly ownsDb: boolean;
  readonly maxBytes: number;
  readonly maxRows: number;
  readonly maxCriticalBytes: number;
  readonly ackRetentionMs: number;
  private readonly opts: EventSpoolOptions;
  private lastAckedSeq = 0;

  constructor(dbOrPath: DatabaseSync | string, options: EventSpoolOptions = {}) {
    if (typeof dbOrPath === 'string') {
      this.db = openRunnerLocalDatabase(dbOrPath);
      this.ownsDb = true;
    } else {
      this.db = dbOrPath;
      this.ownsDb = false;
    }
    ensureSpoolTable(this.db);
    this.maxBytes = options.maxBytes ?? DEFAULT_SPOOL_MAX_BYTES;
    this.maxRows = options.maxRows ?? DEFAULT_SPOOL_MAX_ROWS;
    this.maxCriticalBytes = options.maxCriticalBytes ?? DEFAULT_SPOOL_CRITICAL_MAX_BYTES;
    this.ackRetentionMs = options.ackRetentionMs ?? DEFAULT_SPOOL_ACK_RETENTION_MS;
    this.opts = options;
  }

  private usageByPriority(priority: 'telemetry' | 'critical'): { rows: number; bytes: number } {
    const row = this.db.prepare(`
      SELECT COUNT(*) AS cnt, COALESCE(SUM(LENGTH(payload_json)), 0) AS bytes
      FROM runner_event_spool WHERE acked_at IS NULL AND priority = ?
    `).get(priority) as { cnt?: number; bytes?: number } | undefined;
    return { rows: Number(row?.cnt ?? 0), bytes: Number(row?.bytes ?? 0) };
  }

  stats(): { pendingRows: number; pendingBytes: number; criticalRows: number; criticalBytes: number } {
    const t = this.usageByPriority('telemetry');
    const c = this.usageByPriority('critical');
    return { pendingRows: t.rows, pendingBytes: t.bytes, criticalRows: c.rows, criticalBytes: c.bytes };
  }

  append(input: SpoolAppendInput): SpoolAppendResult {
    const eventId = input.eventId ?? randomUUID();
    const channel = input.channel ?? 'runner.event';
    const payloadJson = input.payloadJson ?? JSON.stringify(input.payload ?? {});
    const priority: 'telemetry' | 'critical' = input.critical ? 'critical' : 'telemetry';
    const createdAt = input.createdAt ?? Date.now();

    if (priority === 'telemetry') {
      const usage = this.usageByPriority('telemetry');
      if (usage.rows >= this.maxRows || usage.bytes + Buffer.byteLength(payloadJson, 'utf8') > this.maxBytes) {
        const reason = 'SPOOL_TELEMETRY_QUOTA_EXCEEDED';
        const alert = `Runner telemetry spool quota reached (${usage.rows} rows / ${usage.bytes} bytes); non-critical telemetry blocked to preserve disk and critical events`;
        this.opts.onQuotaExceeded?.({ reason, pendingBytes: usage.bytes, pendingRows: usage.rows });
        return { accepted: false, eventId, reason, alert };
      }
    } else {
      const usage = this.usageByPriority('critical');
      if (usage.bytes + Buffer.byteLength(payloadJson, 'utf8') > this.maxCriticalBytes) {
        const reason = 'SPOOL_CRITICAL_QUOTA_EXCEEDED';
        this.opts.onQuotaExceeded?.({ reason, pendingBytes: usage.bytes, pendingRows: usage.rows });
        return { accepted: false, eventId, reason };
      }
    }

    // Persist to local SQLite BEFORE attempting any network send.
    const res = this.db.prepare(`
      INSERT INTO runner_event_spool (event_id, channel, payload_json, created_at, acked_at, priority)
      VALUES (?, ?, ?, ?, NULL, ?)
    `).run(eventId, channel, payloadJson, createdAt, priority);
    const seq = Number(res.lastInsertRowid);
    return { accepted: true, seq, eventId };
  }

  pendingAfter(lastAckedSeq: number, limit = 200): SpooledEvent[] {
    const rows = this.db.prepare(`
      SELECT seq, event_id, channel, payload_json, created_at, acked_at
      FROM runner_event_spool
      WHERE seq > ? AND acked_at IS NULL
      ORDER BY seq ASC
      LIMIT ?
    `).all(Math.max(0, Math.floor(lastAckedSeq)), Math.max(1, Math.floor(limit))) as Array<Record<string, unknown>>;
    return rows.map((r) => {
      const payloadJson = String(r.payload_json ?? '{}');
      let payload: unknown;
      try { payload = JSON.parse(payloadJson); } catch { payload = payloadJson; }
      return {
        seq: Number(r.seq),
        eventId: String(r.event_id),
        channel: String(r.channel),
        payload,
        payloadJson,
        createdAt: Number(r.created_at ?? 0),
        ackedAt: r.acked_at === null || r.acked_at === undefined ? null : Number(r.acked_at),
      };
    });
  }

  listAll(limit = 100_000): SpooledEvent[] {
    const rows = this.db.prepare(`
      SELECT seq, event_id, channel, payload_json, created_at, acked_at
      FROM runner_event_spool ORDER BY seq ASC LIMIT ?
    `).all(Math.max(1, Math.floor(limit))) as Array<Record<string, unknown>>;
    return rows.map((r) => ({
      seq: Number(r.seq),
      eventId: String(r.event_id),
      channel: String(r.channel),
      payload: JSON.parse(String(r.payload_json ?? 'null')) as unknown,
      payloadJson: String(r.payload_json ?? ''),
      createdAt: Number(r.created_at ?? 0),
      ackedAt: r.acked_at === null || r.acked_at === undefined ? null : Number(r.acked_at),
    }));
  }

  ack(upToSeq: number, now = Date.now()): number {
    const res = this.db.prepare('UPDATE runner_event_spool SET acked_at = ? WHERE seq <= ? AND acked_at IS NULL').run(now, Math.floor(upToSeq));
    this.lastAckedSeq = Math.max(this.lastAckedSeq, Math.floor(upToSeq));
    return Number(res.changes);
  }

  ackMany(seqs: ReadonlyArray<number>, now = Date.now()): number {
    if (!seqs.length) return 0;
    const stmt = this.db.prepare('UPDATE runner_event_spool SET acked_at = ? WHERE seq = ? AND acked_at IS NULL');
    let changes = 0;
    for (const s of seqs) changes += Number(stmt.run(now, Math.floor(s)).changes);
    return changes;
  }

  getLastAckedSeq(): number {
    return this.lastAckedSeq;
  }

  pruneAcked(now = Date.now(), retentionMs = this.ackRetentionMs): number {
    const cutoff = now - retentionMs;
    const res = this.db.prepare('DELETE FROM runner_event_spool WHERE acked_at IS NOT NULL AND acked_at < ?').run(cutoff);
    return Number(res.changes);
  }

  async flushUnacked(limit = 200): Promise<number> {
    if (!this.opts.onSendAttempt) return 0;
    const batch = this.pendingAfter(this.lastAckedSeq, limit);
    if (batch.length === 0) return 0;
    await this.opts.onSendAttempt(batch);
    return batch.length;
  }

  close(): void {
    if (this.ownsDb) this.db.close();
  }
}
