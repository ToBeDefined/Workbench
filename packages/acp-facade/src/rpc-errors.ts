import { RequestError } from '@agentclientprotocol/sdk';

export { RequestError };

export const RPC_ERROR_CODES = {
  PARSE_ERROR: -32700,
  INVALID_REQUEST: -32600,
  METHOD_NOT_FOUND: -32601,
  INVALID_PARAMS: -32602,
  INTERNAL_ERROR: -32603,
  AUTH_REQUIRED: -32000,
  REQUEST_CANCELLED: -32800,
} as const;

export type JsonRpcId = string | number | null;

export interface JsonRpcErrorPayload {
  code: number;
  message: string;
  data?: unknown;
}

export interface JsonRpcResponseObject {
  jsonrpc: '2.0';
  id: JsonRpcId;
  result?: unknown;
  error?: JsonRpcErrorPayload;
}

export function makeRpcError(code: number, message: string, data?: unknown): RequestError {
  return new RequestError(code, message, data);
}

export function toJsonRpcErrorPayload(err: unknown): JsonRpcErrorPayload {
  if (err instanceof RequestError) {
    return {
      code: err.code,
      message: err.message,
      ...(err.data !== undefined ? { data: err.data } : {}),
    };
  }
  if (err && typeof err === 'object') {
    const rec = err as { code?: unknown; message?: unknown; data?: unknown; name?: unknown };
    if (typeof rec.code === 'number' && typeof rec.message === 'string') {
      return {
        code: rec.code,
        message: rec.message.slice(0, 1024),
        ...(rec.data !== undefined ? { data: rec.data } : {}),
      };
    }
    if (rec.name === 'ZodError') {
      return { code: RPC_ERROR_CODES.INVALID_PARAMS, message: 'Invalid params' };
    }
  }
  return { code: RPC_ERROR_CODES.INTERNAL_ERROR, message: 'Internal error' };
}

export function jsonRpcErrorResponse(id: JsonRpcId, err: unknown): JsonRpcResponseObject {
  return { jsonrpc: '2.0', id, error: toJsonRpcErrorPayload(err) };
}

export function jsonRpcSuccessResponse(id: JsonRpcId, result: unknown): JsonRpcResponseObject {
  return { jsonrpc: '2.0', id, result: result === undefined ? null : result };
}

export function isValidRpcId(value: unknown): value is JsonRpcId {
  return value === null || typeof value === 'string' || (typeof value === 'number' && Number.isFinite(value));
}
