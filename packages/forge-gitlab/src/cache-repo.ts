import type { DatabaseSync } from 'node:sqlite';

type SqliteDbLike = Pick<DatabaseSync, 'prepare' | 'exec'>;

export interface ForgeCacheEntry<T = unknown> {
  kind: string;
  cacheKey: string;
  headSha: string;
  payload: T;
  fetchedAt: number;
  expiresAt: number;
  fresh: boolean;
}

export interface CacheSetOptions {
  headSha?: string | undefined;
  fingerprint?: string | undefined;
  ttlMs?: number | undefined;
  nowMs?: number | undefined;
}

export interface CacheGetOptions {
  fingerprint?: string | undefined;
  headSha?: string | undefined;
}

export class ForgeCacheRepo {
  private readonly db: SqliteDbLike;
  private readonly nowFn: () => number;

  constructor(db: SqliteDbLike, opts: { now?: () => number } = {}) {
    this.db = db;
    this.nowFn = opts.now ?? Date.now;
  }

  getEntry<T = unknown>(kind: string, cacheKey: string): ForgeCacheEntry<T> | null {
    const row = this.db
      .prepare('SELECT kind, cache_key, head_sha, payload_json, fetched_at, expires_at FROM forge_cache WHERE kind = ? AND cache_key = ?')
      .get(kind, cacheKey) as Record<string, unknown> | undefined;
    if (!row) return null;
    const now = this.nowFn();
    const expiresAt = Number(row.expires_at);
    let payload: T;
    try {
      payload = JSON.parse(String(row.payload_json)) as T;
    } catch {
      return null;
    }
    return {
      kind: String(row.kind),
      cacheKey: String(row.cache_key),
      headSha: String(row.head_sha ?? ''),
      payload,
      fetchedAt: Number(row.fetched_at),
      expiresAt,
      fresh: expiresAt > now,
    };
  }

  /**
   * Returns cached payload iff within TTL AND (when fingerprint/headSha given) stored fingerprint matches exactly.
   */
  get<T = unknown>(kind: string, cacheKey: string, opts: CacheGetOptions = {}): T | null {
    const entry = this.getEntry<T>(kind, cacheKey);
    if (!entry || !entry.fresh) return null;
    const expectedFp = opts.fingerprint ?? opts.headSha;
    if (expectedFp !== undefined && entry.headSha !== expectedFp) return null;
    return entry.payload;
  }

  set(kind: string, cacheKey: string, payload: unknown, opts: CacheSetOptions = {}): void {
    const now = opts.nowMs ?? this.nowFn();
    const ttlMs = Math.max(0, opts.ttlMs ?? 15_000);
    const fp = opts.headSha ?? opts.fingerprint ?? '';
    this.db
      .prepare(
        `INSERT INTO forge_cache (kind, cache_key, head_sha, payload_json, fetched_at, expires_at)
         VALUES (?,?,?,?,?,?)
         ON CONFLICT(kind, cache_key) DO UPDATE SET
           head_sha = excluded.head_sha,
           payload_json = excluded.payload_json,
           fetched_at = excluded.fetched_at,
           expires_at = excluded.expires_at`,
      )
      .run(kind, cacheKey, fp, JSON.stringify(payload ?? null), now, now + ttlMs);
  }

  invalidate(kind: string, cacheKey?: string): number {
    if (cacheKey !== undefined) {
      const r = this.db.prepare('DELETE FROM forge_cache WHERE kind = ? AND cache_key = ?').run(kind, cacheKey);
      return Number(r.changes);
    }
    const r = this.db.prepare('DELETE FROM forge_cache WHERE kind = ?').run(kind);
    return Number(r.changes);
  }

  purgeExpired(nowMs?: number): number {
    const now = nowMs ?? this.nowFn();
    const r = this.db.prepare('DELETE FROM forge_cache WHERE expires_at <= ?').run(now);
    return Number(r.changes);
  }
}

export { ForgeCacheRepo as CacheRepo };
