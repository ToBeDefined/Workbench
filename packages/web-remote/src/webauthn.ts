import crypto from 'node:crypto';
import {
  generateRegistrationOptions,
  verifyRegistrationResponse,
  generateAuthenticationOptions,
  verifyAuthenticationResponse,
} from '@simplewebauthn/server';
import type { RegistrationResponseJSON, AuthenticationResponseJSON } from '@simplewebauthn/server';
import type { SqliteDbLike } from './dpop.js';

export const WEBAUTHN_CHALLENGE_TTL_MS = 120_000;

export class WebAuthnError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'WebAuthnError';
    this.code = code;
  }
}

interface ChallengeEntry {
  challenge: string;
  kind: 'register' | 'auth';
  expiresAt: number;
  principalId?: string | undefined;
  userIdBase64Url?: string | undefined;
  userVerification: 'required' | 'preferred';
}

export interface CreateWebAuthnServiceOptions {
  db: SqliteDbLike;
  rpName?: string | undefined;
  rpID: string;
  expectedOrigins: string[];
  now?: (() => number) | undefined;
  audit?: ((entry: Record<string, unknown>) => void) | undefined;
}

interface StoredCredRow {
  credential_id: string;
  principal_id: string;
  public_key_jwk_json: string;
  sign_count: number | bigint;
  transports_json: string | null;
  aaguid: string | null;
  revoked_at: number | null;
}

export function createWebAuthnService(options: CreateWebAuthnServiceOptions) {
  const rpID = options.rpID;
  const rpName = options.rpName ?? 'Workbench Control';
  if (typeof rpID !== 'string' || !rpID || rpID.includes('://') || rpID.includes(':') || rpID.includes('/') || rpID.includes('*') || rpID.includes(' ')) {
    throw new Error(`rpID must be a bare domain name without scheme or port: ${rpID}`);
  }
  if (!Array.isArray(options.expectedOrigins) || options.expectedOrigins.length === 0 || options.expectedOrigins.some((o) => o.includes('*'))) {
    throw new Error('expectedOrigins must be non-empty exact origins without wildcards');
  }
  const expectedOrigins = options.expectedOrigins.map((o) => new URL(o).origin);
  const { db } = options;
  const nowFn = options.now ?? Date.now;

  const challenges = new Map<string, ChallengeEntry>();

  function pruneExpiredChallenges(now: number): void {
    for (const [k, v] of challenges) {
      if (v.expiresAt <= now) challenges.delete(k);
    }
  }

  function consumeChallenge(key: string | undefined, kind: 'register' | 'auth', now: number): ChallengeEntry {
    pruneExpiredChallenges(now);
    if (!key) throw new WebAuthnError('challenge_invalid', 'challengeKey is required');
    const entry = challenges.get(key);
    // Atomic take-and-delete BEFORE any async verification -> one-time use guaranteed.
    challenges.delete(key);
    if (!entry || entry.kind !== kind) throw new WebAuthnError('challenge_invalid', 'challenge missing or already used');
    if (entry.expiresAt <= now) throw new WebAuthnError('challenge_expired', 'challenge TTL exceeded (max 120s)');
    return entry;
  }

  return {
    async beginRegistration(input: { principalId: string; userName: string; challengeKey?: string; userVerification?: 'required' | 'preferred' }): Promise<Record<string, unknown> & { challengeKey: string; challenge: string }> {
      const now = nowFn();
      pruneExpiredChallenges(now);
      const uv = input.userVerification ?? 'required';
      const optionsOut = await generateRegistrationOptions({
        rpName,
        rpID,
        userName: input.userName,
        attestationType: 'none',
        authenticatorSelection: { residentKey: 'preferred', userVerification: uv },
        timeout: WEBAUTHN_CHALLENGE_TTL_MS,
      });
      const challengeKey = input.challengeKey ?? `${input.principalId}:register`;
      const userIdBase64Url = Buffer.from(input.principalId, 'utf8').toString('base64url');
      challenges.set(challengeKey, {
        challenge: optionsOut.challenge,
        kind: 'register',
        expiresAt: now + WEBAUTHN_CHALLENGE_TTL_MS,
        principalId: input.principalId,
        userIdBase64Url,
        userVerification: uv,
      });
      return { ...(optionsOut as unknown as Record<string, unknown>), challengeKey, challenge: optionsOut.challenge };
    },

    async finishRegistration(input: {
      principalId: string;
      response: RegistrationResponseJSON;
      challengeKey?: string;
      requireUserVerification?: boolean;
    }): Promise<{ verified: boolean; credentialId: string; userVerified: boolean }> {
      const now = nowFn();
      const entry = consumeChallenge(input.challengeKey ?? `${input.principalId}:register`, 'register', now);
      const requireUv = input.requireUserVerification ?? entry.userVerification === 'required';

      let verification;
      try {
        verification = await verifyRegistrationResponse({
          response: input.response,
          expectedChallenge: entry.challenge, // always server-stored challenge, never client-asserted
          expectedOrigin: expectedOrigins,
          expectedRPID: rpID,
          requireUserPresence: true,
          requireUserVerification: requireUv,
        });
      } catch (err) {
        throw new WebAuthnError('registration_rejected', err instanceof Error ? 'registration verification failed' : String(err));
      }

      if (!verification.verified || !verification.registrationInfo) {
        throw new WebAuthnError('registration_rejected', 'registration not verified');
      }
      const info = verification.registrationInfo;
      // Exact origin equality (no startsWith / suffix trust).
      if (!expectedOrigins.includes(info.origin)) {
        throw new WebAuthnError('origin_mismatch', 'authenticator origin is not an exact expected origin');
      }
      if (requireUv && !info.userVerified) {
        throw new WebAuthnError('uv_required', 'user verification flag is required but not set');
      }

      const cred = info.credential;
      const coseBase64url = Buffer.from(cred.publicKey).toString('base64url');
      const storedJson = JSON.stringify({ format: 'cose', alg: -7, coseBase64url });
      const transports = Array.isArray(input.response.response.transports)
        ? input.response.response.transports
        : (cred.transports ?? []);

      try {
        db.prepare(`
          INSERT INTO webauthn_credentials (credential_id, principal_id, public_key_jwk_json, sign_count, transports_json, aaguid, created_at, last_used_at, revoked_at)
          VALUES (?, ?, ?, ?, ?, ?, ?, NULL, NULL)
        `).run(cred.id, input.principalId, storedJson, Number(cred.counter ?? 0), JSON.stringify(transports), info.aaguid ?? null, now);
      } catch (err) {
        throw new WebAuthnError('credential_store_failed', err instanceof Error ? err.message : 'failed to store credential');
      }

      return { verified: true, credentialId: cred.id, userVerified: info.userVerified };
    },

    async beginAuthentication(input: { principalId?: string; userVerification?: 'required' | 'preferred'; challengeKey?: string } = {}): Promise<Record<string, unknown> & { challengeKey: string; challenge: string }> {
      const now = nowFn();
      pruneExpiredChallenges(now);
      const uv = input.userVerification ?? 'required';

      let allowCredentials: Array<{ id: string; transports?: string[] }> | undefined;
      if (input.principalId) {
        const rows = db.prepare('SELECT credential_id, transports_json FROM webauthn_credentials WHERE principal_id = ? AND revoked_at IS NULL').all(input.principalId) as Array<{ credential_id: string; transports_json?: string | null }>;
        allowCredentials = rows.map((r) => {
          let transports: string[] | undefined;
          try { transports = r.transports_json ? JSON.parse(r.transports_json) as string[] : undefined; } catch { transports = undefined; }
          return { id: r.credential_id, ...(transports && transports.length > 0 ? { transports } : {}) };
        });
      }

      const optionsOut = await generateAuthenticationOptions({
        rpID,
        ...(allowCredentials !== undefined ? { allowCredentials } : {}),
        userVerification: uv,
        timeout: WEBAUTHN_CHALLENGE_TTL_MS,
      });
      const challengeKey = input.challengeKey ?? (input.principalId ? `${input.principalId}:auth` : `auth:${crypto.randomUUID()}`);
      challenges.set(challengeKey, {
        challenge: optionsOut.challenge,
        kind: 'auth',
        expiresAt: now + WEBAUTHN_CHALLENGE_TTL_MS,
        ...(input.principalId !== undefined ? { principalId: input.principalId } : {}),
        userVerification: uv,
      });
      return { ...(optionsOut as unknown as Record<string, unknown>), challengeKey, challenge: optionsOut.challenge };
    },

    async finishAuthentication(input: {
      response: AuthenticationResponseJSON;
      challengeKey: string;
      requireUserVerification?: boolean;
    }): Promise<{ verified: boolean; credentialId: string; newCounter: number; userVerified: boolean; zeroCounter?: boolean }> {
      const now = nowFn();
      const entry = consumeChallenge(input.challengeKey, 'auth', now);
      const requireUv = input.requireUserVerification ?? entry.userVerification === 'required';

      const credId = input.response?.id;
      if (!credId || typeof credId !== 'string') throw new WebAuthnError('credential_unknown', 'credential id missing');
      const row = db.prepare('SELECT * FROM webauthn_credentials WHERE credential_id = ?').get(credId) as StoredCredRow | undefined;
      if (!row) throw new WebAuthnError('credential_unknown', 'credential not registered');
      if (row.revoked_at !== null && row.revoked_at !== undefined) {
        throw new WebAuthnError('credential_revoked', 'credential has been revoked');
      }

      let parsedPub: { coseBase64url?: string };
      try {
        parsedPub = JSON.parse(row.public_key_jwk_json) as { coseBase64url?: string };
      } catch {
        throw new WebAuthnError('credential_corrupt', 'stored credential key json invalid');
      }
      if (!parsedPub.coseBase64url) throw new WebAuthnError('credential_corrupt', 'stored COSE public key missing');

      let transports: string[] | undefined;
      try { transports = row.transports_json ? JSON.parse(row.transports_json) as string[] : undefined; } catch { transports = undefined; }

      const storedSignCount = Number(row.sign_count);
      const credential = {
        id: row.credential_id,
        publicKey: new Uint8Array(Buffer.from(parsedPub.coseBase64url, 'base64url')),
        // Pass counter 0 to library verification so signature/UV checks run and return the real newCounter;
        // strict monotonic counter enforcement + revocation is enforced below by this service (rule ④).
        counter: 0,
        ...(transports && transports.length > 0 ? { transports } : {}),
      };

      let verification;
      try {
        verification = await verifyAuthenticationResponse({
          response: input.response,
          expectedChallenge: entry.challenge,
          expectedOrigin: expectedOrigins,
          expectedRPID: rpID,
          credential,
          requireUserVerification: requireUv,
        });
      } catch (err) {
        throw new WebAuthnError('authentication_rejected', err instanceof Error ? 'assertion verification failed' : String(err));
      }

      if (!verification.verified || !verification.authenticationInfo) {
        throw new WebAuthnError('authentication_rejected', 'assertion not verified');
      }
      const info = verification.authenticationInfo;
      if (!expectedOrigins.includes(info.origin)) {
        throw new WebAuthnError('origin_mismatch', 'assertion origin is not an exact expected origin');
      }
      if (requireUv && !info.userVerified) {
        throw new WebAuthnError('uv_required', 'UV flag required but authenticator data has UV=0');
      }
      if (entry.principalId && row.principal_id !== entry.principalId) {
        throw new WebAuthnError('principal_mismatch', 'credential belongs to a different principal than allowCredentials session');
      }

      const newCounter = Number(info.newCounter);
      if (storedSignCount > 0 || newCounter > 0) {
        if (!(newCounter > storedSignCount)) {
          // Cloned/suspect authenticator: revoke credential immediately and record high-risk audit.
          db.prepare('UPDATE webauthn_credentials SET revoked_at = ? WHERE credential_id = ?').run(now, row.credential_id);
          options.audit?.({
            action: 'webauthn_clone_suspected',
            outcome: 'deny',
            riskClass: 'high',
            risk_class: 'high',
            credentialId: row.credential_id,
            storedSignCount,
            newCounter,
          });
          throw new WebAuthnError('sign_count_regression', `counter regression detected (${newCounter} <= ${storedSignCount}); credential revoked`);
        }
      }

      db.prepare('UPDATE webauthn_credentials SET sign_count = ?, last_used_at = ? WHERE credential_id = ?').run(newCounter, now, row.credential_id);
      return {
        verified: true,
        credentialId: row.credential_id,
        newCounter,
        userVerified: info.userVerified,
        ...(storedSignCount === 0 && newCounter === 0 ? { zeroCounter: true } : {}),
      };
    },
  };
}
