import { z } from 'zod';

export const ERROR_CODES = {
  INVALID_INPUT: 'INVALID_INPUT',
  INVALID_PARAMS: 'INVALID_PARAMS',
  METHOD_NOT_FOUND: 'METHOD_NOT_FOUND',
  NOT_FOUND: 'NOT_FOUND',
  INTERNAL_ERROR: 'INTERNAL_ERROR',
  TIMEOUT: 'TIMEOUT',
  CANCELLED: 'CANCELLED',
  INFRA_ERROR: 'INFRA_ERROR',
  WORKTREE_BUSY: 'WORKTREE_BUSY',
  SESSION_LEASED: 'SESSION_LEASED',
  SESSION_MOVED: 'SESSION_MOVED',
  BUDGET_EXCEEDED: 'BUDGET_EXCEEDED',
  BUDGET_INSUFFICIENT: 'BUDGET_INSUFFICIENT',
  STALE_GENERATION: 'STALE_GENERATION',
  UNKNOWN_OUTCOME: 'UNKNOWN_OUTCOME',
  POLICY_DENIED: 'POLICY_DENIED',
  UNSUPPORTED_CAPABILITY: 'UNSUPPORTED_CAPABILITY',
  IDEMPOTENCY_CONFLICT: 'IDEMPOTENCY_CONFLICT',
  VERSION_CONFLICT: 'VERSION_CONFLICT',
  GATE_ALREADY_RESOLVED: 'GATE_ALREADY_RESOLVED',
  FRAME_TOO_LARGE: 'FRAME_TOO_LARGE',
  PACK_UNAVAILABLE: 'PACK_UNAVAILABLE',
} as const;

export type ErrorCode = (typeof ERROR_CODES)[keyof typeof ERROR_CODES];

export const ERROR_CODE_LIST: readonly ErrorCode[] = Object.freeze([
  ERROR_CODES.INVALID_INPUT,
  ERROR_CODES.INVALID_PARAMS,
  ERROR_CODES.METHOD_NOT_FOUND,
  ERROR_CODES.NOT_FOUND,
  ERROR_CODES.INTERNAL_ERROR,
  ERROR_CODES.TIMEOUT,
  ERROR_CODES.CANCELLED,
  ERROR_CODES.INFRA_ERROR,
  ERROR_CODES.WORKTREE_BUSY,
  ERROR_CODES.SESSION_LEASED,
  ERROR_CODES.SESSION_MOVED,
  ERROR_CODES.BUDGET_EXCEEDED,
  ERROR_CODES.BUDGET_INSUFFICIENT,
  ERROR_CODES.STALE_GENERATION,
  ERROR_CODES.UNKNOWN_OUTCOME,
  ERROR_CODES.POLICY_DENIED,
  ERROR_CODES.UNSUPPORTED_CAPABILITY,
  ERROR_CODES.IDEMPOTENCY_CONFLICT,
  ERROR_CODES.VERSION_CONFLICT,
  ERROR_CODES.GATE_ALREADY_RESOLVED,
  ERROR_CODES.FRAME_TOO_LARGE,
  ERROR_CODES.PACK_UNAVAILABLE,
]);

export const ErrorCodeSchema = z.enum([
  'INVALID_INPUT',
  'INVALID_PARAMS',
  'METHOD_NOT_FOUND',
  'NOT_FOUND',
  'INTERNAL_ERROR',
  'TIMEOUT',
  'CANCELLED',
  'INFRA_ERROR',
  'WORKTREE_BUSY',
  'SESSION_LEASED',
  'SESSION_MOVED',
  'BUDGET_EXCEEDED',
  'BUDGET_INSUFFICIENT',
  'STALE_GENERATION',
  'UNKNOWN_OUTCOME',
  'POLICY_DENIED',
  'UNSUPPORTED_CAPABILITY',
  'IDEMPOTENCY_CONFLICT',
  'VERSION_CONFLICT',
  'GATE_ALREADY_RESOLVED',
  'FRAME_TOO_LARGE',
  'PACK_UNAVAILABLE',
]);

export interface DomainError {
  code: string;
  message: string;
  reasonCode?: string;
  retryable?: boolean;
  details?: Record<string, unknown>;
}

export const DomainErrorSchema = z
  .object({
    code: z.string().min(1).max(128),
    message: z.string().max(2048),
    reasonCode: z.string().max(128).optional(),
    retryable: z.boolean().optional(),
    details: z.record(z.string(), z.unknown()).optional(),
  })
  .strict();

const SENSITIVE_KEY_RE =
  /token|secret|password|passwd|authorization|cookie|setcookie|dpop|proof|privatekey|spki|apikey|credential/i;

const SECRET_VALUE_PATTERNS: RegExp[] = [
  /sk-[A-Za-z0-9_-]{6,}/g,
  /glpat-[A-Za-z0-9_-]{6,}/g,
  /gh[pousr]_[A-Za-z0-9]{8,}/g,
  /Bearer\s+[A-Za-z0-9._~+/=-]{8,}/gi,
  /-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----/g,
];

export function sanitizeErrorMessage(message: string, maxLength = 1024): string {
  let s = String(message).replace(/[\r\n]+/g, ' ');
  for (const re of SECRET_VALUE_PATTERNS) {
    s = s.replace(re, '[REDACTED]');
  }
  s = s.replace(/(?:\/Users\/|\/home\/)[^\s'"]+/g, '[PATH]');
  if (s.length > maxLength) s = s.slice(0, maxLength - 1) + '…';
  return s;
}

function redactDetails(value: unknown, depth: number, seen: WeakSet<object>): unknown {
  if (value === null || typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean') {
    return typeof value === 'string' ? sanitizeErrorMessage(value, 512) : value;
  }
  if (depth >= 5) return '[depth-limit]';
  if (typeof value === 'object') {
    if (seen.has(value)) return '[circular]';
    seen.add(value);
    if (Array.isArray(value)) {
      return value.slice(0, 50).map((v) => redactDetails(v, depth + 1, seen));
    }
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      if (SENSITIVE_KEY_RE.test(k) || k === 'stack') continue;
      out[k] = redactDetails(v, depth + 1, seen);
    }
    return out;
  }
  return String(value);
}

export interface DomainErrorOptions {
  reasonCode?: string;
  retryable?: boolean;
  details?: Record<string, unknown>;
}

export function makeDomainError(code: string, message: string, opts?: DomainErrorOptions): DomainError {
  const err: DomainError = { code, message: sanitizeErrorMessage(message) };
  if (opts?.reasonCode !== undefined) err.reasonCode = opts.reasonCode;
  if (opts?.retryable !== undefined) err.retryable = opts.retryable;
  if (opts?.details !== undefined) {
    err.details = redactDetails(opts.details, 0, new WeakSet()) as Record<string, unknown>;
  }
  return err;
}

export const domainError = makeDomainError;

export function isDomainError(value: unknown): value is DomainError {
  if (!value || typeof value !== 'object') return false;
  const v = value as Record<string, unknown>;
  return typeof v.code === 'string' && v.code.length > 0 && typeof v.message === 'string';
}

export function toDomainError(err: unknown, fallbackCode: string = ERROR_CODES.INTERNAL_ERROR): DomainError {
  if (isDomainError(err)) {
    return makeDomainError(err.code, err.message, {
      ...(err.reasonCode !== undefined ? { reasonCode: err.reasonCode } : {}),
      ...(err.retryable !== undefined ? { retryable: err.retryable } : {}),
      ...(err.details !== undefined ? { details: err.details } : {}),
    });
  }
  if (err instanceof z.ZodError) {
    const first = err.issues.slice(0, 3).map((i) => `${i.path.join('.') || '<root>'}: ${i.message}`).join('; ');
    return makeDomainError(ERROR_CODES.INVALID_INPUT, `validation failed: ${sanitizeErrorMessage(first, 512)}`, {
      reasonCode: 'ZOD_VALIDATION_FAILED',
      details: { issueCount: err.issues.length },
    });
  }
  if (err instanceof Error) {
    return makeDomainError(fallbackCode, sanitizeErrorMessage(err.message || err.name));
  }
  return makeDomainError(fallbackCode, sanitizeErrorMessage(String(err)));
}
