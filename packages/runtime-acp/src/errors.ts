import { RequestError } from '@agentclientprotocol/sdk';
import { ERROR_CODES } from '@wb/contracts/errors';

export interface AcpRuntimeErrorOptions {
  reasonCode?: string;
  domainCode?: string;
  retryable?: boolean;
  rpcCode?: number;
  details?: Record<string, unknown>;
  cause?: unknown;
}

export class AcpRuntimeError extends Error {
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly retryable: boolean;
  readonly rpcCode: number;
  readonly details?: Record<string, unknown>;

  constructor(message: string, opts: AcpRuntimeErrorOptions = {}) {
    super(message, opts.cause !== undefined ? { cause: opts.cause } : undefined);
    this.name = 'AcpRuntimeError';
    this.domainCode = opts.domainCode ?? ERROR_CODES.INFRA_ERROR;
    this.reasonCode = opts.reasonCode ?? 'acp_runtime_error';
    this.retryable = opts.retryable ?? false;
    this.rpcCode = opts.rpcCode ?? -32000;
    if (opts.details !== undefined) this.details = opts.details;
  }

  toRpcError(): { code: number; message: string; data: Record<string, unknown> } {
    return {
      code: this.rpcCode,
      message: this.message,
      data: {
        domainCode: this.domainCode,
        reasonCode: this.reasonCode,
        retryable: this.retryable,
        ...(this.details !== undefined ? this.details : {}),
      },
    };
  }
}

export class AcpChildSessionForbiddenError extends AcpRuntimeError {
  readonly sessionMethod: string;
  readonly targetSessionId: string;

  constructor(sessionMethod: string, targetSessionId: string) {
    super(`Refusing outbound ACP '${sessionMethod}' to child session '${targetSessionId}': child sessions are read-only for prompts/lifecycle mutations`, {
      domainCode: ERROR_CODES.POLICY_DENIED,
      reasonCode: 'child_session_write_forbidden',
      rpcCode: -32602,
      details: { sessionMethod, targetSessionId },
    });
    this.name = 'AcpChildSessionForbiddenError';
    this.sessionMethod = sessionMethod;
    this.targetSessionId = targetSessionId;
  }
}

export function makeUnsupportedCapabilityError(capability: string, method?: string): AcpRuntimeError {
  return new AcpRuntimeError(`ACP agent does not advertise capability '${capability}'${method ? ` for '${method}'` : ''}`, {
    domainCode: ERROR_CODES.UNSUPPORTED_CAPABILITY,
    reasonCode: 'unsupported_capability',
    rpcCode: -32601,
    details: { capability, ...(method !== undefined ? { method } : {}) },
  });
}

export function isMethodNotFoundError(err: unknown): boolean {
  if (err instanceof RequestError) return err.code === -32601;
  if (typeof err === 'object' && err !== null) {
    const c = (err as { code?: unknown; rpcCode?: unknown }).code ?? (err as { rpcCode?: unknown }).rpcCode;
    if (c === -32601) return true;
  }
  return /method not found/i.test(err instanceof Error ? err.message : String(err));
}

export function isInvalidParamsError(err: unknown): boolean {
  if (err instanceof RequestError) return err.code === -32602;
  return typeof err === 'object' && err !== null && (err as { code?: unknown }).code === -32602;
}

export function isRequestCancelledError(err: unknown): boolean {
  if (err instanceof RequestError) return err.code === -32800;
  return typeof err === 'object' && err !== null && (err as { code?: unknown }).code === -32800;
}

export function toAcpRuntimeError(err: unknown, fallbackDomainCode: string = ERROR_CODES.INFRA_ERROR, fallbackReason = 'acp_request_failed'): AcpRuntimeError {
  if (err instanceof AcpRuntimeError) return err;
  if (err instanceof RequestError) {
    const msg = redactErrText(err.message);
    return new AcpRuntimeError(msg, {
      domainCode: err.code === -32601 ? ERROR_CODES.UNSUPPORTED_CAPABILITY : err.code === -32602 ? ERROR_CODES.INVALID_INPUT : fallbackDomainCode,
      reasonCode: err.code === -32601 ? 'method_not_found' : err.code === -32602 ? 'invalid_params' : fallbackReason,
      rpcCode: err.code,
      ...(err.data !== undefined ? { details: { peerData: safePlainValue(err.data) } } : {}),
      retryable: false,
    });
  }
  const msg = err instanceof Error ? err.message : String(err);
  return new AcpRuntimeError(redactErrText(msg) || fallbackReason, {
    domainCode: fallbackDomainCode,
    reasonCode: fallbackReason,
    cause: err,
  });
}

function safePlainValue(v: unknown): unknown {
  try {
    return JSON.parse(JSON.stringify(v));
  } catch {
    return String(v).slice(0, 200);
  }
}

export function redactErrText(s: string): string {
  return s
    .replace(/sk-[A-Za-z0-9_-]{6,}/g, '<redacted>')
    .replace(/glpat-[A-Za-z0-9_-]{8,}/g, '<redacted>')
    .slice(0, 500);
}
