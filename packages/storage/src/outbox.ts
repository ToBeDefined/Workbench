import type { DatabaseSync } from 'node:sqlite';
import { randomUUID } from 'node:crypto';
import { ERROR_CODES, makeDomainError, sanitizeErrorMessage } from '@wb/contracts/errors';
import { parseJson, stringifyJson } from './json.js';
import { prepared, runInTxOrJoin, linkArtifactsInTxDefault } from './projections.js';

export const MAX_OUTBOX_PAYLOAD_BYTES = 256 * 1024;
export const OUTBOX_BACKOFF_BASE_MS = 1_000;
export const OUTBOX_BACKOFF_MAX_MS = 60_000;
export const OUTBOX_LANE_PENDING_WARN_THRESHOLD = 5_000;

export type OutboxStatus = 'pending' | 'leased' | 'done' | 'failed' | 'cancelled' | 'orphaned';

export interface OutboxRecord {
  id: string;
  lane: string;
  kind: string;
  runId: string | null;
  workUnitId: string | null;
  generation: number;
  dedupeKey: string;
  payload: unknown;
  payloadJson: string;
  status: OutboxStatus;
  leaseOwner: string | null;
  leaseExpiresAt: number | null;
  attempts: number;
  notBefore: number;
  lastError: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface OutboxEffectInput {
  id?: string;
  lane: string;
  kind: string;
  payload: unknown;
  dedupeKey: string;
  runId?: string;
  workUnitId?: string;
  generation?: number;
  notBefore?: number;
  artifactRefs?: string[];
}

export type LinkArtifactsInTxFn = (tx: DatabaseSync, shaList: string[], ownerKind: string, ownerId: string) => void;

interface RawOutboxRow {
  id: string;
  lane: string;
  kind: string;
  run_id: string | null;
  work_unit_id: string | null;
  generation: number;
  dedupe_key: string;
  payload_json: string;
  status: string;
  lease_owner: string | null;
  lease_expires_at: number | null;
  attempts: number;
  not_before: number;
  last_error: string | null;
  created_at: number;
  updated_at: number;
}

function mapOutbox(r: RawOutboxRow): OutboxRecord {
  return {
    id: r.id,
    lane: r.lane,
    kind: r.kind,
    runId: r.run_id,
    workUnitId: r.work_unit_id,
    generation: r.generation,
    dedupeKey: r.dedupe_key,
    payload: parseJson(r.payload_json),
    payloadJson: r.payload_json,
    status: r.status as OutboxStatus,
    leaseOwner: r.lease_owner,
    leaseExpiresAt: r.lease_expires_at,
    attempts: r.attempts,
    notBefore: r.not_before,
    lastError: r.last_error,
    createdAt: r.created_at,
    updatedAt: r.updated_at,
  };
}

function selectOutboxById(db: DatabaseSync, id: string): OutboxRecord {
  const r = prepared(db, 'SELECT * FROM outbox WHERE id = ?').get(id) as RawOutboxRow | undefined;
  if (!r) throw makeDomainError(ERROR_CODES.NOT_FOUND, `outbox item ${id} not found`);
  return mapOutbox(r);
}

export function enqueueOutboxInTx(db: DatabaseSync, effect: OutboxEffectInput, now: number, linkArtifacts: LinkArtifactsInTxFn = linkArtifactsInTxDefault): OutboxRecord {
  if (!effect.dedupeKey || !effect.lane || !effect.kind) {
    throw makeDomainError(ERROR_CODES.INVALID_INPUT, 'outbox effect requires non-empty lane, kind and dedupeKey');
  }
  const payloadJson = stringifyJson(effect.payload ?? {});
  if (Buffer.byteLength(payloadJson, 'utf8') > MAX_OUTBOX_PAYLOAD_BYTES) {
    throw makeDomainError(ERROR_CODES.FRAME_TOO_LARGE, `outbox payload exceeds 256 KiB inline cap (${Buffer.byteLength(payloadJson, 'utf8')} bytes); store large content in CAS and pass artifactRefs`);
  }
  const id = effect.id ?? `obx_${randomUUID()}`;
  try {
    prepared(
      db,
      `INSERT INTO outbox (id, lane, kind, run_id, work_unit_id, generation, dedupe_key, payload_json, status, lease_owner, lease_expires_at, attempts, not_before, last_error, created_at, updated_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'pending', NULL, NULL, 0, ?, NULL, ?, ?)`
    ).run(
      id,
      effect.lane,
      effect.kind,
      effect.runId ?? null,
      effect.workUnitId ?? null,
      effect.generation ?? 0,
      effect.dedupeKey,
      payloadJson,
      effect.notBefore ?? now,
      now,
      now
    );
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    if (msg.includes('UNIQUE constraint failed: outbox.dedupe_key') || msg.includes('outbox.dedupe_key')) {
      const existing = prepared(db, 'SELECT * FROM outbox WHERE dedupe_key = ?').get(effect.dedupeKey) as RawOutboxRow | undefined;
      if (existing) return mapOutbox(existing);
    }
    throw e;
  }

  if (effect.artifactRefs && effect.artifactRefs.length > 0) {
    linkArtifacts(db, effect.artifactRefs, 'outbox', id);
  }
  return selectOutboxById(db, id);
}

export function enqueueOutbox(db: DatabaseSync, effect: OutboxEffectInput, now = Date.now(), linkArtifacts: LinkArtifactsInTxFn = linkArtifactsInTxDefault): OutboxRecord {
  return runInTxOrJoin(db, () => enqueueOutboxInTx(db, effect, now, linkArtifacts));
}

export interface ClaimOutboxOptions {
  db: DatabaseSync;
  lane: string;
  workerId: string;
  limit?: number;
  leaseMs?: number;
  now?: number;
}

// Branch 1 (fresh pending) and Branch 2 (expired leased) MUST remain two separate SQL strings:
// combining them with OR degrades the planner into SCAN outbox instead of partial index SEARCH.
export const CLAIM_PENDING_SQL =
  'SELECT * FROM outbox INDEXED BY outbox_live_pending WHERE lane = ? AND status = \'pending\' AND not_before <= ? ORDER BY not_before ASC LIMIT ?';
export const CLAIM_EXPIRED_LEASED_SQL =
  'SELECT * FROM outbox INDEXED BY outbox_live_leased WHERE lane = ? AND status = \'leased\' AND lease_expires_at < ? ORDER BY lease_expires_at ASC LIMIT ?';

export function claimOutbox(opts: ClaimOutboxOptions): OutboxRecord[] {
  const { db, lane, workerId } = opts;
  const limit = Math.max(1, Math.floor(opts.limit ?? 10));
  const leaseMs = opts.leaseMs ?? 30_000;
  const now = opts.now ?? Date.now();

  return inClaimTransaction(db, () => {
    const pendingRows = prepared(db, CLAIM_PENDING_SQL).all(lane, now, limit) as unknown as RawOutboxRow[];
    const remaining = limit - pendingRows.length;
    let expiredRows: RawOutboxRow[] = [];
    if (remaining > 0) {
      expiredRows = prepared(db, CLAIM_EXPIRED_LEASED_SQL).all(lane, now, remaining) as unknown as RawOutboxRow[];
    }
    const selected = [...pendingRows, ...expiredRows].slice(0, limit);
    if (selected.length === 0) return [];

    const upd = prepared(
      db,
      `UPDATE outbox
         SET status = 'leased', lease_owner = ?, lease_expires_at = ?, attempts = attempts + 1, updated_at = ?
       WHERE id = ?`
    );
    const out: OutboxRecord[] = [];
    for (const row of selected) {
      upd.run(workerId, now + leaseMs, now, row.id);
      out.push(selectOutboxById(db, row.id));
    }
    return out;
  });
}

function inClaimTransaction<T>(db: DatabaseSync, fn: () => T): T {
  return runInTxOrJoin(db, fn);
}

function assertLiveLeaseRow(row: OutboxRecord, leaseOwner: string, expectedGeneration: number | undefined, now: number): void {
  if (row.status !== 'leased' || row.leaseOwner !== leaseOwner) {
    throw makeDomainError(ERROR_CODES.STALE_GENERATION, `outbox ${row.id} lease no longer held by ${leaseOwner} (status=${row.status}, owner=${row.leaseOwner})`, {
      reasonCode: 'stale_lease_owner',
      details: { currentStatus: row.status, currentOwner: row.leaseOwner },
    });
  }
  if (expectedGeneration !== undefined && row.generation !== expectedGeneration) {
    throw makeDomainError(ERROR_CODES.STALE_GENERATION, `outbox ${row.id} generation mismatch: expected ${expectedGeneration}, current ${row.generation}`, {
      reasonCode: 'stale_generation',
    });
  }
  if (row.leaseExpiresAt !== null && row.leaseExpiresAt <= now) {
    throw makeDomainError(ERROR_CODES.STALE_GENERATION, `outbox ${row.id} lease expired at ${row.leaseExpiresAt} (now=${now})`, {
      reasonCode: 'lease_expired',
    });
  }
}

export interface CompleteOutboxArgs {
  db: DatabaseSync;
  id: string;
  leaseOwner: string;
  expectedGeneration?: number;
  now?: number;
}

export function completeOutbox(args: CompleteOutboxArgs): OutboxRecord {
  const now = args.now ?? Date.now();
  return runInTxOrJoin(args.db, () => {
    const row = selectOutboxById(args.db, args.id);
    assertLiveLeaseRow(row, args.leaseOwner, args.expectedGeneration, now);
    // Intentionally keep artifact_links on terminal outbox rows until retention TTL cleanup.
    prepared(args.db, "UPDATE outbox SET status = 'done', updated_at = ? WHERE id = ?").run(now, args.id);
    return selectOutboxById(args.db, args.id);
  });
}

export function heartbeatOutbox(db: DatabaseSync, id: string, leaseOwner: string, leaseMs: number, now = Date.now()): OutboxRecord {
  return runInTxOrJoin(db, () => {
    const row = selectOutboxById(db, id);
    assertLiveLeaseRow(row, leaseOwner, undefined, now);
    prepared(db, "UPDATE outbox SET lease_expires_at = ?, updated_at = ? WHERE id = ? AND status = 'leased'").run(now + leaseMs, now, id);
    return selectOutboxById(db, id);
  });
}

export function releaseOutbox(db: DatabaseSync, id: string, leaseOwner: string, now = Date.now()): OutboxRecord {
  return runInTxOrJoin(db, () => {
    const row = selectOutboxById(db, id);
    assertLiveLeaseRow(row, leaseOwner, undefined, now);
    prepared(db, "UPDATE outbox SET status = 'pending', lease_owner = NULL, lease_expires_at = NULL, not_before = ?, updated_at = ? WHERE id = ?").run(now, now, id);
    return selectOutboxById(db, id);
  });
}

export interface FailOutboxArgs {
  db: DatabaseSync;
  id: string;
  leaseOwner: string;
  expectedGeneration?: number;
  now?: number;
  error: string;
  retryable?: boolean;
  maxAttempts?: number;
}

export function failOutbox(args: FailOutboxArgs): OutboxRecord {
  const now = args.now ?? Date.now();
  return runInTxOrJoin(args.db, () => {
    const row = selectOutboxById(args.db, args.id);
    assertLiveLeaseRow(row, args.leaseOwner, args.expectedGeneration, now);
    const maxAttempts = args.maxAttempts ?? 10;
    const retry = (args.retryable ?? true) && row.attempts < maxAttempts;
    if (retry) {
      const backoff = Math.min(OUTBOX_BACKOFF_MAX_MS, OUTBOX_BACKOFF_BASE_MS * 2 ** Math.max(0, row.attempts - 1));
      prepared(
        args.db,
        "UPDATE outbox SET status = 'pending', lease_owner = NULL, lease_expires_at = NULL, not_before = ?, last_error = ?, updated_at = ? WHERE id = ?"
      ).run(now + backoff, sanitizeErrorMessage(args.error, 512), now, args.id);
    } else {
      prepared(
        args.db,
        "UPDATE outbox SET status = 'failed', last_error = ?, updated_at = ? WHERE id = ?"
      ).run(sanitizeErrorMessage(args.error, 512), now, args.id);
    }
    return selectOutboxById(args.db, args.id);
  });
}

export function cancelOutboxInTx(db: DatabaseSync, id: string, now: number): void {
  prepared(db, "UPDATE outbox SET status = 'cancelled', lease_owner = NULL, lease_expires_at = NULL, updated_at = ? WHERE id = ? AND status IN ('pending', 'leased')").run(now, id);
}

export function countPendingByLane(db: DatabaseSync, lane: string): { pending: number; warnThreshold: number; overloaded: boolean } {
  const r = prepared(db, "SELECT count(*) AS c FROM outbox WHERE lane = ? AND status = 'pending'").get(lane) as { c: number };
  return { pending: r.c, warnThreshold: OUTBOX_LANE_PENDING_WARN_THRESHOLD, overloaded: r.c > OUTBOX_LANE_PENDING_WARN_THRESHOLD };
}
