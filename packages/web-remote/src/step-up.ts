import crypto from 'node:crypto';

export const STEP_UP_WINDOW_MS = 5 * 60_000;
export const STEP_UP_SKEW_MS = 30_000;

export class StepUpError extends Error {
  readonly code = 'STEP_UP_REQUIRED';

  constructor(message = 'Recent Passkey UV step-up required') {
    super(message);
    this.name = 'StepUpError';
  }
}

export interface StepUpTokenPayload {
  sessionId: string;
  principalId: string;
  actionKey: string;
  iat: number;
  exp: number;
}

export interface CreateStepUpServiceOptions {
  secretProvider?: (() => Buffer) | undefined;
  ttlMs?: number | undefined;
  now?: (() => number) | undefined;
}

function safeEqualStrings(a: string, b: string): boolean {
  const ba = Buffer.from(a, 'utf8');
  const bb = Buffer.from(b, 'utf8');
  if (ba.byteLength !== bb.byteLength || ba.byteLength === 0) return false;
  return crypto.timingSafeEqual(ba, bb);
}

export function isRecentStepUp(session: { last_step_up_at?: number | null; lastStepUpAt?: number | null } | null | undefined, now = Date.now(), maxAgeMs = STEP_UP_WINDOW_MS): boolean {
  if (!session) return false;
  const at = session.last_step_up_at !== undefined ? session.last_step_up_at : session.lastStepUpAt;
  if (at === null || at === undefined || typeof at !== 'number' || !Number.isFinite(at)) return false;
  const windowMs = Math.min(maxAgeMs, STEP_UP_WINDOW_MS);
  const delta = now - at;
  return delta >= -STEP_UP_SKEW_MS && delta <= windowMs;
}

export function createStepUpService(options: CreateStepUpServiceOptions = {}) {
  const defaultSecret = crypto.randomBytes(32);
  const getSecret = () => (options.secretProvider ? options.secretProvider() : defaultSecret);
  const nowFn = options.now ?? Date.now;

  return {
    issueStepUpToken(input: { sessionId: string; principalId: string; actionKey: string }): string {
      if (!input.sessionId || !input.principalId || !input.actionKey) {
        throw new Error('sessionId, principalId and actionKey are required for step-up token');
      }
      const iat = nowFn();
      const ttl = Math.min(options.ttlMs ?? STEP_UP_WINDOW_MS, STEP_UP_WINDOW_MS);
      const exp = iat + ttl;
      const payloadJson = JSON.stringify({
        sessionId: input.sessionId,
        principalId: input.principalId,
        actionKey: input.actionKey,
        iat,
        exp,
      });
      const bodyPart = Buffer.from(payloadJson, 'utf8').toString('base64url');
      const sigPart = crypto.createHmac('sha256', getSecret()).update(payloadJson, 'utf8').digest('base64url');
      return `${bodyPart}.${sigPart}`;
    },

    verifyStepUpToken(input: { token: string; sessionId: string; principalId: string; actionKey: string; now?: number | undefined }): boolean {
      const token = input.token;
      if (typeof token !== 'string' || !token) return false;
      const parts = token.split('.');
      if (parts.length !== 2 || !parts[0] || !parts[1]) return false;
      const [bodyPart, sigPart] = parts;
      if (!/^[A-Za-z0-9_-]+$/.test(bodyPart) || !/^[A-Za-z0-9_-]+$/.test(sigPart)) return false;

      let payloadJson: string;
      try { payloadJson = Buffer.from(bodyPart, 'base64url').toString('utf8'); } catch { return false; }
      const expectedSig = crypto.createHmac('sha256', getSecret()).update(payloadJson, 'utf8').digest('base64url');
      if (!safeEqualStrings(expectedSig, sigPart)) return false;

      let payload: StepUpTokenPayload;
      try {
        payload = JSON.parse(payloadJson) as StepUpTokenPayload;
      } catch {
        return false;
      }
      if (!payload || typeof payload !== 'object') return false;
      if (typeof payload.exp !== 'number' || typeof payload.iat !== 'number') return false;

      const now = input.now ?? nowFn();
      if (now >= payload.exp) return false;
      const iatAge = now - payload.iat;
      if (iatAge > STEP_UP_WINDOW_MS || iatAge < -STEP_UP_SKEW_MS) return false;

      // Bind exact session + principal + action (prevents cross-purpose and cross-session token replay).
      return payload.sessionId === input.sessionId
        && payload.principalId === input.principalId
        && payload.actionKey === input.actionKey;
    },

    assertRecentStepUp(session: { last_step_up_at?: number | null; lastStepUpAt?: number | null } | null | undefined, now?: number, maxAgeMs?: number): boolean {
      const nowMs = now ?? nowFn();
      if (!isRecentStepUp(session, nowMs, maxAgeMs ?? STEP_UP_WINDOW_MS)) {
        throw new StepUpError();
      }
      return true;
    },

    isRecentStepUp(session: { last_step_up_at?: number | null; lastStepUpAt?: number | null } | null | undefined, now?: number, maxAgeMs?: number): boolean {
      return isRecentStepUp(session, now ?? nowFn(), maxAgeMs ?? STEP_UP_WINDOW_MS);
    },
  };
}
