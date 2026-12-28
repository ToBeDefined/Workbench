import { z } from 'zod';
import { ProvenanceSchema } from '@wb/contracts/evidence';

export const ProvenanceWriteChannelSchema = z.enum(['local-control', 'authenticated-user-ui', 'model-tool', 'internal']);
export type ProvenanceWriteChannel = z.infer<typeof ProvenanceWriteChannelSchema>;

export const ContextBlockStatusSchema = z.enum(['active', 'superseded', 'archived']);
export type ContextBlockStatus = z.infer<typeof ContextBlockStatusSchema>;

export const CONTEXT_BLOCK_KINDS = Object.freeze({
  goal: 'goal',
  acceptance: 'acceptance',
  constraints: 'constraints',
} as const);

export const ContextBlockKindSchema = z.string().min(1).max(64).regex(/^[a-z][a-z0-9_]*$/);
export type ContextBlockKind = string;

export const ContextBlockSchema = z
  .object({
    id: z.string().min(1),
    threadId: z.string().min(1),
    kind: z.string().min(1),
    version: z.number().int().positive(),
    status: ContextBlockStatusSchema,
    content: z.unknown(),
    provenance: ProvenanceSchema,
    sizeBytes: z.number().int().nonnegative(),
    readOnly: z.boolean(),
    createdAt: z.number().int().nonnegative(),
  })
  .strict();

export type ContextBlock = z.infer<typeof ContextBlockSchema>;
export type Provenance = z.infer<typeof ProvenanceSchema>;

export interface PutBlockInput {
  threadId: string;
  kind: string;
  content: unknown;
  expectedBaseVersion?: number;
  provenance: Provenance;
  maxBytes?: number;
  readOnly?: boolean;
  id?: string;
  callerChannel?: ProvenanceWriteChannel;
}

export type PutBlockResult =
  | { ok: true; block: ContextBlock }
  | {
      ok: false;
      code: 'VERSION_CONFLICT' | 'POLICY_DENIED' | 'FRAME_TOO_LARGE' | 'INVALID_INPUT';
      reasonCode: string;
      message: string;
      latestVersion: number;
      sizeBytes?: number;
      maxBytes?: number;
    };

export const DEFAULT_CONTEXT_BLOCK_MAX_BYTES = 256 * 1024;

const REDACTED = '<redacted>';
const SENSITIVE_KEY_RE =
  /(?:token|secret|api_?key|apikey|authorization|auth|cookie|password|passwd|private_?key|privatekey|credential|access_?key|client_?secret|refresh_?token|session_?token)/i;

const STRING_SECRET_RES: RegExp[] = [
  /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g,
  /\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\b/g,
  /\bglpat-[A-Za-z0-9_-]{8,}/g,
  /\bgithub_pat_[A-Za-z0-9_]{16,}/g,
  /\bgh[pousr]_[A-Za-z0-9]{12,}/g,
  /\bsk-[A-Za-z0-9_-]{6,}/g,
  /Bearer\s+[A-Za-z0-9._~+/=-]{8,}/gi,
  /\bxox[baprs]-[A-Za-z0-9-]{10,}/g,
];

export function redactStringSecretPatterns(text: string): string {
  let s = text;
  for (const re of STRING_SECRET_RES) s = s.replace(re, REDACTED);
  return s;
}

/**
 * Deep secret redaction without per-string length truncation (Context Store stores bounded block bodies,
 * size limit enforced separately by maxBytes). Mirrors @wb/policy redaction key patterns while respecting
 * layer boundary (context does not import policy).
 */
export function redactContextSecrets(value: unknown): unknown {
  return walkRedact(value, 0, new WeakSet<object>());
}

function walkRedact(value: unknown, depth: number, seen: WeakSet<object>): unknown {
  if (value === null || value === undefined) return value ?? null;
  if (typeof value === 'string') return redactStringSecretPatterns(value);
  if (typeof value === 'number' || typeof value === 'boolean') return value;
  if (typeof value === 'bigint') return value.toString();
  if (typeof value === 'function' || typeof value === 'symbol') return null;
  if (depth >= 16) return '[max-depth]';
  if (typeof value === 'object') {
    if (seen.has(value)) return '[circular]';
    seen.add(value);
    if (Array.isArray(value)) {
      const out = value.map((item) => walkRedact(item, depth + 1, seen));
      seen.delete(value);
      return out;
    }
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      if (SENSITIVE_KEY_RE.test(k)) {
        out[k] = REDACTED;
        continue;
      }
      const r = walkRedact(v, depth + 1, seen);
      if (r !== undefined) out[k] = r;
    }
    seen.delete(value);
    return out;
  }
  return String(value);
}
