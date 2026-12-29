import crypto from 'node:crypto';
import type { KeyObject } from 'node:crypto';
import { fingerprintOfPublicKey, publicKeyFromSpki } from './identity.js';

export const CHALLENGE_DOMAIN = 'wb-auth-v1';
export const MAX_CHALLENGE_TTL_MS = 120_000;
export const CHALLENGE_CLOCK_SKEW_MS = 30_000;
export const MAX_INVITE_TTL_MS = 600_000;
export const MAX_ACTIVE_INVITES_PER_CREATOR = 4;
export const DEFAULT_INVITE_MAX_ATTEMPTS = 5;
export const INVITE_TOKEN_BYTES = 32;
export const INVITE_INVALID_OR_EXPIRED = 'INVITE_INVALID_OR_EXPIRED';

export const CHALLENGE_ROLES = ['control-device', 'runner', 'human-browser'] as const;
export type ChallengeRole = (typeof CHALLENGE_ROLES)[number];

export interface Challenge {
  audience: string;
  nonce: string;
  exp: number;
  principalId?: string;
}

export interface ChallengeNonceStore {
  issue(challenge: { nonce: string; exp: number }): void;
  consume(nonce: string, exp: number, now: number): boolean;
  sweep(now: number): number;
}

export function createChallengeNonceStore(): ChallengeNonceStore {
  const issued = new Map<string, number>();
  const consumed = new Map<string, number>();
  return {
    issue(challenge) {
      issued.set(challenge.nonce, challenge.exp);
    },
    consume(nonce, exp, now) {
      this.sweep(now);
      if (consumed.has(nonce)) return false;
      const issuedExp = issued.get(nonce);
      if (issuedExp === undefined || issuedExp !== exp || now >= exp) return false;
      issued.delete(nonce);
      consumed.set(nonce, exp);
      return true;
    },
    sweep(now) {
      let removed = 0;
      for (const [k, exp] of issued) {
        if (exp <= now) {
          issued.delete(k);
          removed++;
        }
      }
      for (const [k, exp] of consumed) {
        if (exp + MAX_CHALLENGE_TTL_MS <= now) {
          consumed.delete(k);
          removed++;
        }
      }
      return removed;
    },
  };
}

const defaultChallengeStore = createChallengeNonceStore();

export function createChallenge(input: {
  audience: string;
  principalId?: string;
  ttlMs?: number;
  now?: number;
  store?: ChallengeNonceStore;
}): Challenge {
  if (typeof input.audience !== 'string' || input.audience.length === 0) {
    throw new Error('challenge audience must be non-empty');
  }
  const now = input.now ?? Date.now();
  const ttl = input.ttlMs === undefined ? MAX_CHALLENGE_TTL_MS : Math.min(Math.max(1, input.ttlMs), MAX_CHALLENGE_TTL_MS);
  const challenge: Challenge = {
    audience: input.audience,
    nonce: crypto.randomBytes(32).toString('base64url'),
    exp: now + ttl,
    ...(input.principalId !== undefined ? { principalId: input.principalId } : {}),
  };
  (input.store ?? defaultChallengeStore).issue(challenge);
  return challenge;
}

export function buildChallengeSigningPayload(challenge: { audience: string; nonce: string; exp: number }, role: string): string {
  return `${CHALLENGE_DOMAIN}\n${role}\n${challenge.audience}\n${challenge.nonce}\n${challenge.exp}`;
}

function resolvePrivateKey(key: KeyObject | string | Buffer): KeyObject | string | Buffer {
  if (Buffer.isBuffer(key)) return crypto.createPrivateKey({ key, format: 'pem' });
  if (typeof key === 'string') return crypto.createPrivateKey({ key, format: 'pem' });
  return key;
}

export function signChallenge(privateKey: KeyObject | string | Buffer, challenge: { audience: string; nonce: string; exp: number }, role: ChallengeRole | string): string {
  const payload = Buffer.from(buildChallengeSigningPayload(challenge, role), 'utf8');
  return crypto.sign(null, payload, resolvePrivateKey(privateKey) as crypto.KeyLike).toString('base64');
}

export interface VerifyChallengeInput {
  publicKey?: KeyObject | string;
  publicKeySpki?: string;
  signature: string;
  challenge: Challenge;
  role: string;
  expectedAudience?: string;
  expectedRole?: string;
  expectedPrincipalId?: string;
  expectedFingerprint?: string;
  now?: number;
  store?: ChallengeNonceStore;
}

function safeStringEqual(a: string, b: string): boolean {
  const ab = Buffer.from(a, 'utf8');
  const bb = Buffer.from(b, 'utf8');
  if (ab.length !== bb.length) return false;
  return crypto.timingSafeEqual(ab, bb);
}

function resolveVerifyPublicKey(input: VerifyChallengeInput): KeyObject {
  if (input.publicKeySpki) return publicKeyFromSpki(input.publicKeySpki);
  if (input.publicKey) {
    if (typeof input.publicKey === 'string') {
      return input.publicKey.includes('BEGIN PUBLIC KEY')
        ? crypto.createPublicKey({ key: input.publicKey, format: 'pem' })
        : publicKeyFromSpki(input.publicKey);
    }
    return crypto.createPublicKey(input.publicKey);
  }
  throw new Error('publicKey or publicKeySpki required');
}

function verifyChallengeImpl(input: VerifyChallengeInput): boolean {
  try {
    const { challenge, role, signature } = input;
    if (!challenge || typeof challenge.nonce !== 'string' || challenge.nonce.length === 0) return false;
    if (typeof challenge.audience !== 'string' || challenge.audience.length === 0) return false;
    if (!(CHALLENGE_ROLES as readonly string[]).includes(role)) return false;
    if (input.expectedRole !== undefined && input.expectedRole !== role) return false;
    if (input.expectedAudience !== undefined && !safeStringEqual(challenge.audience, input.expectedAudience)) return false;
    if (input.expectedPrincipalId !== undefined && challenge.principalId !== input.expectedPrincipalId) return false;
    if (typeof challenge.exp !== 'number' || !Number.isFinite(challenge.exp)) return false;
    const now = input.now ?? Date.now();
    if (now >= challenge.exp || challenge.exp - now > MAX_CHALLENGE_TTL_MS + CHALLENGE_CLOCK_SKEW_MS) return false;

    const pub = resolveVerifyPublicKey(input);
    if (input.expectedFingerprint !== undefined) {
      if (!safeStringEqual(fingerprintOfPublicKey(pub).toLowerCase(), input.expectedFingerprint.toLowerCase())) return false;
    }
    const sigBuf = Buffer.from(signature, 'base64');
    if (sigBuf.length !== 64) return false;
    const payload = Buffer.from(buildChallengeSigningPayload(challenge, role), 'utf8');
    const ok = crypto.verify(null, payload, pub, sigBuf);
    if (!ok) return false;

    const store = input.store ?? defaultChallengeStore;
    return store.consume(challenge.nonce, challenge.exp, now);
  } catch {
    return false;
  }
}

export function verifyChallenge(input: VerifyChallengeInput): boolean;
export function verifyChallenge(
  publicKey: KeyObject | string,
  challenge: Challenge,
  signature: string,
  opts: Omit<VerifyChallengeInput, 'publicKey' | 'challenge' | 'signature'> & { role: string }
): boolean;
export function verifyChallenge(
  a: VerifyChallengeInput | KeyObject | string,
  b?: Challenge,
  c?: string,
  d?: Omit<VerifyChallengeInput, 'publicKey' | 'challenge' | 'signature'> & { role: string }
): boolean {
  if (b !== undefined && c !== undefined) {
    return verifyChallengeImpl({ ...d, publicKey: a, challenge: b, signature: c } as VerifyChallengeInput);
  }
  return verifyChallengeImpl(a as VerifyChallengeInput);
}

export class InviteConsumeError extends Error {
  readonly code = INVITE_INVALID_OR_EXPIRED;
  readonly domainCode = INVITE_INVALID_OR_EXPIRED;
  readonly reasonCode = INVITE_INVALID_OR_EXPIRED;
  readonly httpStatus = 401;

  constructor() {
    super(INVITE_INVALID_OR_EXPIRED);
    this.name = 'InviteConsumeError';
  }
}

export class PairingInviteCreateError extends Error {
  readonly code: string;
  readonly reasonCode: string;

  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'PairingInviteCreateError';
    this.code = reasonCode;
    this.reasonCode = reasonCode;
  }
}

type SqlParam = string | number | null;

export interface SqliteStatementLike {
  run(...params: SqlParam[]): { changes: number | bigint; lastInsertRowid?: number | bigint };
  get(...params: SqlParam[]): unknown;
  all(...params: SqlParam[]): unknown[];
}

export interface SqliteDbLike {
  prepare(sql: string): SqliteStatementLike;
  exec(sql: string): void;
  readonly isTransaction?: boolean;
}

function runImmediate<T>(db: SqliteDbLike, fn: () => T): T {
  const already = db.isTransaction === true;
  if (!already) db.exec('BEGIN IMMEDIATE');
  try {
    const out = fn();
    if (!already) db.exec('COMMIT');
    return out;
  } catch (err) {
    if (!already) {
      try { db.exec('ROLLBACK'); } catch { /* ignore rollback error */ }
    }
    throw err;
  }
}

export function hashInviteToken(token: string): string {
  return crypto.createHash('sha256').update(token, 'utf8').digest('hex');
}

function parseScopesJson(raw: unknown): string[] {
  if (typeof raw !== 'string') return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((s): s is string => typeof s === 'string');
  } catch {
    return [];
  }
}

function dummyHashWork(seed: string): void {
  let h = crypto.createHash('sha256').update(seed, 'utf8').digest();
  for (let i = 0; i < 64; i++) {
    h = crypto.createHash('sha256').update(h).digest();
  }
}

export interface CreatePairingInviteInput {
  createdBy: string;
  accountId: string;
  creatorScopes?: readonly string[];
  requestedScopes?: readonly string[];
  defaultScopes?: readonly string[];
  scopes?: readonly string[];
  ttlMs?: number;
  maxAttempts?: number;
  kindFor?: 'device' | 'human';
  createdIpPrefix?: string;
  now?: number;
}

export interface CreatedPairingInvite {
  token: string;
  tokenHash: string;
  expiresAt: number;
  defaultScopes: string[];
  maxAttempts: number;
  fragment: string;
}

export interface ConsumedPairingInvite {
  tokenHash: string;
  createdBy: string;
  accountId: string;
  kindFor: 'device' | 'human';
  defaultScopes: string[];
  usedAt: number;
}

const INCREMENT_ATTEMPT_SQL =
  'UPDATE pairing_invites SET attempt_count = attempt_count + 1 WHERE token_hash = ? AND used_at IS NULL AND revoked_at IS NULL AND attempt_count < max_attempts';
const CONSUME_INVITE_SQL =
  'UPDATE pairing_invites SET used_at = ?, used_by = ? WHERE token_hash = ? AND used_at IS NULL AND revoked_at IS NULL AND expires_at > ? AND attempt_count < max_attempts';

export class PairingInviteCodec {
  static readonly MAX_TTL_MS = MAX_INVITE_TTL_MS;
  static readonly MAX_ACTIVE_PER_CREATOR = MAX_ACTIVE_INVITES_PER_CREATOR;
  static readonly DEFAULT_MAX_ATTEMPTS = DEFAULT_INVITE_MAX_ATTEMPTS;
  private readonly nowFn: () => number;

  constructor(opts: { now?: () => number } = {}) {
    this.nowFn = opts.now ?? (() => Date.now());
  }

  generateToken(): string {
    return crypto.randomBytes(INVITE_TOKEN_BYTES).toString('base64url');
  }

  hashToken(token: string): string {
    return hashInviteToken(token);
  }

  countActiveInvites(db: SqliteDbLike, createdBy: string, now: number): number {
    const row = db
      .prepare('SELECT count(*) AS c FROM pairing_invites WHERE created_by = ? AND used_at IS NULL AND revoked_at IS NULL AND expires_at > ?')
      .get(createdBy, now) as { c: number } | undefined;
    return row?.c ?? 0;
  }

  createInvite(db: SqliteDbLike, input: CreatePairingInviteInput): CreatedPairingInvite {
    const now = input.now ?? this.nowFn();
    const ttl = input.ttlMs === undefined ? MAX_INVITE_TTL_MS : input.ttlMs;
    if (!Number.isFinite(ttl) || ttl <= 0) {
      throw new PairingInviteCreateError('INVITE_TTL_INVALID', 'Invite TTL must be positive');
    }
    const effectiveTtl = Math.min(ttl, MAX_INVITE_TTL_MS);
    const maxAttempts = Math.min(Math.max(1, Math.floor(input.maxAttempts ?? DEFAULT_INVITE_MAX_ATTEMPTS)), DEFAULT_INVITE_MAX_ATTEMPTS);

    const requested = input.requestedScopes ?? input.defaultScopes ?? input.scopes ?? [];
    if (requested.some((s) => typeof s !== 'string' || s.length === 0 || s.includes('*'))) {
      throw new PairingInviteCreateError('FORBIDDEN_SCOPE_ESCALATION', 'Invite scopes must be explicit semantic scopes');
    }

    return runImmediate(db, () => {
      const creator = db.prepare('SELECT scopes_json, revoked_at FROM principals WHERE id = ?').get(input.createdBy) as
        | { scopes_json: string; revoked_at: number | null }
        | undefined;
      if (!creator || creator.revoked_at !== null) {
        throw new PairingInviteCreateError('INVITE_CREATOR_INVALID', 'Creator principal is missing or revoked');
      }
      const dbScopes = parseScopesJson(creator.scopes_json);
      const allowedSet = new Set(dbScopes);
      for (const s of requested) {
        if (!allowedSet.has(s) || (input.creatorScopes !== undefined && !input.creatorScopes.includes(s))) {
          throw new PairingInviteCreateError('FORBIDDEN_SCOPE_ESCALATION', `Requested invite scope '${s}' is outside creator scopes`);
        }
      }

      const active = this.countActiveInvites(db, input.createdBy, now);
      if (active >= MAX_ACTIVE_INVITES_PER_CREATOR) {
        throw new PairingInviteCreateError('INVITE_ACTIVE_LIMIT_REACHED', 'Too many active invites for creator; revoke an old invite first');
      }

      const token = this.generateToken();
      const tokenHash = hashInviteToken(token);
      const expiresAt = now + effectiveTtl;
      const defaultScopes = [...requested];
      db.prepare(
        'INSERT INTO pairing_invites (token_hash, created_by, account_id, kind_for, default_scopes_json, expires_at, attempt_count, max_attempts, created_ip_prefix, created_at) VALUES (?, ?, ?, ?, ?, ?, 0, ?, ?, ?)'
      ).run(
        tokenHash,
        input.createdBy,
        input.accountId,
        input.kindFor ?? 'device',
        JSON.stringify(defaultScopes),
        expiresAt,
        maxAttempts,
        input.createdIpPrefix ?? null,
        now
      );
      return { token, tokenHash, expiresAt, defaultScopes, maxAttempts, fragment: `#t=${token}` };
    });
  }

  consumeInvite(db: SqliteDbLike, token: string, now?: number, usedBy?: string): ConsumedPairingInvite {
    const nowMs = now ?? this.nowFn();
    const isToken = typeof token === 'string' && token.length > 0;
    const tokenHash = isToken ? hashInviteToken(token) : hashInviteToken(`invalid:${String(token)}`);

    const result = runImmediate(db, (): ConsumedPairingInvite | null => {
      const row = db
        .prepare('SELECT token_hash, created_by, account_id, kind_for, default_scopes_json, expires_at, attempt_count, max_attempts, used_at, revoked_at FROM pairing_invites WHERE token_hash = ?')
        .get(tokenHash) as
        | {
            token_hash: string;
            created_by: string;
            account_id: string;
            kind_for: 'device' | 'human';
            default_scopes_json: string;
            expires_at: number;
            attempt_count: number;
            max_attempts: number;
            used_at: number | null;
            revoked_at: number | null;
          }
        | undefined;

      if (!row) {
        dummyHashWork(tokenHash);
        return null;
      }

      const creator = db
        .prepare('SELECT scopes_json, revoked_at FROM principals WHERE id = (SELECT created_by FROM pairing_invites WHERE token_hash = ?)')
        .get(tokenHash) as { scopes_json: string; revoked_at: number | null } | undefined;

      const defaultScopes = parseScopesJson(row.default_scopes_json);
      const creatorScopes = creator ? parseScopesJson(creator.scopes_json) : [];
      const creatorSet = new Set(creatorScopes);
      const creatorValid = !!creator && creator.revoked_at === null && defaultScopes.every((s) => creatorSet.has(s));
      if (!creatorValid) {
        db.prepare(INCREMENT_ATTEMPT_SQL).run(tokenHash);
        dummyHashWork(tokenHash);
        return null;
      }

      const changes = Number(
        db.prepare(CONSUME_INVITE_SQL).run(nowMs, usedBy ?? null, tokenHash, nowMs).changes
      );

      if (changes === 1) {
        dummyHashWork(tokenHash);
        return {
          tokenHash,
          createdBy: row.created_by,
          accountId: row.account_id,
          kindFor: row.kind_for,
          defaultScopes,
          usedAt: nowMs,
        };
      }

      db.prepare(INCREMENT_ATTEMPT_SQL).run(tokenHash);
      dummyHashWork(tokenHash);
      return null;
    });

    if (result === null) {
      throw new InviteConsumeError();
    }
    return result;
  }

  revokeInvite(db: SqliteDbLike, opts: { tokenHash?: string; token?: string }, now?: number): boolean {
    const tokenHash = opts.tokenHash ?? (opts.token !== undefined ? hashInviteToken(opts.token) : undefined);
    if (!tokenHash) return false;
    const nowMs = now ?? this.nowFn();
    const changes = Number(
      db.prepare('UPDATE pairing_invites SET revoked_at = ? WHERE token_hash = ? AND used_at IS NULL AND revoked_at IS NULL').run(nowMs, tokenHash).changes
    );
    return changes === 1;
  }
}

const defaultCodec = new PairingInviteCodec();

export function createPairingInvite(db: SqliteDbLike, input: CreatePairingInviteInput): CreatedPairingInvite {
  return defaultCodec.createInvite(db, input);
}

export const issuePairingInvite = createPairingInvite;

export function recordInviteFailure(db: SqliteDbLike, tokenOrHash: string): number {
  const tokenHash = tokenOrHash.length === 64 && /^[0-9a-f]{64}$/i.test(tokenOrHash) ? tokenOrHash.toLowerCase() : hashInviteToken(tokenOrHash);
  return Number(db.prepare(INCREMENT_ATTEMPT_SQL).run(tokenHash).changes);
}

export function consumeInvite(db: SqliteDbLike, token: string, now?: number, usedBy?: string): ConsumedPairingInvite {
  return defaultCodec.consumeInvite(db, token, now, usedBy);
}

export function buildInvitePairingUrl(origin: string, token: string): string {
  return `${origin.replace(/\/+$/, '')}/#t=${encodeURIComponent(token)}`;
}
