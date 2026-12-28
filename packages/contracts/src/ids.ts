import { z } from 'zod';
import type { Clock } from './clock.js';
import { systemClock } from './clock.js';

export interface IdGen {
  next(prefix: string): string;
}

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const UUID_V7_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const PREFIX_RE = /^[a-z][a-z0-9_-]*$/;

export const FacadeSessionIdSchema = z
  .string()
  .min(36)
  .max(64)
  .refine((s) => !s.includes(':') && UUID_RE.test(s), { message: 'Facade session id must be a UUID without colons' });

let lastMs = -1;
let seq = 0;

function randomBytes16(): Uint8Array {
  const out = new Uint8Array(16);
  const c = globalThis.crypto;
  if (!c || typeof c.getRandomValues !== 'function') {
    throw new Error('Web Crypto getRandomValues is required to generate identifiers');
  }
  c.getRandomValues(out);
  return out;
}

export function uuidv7(nowMs: number = Date.now()): string {
  const ms = Math.floor(nowMs);
  if (ms === lastMs) {
    seq = (seq + 1) & 0x0fff;
  } else {
    lastMs = ms;
    seq = 0;
  }

  const bytes = randomBytes16();
  bytes[0] = (ms >>> 40) & 0xff;
  bytes[1] = (ms >>> 32) & 0xff;
  bytes[2] = (ms >>> 24) & 0xff;
  bytes[3] = (ms >>> 16) & 0xff;
  bytes[4] = (ms >>> 8) & 0xff;
  bytes[5] = ms & 0xff;

  const seqHigh = (seq >>> 8) & 0x0f;
  bytes[6] = 0x70 | seqHigh;
  bytes[7] = seq & 0xff;
  bytes[8] = 0x80 | (bytes[8] & 0x3f);

  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export function createIdGen(clock: Clock = systemClock): IdGen {
  return {
    next(prefix: string): string {
      if (!prefix || !PREFIX_RE.test(prefix)) {
        throw new Error(`Invalid id prefix '${prefix}': expected ^[a-z][a-z0-9_-]*$`);
      }
      return `${prefix}_${uuidv7(clock.now())}`;
    },
  };
}

export const defaultIdGen: IdGen = createIdGen(systemClock);

export function createPrefixedId(prefix: string, clock: Clock = systemClock): string {
  return createIdGen(clock).next(prefix);
}

export function isUuid(value: unknown): value is string {
  return typeof value === 'string' && UUID_RE.test(value);
}

export function isUuidV7(value: unknown): value is string {
  return typeof value === 'string' && UUID_V7_RE.test(value);
}

export function isFacadeSessionId(value: unknown): value is string {
  return typeof value === 'string' && !value.includes(':') && UUID_RE.test(value);
}

export function assertValidIdPrefix(prefix: string): void {
  if (!PREFIX_RE.test(prefix)) throw new Error(`Invalid id prefix '${prefix}'`);
}
