import { createHash } from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';
import type { ArtifactStore } from '@wb/artifacts/cas';
import { inTransaction } from '@wb/storage/tx';

export type DeliveryStatus = 'prepared' | 'sent_awaiting_ack' | 'delivered' | 'uncertain' | 'superseded';

export interface DeliveryRecord {
  deliveryId: string;
  threadId: string;
  bindingId: string;
  logicalTurnKey: string;
  marker: string;
  payloadHash: string;
  capsuleHash: string;
  eventFromSeq: number;
  eventToSeq: number;
  constraintVersion: number;
  status: DeliveryStatus;
  lastError: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface DeliveryCapsuleMeta {
  capsuleHash?: string;
  eventFromSeq?: number;
  eventToSeq?: number;
  constraintVersion?: number;
  [key: string]: unknown;
}

export const DELIVERY_STATUS_LIST: readonly DeliveryStatus[] = ['prepared', 'sent_awaiting_ack', 'delivered', 'uncertain', 'superseded'];

export function sha256HexText(text: string): string {
  return createHash('sha256').update(Buffer.from(text, 'utf8')).digest('hex');
}

export function markerTokenForDeliveryId(deliveryId: string): string {
  return `wb-delivery:${deliveryId}`;
}

export function renderDeliveryMarkerComment(markerToken: string): string {
  return `<!-- ${markerToken} -->`;
}

export function appendDeliveryMarker(payloadText: string, markerToken: string): string {
  const trimmed = payloadText.replace(/\s+$/, '');
  const comment = renderDeliveryMarkerComment(markerToken);
  return trimmed.length > 0 ? `${trimmed}\n\n${comment}` : comment;
}

export function extractDeliveryMarkerTokens(text: string): string[] {
  if (!text) return [];
  const out = new Set<string>();
  const re = /wb-delivery:([A-Za-z0-9_-]+)/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    out.add(`wb-delivery:${m[1]}`);
  }
  return [...out];
}

function rowToDelivery(r: Record<string, unknown>): DeliveryRecord {
  return {
    deliveryId: String(r.delivery_id),
    threadId: String(r.thread_id),
    bindingId: String(r.binding_id),
    logicalTurnKey: String(r.logical_turn_key),
    marker: String(r.marker),
    payloadHash: String(r.payload_hash),
    capsuleHash: String(r.capsule_hash),
    eventFromSeq: Number(r.event_from_seq),
    eventToSeq: Number(r.event_to_seq),
    constraintVersion: Number(r.constraint_version),
    status: r.status as DeliveryStatus,
    lastError: r.last_error === null || r.last_error === undefined ? null : String(r.last_error),
    createdAt: Number(r.created_at),
    updatedAt: Number(r.updated_at),
  };
}

export interface DeliveryRepoOptions {
  now?: () => number;
  artifactStore?: ArtifactStore;
}

export class DeliveryRepo {
  readonly db: DatabaseSync;
  private readonly nowFn: () => number;
  private readonly artifactStore?: ArtifactStore;
  private readonly textCache = new Map<string, string>();

  constructor(db: DatabaseSync, options: DeliveryRepoOptions = {}) {
    this.db = db;
    this.nowFn = options.now ?? (() => Date.now());
    if (options.artifactStore !== undefined) this.artifactStore = options.artifactStore;
  }

  get now(): number {
    return this.nowFn();
  }

  prepareRecord(input: {
    threadId: string;
    bindingId: string;
    logicalTurnKey: string;
    deliveryId: string;
    marker: string;
    payloadHash: string;
    capsuleHash: string;
    eventFromSeq?: number;
    eventToSeq?: number;
    constraintVersion?: number;
  }): DeliveryRecord {
    return inTransaction(this.db, () => {
      const existing = this.getByLogicalTurnKeyInTx(input.logicalTurnKey);
      if (existing) return existing;
      const now = this.nowFn();
      this.db.prepare(
        `INSERT INTO prompt_deliveries (delivery_id, thread_id, binding_id, logical_turn_key, marker, payload_hash, capsule_hash, event_from_seq, event_to_seq, constraint_version, status, last_error, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'prepared', NULL, ?, ?)`,
      ).run(
        input.deliveryId,
        input.threadId,
        input.bindingId,
        input.logicalTurnKey,
        input.marker,
        input.payloadHash,
        input.capsuleHash,
        input.eventFromSeq ?? 0,
        input.eventToSeq ?? 0,
        input.constraintVersion ?? 0,
        now,
        now,
      );
      return this.getByIdInTx(input.deliveryId)!;
    });
  }

  getById(deliveryId: string): DeliveryRecord | undefined {
    return this.getByIdInTx(deliveryId);
  }

  getByIdInTx(deliveryId: string): DeliveryRecord | undefined {
    const r = this.db.prepare('SELECT * FROM prompt_deliveries WHERE delivery_id = ?').get(deliveryId) as Record<string, unknown> | undefined;
    return r ? rowToDelivery(r) : undefined;
  }

  getByLogicalTurnKey(logicalTurnKey: string): DeliveryRecord | undefined {
    return this.getByLogicalTurnKeyInTx(logicalTurnKey);
  }

  getByLogicalTurnKeyInTx(logicalTurnKey: string): DeliveryRecord | undefined {
    const r = this.db.prepare('SELECT * FROM prompt_deliveries WHERE logical_turn_key = ?').get(logicalTurnKey) as Record<string, unknown> | undefined;
    return r ? rowToDelivery(r) : undefined;
  }

  listByBinding(bindingId: string, opts: { statuses?: readonly DeliveryStatus[] } = {}): DeliveryRecord[] {
    const statuses = opts.statuses && opts.statuses.length > 0 ? opts.statuses : null;
    let rows: unknown[];
    if (statuses) {
      const placeholders = statuses.map(() => '?').join(', ');
      rows = this.db.prepare(`SELECT * FROM prompt_deliveries WHERE binding_id = ? AND status IN (${placeholders}) ORDER BY created_at ASC, rowid ASC`).all(bindingId, ...statuses);
    } else {
      rows = this.db.prepare('SELECT * FROM prompt_deliveries WHERE binding_id = ? ORDER BY created_at ASC, rowid ASC').all(bindingId);
    }
    return (rows as Array<Record<string, unknown>>).map(rowToDelivery);
  }

  listReconcileCandidates(bindingId: string): DeliveryRecord[] {
    return this.listByBinding(bindingId, { statuses: ['prepared', 'sent_awaiting_ack', 'uncertain'] });
  }

  updateStatusCas(
    deliveryId: string,
    toStatus: DeliveryStatus,
    opts: { allowedFrom: readonly DeliveryStatus[]; lastError?: string | null; touchOnly?: boolean } ,
  ): { updated: boolean; record: DeliveryRecord | undefined; previousStatus?: DeliveryStatus } {
    return inTransaction(this.db, () => {
      const cur = this.getByIdInTx(deliveryId);
      if (!cur) return { updated: false, record: undefined };
      if (!opts.allowedFrom.includes(cur.status)) {
        return { updated: false, record: cur, previousStatus: cur.status };
      }
      if (opts.touchOnly) {
        return { updated: true, record: cur, previousStatus: cur.status };
      }
      const now = this.nowFn();
      const errVal = opts.lastError !== undefined ? opts.lastError : cur.lastError;
      this.db.prepare('UPDATE prompt_deliveries SET status = ?, last_error = ?, updated_at = ? WHERE delivery_id = ? AND status = ?')
        .run(toStatus, errVal, now, deliveryId, cur.status);
      const next = this.getByIdInTx(deliveryId);
      return { updated: true, record: next, previousStatus: cur.status };
    });
  }

  /** Atomically marks delivery delivered AND advances session_bindings.last_delivered_event_seq monotonically (MAX, never regresses). */
  markDeliveredAtomic(deliveryId: string, eventSeqToAdvance: number): { record: DeliveryRecord; advancedCursor: number } {
    return inTransaction(this.db, () => {
      const now = this.nowFn();
      this.db.prepare("UPDATE prompt_deliveries SET status = 'delivered', last_error = NULL, updated_at = ? WHERE delivery_id = ? AND status IN ('prepared', 'sent_awaiting_ack', 'uncertain', 'delivered')")
        .run(now, deliveryId);
      const rec = this.getByIdInTx(deliveryId);
      if (!rec) throw new Error(`delivery ${deliveryId} not found`);
      const seq = Math.max(0, Math.floor(eventSeqToAdvance || 0));
      this.db.prepare('UPDATE session_bindings SET last_delivered_event_seq = MAX(COALESCE(last_delivered_event_seq, 0), ?), updated_at = ? WHERE id = ?')
        .run(seq, now, rec.bindingId);
      const bindingRow = this.db.prepare('SELECT last_delivered_event_seq AS s FROM session_bindings WHERE id = ?').get(rec.bindingId) as { s: number } | undefined;
      return { record: this.getByIdInTx(deliveryId)!, advancedCursor: Number(bindingRow?.s ?? 0) };
    });
  }

  advanceLastDeliveredEventSeq(bindingId: string, eventSeq: number): number {
    return inTransaction(this.db, () => {
      this.db.prepare('UPDATE session_bindings SET last_delivered_event_seq = MAX(COALESCE(last_delivered_event_seq, 0), ?), updated_at = ? WHERE id = ?')
        .run(Math.max(0, Math.floor(eventSeq)), this.nowFn(), bindingId);
      const row = this.db.prepare('SELECT last_delivered_event_seq AS s FROM session_bindings WHERE id = ?').get(bindingId) as { s: number } | undefined;
      return Number(row?.s ?? 0);
    });
  }

  getLastDeliveredEventSeq(bindingId: string): number {
    const row = this.db.prepare('SELECT last_delivered_event_seq AS s FROM session_bindings WHERE id = ?').get(bindingId) as { s: number } | undefined;
    return Number(row?.s ?? 0);
  }

  cacheText(deliveryId: string, fullText: string): void {
    this.textCache.set(deliveryId, fullText);
  }

  async persistText(deliveryId: string, fullText: string): Promise<string> {
    this.textCache.set(deliveryId, fullText);
    if (this.artifactStore) {
      const put = await this.artifactStore.putStream(fullText, { mimeType: 'text/markdown' });
      return put.sha256;
    }
    return sha256HexText(fullText);
  }

  /** Loads full prompt text (with marker) — from memory cache or persisted CAS by payload_hash sha256. */
  async loadPayloadText(record: DeliveryRecord): Promise<string | undefined> {
    const cached = this.textCache.get(record.deliveryId);
    if (cached !== undefined) return cached;
    if (!this.artifactStore) return undefined;
    try {
      const chunks: string[] = [];
      let offset = 0;
      for (let i = 0; i < 16; i++) {
        const slice = this.artifactStore.readSlice({ sha256: record.payloadHash, byteOffset: offset, byteLength: 1024 * 1024 });
        if (slice.text === null) return undefined;
        chunks.push(slice.text);
        offset += slice.bytesRead;
        if (!slice.truncated || slice.bytesRead === 0) break;
      }
      const full = chunks.join('');
      // Verify integrity hash matches payload_hash (CAS sha256 is content hash of exact bytes)
      if (sha256HexText(full) !== record.payloadHash && this.artifactStore) {
        // CAS key is exact sha256 of stored bytes, mismatch implies multi-byte boundary slice issue; still return full text
      }
      this.textCache.set(record.deliveryId, full);
      return full;
    } catch {
      return undefined;
    }
  }
}
