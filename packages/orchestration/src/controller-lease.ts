import { randomUUID } from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';
import { inTransaction } from '@wb/storage/tx';
import { parseJson, stringifyJson } from '@wb/storage/json';

export interface InteractiveLeaseInfo {
  threadId: string;
  controllerId: string;
  leaseId: string;
  fencingToken: number;
  acquiredAt: number;
  expiresAt: number;
}

interface StoredLeaseRow {
  lease: InteractiveLeaseInfo | null;
  audit: Array<Record<string, unknown>>;
}

export type AcquireInteractiveLeaseResult =
  | { ok: true; lease: InteractiveLeaseInfo; takeover: boolean }
  | { ok: false; code: string; reasonCode: string; holderControllerId: string; expiresAt: number };

const META_PREFIX = 'controller_lease:';

/**
 * DB-backed single interactive controller lease per thread (meta table + BEGIN IMMEDIATE atomic CAS).
 * Multiple controllers/observers: only one holds interactive lease; observers do not acquire it and
 * can always subscribe to live deltas. Explicit takeover bumps fencingToken and records audit trail.
 */
export class ControllerLeaseManager {
  readonly db: DatabaseSync;
  private readonly nowFn: () => number;
  private readonly defaultTtlMs: number;
  private readonly onAuditEvent?: (ev: { type: string; threadId: string; payload: Record<string, unknown> }) => void;

  constructor(db: DatabaseSync, opts: { now?: () => number; defaultTtlMs?: number; onAuditEvent?: (ev: { type: string; threadId: string; payload: Record<string, unknown> }) => void } = {}) {
    this.db = db;
    this.nowFn = opts.now ?? Date.now;
    this.defaultTtlMs = opts.defaultTtlMs ?? 60_000;
    if (opts.onAuditEvent) this.onAuditEvent = opts.onAuditEvent;
  }

  private readRow(threadId: string): StoredLeaseRow {
    const r = this.db.prepare('SELECT value_json FROM meta WHERE key = ?').get(META_PREFIX + threadId) as { value_json: string } | undefined;
    if (!r) return { lease: null, audit: [] };
    const parsed = parseJson<Partial<StoredLeaseRow>>(r.value_json);
    return {
      lease: parsed && parsed.lease ? (parsed.lease as InteractiveLeaseInfo) : null,
      audit: Array.isArray(parsed?.audit) ? (parsed.audit as Array<Record<string, unknown>>) : [],
    };
  }

  getLease(threadId: string): InteractiveLeaseInfo | undefined {
    const now = this.nowFn();
    const { lease } = this.readRow(threadId);
    if (!lease || lease.expiresAt <= now) return undefined;
    return lease;
  }

  acquire(input: { threadId: string; controllerId: string; ttlMs?: number; takeover?: boolean; reason?: string }): AcquireInteractiveLeaseResult {
    const now = this.nowFn();
    const ttlMs = input.ttlMs ?? this.defaultTtlMs;
    let auditEvent: { type: string; threadId: string; payload: Record<string, unknown> } | undefined;

    const result = inTransaction(this.db, (): AcquireInteractiveLeaseResult => {
      const row = this.readRow(input.threadId);
      const cur = row.lease && row.lease.expiresAt > now ? row.lease : null;
      const nextFence = (cur?.fencingToken ?? 0) + 1;

      if (cur && cur.controllerId !== input.controllerId && !input.takeover) {
        return {
          ok: false,
          code: 'SESSION_LEASED',
          reasonCode: 'interactive_lease_held',
          holderControllerId: cur.controllerId,
          expiresAt: cur.expiresAt,
        };
      }

      const isTakeover = Boolean(cur && cur.controllerId !== input.controllerId && input.takeover);
      const lease: InteractiveLeaseInfo = {
        threadId: input.threadId,
        controllerId: input.controllerId,
        leaseId: cur && cur.controllerId === input.controllerId ? cur.leaseId : `ilease_${randomUUID().slice(0, 12)}`,
        fencingToken: nextFence,
        acquiredAt: cur && cur.controllerId === input.controllerId ? cur.acquiredAt : now,
        expiresAt: now + ttlMs,
      };

      const audit = [...row.audit];
      if (isTakeover) {
        const entry = {
          type: 'controller_takeover',
          fromControllerId: cur!.controllerId,
          toControllerId: input.controllerId,
          at: now,
          fencingToken: nextFence,
          ...(input.reason !== undefined ? { reason: input.reason } : {}),
        };
        audit.push(entry);
        auditEvent = {
          type: 'binding_state_changed',
          threadId: input.threadId,
          payload: {
            eventKind: 'controller_takeover',
            audit: true,
            fromControllerId: cur!.controllerId,
            toControllerId: input.controllerId,
            fencingToken: nextFence,
            ...(input.reason !== undefined ? { reason: input.reason } : {}),
          },
        };
      }
      while (audit.length > 50) audit.shift();

      this.db
        .prepare(
          `INSERT INTO meta (key, value_json) VALUES (?, ?)
           ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json`,
        )
        .run(META_PREFIX + input.threadId, stringifyJson({ lease, audit }));

      return { ok: true, lease, takeover: isTakeover };
    });

    if (auditEvent && this.onAuditEvent) {
      try { this.onAuditEvent(auditEvent); } catch {}
    }
    return result;
  }

  heartbeat(threadId: string, controllerId: string, ttlMs?: number): boolean {
    return inTransaction(this.db, () => {
      const row = this.readRow(threadId);
      const now = this.nowFn();
      if (!row.lease || row.lease.expiresAt <= now || row.lease.controllerId !== controllerId) return false;
      row.lease.expiresAt = now + (ttlMs ?? this.defaultTtlMs);
      this.db.prepare('UPDATE meta SET value_json = ? WHERE key = ?').run(stringifyJson(row), META_PREFIX + threadId);
      return true;
    });
  }

  assertCallerAllowed(threadId: string, controllerId?: string): { ok: true; lease?: InteractiveLeaseInfo } | { ok: false; code: string; reasonCode: string; holderControllerId: string } {
    const cur = this.getLease(threadId);
    if (!cur) return { ok: true };
    if (controllerId !== undefined && cur.controllerId === controllerId) return { ok: true, lease: cur };
    return { ok: false, code: 'SESSION_LEASED', reasonCode: 'interactive_lease_held', holderControllerId: cur.controllerId };
  }

  assertLeaseValid(threadId: string, controllerId: string, fencingToken?: number): boolean {
    const cur = this.getLease(threadId);
    if (!cur || cur.controllerId !== controllerId) return false;
    if (fencingToken !== undefined && cur.fencingToken !== fencingToken) return false;
    return true;
  }

  release(threadId: string, controllerId?: string): boolean {
    return inTransaction(this.db, () => {
      const row = this.readRow(threadId);
      if (!row.lease) return false;
      if (controllerId !== undefined && row.lease.controllerId !== controllerId) return false;
      row.lease = null;
      this.db.prepare('UPDATE meta SET value_json = ? WHERE key = ?').run(stringifyJson(row), META_PREFIX + threadId);
      return true;
    });
  }
}
