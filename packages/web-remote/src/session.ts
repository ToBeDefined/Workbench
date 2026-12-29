import crypto from 'node:crypto';
import { z } from 'zod';
import { DEFAULT_REMOTE_SCOPES, REMOTE_SCOPES } from '@wb/contracts/control/remote';
import { buildSessionCookie, sha256Hex, timingSafeEqualHex } from '@wb/web-server/auth';

export const ExchangeBodySchema = z.object({ token: z.string().min(1).max(512) }).strict();

export const DEFAULT_SESSION_ABSOLUTE_TTL_MS = 8 * 60 * 60 * 1000;
export const DEFAULT_SESSION_IDLE_TTL_MS = 15 * 60 * 1000;

export interface SessionRecord {
  sessionId: string;
  tokenHash: string;
  csrfTokenHash: string;
  csrfSecretHash?: string;
  principalId: string;
  accountId: string;
  scopes: string[];
  expiresAt: number;
  idleExpiresAt: number;
  revokedAt?: number | null;
  authzVersion: number;
  revocationEpoch?: number | undefined;
  lastStepUpAt?: number | null;
  last_step_up_at?: number | null;
  cnfJkt?: string | null;
  cnf_jkt?: string | null;
  authMethod: string;
  [key: string]: unknown;
}

export interface PrincipalRecord {
  principalId: string;
  accountId: string;
  scopes?: string[];
  authzVersion?: number;
  authz_version?: number;
  revokedAt?: number | null;
  revoked_at?: number | null;
  revocationEpoch?: number;
  [key: string]: unknown;
}

export interface InviteConsumeOutcome {
  ok: boolean;
  reason?: string;
  invite?: {
    id?: string;
    principalId?: string;
    principal_id?: string;
    accountId?: string;
    account_id?: string;
    defaultScopes?: string[];
    default_scopes_json?: string | string[];
    authzVersion?: number;
    audience?: string;
    [key: string]: unknown;
  };
}

export interface SessionStorePort {
  createSession(record: SessionRecord): SessionRecord | Promise<SessionRecord>;
  getSessionByTokenHash(tokenHash: string): Record<string, unknown> | null | undefined | Promise<Record<string, unknown> | null | undefined>;
  getSessionById?(sessionId: string): Record<string, unknown> | null | undefined | Promise<Record<string, unknown> | null | undefined>;
  revokeSession?(sessionId: string, now: number): void | Promise<void>;
  revoke?(sessionId: string, now: number): void | Promise<void>;
  touchSession?(sessionId: string, idleExpiresAt: number, now: number): void | Promise<void>;
  listSessionsByPrincipal?(principalId: string): Array<Record<string, unknown>> | Promise<Array<Record<string, unknown>>>;
}

export interface PrincipalStorePort {
  getPrincipal?(principalId: string): PrincipalRecord | Record<string, unknown> | null | undefined | Promise<PrincipalRecord | Record<string, unknown> | null | undefined>;
  createPrincipal?(record: PrincipalRecord): PrincipalRecord | void | Promise<PrincipalRecord | void>;
  upsertPrincipal?(record: PrincipalRecord): PrincipalRecord | void | Promise<PrincipalRecord | void>;
  createOrGetPrincipal?(input: { principalId: string; accountId: string; scopes?: string[] }): PrincipalRecord | Promise<PrincipalRecord>;
}

export interface InviteStorePort {
  consume?(input: { token: string; tokenHash: string; now: number }): InviteConsumeOutcome | Promise<InviteConsumeOutcome>;
  consumeInvite?(input: { token: string; tokenHash: string; now: number }): InviteConsumeOutcome | Promise<InviteConsumeOutcome>;
}

function str(v: unknown): string | undefined {
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function num(v: unknown, fallback = 0): number {
  const n = Number(v);
  return Number.isFinite(n) ? n : fallback;
}

export function normalizeSessionRecord(raw: Record<string, unknown>): SessionRecord {
  const sessionId = str(raw.sessionId) ?? str(raw.session_id) ?? str(raw.id) ?? '';
  const tokenHash = str(raw.tokenHash) ?? str(raw.token_hash) ?? '';
  const csrfTokenHash = str(raw.csrfTokenHash) ?? str(raw.csrfSecretHash) ?? str(raw.csrf_token_hash) ?? str(raw.csrf_secret_hash) ?? '';
  const scopesRaw = raw.scopes ?? raw.scopes_json;
  const scopes = Array.isArray(scopesRaw) ? scopesRaw.map(String) : typeof scopesRaw === 'string' ? (JSON.parse(scopesRaw) as string[]) : [];

  return {
    ...raw,
    sessionId,
    tokenHash,
    csrfTokenHash,
    csrfSecretHash: csrfTokenHash,
    principalId: str(raw.principalId) ?? str(raw.principal_id) ?? '',
    accountId: str(raw.accountId) ?? str(raw.account_id) ?? '',
    scopes,
    expiresAt: num(raw.expiresAt ?? raw.expires_at),
    idleExpiresAt: num(raw.idleExpiresAt ?? raw.idle_expires_at, num(raw.expiresAt ?? raw.expires_at)),
    revokedAt: (raw.revokedAt ?? raw.revoked_at ?? null) as number | null,
    authzVersion: num(raw.authzVersion ?? raw.authz_version, 1),
    revocationEpoch: raw.revocationEpoch !== undefined || raw.revocation_epoch !== undefined ? num(raw.revocationEpoch ?? raw.revocation_epoch) : undefined,
    lastStepUpAt: (raw.lastStepUpAt ?? raw.last_step_up_at ?? null) as number | null,
    cnfJkt: (raw.cnfJkt ?? raw.cnf_jkt ?? null) as string | null,
    authMethod: str(raw.authMethod) ?? str(raw.auth_method) ?? 'invite',
  };
}

export function toCookieAuthShape(s: SessionRecord): Record<string, unknown> {
  return {
    sessionId: s.sessionId,
    tokenHash: s.tokenHash,
    csrfTokenHash: s.csrfTokenHash,
    principalId: s.principalId,
    scopes: s.scopes,
    expiresAt: s.expiresAt,
    idleExpiresAt: s.idleExpiresAt,
    revokedAt: s.revokedAt ?? null,
  };
}

export function resolveInviteScopes(invite: NonNullable<InviteConsumeOutcome['invite']>): string[] {
  let explicit: string[] | undefined;
  const raw = invite.defaultScopes ?? invite.default_scopes_json;
  if (Array.isArray(raw)) explicit = raw.map(String);
  else if (typeof raw === 'string' && raw.trim() !== '') {
    try {
      const parsed = JSON.parse(raw) as unknown;
      if (Array.isArray(parsed)) explicit = parsed.map(String);
    } catch { /* ignore malformed json -> fall back to default */ }
  }

  const allowed = new Set<string>(REMOTE_SCOPES as readonly string[]);
  if (explicit) {
    const filtered = explicit.filter((s) => allowed.has(s));
    if (filtered.length > 0) return filtered;
  }
  return [...DEFAULT_REMOTE_SCOPES];
}

export interface SessionManagerOptions {
  sessionStore: SessionStorePort;
  principalStore?: PrincipalStorePort | undefined;
  inviteStore: InviteStorePort;
  nowFn?: (() => number) | undefined;
  defaultAccountId?: string | undefined;
  sessionTtlMs?: number | undefined;
  idleTtlMs?: number | undefined;
  cookieName: string;
  cookieSecure: boolean;
  audit?: ((entry: Record<string, unknown>) => void) | undefined;
}

export class SessionManager {
  private readonly opts: SessionManagerOptions;
  private readonly nowFn: () => number;
  private readonly consumedTokenHashes = new Set<string>();
  private readonly revokeListeners = new Set<(sessionId: string) => void>();

  constructor(options: SessionManagerOptions) {
    this.opts = options;
    this.nowFn = options.nowFn ?? Date.now;
  }

  onRevoke(fn: (sessionId: string) => void): () => void {
    this.revokeListeners.add(fn);
    return () => this.revokeListeners.delete(fn);
  }

  get cookieName(): string {
    return this.opts.cookieName;
  }

  get store(): SessionStorePort {
    return this.opts.sessionStore;
  }

  async listOwnSessions(principalId: string): Promise<Array<Record<string, unknown>>> {
    const fn = this.opts.sessionStore.listSessionsByPrincipal;
    if (!fn) return [];
    return fn.call(this.opts.sessionStore, principalId);
  }

  async findSessionById(sessionId: string): Promise<SessionRecord | null> {
    if (this.opts.sessionStore.getSessionById) {
      const row = await this.opts.sessionStore.getSessionById(sessionId);
      return row ? normalizeSessionRecord(row) : null;
    }
    const own = await this.listOwnSessions('');
    for (const r of own) {
      if (String(r.sessionId ?? r.session_id) === sessionId) return normalizeSessionRecord(r);
    }
    return null;
  }

  async exchangeInvite(rawBody: unknown, requestMeta?: { ip?: string | undefined }): Promise<{
    sessionToken: string;
    csrfToken: string;
    cookie: string;
    session: SessionRecord;
  }> {
    const body = ExchangeBodySchema.parse(rawBody);
    const tokenHash = sha256Hex(body.token);

    // Process-local synchronous atomic claim prevents same-process parallel exchange races before store round-trip.
    if (this.consumedTokenHashes.has(tokenHash)) {
      throw Object.assign(new Error('invite already consumed'), { status: 401, code: 'INVITE_INVALID_OR_EXPIRED' });
    }
    this.consumedTokenHashes.add(tokenHash);
    if (this.consumedTokenHashes.size > 100_000) {
      const first = this.consumedTokenHashes.values().next().value;
      if (first !== undefined) this.consumedTokenHashes.delete(first);
    }

    const consumeFn = this.opts.inviteStore.consume ?? this.opts.inviteStore.consumeInvite;
    let outcome: InviteConsumeOutcome;
    if (consumeFn) {
      outcome = await consumeFn.call(this.opts.inviteStore, { token: body.token, tokenHash, now: this.nowFn() });
    } else {
      outcome = { ok: false, reason: 'invite_store_missing_consume' };
    }

    if (!outcome || !outcome.ok || !outcome.invite) {
      this.opts.audit?.({ action: 'session.exchange', outcome: 'deny', riskClass: 'medium', risk_class: 'medium', reason: outcome?.reason ?? 'invalid_invite', ip: requestMeta?.ip });
      throw Object.assign(new Error('配对链接无效或已过期，请重新生成配对链接'), { status: 401, code: 'INVITE_INVALID_OR_EXPIRED' });
    }

    const invite = outcome.invite;
    const accountId = invite.accountId ?? invite.account_id ?? this.opts.defaultAccountId ?? 'account-local-owner';
    const principalId = invite.principalId ?? invite.principal_id ?? `prn-${crypto.randomUUID()}`;
    const scopes = resolveInviteScopes(invite);

    // Create principal record if store supports persistence.
    const ps = this.opts.principalStore;
    if (ps) {
      if (ps.upsertPrincipal) await ps.upsertPrincipal({ principalId, accountId, scopes });
      else if (ps.createPrincipal) {
        try { await ps.createPrincipal({ principalId, accountId, scopes }); } catch { /* already exists */ }
      }
    }

    let authzVersion = num(invite.authzVersion, 1);
    let revocationEpoch: number | undefined;
    if (ps?.getPrincipal) {
      const p = await ps.getPrincipal(principalId);
      if (p) {
        authzVersion = num((p as PrincipalRecord).authzVersion ?? (p as PrincipalRecord).authz_version, authzVersion);
        if ((p as PrincipalRecord).revocationEpoch !== undefined) revocationEpoch = Number((p as PrincipalRecord).revocationEpoch);
      }
    }

    const now = this.nowFn();
    const sessionToken = crypto.randomBytes(32).toString('base64url');
    const csrfToken = crypto.randomBytes(32).toString('base64url');
    const expiresAt = now + Math.min(this.opts.sessionTtlMs ?? DEFAULT_SESSION_ABSOLUTE_TTL_MS, DEFAULT_SESSION_ABSOLUTE_TTL_MS);
    const idleExpiresAt = now + Math.min(this.opts.idleTtlMs ?? DEFAULT_SESSION_IDLE_TTL_MS, 60 * 60 * 1000);

    const session = await this.opts.sessionStore.createSession({
      sessionId: `sess-${crypto.randomUUID()}`,
      tokenHash: sha256Hex(sessionToken),
      csrfTokenHash: sha256Hex(csrfToken),
      csrfSecretHash: sha256Hex(csrfToken),
      principalId,
      accountId,
      scopes,
      expiresAt,
      idleExpiresAt,
      revokedAt: null,
      authzVersion,
      ...(revocationEpoch !== undefined ? { revocationEpoch } : {}),
      lastStepUpAt: null,
      authMethod: 'invite',
    });

    const cookie = buildSessionCookie(sessionToken, {
      cookieName: this.opts.cookieName,
      secure: this.opts.cookieSecure,
      maxAgeSeconds: Math.floor(DEFAULT_SESSION_ABSOLUTE_TTL_MS / 1000),
    });

    this.opts.audit?.({ action: 'session.exchange', outcome: 'allow', riskClass: 'low', risk_class: 'low', principalId, sessionId: session.sessionId });
    return { sessionToken, csrfToken, cookie, session: normalizeSessionRecord(session as unknown as Record<string, unknown>) };
  }

  async findSessionByRawToken(rawToken: string | undefined): Promise<SessionRecord | null> {
    if (!rawToken || rawToken.length < 16) return null;
    const raw = await this.opts.sessionStore.getSessionByTokenHash(sha256Hex(rawToken));
    if (!raw) return null;
    return normalizeSessionRecord(raw);
  }

  async isSessionUsableNow(session: SessionRecord): Promise<boolean> {
    const now = this.nowFn();
    if (session.revokedAt !== null && session.revokedAt !== undefined) return false;
    if (session.expiresAt <= now || session.idleExpiresAt <= now) return false;

    // Re-read fresh row from store to observe external revocation immediately (SSE revocation guarantee).
    if (session.tokenHash) {
      const fresh = await this.opts.sessionStore.getSessionByTokenHash(session.tokenHash);
      if (!fresh) return false;
      const f = normalizeSessionRecord(fresh);
      if (f.revokedAt !== null && f.revokedAt !== undefined) return false;
      if (f.expiresAt <= now || f.idleExpiresAt <= now) return false;
    }

    const ps = this.opts.principalStore;
    if (ps?.getPrincipal) {
      const p = await ps.getPrincipal(session.principalId);
      if (p) {
        const pr = p as PrincipalRecord;
        const pRevoked = pr.revokedAt ?? pr.revoked_at ?? null;
        if (pRevoked !== null && pRevoked !== undefined) return false;
        const pAuthz = num(pr.authzVersion ?? pr.authz_version, session.authzVersion);
        if (pAuthz !== session.authzVersion) return false;
        if (session.revocationEpoch !== undefined && pr.revocationEpoch !== undefined && Number(pr.revocationEpoch) !== Number(session.revocationEpoch)) {
          return false;
        }
      }
    }
    return true;
  }

  verifyCsrf(session: SessionRecord, csrfHeader: string | undefined): boolean {
    if (!csrfHeader || csrfHeader.length === 0 || !session.csrfTokenHash) return false;
    return timingSafeEqualHex(sha256Hex(csrfHeader), session.csrfTokenHash);
  }

  async revokeSession(sessionId: string, now = this.nowFn()): Promise<boolean> {
    const ss = this.opts.sessionStore;
    if (ss.revokeSession) await ss.revokeSession(sessionId, now);
    else if (ss.revoke) await ss.revoke(sessionId, now);
    else return false;

    for (const fn of this.revokeListeners) {
      try { fn(sessionId); } catch { /* isolate */ }
    }
    this.opts.audit?.({ action: 'session.revoke', outcome: 'allow', riskClass: 'medium', risk_class: 'medium', sessionId });
    return true;
  }
}

export function extractCookieValue(cookieHeader: string | string[] | undefined, name: string): string | undefined {
  const header = Array.isArray(cookieHeader) ? cookieHeader.join('; ') : cookieHeader;
  if (!header) return undefined;
  for (const part of header.split(';')) {
    const eq = part.indexOf('=');
    if (eq <= 0) continue;
    const k = part.slice(0, eq).trim();
    if (k === name) return part.slice(eq + 1).trim();
  }
  return undefined;
}
