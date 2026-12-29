import type { DatabaseSync } from 'node:sqlite';

export const DEFAULT_DISTRIBUTED_LEASE_TTL_MS = 30_000;

export interface DistributedLease {
  resourceKey: string;
  holderPrincipal: string;
  holderGeneration: string;
  fencingToken: number;
  state: string;
  expiresAt: number;
  updatedAt: number;
}

export interface LeaseAcquireInput {
  resourceKey: string;
  holderPrincipal: string;
  holderGeneration: number | string;
  ttlMs?: number | undefined;
  now?: number | undefined;
}

export interface LeaseAcquireResult {
  ok: boolean;
  acquired: boolean;
  deduped?: boolean;
  code?: string;
  reason?: string;
  fencingToken: number;
  currentFencingToken: number;
  lease: DistributedLease | null;
}

export interface LeaseRenewInput {
  resourceKey: string;
  holderPrincipal: string;
  holderGeneration: number | string;
  fencingToken: number;
  ttlMs?: number | undefined;
  now?: number | undefined;
}

export interface LeaseMutationResult {
  ok: boolean;
  renewed?: boolean;
  released?: boolean;
  code?: string;
  reason?: string;
  expiresAt?: number;
  lease?: DistributedLease | null;
}

export interface DistributedLeaseBrokerOptions {
  now?: (() => number) | undefined;
  defaultTtlMs?: number | undefined;
}

interface RawLeaseRow {
  resource_key: string;
  holder_principal: string;
  holder_generation: string;
  fencing_token: number | bigint;
  state: string;
  expires_at: number | bigint;
  updated_at: number | bigint;
}

function mapRow(row: RawLeaseRow): DistributedLease {
  return {
    resourceKey: String(row.resource_key),
    holderPrincipal: String(row.holder_principal),
    holderGeneration: String(row.holder_generation),
    fencingToken: Number(row.fencing_token),
    state: String(row.state),
    expiresAt: Number(row.expires_at),
    updatedAt: Number(row.updated_at),
  };
}

function isRowActive(row: RawLeaseRow, now: number): boolean {
  const state = String(row.state);
  return (state === 'held' || state === 'active') && Number(row.expires_at) > now;
}

export class DistributedLeaseBroker {
  readonly db: DatabaseSync;
  private readonly nowFn: () => number;
  private readonly defaultTtlMs: number;
  private readonly maxIssuedToken = new Map<string, number>();

  constructor(db: DatabaseSync, options: DistributedLeaseBrokerOptions = {}) {
    if (!db) throw new Error('DistributedLeaseBroker requires migrated Control SQLite DatabaseSync handle');
    this.db = db;
    this.nowFn = options.now ?? Date.now;
    this.defaultTtlMs = options.defaultTtlMs ?? DEFAULT_DISTRIBUTED_LEASE_TTL_MS;
    // Initialize in-memory high-water from persisted table (never resets token counter on process restart).
    const rows = this.db.prepare('SELECT resource_key, MAX(fencing_token) AS max_t FROM distributed_leases GROUP BY resource_key').all() as Array<{ resource_key: string; max_t: number | bigint }>;
    for (const r of rows) this.maxIssuedToken.set(String(r.resource_key), Number(r.max_t));
  }

  private runImmediate<T>(fn: () => T): T {
    this.db.exec('BEGIN IMMEDIATE;');
    try {
      const out = fn();
      this.db.exec('COMMIT;');
      return out;
    } catch (err) {
      try { this.db.exec('ROLLBACK;'); } catch { /* ignore */ }
      throw err;
    }
  }

  acquire(input: LeaseAcquireInput): LeaseAcquireResult {
    const now = input.now ?? this.nowFn();
    const ttlMs = Math.max(1, input.ttlMs ?? this.defaultTtlMs);
    const { resourceKey, holderPrincipal } = input;
    const holderGeneration = String(input.holderGeneration);
    if (!resourceKey || !holderPrincipal || !holderGeneration) {
      throw new Error('resourceKey, holderPrincipal and holderGeneration are required');
    }

    return this.runImmediate(() => {
      const raw = this.db.prepare('SELECT * FROM distributed_leases WHERE resource_key = ?').get(resourceKey) as RawLeaseRow | undefined;
      if (raw && isRowActive(raw, now)) {
        if (String(raw.holder_principal) === holderPrincipal && String(raw.holder_generation) === holderGeneration) {
          const newExp = now + ttlMs;
          this.db.prepare('UPDATE distributed_leases SET expires_at = ?, updated_at = ? WHERE resource_key = ?').run(newExp, now, resourceKey);
          const updated = mapRow({ ...raw, expires_at: newExp, updated_at: now });
          return {
            ok: true, acquired: true, deduped: true, fencingToken: updated.fencingToken, currentFencingToken: updated.fencingToken, lease: updated,
          };
        }
        return {
          ok: false,
          acquired: false,
          code: 'SESSION_LEASED',
          reason: 'SESSION_LEASED',
          fencingToken: Number(raw.fencing_token),
          currentFencingToken: Number(raw.fencing_token),
          lease: mapRow(raw),
        };
      }

      const prevToken = raw ? Number(raw.fencing_token) : 0;
      const nextToken = Math.max(prevToken, this.maxIssuedToken.get(resourceKey) ?? 0) + 1;
      this.maxIssuedToken.set(resourceKey, nextToken);
      const expiresAt = now + ttlMs;

      this.db.prepare(`
        INSERT INTO distributed_leases (resource_key, holder_principal, holder_generation, fencing_token, state, expires_at, updated_at)
        VALUES (?, ?, ?, ?, 'held', ?, ?)
        ON CONFLICT(resource_key) DO UPDATE SET
          holder_principal = excluded.holder_principal,
          holder_generation = excluded.holder_generation,
          fencing_token = excluded.fencing_token,
          state = 'held',
          expires_at = excluded.expires_at,
          updated_at = excluded.updated_at
      `).run(resourceKey, holderPrincipal, holderGeneration, nextToken, expiresAt, now);

      const lease: DistributedLease = {
        resourceKey, holderPrincipal, holderGeneration, fencingToken: nextToken, state: 'held', expiresAt, updatedAt: now,
      };
      return { ok: true, acquired: true, fencingToken: nextToken, currentFencingToken: nextToken, lease };
    });
  }

  renew(input: LeaseRenewInput): LeaseMutationResult {
    const now = input.now ?? this.nowFn();
    const ttlMs = Math.max(1, input.ttlMs ?? this.defaultTtlMs);
    const holderGeneration = String(input.holderGeneration);

    return this.runImmediate(() => {
      const raw = this.db.prepare('SELECT * FROM distributed_leases WHERE resource_key = ?').get(input.resourceKey) as RawLeaseRow | undefined;
      if (!raw) return { ok: false, renewed: false, code: 'SESSION_LEASED', reason: 'no lease row for resource' };

      const holderMismatch = String(raw.holder_principal) !== input.holderPrincipal;
      const genMismatch = String(raw.holder_generation) !== holderGeneration;
      const tokenMismatch = Number(raw.fencing_token) !== Number(input.fencingToken);
      const notActive = !isRowActive(raw, now);

      if (genMismatch || tokenMismatch || (holderMismatch && Number(raw.fencing_token) <= Number(input.fencingToken))) {
        return {
          ok: false, renewed: false, code: 'STALE_GENERATION', reason: 'holder generation or fencing token mismatch',
          lease: mapRow(raw),
        };
      }
      if (holderMismatch || notActive) {
        return { ok: false, renewed: false, code: 'SESSION_LEASED', reason: holderMismatch ? 'different holder owns lease' : 'lease already expired', lease: mapRow(raw) };
      }

      const newExp = now + ttlMs;
      this.db.prepare('UPDATE distributed_leases SET expires_at = ?, updated_at = ? WHERE resource_key = ?').run(newExp, now, input.resourceKey);
      return { ok: true, renewed: true, expiresAt: newExp, lease: { ...mapRow(raw), expiresAt: newExp, updatedAt: now } };
    });
  }

  release(input: { resourceKey: string; holderPrincipal: string; holderGeneration?: number | string | undefined; fencingToken: number; now?: number | undefined }): LeaseMutationResult {
    const now = input.now ?? this.nowFn();
    return this.runImmediate(() => {
      const raw = this.db.prepare('SELECT * FROM distributed_leases WHERE resource_key = ?').get(input.resourceKey) as RawLeaseRow | undefined;
      if (!raw) return { ok: false, released: false, code: 'SESSION_LEASED', reason: 'lease not found' };
      if (String(raw.holder_principal) !== input.holderPrincipal || Number(raw.fencing_token) !== Number(input.fencingToken)) {
        return { ok: false, released: false, code: 'STALE_GENERATION', reason: 'holder or fencing token mismatch' };
      }
      if (input.holderGeneration !== undefined && String(raw.holder_generation) !== String(input.holderGeneration)) {
        return { ok: false, released: false, code: 'STALE_GENERATION', reason: 'holder generation mismatch' };
      }
      // Keep row with token intact (never delete -> never reuse token on subsequent acquire).
      this.db.prepare("UPDATE distributed_leases SET state = 'released', expires_at = 0, updated_at = ? WHERE resource_key = ?").run(now, input.resourceKey);
      return { ok: true, released: true, lease: { ...mapRow(raw), state: 'released', expiresAt: 0, updatedAt: now } };
    });
  }

  get(resourceKey: string): DistributedLease | undefined {
    const raw = this.db.prepare('SELECT * FROM distributed_leases WHERE resource_key = ?').get(resourceKey) as RawLeaseRow | undefined;
    return raw ? mapRow(raw) : undefined;
  }

  listActive(now = this.nowFn()): DistributedLease[] {
    const rows = this.db.prepare("SELECT * FROM distributed_leases WHERE state IN ('held','active') AND expires_at > ? ORDER BY resource_key ASC").all(now) as unknown as RawLeaseRow[];
    return rows.map(mapRow);
  }
}
