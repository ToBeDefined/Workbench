import { createHash, randomBytes, timingSafeEqual } from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';
import type { CallerScope } from '@wb/contracts/policy';

export interface IssueTokenInput {
  principal: string;
  grants?: readonly string[];
  ttlMs?: number;
  threadId?: string;
  bindingId?: string;
}

export interface VerifiedTokenScope extends CallerScope {
  grants: string[];
  tokenHash: string;
  bindingId?: string;
  threadId?: string;
}

export interface TokenVaultOptions {
  db?: DatabaseSync;
  defaultTtlMs?: number;
  maxTtlMs?: number;
  now?: () => number;
  cleanupIntervalMs?: number;
}

interface TokenEntryRecord {
  tokenHash: string;
  principal: string;
  scopes: string[];
  threadId?: string;
  bindingId?: string;
  issuedAt: number;
  expiresAt: number;
  revokedAt: number | null;
}

const TABLE_SQL = `
CREATE TABLE IF NOT EXISTS tool_scope_tokens (
  token_hash TEXT PRIMARY KEY,
  principal TEXT NOT NULL,
  scopes_json TEXT NOT NULL,
  thread_id TEXT,
  binding_id TEXT,
  issued_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  revoked_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_tool_scope_tokens_binding ON tool_scope_tokens(binding_id);
`;

function sha256Hex(text: string): string {
  return createHash('sha256').update(text, 'utf8').digest('hex');
}

export class TokenVault {
  private readonly db?: DatabaseSync;
  private readonly nowFn: () => number;
  private readonly defaultTtlMs: number;
  private readonly maxTtlMs: number;
  private readonly mem = new Map<string, TokenEntryRecord>();
  private timer: ReturnType<typeof setInterval> | null = null;
  private closed = false;

  constructor(options: TokenVaultOptions | DatabaseSync = {}) {
    const opts: TokenVaultOptions = options && typeof (options as DatabaseSync).prepare === 'function'
      ? { db: options as DatabaseSync }
      : (options as TokenVaultOptions);

    if (opts.db) {
      this.db = opts.db;
      this.db.exec(TABLE_SQL);
    }
    this.nowFn = opts.now ?? (() => Date.now());
    this.defaultTtlMs = opts.defaultTtlMs ?? 15 * 60 * 1_000;
    this.maxTtlMs = opts.maxTtlMs ?? 60 * 60 * 1_000;

    const interval = opts.cleanupIntervalMs ?? 30_000;
    if (interval > 0) {
      this.timer = setInterval(() => {
        try { this.sweepExpired(); } catch {}
      }, interval);
      this.timer.unref?.();
    }
  }

  issue(input: IssueTokenInput): string {
    if (this.closed) throw Object.assign(new Error('TokenVault is closed'), { code: 'INTERNAL_ERROR' });
    if (!input || typeof input.principal !== 'string' || !input.principal.trim()) {
      throw Object.assign(new Error('TokenVault.issue requires non-empty principal'), { code: 'INVALID_INPUT' });
    }
    const grants = Array.isArray(input.grants) ? input.grants.filter((g): g is string => typeof g === 'string' && g.length > 0) : [];
    const requestedTtl = input.ttlMs ?? this.defaultTtlMs;
    const ttl = Number.isFinite(requestedTtl) ? Math.max(1, Math.min(Math.floor(requestedTtl), this.maxTtlMs)) : this.defaultTtlMs;
    const now = this.nowFn();
    const rawToken = `wbtok_${randomBytes(32).toString('base64url')}`; // 256-bit random entropy
    const hash = sha256Hex(rawToken);

    const rec: TokenEntryRecord = {
      tokenHash: hash,
      principal: input.principal,
      scopes: grants,
      ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
      ...(input.bindingId !== undefined ? { bindingId: input.bindingId } : {}),
      issuedAt: now,
      expiresAt: now + ttl,
      revokedAt: null,
    };

    if (this.db) {
      this.db.prepare('INSERT INTO tool_scope_tokens (token_hash, principal, scopes_json, thread_id, binding_id, issued_at, expires_at, revoked_at) VALUES (?, ?, ?, ?, ?, ?, ?, NULL)')
        .run(hash, rec.principal, JSON.stringify(rec.scopes), rec.threadId ?? null, rec.bindingId ?? null, now, rec.expiresAt);
    } else {
      this.mem.set(hash, rec);
    }
    return rawToken;
  }

  /**
   * Verifies token via constant-time hash comparison. Returns CallerScope (with grants) or null if
   * unknown, expired or revoked. Performs a dummy timingSafeEqual on lookup miss to resist timing oracle.
   */
  verify(token: string): VerifiedTokenScope | null {
    if (this.closed || typeof token !== 'string' || token.length === 0 || token.length > 512) return null;
    const hash = sha256Hex(token);
    const candBuf = Buffer.from(hash, 'hex');

    const rec = this.findByHash(hash);
    if (!rec) {
      try { timingSafeEqual(candBuf, Buffer.alloc(32, 7)); } catch {}
      return null;
    }

    const storedBuf = Buffer.from(rec.tokenHash, 'hex');
    const eq = candBuf.length === storedBuf.length && timingSafeEqual(candBuf, storedBuf);
    if (!eq) return null;
    if (rec.revokedAt !== null) return null;
    if (rec.expiresAt <= this.nowFn()) return null;

    return {
      principalId: rec.principal,
      scopes: [...rec.scopes],
      kind: 'service',
      channelKind: 'internal',
      grants: [...rec.scopes],
      tokenHash: rec.tokenHash,
      ...(rec.bindingId !== undefined ? { bindingId: rec.bindingId } : {}),
      ...(rec.threadId !== undefined ? { threadId: rec.threadId } : {}),
    };
  }

  private findByHash(hash: string): TokenEntryRecord | undefined {
    if (this.db) {
      const r = this.db.prepare('SELECT token_hash, principal, scopes_json, thread_id, binding_id, issued_at, expires_at, revoked_at FROM tool_scope_tokens WHERE token_hash = ?')
        .get(hash) as Record<string, unknown> | undefined;
      if (!r) return undefined;
      return {
        tokenHash: String(r.token_hash),
        principal: String(r.principal),
        scopes: safeParseStringArray(String(r.scopes_json)),
        ...(r.thread_id !== null && r.thread_id !== undefined ? { threadId: String(r.thread_id) } : {}),
        ...(r.binding_id !== null && r.binding_id !== undefined ? { bindingId: String(r.binding_id) } : {}),
        issuedAt: Number(r.issued_at),
        expiresAt: Number(r.expires_at),
        revokedAt: r.revoked_at === null || r.revoked_at === undefined ? null : Number(r.revoked_at),
      };
    }
    return this.mem.get(hash);
  }

  revoke(token: string): boolean {
    if (typeof token !== 'string' || !token) return false;
    return this.revokeByHash(sha256Hex(token));
  }

  revokeByHash(hash: string): boolean {
    const now = this.nowFn();
    if (this.db) {
      const res = this.db.prepare('UPDATE tool_scope_tokens SET revoked_at = ? WHERE token_hash = ? AND revoked_at IS NULL').run(now, hash);
      return Number(res.changes) > 0;
    }
    const r = this.mem.get(hash);
    if (!r || r.revokedAt !== null) return false;
    r.revokedAt = now;
    return true;
  }

  revokeByBinding(bindingId: string): number {
    if (!bindingId) return 0;
    const now = this.nowFn();
    if (this.db) {
      const res = this.db.prepare('UPDATE tool_scope_tokens SET revoked_at = ? WHERE binding_id = ? AND revoked_at IS NULL').run(now, bindingId);
      return Number(res.changes);
    }
    let count = 0;
    for (const r of this.mem.values()) {
      if (r.bindingId === bindingId && r.revokedAt === null) {
        r.revokedAt = now;
        count += 1;
      }
    }
    return count;
  }

  revokeByBindingId(bindingId: string): number {
    return this.revokeByBinding(bindingId);
  }

  /** Deletes long-expired/revoked rows from DB (bounded) to keep table compact. */
  sweepExpired(nowMs?: number, retentionMs = 60_000): number {
    const cutoff = (nowMs ?? this.nowFn()) - retentionMs;
    if (this.db) {
      const res = this.db.prepare('DELETE FROM tool_scope_tokens WHERE (expires_at < ?) OR (revoked_at IS NOT NULL AND revoked_at < ?)').run(cutoff, cutoff);
      return Number(res.changes);
    }
    let n = 0;
    for (const [k, r] of this.mem.entries()) {
      if (r.expiresAt < cutoff || (r.revokedAt !== null && r.revokedAt < cutoff)) {
        this.mem.delete(k);
        n += 1;
      }
    }
    return n;
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    if (this.timer) {
      clearInterval(this.timer);
      this.timer = null;
    }
  }

  dispose(): void {
    this.close();
  }
}

function safeParseStringArray(json: string): string[] {
  try {
    const v = JSON.parse(json);
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}
