import crypto from 'node:crypto';
import type { WorkbenchDb } from '@wb/storage/db';
import { inTransaction } from '@wb/storage/tx';
import {
  ResourceLeaseRequestSchema,
  type PoolReasonCode,
  POOL_REASON_CODES,
  POOL_REASON_CODE_DOMAIN_CODE,
  type ResourceLeaseRequest,
  type MutexResourceKind,
} from '@wb/contracts/pool';
import { canonicalRealpath, pathsOverlap } from './path-guards.js';
import { tryAcquireHostLocks, type HostLockSet, type TryAcquireOptions } from './host-lock.js';

export class LeaseCoordinatorError extends Error {
  readonly code: string;
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly retryable: boolean;
  readonly details?: Record<string, unknown>;

  constructor(domainCode: string, reasonCode: string, message: string, details?: Record<string, unknown>, retryable = false) {
    super(message);
    this.name = 'LeaseCoordinatorError';
    this.code = domainCode;
    this.domainCode = domainCode;
    this.reasonCode = reasonCode;
    this.retryable = retryable;
    if (details !== undefined) this.details = details;
  }

  toDomainError(): { code: string; message: string; reasonCode: string; retryable: boolean; details?: Record<string, unknown> } {
    return {
      code: this.domainCode,
      message: this.message,
      reasonCode: this.reasonCode,
      retryable: this.retryable,
      ...(this.details !== undefined ? { details: this.details } : {}),
    };
  }
}

export interface LeaseAcquireContext {
  ownerTaskId: string;
  runnerId: string;
  workspaceSetId?: string;
  poolSlotId?: string;
  meta?: Record<string, unknown>;
}

export interface LeaseAcquireOptions {
  /** Max bounded wait time in ms (0 = non-blocking immediate fail). External queue retry outside DB transactions. */
  waitMs?: number;
  retryIntervalMs?: number;
}

export interface LeaseHandle {
  readonly id: string;
  readonly resourceKey: string;
  readonly kind: MutexResourceKind;
  readonly fencingToken: number;
  readonly canonicalPath?: string;
  assertValid(): Promise<void>;
  markReleasing(): Promise<void>;
  release(): Promise<void>;
}

export interface ActivePathLeaseSummary {
  leaseId: string;
  resourceKey: string;
  kind: string;
  canonicalPath: string;
  ownerTaskId: string | null;
  runnerId: string;
  poolSlotId: string | null;
  fencingToken: number;
  acquiredAt: number;
  overlappingWithPath: string;
}

interface BatchSharedLocks {
  hostLocks: HostLockSet;
  remainingHandles: number;
}

interface HandleInternal {
  batch: BatchSharedLocks;
  releasedLocal: boolean;
}

const handleInternals = new WeakMap<LeaseHandle, HandleInternal>();

function makeLeaseErrorFromReason(reasonCode: PoolReasonCode | string, message: string, details?: Record<string, unknown>, domainCodeOverride?: string): LeaseCoordinatorError {
  const mappedDomain = domainCodeOverride || (reasonCode in POOL_REASON_CODE_DOMAIN_CODE
    ? POOL_REASON_CODE_DOMAIN_CODE[reasonCode as PoolReasonCode]
    : 'WORKTREE_BUSY');
  const retryable = mappedDomain === 'WORKTREE_BUSY';
  return new LeaseCoordinatorError(mappedDomain, reasonCode, message, details, retryable);
}

export interface LeaseCoordinatorOptions {
  db: WorkbenchDb;
  hostLockDir?: string;
  now?: () => number;
}

interface NormalizedRequest {
  resourceKey: string;
  kind: MutexResourceKind;
  canonicalPath?: string;
}

interface LeaseRowDb {
  id: string;
  resource_key: string;
  kind: string;
  runner_id: string;
  owner_task_id: string | null;
  workspace_set_id: string | null;
  pool_slot_id: string | null;
  canonical_path: string | null;
  fencing_token: number;
  state: string;
  acquired_at: number;
  heartbeat_at: number;
  released_at: number | null;
}

const ACTIVE_PATHS_SQL = `SELECT id, resource_key, kind, canonical_path, owner_task_id, runner_id, pool_slot_id, fencing_token, acquired_at
FROM resource_leases INDEXED BY resource_leases_active_paths
WHERE released_at IS NULL AND canonical_path IS NOT NULL`;

export class LeaseCoordinator {
  private readonly db: WorkbenchDb;
  private readonly hostLockDir?: string;
  private readonly nowFn: () => number;

  constructor(dbOrOptions: WorkbenchDb | LeaseCoordinatorOptions, maybeOptions: Omit<LeaseCoordinatorOptions, 'db'> = {}) {
    if (typeof (dbOrOptions as WorkbenchDb).prepare === 'function') {
      this.db = dbOrOptions as WorkbenchDb;
      if (maybeOptions.hostLockDir !== undefined) this.hostLockDir = maybeOptions.hostLockDir;
      this.nowFn = maybeOptions.now ?? (() => Date.now());
    } else {
      const o = dbOrOptions as LeaseCoordinatorOptions;
      this.db = o.db;
      if (o.hostLockDir !== undefined) this.hostLockDir = o.hostLockDir;
      this.nowFn = o.now ?? (() => Date.now());
    }
  }

  private normalizeRequests(requests: ResourceLeaseRequest[]): NormalizedRequest[] {
    if (!Array.isArray(requests)) {
      throw new LeaseCoordinatorError('INVALID_INPUT', 'invalid_lease_requests', 'requests must be an array');
    }
    const byKey = new Map<string, NormalizedRequest>();
    for (const raw of requests) {
      const req = ResourceLeaseRequestSchema.parse(raw);
      let canonicalPath: string | undefined;
      if (req.canonicalPath !== undefined) {
        canonicalPath = canonicalRealpath(req.canonicalPath);
      }
      if (byKey.has(req.resourceKey)) {
        const prev = byKey.get(req.resourceKey)!;
        if (prev.canonicalPath && canonicalPath && prev.canonicalPath !== canonicalPath) {
          throw new LeaseCoordinatorError('INVALID_INPUT', 'conflicting_duplicate_resource_key', `Duplicate resourceKey ${req.resourceKey} with different canonicalPath`);
        }
        continue;
      }
      byKey.set(req.resourceKey, {
        resourceKey: req.resourceKey,
        kind: req.kind,
        ...(canonicalPath !== undefined ? { canonicalPath } : {}),
      });
    }
    const list = [...byKey.values()].sort((a, b) => (a.resourceKey < b.resourceKey ? -1 : a.resourceKey > b.resourceKey ? 1 : 0));

    // Intra-batch path overlap check
    for (let i = 0; i < list.length; i++) {
      const a = list[i]!;
      if (!a.canonicalPath) continue;
      for (let j = i + 1; j < list.length; j++) {
        const b = list[j]!;
        if (!b.canonicalPath) continue;
        if (pathsOverlap(a.canonicalPath, b.canonicalPath)) {
          throw new LeaseCoordinatorError(
            'INVALID_INPUT',
            POOL_REASON_CODES.PATH_OVERLAP,
            `Batch itself contains overlapping paths: ${a.canonicalPath} and ${b.canonicalPath}`,
            { pathA: a.canonicalPath, pathB: b.canonicalPath },
          );
        }
      }
    }
    return list;
  }

  /**
   * Non-blocking single-attempt acquisition. Acquires sorted non-blocking SQLite host file locks first,
   * then checks realpath ancestor overlaps and inserts rows in one BEGIN IMMEDIATE transaction with
   * per-resource_key monotonically increasing fencing_token. Any failure rolls back DB and host locks.
   */
  tryAcquireSync(requests: ResourceLeaseRequest[], ctx: LeaseAcquireContext): LeaseHandle[] {
    if (!ctx || !ctx.ownerTaskId || !ctx.runnerId) {
      throw new LeaseCoordinatorError('INVALID_INPUT', 'lease_context_required', 'ctx.ownerTaskId and ctx.runnerId are required');
    }
    const norm = this.normalizeRequests(requests);
    if (norm.length === 0) return [];

    const lockOpts: TryAcquireOptions = {};
    if (this.hostLockDir !== undefined) lockOpts.hostLockDir = this.hostLockDir;
    const hostResult = tryAcquireHostLocks(norm.map((r) => r.resourceKey), lockOpts);

    if (!hostResult.ok) {
      const busyReq = norm.find((r) => r.resourceKey === hostResult.busyKey);
      const reason = busyReq?.canonicalPath ? POOL_REASON_CODES.PATH_OVERLAP : POOL_REASON_CODES.POOL_EXHAUSTED;
      throw makeLeaseErrorFromReason(
        reason,
        `Host file lock busy for resource "${hostResult.busyKey}" (resourceKey=${hostResult.busyKey})`,
        { busyResourceKey: hostResult.busyKey, busyKey: hostResult.busyKey },
      );
    }

    const hostLocks = hostResult.locks;
    let insertedRows: LeaseRowDb[] = [];

    try {
      insertedRows = inTransaction(this.db, () => {
        // 1. Cross-DB path overlap check against active/releasing leases
        const activePaths = this.db.prepare(ACTIVE_PATHS_SQL).all() as unknown as Array<{
          id: string; resource_key: string; kind: string; canonical_path: string;
          owner_task_id: string | null; runner_id: string; pool_slot_id: string | null;
          fencing_token: number; acquired_at: number;
        }>;
        for (const req of norm) {
          if (!req.canonicalPath) continue;
          for (const row of activePaths) {
            if (pathsOverlap(req.canonicalPath, row.canonical_path)) {
              throw makeLeaseErrorFromReason(
                POOL_REASON_CODES.PATH_OVERLAP,
                `Path ${req.canonicalPath} overlaps active lease ${row.id} on ${row.canonical_path} (held by task=${row.owner_task_id}, runner=${row.runner_id})`,
                {
                  conflictingLeaseId: row.id,
                  requestedPath: req.canonicalPath,
                  existingCanonicalPath: row.canonical_path,
                  holderTaskId: row.owner_task_id,
                  holderRunnerId: row.runner_id,
                  holderResourceKey: row.resource_key,
                },
              );
            }
          }
        }

        const now = this.nowFn();
        const createdRows: LeaseRowDb[] = [];
        for (const req of norm) {
          const maxRow = this.db.prepare('SELECT COALESCE(MAX(fencing_token), 0) AS max_token FROM resource_leases WHERE resource_key = ?')
            .get(req.resourceKey) as { max_token: number };
          const fencingToken = Number(maxRow.max_token) + 1;
          const id = 'lease_' + crypto.randomUUID();
          this.db.prepare(`INSERT INTO resource_leases
            (id, resource_key, kind, runner_id, owner_task_id, workspace_set_id, pool_slot_id, canonical_path, fencing_token, state, meta_json, acquired_at, heartbeat_at, released_at)
            VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,NULL)`)
            .run(
              id,
              req.resourceKey,
              req.kind,
              ctx.runnerId,
              ctx.ownerTaskId,
              ctx.workspaceSetId ?? null,
              ctx.poolSlotId ?? null,
              req.canonicalPath ?? null,
              fencingToken,
              'held',
              JSON.stringify({ ...(ctx.meta), pid: process.pid }),
              now,
              now,
            );
          createdRows.push({
            id,
            resource_key: req.resourceKey,
            kind: req.kind,
            runner_id: ctx.runnerId,
            owner_task_id: ctx.ownerTaskId,
            workspace_set_id: ctx.workspaceSetId ?? null,
            pool_slot_id: ctx.poolSlotId ?? null,
            canonical_path: req.canonicalPath ?? null,
            fencing_token: fencingToken,
            state: 'held',
            acquired_at: now,
            heartbeat_at: now,
            released_at: null,
          });
        }
        return createdRows;
      });
    } catch (err) {
      hostLocks.release();
      if (err instanceof LeaseCoordinatorError) throw err;
      const msg = (err as Error)?.message || String(err);
      if (/UNIQUE constraint failed: resource_leases\.resource_key/i.test(msg)) {
        throw makeLeaseErrorFromReason(POOL_REASON_CODES.PATH_OVERLAP, `Active lease unique index conflict: ${msg}`, undefined);
      }
      if (/FOREIGN KEY constraint failed/i.test(msg)) {
        throw new LeaseCoordinatorError('INVALID_INPUT', 'lease_foreign_key_missing', `resource_leases foreign key missing (insert referenced tasks/pool_slots rows first): ${msg}`);
      }
      throw err;
    }

    const shared: BatchSharedLocks = { hostLocks, remainingHandles: insertedRows.length };
    return insertedRows.map((row) => this.wrapHandle(row, shared));
  }

  private wrapHandle(row: LeaseRowDb, shared: BatchSharedLocks): LeaseHandle {
    const handle: LeaseHandle = {
      id: row.id,
      resourceKey: row.resource_key,
      kind: row.kind as MutexResourceKind,
      fencingToken: row.fencing_token,
      ...(row.canonical_path ? { canonicalPath: row.canonical_path } : {}),
      assertValid: async () => {
        this.assertHandleValid(handle);
      },
      markReleasing: async () => {
        this.markHandleReleasing(handle);
      },
      release: async () => {
        this.releaseHandle(handle);
      },
    };
    handleInternals.set(handle, { batch: shared, releasedLocal: false });
    return handle;
  }

  private assertHandleValid(h: LeaseHandle): void {
    const internal = handleInternals.get(h);
    if (!internal || internal.releasedLocal) {
      throw new LeaseCoordinatorError('STALE_GENERATION', POOL_REASON_CODES.FENCING_TOKEN_MISMATCH, `Lease handle ${h.id} already released`, undefined, false);
    }
    const row = this.db.prepare('SELECT state, released_at, fencing_token FROM resource_leases WHERE id = ?').get(h.id) as
      | { state: string; released_at: number | null; fencing_token: number }
      | undefined;
    if (!row || row.released_at !== null || row.state === 'released' || row.fencing_token !== h.fencingToken) {
      throw new LeaseCoordinatorError(
        'STALE_GENERATION',
        POOL_REASON_CODES.FENCING_TOKEN_MISMATCH,
        `Lease ${h.id} fencing/state check failed (state=${row?.state}, releasedAt=${row?.released_at}, dbToken=${row?.fencing_token}, handleToken=${h.fencingToken})`,
        { leaseId: h.id, handleToken: h.fencingToken, dbToken: row?.fencing_token ?? null },
      );
    }
  }

  private markHandleReleasing(h: LeaseHandle): void {
    const internal = handleInternals.get(h);
    if (!internal || internal.releasedLocal) {
      throw new LeaseCoordinatorError('STALE_GENERATION', POOL_REASON_CODES.FENCING_TOKEN_MISMATCH, `Lease ${h.id} already released`);
    }
    const r = this.db.prepare("UPDATE resource_leases SET state = 'releasing', heartbeat_at = ? WHERE id = ? AND fencing_token = ? AND released_at IS NULL AND state IN ('held', 'releasing')")
      .run(this.nowFn(), h.id, h.fencingToken);
    if (Number(r.changes) !== 1) {
      throw new LeaseCoordinatorError('STALE_GENERATION', POOL_REASON_CODES.FENCING_TOKEN_MISMATCH, `markReleasing CAS failed for ${h.id}`);
    }
  }

  private releaseHandle(h: LeaseHandle): void {
    const internal = handleInternals.get(h);
    if (!internal || internal.releasedLocal) return;
    this.releaseMany([h]);
  }

  /**
   * Releases leases in REVERSE acquisition order within their batches. Marks DB rows released in one
   * transaction per batch, and decrements shared host-lock refcount so underlying SQLite host locks
   * release only once all handles of the batch are released.
   */
  async releaseMany(handles: readonly LeaseHandle[]): Promise<void> {
    const groups = new Map<BatchSharedLocks, LeaseHandle[]>();
    for (const h of handles) {
      const internal = handleInternals.get(h);
      if (!internal || internal.releasedLocal) continue;
      const arr = groups.get(internal.batch) || [];
      arr.push(h);
      groups.set(internal.batch, arr);
    }

    for (const [batch, hs] of groups) {
      const now = this.nowFn();
      inTransaction(this.db, () => {
        for (const h of hs) {
          this.db.prepare("UPDATE resource_leases SET state = 'released', released_at = ?, heartbeat_at = ? WHERE id = ? AND fencing_token = ? AND released_at IS NULL")
            .run(now, now, h.id, h.fencingToken);
        }
      });
      for (const h of hs) {
        const internal = handleInternals.get(h);
        if (internal) {
          internal.releasedLocal = true;
          batch.remainingHandles = Math.max(0, batch.remainingHandles - 1);
        }
      }
      if (batch.remainingHandles === 0) {
        batch.hostLocks.release();
      }
    }
  }

  /** Releases only path-specific lease handles (keeping sibling non-path handles in the same batch active). */
  async releasePathMutexOnly(handles: readonly LeaseHandle[]): Promise<void> {
    const pathHandles = handles.filter((h) => Boolean(h.canonicalPath) || ['dir-slot', 'project-root', 'in-place', 'path-overlap'].includes(h.kind));
    await this.releaseMany(pathHandles);
  }

  async acquire(requests: ResourceLeaseRequest[], ctx: LeaseAcquireContext, options: LeaseAcquireOptions = {}): Promise<LeaseHandle[]> {
    const maxWaitMs = Math.max(0, options.waitMs ?? 0);
    const retryIntervalMs = Math.max(1, options.retryIntervalMs ?? 25);
    const deadline = Date.now() + maxWaitMs;
    for (;;) {
      try {
        return this.tryAcquireSync(requests, ctx);
      } catch (err) {
        const isBusy = err instanceof LeaseCoordinatorError && err.domainCode === 'WORKTREE_BUSY';
        if (!isBusy || Date.now() >= deadline) throw err;
        // Bounded external backoff OUTSIDE any SQLite transaction (never sleep inside tx)
        const remaining = deadline - Date.now();
        await new Promise((r) => setTimeout(r, Math.min(retryIntervalMs, Math.max(1, remaining))));
      }
    }
  }

  async heartbeat(leaseId: string): Promise<void> {
    const now = this.nowFn();
    const r = this.db.prepare('UPDATE resource_leases SET heartbeat_at = ? WHERE id = ? AND released_at IS NULL').run(now, leaseId);
    if (Number(r.changes) !== 1) {
      throw new LeaseCoordinatorError('NOT_FOUND', 'lease_not_active', `Cannot heartbeat lease ${leaseId}: no active (unreleased) lease row with this id`);
    }
  }

  probeActivePathLeases(realPaths: readonly string[]): ActivePathLeaseSummary[] {
    const canonicalTargets = realPaths.map((p) => canonicalRealpath(p));
    const rows = this.db.prepare(ACTIVE_PATHS_SQL).all() as unknown as Array<{
      id: string; resource_key: string; kind: string; canonical_path: string;
      owner_task_id: string | null; runner_id: string; pool_slot_id: string | null;
      fencing_token: number; acquired_at: number;
    }>;
    const out: ActivePathLeaseSummary[] = [];
    for (const target of canonicalTargets) {
      for (const row of rows) {
        if (pathsOverlap(target, row.canonical_path)) {
          out.push({
            leaseId: row.id,
            resourceKey: row.resource_key,
            kind: row.kind,
            canonicalPath: row.canonical_path,
            ownerTaskId: row.owner_task_id,
            runnerId: row.runner_id,
            poolSlotId: row.pool_slot_id,
            fencingToken: row.fencing_token,
            acquiredAt: row.acquired_at,
            overlappingWithPath: target,
          });
        }
      }
    }
    return out;
  }
}
