import { z } from 'zod';
import { WIRE_VERSION } from './version.js';
import { ERROR_CODES, makeDomainError, sanitizeErrorMessage, toDomainError } from './errors.js';
import { ok, err, type Result } from './result.js';

export const WIRE_TYPES = ['cmd', 'res', 'evt', 'ack', 'ping', 'pong'] as const;
export const WireTypeSchema = z.enum(WIRE_TYPES);
export type WireType = (typeof WIRE_TYPES)[number];

export const WIRE_METHOD_PATTERN = /^[a-zA-Z_][a-zA-Z0-9_.-]*$/;
export const MAX_WIRE_METHOD_LENGTH = 128;

export const WireEnvelopeSchema = z
  .object({
    v: z.literal(WIRE_VERSION),
    connectionId: z.string().min(1).max(128),
    epoch: z.string().min(1).max(128),
    seq: z.number().int().nonnegative(),
    type: WireTypeSchema,
    id: z.union([z.string().max(128), z.number().int()]).optional(),
    method: z.string().min(1).max(MAX_WIRE_METHOD_LENGTH).regex(WIRE_METHOD_PATTERN).optional(),
    replyTo: z.union([z.string().max(128), z.number().int()]).optional(),
    traceparent: z.string().max(256).optional(),
    body: z.unknown(),
  })
  .strict()
  .superRefine((env, ctx) => {
    if (env.type === 'cmd' && !env.method) {
      ctx.addIssue({ code: 'custom', path: ['method'], message: 'cmd envelope requires method' });
    }
  });

export type WireEnvelope = z.infer<typeof WireEnvelopeSchema>;

export function decodeWireEnvelope(raw: unknown): Result<WireEnvelope> {
  const parsed = WireEnvelopeSchema.safeParse(raw);
  if (!parsed.success) {
    return err(makeDomainError(ERROR_CODES.INVALID_PARAMS, 'invalid wire envelope', { reasonCode: 'INVALID_WIRE_ENVELOPE' }));
  }
  return ok(parsed.data);
}

export const JSON_RPC_CODES = {
  PARSE_ERROR: -32700,
  INVALID_REQUEST: -32600,
  METHOD_NOT_FOUND: -32601,
  INVALID_PARAMS: -32602,
  INTERNAL_ERROR: -32603,
  DOMAIN_ERROR: -32000,
} as const;

export interface RpcErrorData {
  domainCode: string;
  reasonCode?: string;
  retryable?: boolean;
  details?: Record<string, unknown>;
  [key: string]: unknown;
}

export interface RpcErrorObject {
  code: number;
  message: string;
  data: RpcErrorData;
}

export const RpcErrorObjectSchema = z
  .object({
    code: z.number().int(),
    message: z.string(),
    data: z
      .object({
        domainCode: z.string(),
        reasonCode: z.string().optional(),
        retryable: z.boolean().optional(),
        details: z.record(z.string(), z.unknown()).optional(),
      })
      .passthrough(),
  })
  .strict();

export function toRpcError(errValue: unknown): RpcErrorObject {
  if (
    errValue &&
    typeof errValue === 'object' &&
    typeof (errValue as Record<string, unknown>).code === 'number' &&
    typeof (errValue as Record<string, unknown>).message === 'string' &&
    (errValue as Record<string, unknown>).data &&
    typeof (errValue as Record<string, unknown>).data === 'object'
  ) {
    const raw = errValue as unknown as RpcErrorObject;
    return { code: raw.code, message: sanitizeErrorMessage(raw.message), data: raw.data };
  }

  const domain = toDomainError(errValue);
  let rpcCode: number = JSON_RPC_CODES.DOMAIN_ERROR;
  if (domain.code === ERROR_CODES.METHOD_NOT_FOUND) rpcCode = JSON_RPC_CODES.METHOD_NOT_FOUND;
  else if (domain.code === ERROR_CODES.INVALID_INPUT || domain.code === ERROR_CODES.INVALID_PARAMS) rpcCode = JSON_RPC_CODES.INVALID_PARAMS;
  else if (domain.code === ERROR_CODES.INTERNAL_ERROR) rpcCode = JSON_RPC_CODES.INTERNAL_ERROR;

  const data: RpcErrorData = { domainCode: domain.code };
  if (domain.reasonCode !== undefined) data.reasonCode = domain.reasonCode;
  if (domain.retryable !== undefined) data.retryable = domain.retryable;
  if (domain.details !== undefined) data.details = domain.details;
  return { code: rpcCode, message: sanitizeErrorMessage(domain.message), data };
}

export function makeRpcError(code: number, domainCode: string, message: string, extra?: Omit<RpcErrorData, 'domainCode'>): RpcErrorObject {
  const data: RpcErrorData = { domainCode, ...(extra as RpcErrorData | undefined) };
  return { code, message: sanitizeErrorMessage(message), data };
}

export function wireCmdEnvelope(input: {
  connectionId: string;
  epoch: string;
  seq: number;
  id: string | number;
  method: string;
  body: unknown;
  traceparent?: string;
}): WireEnvelope {
  return WireEnvelopeSchema.parse({
    v: WIRE_VERSION,
    connectionId: input.connectionId,
    epoch: input.epoch,
    seq: input.seq,
    type: 'cmd',
    id: input.id,
    method: input.method,
    ...(input.traceparent !== undefined ? { traceparent: input.traceparent } : {}),
    body: input.body,
  });
}
