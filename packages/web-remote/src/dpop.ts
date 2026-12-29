import crypto from 'node:crypto';
import * as jose from 'jose';
import type { JWK } from 'jose';

export interface SqliteRunResult {
  changes?: number | bigint;
  lastInsertRowid?: number | bigint;
}

export interface SqliteStatementLike {
  run(...params: unknown[]): SqliteRunResult | unknown;
  get(...params: unknown[]): unknown;
  all(...params: unknown[]): unknown[];
}

export interface SqliteDbLike {
  prepare(sql: string): SqliteStatementLike;
  exec?(sql: string): void;
}

export type DpopErrorCode =
  | 'malformed' | 'typ' | 'alg' | 'jwk_private' | 'signature' | 'htm' | 'htu' | 'nonce'
  | 'iat' | 'ath' | 'jkt' | 'replay' | 'header_count';

export class DpopError extends Error {
  readonly code: DpopErrorCode;
  readonly reasonCode?: string | undefined;

  constructor(code: DpopErrorCode, message: string, reasonCode?: string | undefined) {
    super(message);
    this.name = 'DpopError';
    this.code = code;
    if (reasonCode !== undefined) this.reasonCode = reasonCode;
  }
}

export function extractSingleDpopHeader(headers: Headers | Record<string, string | string[] | undefined>): string {
  if (headers && typeof (headers as Headers).get === 'function') {
    const val = (headers as Headers).get('dpop');
    if (!val || typeof val !== 'string') throw new DpopError('header_count', 'exactly one DPoP header required');
    const trimmed = val.trim();
    if (!trimmed || trimmed.includes(',') || trimmed.split(/\s+/).length !== 1) {
      throw new DpopError('header_count', 'multiple DPoP header values detected');
    }
    return trimmed;
  }

  const rec = (headers ?? {}) as Record<string, unknown>;
  const keys = Object.keys(rec).filter((k) => k.toLowerCase() === 'dpop' && rec[k] !== undefined);
  if (keys.length !== 1) throw new DpopError('header_count', `expected exactly 1 DPoP header, got ${keys.length}`);
  const raw = rec[keys[0]];
  if (Array.isArray(raw)) {
    if (raw.length !== 1 || typeof raw[0] !== 'string') throw new DpopError('header_count', 'array/multi-value DPoP header rejected');
    return extractSingleDpopHeader({ dpop: raw[0] });
  }
  if (typeof raw !== 'string') throw new DpopError('header_count', 'DPoP header must be string');
  const trimmed = raw.trim();
  if (!trimmed || trimmed.includes(',') || trimmed.split(/\s+/).length !== 1) {
    throw new DpopError('header_count', 'comma-joined or multi-token DPoP header rejected');
  }
  return trimmed;
}

const PRIVATE_JWK_FIELDS = ['d', 'p', 'q', 'dp', 'dq', 'qi', 'oth', 'k'] as const;
const ALLOWED_ALGS = new Set(['ES256', 'EdDSA']);

function normalizeHttpUri(raw: string): { origin: string; canonical: string } {
  let u: URL;
  try { u = new URL(raw); } catch { throw new DpopError('htu', 'htu is not a valid URI'); }
  if (u.protocol !== 'https:' && u.protocol !== 'http:') throw new DpopError('htu', 'htu must use http or https');
  u.hash = '';
  u.search = '';
  const hostLower = u.host.toLowerCase();
  let path = u.pathname || '/';
  if (path.length > 1 && path.endsWith('/')) path = path.replace(/\/+$/, '') || '/';
  const origin = `${u.protocol.toLowerCase()}//${hostLower}`;
  return { origin, canonical: `${origin}${path === '/' ? '' : path}` || origin };
}

function sha256Base64Url(value: string): string {
  return crypto.createHash('sha256').update(value, 'utf8').digest('base64url');
}

export interface NonceProvider {
  issue(): string;
  consume(expected: string | undefined, jkt: string): boolean;
}

export interface CreateDpopVerifierOptions {
  db: SqliteDbLike;
  expectedOrigins: string[];
  maxClockSkewMs?: number | undefined;
  iatMaxAgeMs?: number | undefined;
  nonceProvider?: NonceProvider | undefined;
}

export interface VerifyProofInput {
  proofJwt: string | string[];
  htm: string;
  htu: string;
  accessToken?: string | undefined;
  expectedJkt?: string | undefined;
}

export function createDpopVerifier(options: CreateDpopVerifierOptions) {
  const { db } = options;
  const expectedOriginSet = new Set(options.expectedOrigins.map((o) => normalizeHttpUri(o).origin));
  const maxClockSkewMs = options.maxClockSkewMs ?? 30_000;
  const iatMaxAgeMs = options.iatMaxAgeMs ?? 60_000;

  return {
    async verifyProof(input: VerifyProofInput): Promise<{ jkt: string; jti: string }> {
      // (1) Exactly one DPoP header / single proof string.
      if (typeof input.proofJwt !== 'string') {
        throw new DpopError('header_count', 'array DPoP header rejected');
      }
      const proofJwt = input.proofJwt.trim();
      if (!proofJwt || proofJwt.includes(',') || proofJwt.split(/\s+/).length !== 1) {
        throw new DpopError('header_count', 'comma-joined or whitespace-separated multi value rejected');
      }

      // (2) Single well-formed 3-part compact JWT (reject JWE 5 parts).
      const parts = proofJwt.split('.');
      if (parts.length !== 3 || !parts[0] || !parts[1]) {
        throw new DpopError('malformed', 'DPoP proof must be compact JWS (3 parts)');
      }

      let protectedHeader: jose.JWTPayload & { typ?: string; alg?: string; jwk?: Record<string, unknown> };
      try {
        protectedHeader = jose.decodeProtectedHeader(proofJwt) as unknown as typeof protectedHeader;
      } catch {
        throw new DpopError('malformed', 'invalid protected JOSE header');
      }

      // (4) typ === 'dpop+jwt'
      if (protectedHeader.typ !== 'dpop+jwt') {
        throw new DpopError('typ', `expected typ dpop+jwt, got ${String(protectedHeader.typ)}`);
      }

      // (5) alg allowlist + key type match
      const alg = protectedHeader.alg ?? '';
      if (!ALLOWED_ALGS.has(alg)) {
        throw new DpopError('alg', `algorithm '${alg}' is not allowed (only ES256 and EdDSA)`);
      }
      const jwk = protectedHeader.jwk;
      if (!jwk || typeof jwk !== 'object') {
        throw new DpopError('alg', 'jwk header parameter is required');
      }
      if (alg === 'ES256' && !(jwk.kty === 'EC' && jwk.crv === 'P-256')) {
        throw new DpopError('alg', 'ES256 requires EC P-256 JWK');
      }
      if (alg === 'EdDSA' && !(jwk.kty === 'OKP' && jwk.crv === 'Ed25519')) {
        throw new DpopError('alg', 'EdDSA requires OKP Ed25519 JWK');
      }

      // (7) jwk must NOT contain any private key members.
      for (const field of PRIVATE_JWK_FIELDS) {
        if (field in jwk) {
          throw new DpopError('jwk_private', `jwk header contains forbidden private parameter '${field}'`);
        }
      }

      // (6) Verify signature with jwk public key using jose.
      let payload: jose.JWTPayload;
      try {
        const publicKey = await jose.importJWK(jwk as JWK, alg);
        const verified = await jose.jwtVerify(proofJwt, publicKey, { algorithms: [alg] });
        payload = verified.payload;
      } catch (err) {
        if (err instanceof DpopError) throw err;
        throw new DpopError('signature', 'DPoP proof signature verification failed');
      }

      // (3) Required claims present and well-typed (after verification).
      const jti = payload.jti;
      if (typeof jti !== 'string' || jti.length === 0 || jti.length > 128) {
        throw new DpopError('malformed', 'jti claim missing or invalid');
      }
      if (typeof payload.htm !== 'string' || typeof payload.htu !== 'string') {
        throw new DpopError('malformed', 'htm and htu claims are required strings');
      }
      if (typeof payload.iat !== 'number' || !Number.isInteger(payload.iat)) {
        throw new DpopError('iat', 'iat claim must be integer seconds');
      }

      // (8) htm matches HTTP method.
      if (payload.htm.toUpperCase() !== String(input.htm).toUpperCase()) {
        throw new DpopError('htm', `htm '${payload.htm}' does not match request method '${input.htm}'`);
      }

      // (9) htu matches request target (strip query & fragment, normalize scheme/host/default port),
      // and origin must be in configured expectedOrigins (never trust raw Host header).
      let reqNorm: { origin: string; canonical: string };
      let claimNorm: { origin: string; canonical: string };
      try {
        reqNorm = normalizeHttpUri(input.htu);
      } catch {
        throw new DpopError('htu', 'request htu is invalid');
      }
      try {
        claimNorm = normalizeHttpUri(String(payload.htu));
      } catch (err) {
        if (err instanceof DpopError) throw err;
        throw new DpopError('htu', 'proof htu invalid');
      }
      if (claimNorm.canonical !== reqNorm.canonical) {
        throw new DpopError('htu', `htu mismatch: claim '${claimNorm.canonical}' vs request '${reqNorm.canonical}'`);
      }
      if (!expectedOriginSet.has(claimNorm.origin) || !expectedOriginSet.has(reqNorm.origin)) {
        throw new DpopError('htu', `htu origin ${claimNorm.origin} is not in expectedOrigins`);
      }

      // Compute jkt thumbprint now for nonce binding and expectedJkt checks.
      const jkt = await jose.calculateJwkThumbprint(jwk as JWK, 'sha256');

      // (10) Nonce check when configured.
      if (options.nonceProvider) {
        const nonceVal = typeof payload.nonce === 'string' ? payload.nonce : undefined;
        if (!nonceVal || !options.nonceProvider.consume(nonceVal, jkt)) {
          throw new DpopError('nonce', 'missing, invalid or already consumed nonce');
        }
      }

      // (11) iat window check: [now - iatMaxAgeMs, now + maxClockSkewMs].
      const now = Date.now();
      const iatMs = payload.iat * 1000;
      if (iatMs < now - iatMaxAgeMs || iatMs > now + maxClockSkewMs) {
        throw new DpopError('iat', `iat ${iatMs} outside acceptable window [${now - iatMaxAgeMs}, ${now + maxClockSkewMs}]`);
      }

      // (12) ath binding to access token + cnf jkt binding.
      if (input.accessToken !== undefined) {
        const expectedAth = sha256Base64Url(input.accessToken);
        if (typeof payload.ath !== 'string' || payload.ath !== expectedAth) {
          throw new DpopError('ath', 'ath claim does not match access token hash');
        }
      }
      if (input.expectedJkt !== undefined && jkt !== input.expectedJkt) {
        throw new DpopError('jkt', 'key_mismatch: proof JWK thumbprint does not match session cnf_jkt', 'key_mismatch');
      }

      // ALL cryptographic and claim checks passed. NOW atomically consume jti into replay store (never pre-burn before verify!).
      const replayKey = sha256Base64Url(`${jkt}:${jti}`);
      const expiresAt = now + iatMaxAgeMs + maxClockSkewMs;
      try {
        db.prepare('INSERT INTO dpop_replay_proofs (replay_key, expires_at) VALUES (?, ?)').run(replayKey, expiresAt);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        const errCode = (err as { code?: string })?.code ?? '';
        if (msg.includes('UNIQUE constraint') || msg.includes('PRIMARY KEY') || errCode.includes('CONSTRAINT')) {
          throw new DpopError('replay', 'DPOP_REPLAY: proof jti already consumed', 'DPOP_REPLAY');
        }
        throw err;
      }

      return { jkt, jti };
    },

    purgeExpiredAuthRows(now: number = Date.now()): number {
      let totalDeleted = 0;

      const deleteBatches = (label: string, sql: string, cutoff: number) => {
        for (let batch = 0; batch < 50; batch += 1) {
          try {
            const r = db.prepare(sql).run(cutoff) as SqliteRunResult | undefined;
            const changes = Number(r?.changes ?? 0);
            totalDeleted += changes;
            if (changes === 0) break;
          } catch (err) {
            const msg = err instanceof Error ? err.message : String(err);
            if (label && msg.includes('no such table')) break;
            throw err;
          }
        }
      };

      // Rowid-paginated bounded DELETEs keep each batch as a short implicit transaction (no long full-table lock).
      deleteBatches('dpop_replay_proofs',
        'DELETE FROM dpop_replay_proofs WHERE rowid IN (SELECT rowid FROM dpop_replay_proofs WHERE expires_at < ? LIMIT 1000)', now);
      deleteBatches('ws_tickets',
        'DELETE FROM ws_tickets WHERE rowid IN (SELECT rowid FROM ws_tickets WHERE expires_at < ? AND used_at IS NULL LIMIT 1000)', now);
      deleteBatches('pairing_invites',
        'DELETE FROM pairing_invites WHERE rowid IN (SELECT rowid FROM pairing_invites WHERE expires_at < ? LIMIT 1000)', now - 24 * 60 * 60 * 1000);

      return totalDeleted;
    },
  };
}

export const DPOP_QUERY_PLAN_SQL = 'DELETE FROM dpop_replay_proofs WHERE rowid IN (SELECT rowid FROM dpop_replay_proofs WHERE expires_at < ? LIMIT 1000)';
