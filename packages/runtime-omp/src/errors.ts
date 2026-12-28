import type { DomainError, ErrorCode } from '@wb/contracts/errors';

export interface OmpRpcErrorOptions {
  reasonCode: string;
  message: string;
  domainCode?: ErrorCode;
  retryable?: boolean;
  details?: Record<string, unknown>;
  stderrTail?: string;
  cause?: unknown;
}

export class OmpRpcError extends Error {
  readonly domainCode: ErrorCode;
  readonly code: ErrorCode;
  readonly reasonCode: string;
  readonly retryable: boolean;
  readonly details?: Record<string, unknown>;
  readonly stderrTail?: string;

  constructor(options: OmpRpcErrorOptions) {
    super(options.message, options.cause !== undefined ? { cause: options.cause } : undefined);
    this.name = 'OmpRpcError';
    this.domainCode = options.domainCode ?? 'INFRA_ERROR';
    this.code = this.domainCode;
    this.reasonCode = options.reasonCode;
    this.retryable = options.retryable ?? false;
    if (options.details !== undefined) this.details = options.details;
    if (options.stderrTail !== undefined) this.stderrTail = options.stderrTail;
  }

  toDomainError(): DomainError {
    return {
      code: this.domainCode,
      message: this.message,
      reasonCode: this.reasonCode,
      retryable: this.retryable,
      ...(this.details !== undefined ? { details: this.details } : {}),
    };
  }
}

export class OmpModelRestoreError extends OmpRpcError {
  constructor(input: { exitCode: number | null; signal?: string | null; stderrTail: string }) {
    super({
      domainCode: 'INFRA_ERROR',
      reasonCode: 'model_restore_failed',
      retryable: false,
      message: `ModelRestore failed: omp exited during startup before RPC session became ready (exitCode=${String(input.exitCode)}, signal=${String(input.signal ?? null)}). ${input.stderrTail.slice(-400)}`.trim(),
      stderrTail: input.stderrTail,
      details: {
        exitCode: input.exitCode,
        signal: input.signal ?? null,
        stderrTail: input.stderrTail,
        phase: 'startup',
      },
    });
    this.name = 'OmpModelRestoreError';
  }
}

export function frameTooLargeError(byteLength: number, maxFrameBytes: number): OmpRpcError {
  return new OmpRpcError({
    domainCode: 'FRAME_TOO_LARGE',
    reasonCode: 'frame_too_large',
    retryable: false,
    message: `Serialized frame is ${byteLength} bytes, exceeding maxFrameBytes (${maxFrameBytes}). Send large content via an artifact reference or wb:// host URI (paged read) instead of inline base64.`,
    details: {
      byteLength,
      maxFrameBytes,
      hint: 'Use artifact refs or wb:// URI reads instead of sending large base64 payloads in a single frame.',
    },
  });
}

export function chunkSequenceError(reasonCode: string, message: string, details?: Record<string, unknown>): OmpRpcError {
  return new OmpRpcError({
    domainCode: 'INFRA_ERROR',
    reasonCode,
    retryable: false,
    message,
    ...(details !== undefined ? { details } : {}),
  });
}

export function isOmpRpcError(err: unknown): err is OmpRpcError {
  return err instanceof OmpRpcError;
}

export function toOmpRpcError(err: unknown, fallbackReason = 'internal_client_error'): OmpRpcError {
  if (err instanceof OmpRpcError) return err;
  if (err instanceof Error) {
    return new OmpRpcError({
      domainCode: 'INTERNAL_ERROR',
      reasonCode: fallbackReason,
      retryable: false,
      message: err.message,
      cause: err,
    });
  }
  return new OmpRpcError({
    domainCode: 'INTERNAL_ERROR',
    reasonCode: fallbackReason,
    retryable: false,
    message: String(err),
  });
}
