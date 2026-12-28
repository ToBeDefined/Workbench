import { z, type ZodType } from 'zod';
import type { CallerScope, PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import type { ArtifactRef } from '@wb/contracts/evidence';

export const TOOL_ROLES = ['writer', 'scout', 'planner', 'critic', 'verifier', 'test_author'] as const;
export const ToolRoleSchema = z.enum(TOOL_ROLES);
export type ToolRole = z.infer<typeof ToolRoleSchema>;

export const MAX_TOOL_NAME_LENGTH = 64;
export const TOOL_NAME_PATTERN = /^[A-Za-z][A-Za-z0-9_./-]*$/;

export type ToolContentBlock =
  | { type: 'text'; text: string }
  | { type: 'image'; data: string; mimeType: string }
  | { type: 'audio'; data: string; mimeType: string }
  | { type: 'resource'; uri: string; text?: string; mimeType?: string; artifact?: ArtifactRef };

export interface ToolResult {
  content: ToolContentBlock[];
  isError?: boolean;
  details?: unknown;
  structuredContent?: Record<string, unknown>;
  artifacts?: ArtifactRef[];
  truncated?: boolean;
  sha256?: string;
}

export type ToolResultLike = ToolResult | string | { text: string; isError?: boolean };

export interface ToolCallContext {
  callerScope: CallerScope & { grants?: readonly string[] };
  signal: AbortSignal;
  reportProgress(textOrData: string | Record<string, unknown>): void;
  auditId: string;
  now(): number;
  bindingContext?: ToolBindingContext;
  toolFilter?: ProfileToolFilter;
  role?: ToolRole;
}

export interface ToolCallContextInput {
  callerScope: CallerScope & { grants?: readonly string[] };
  signal?: AbortSignal;
  reportProgress?(textOrData: string | Record<string, unknown>): void | Promise<void>;
  auditId?: string;
  now?(): number;
  bindingContext?: ToolBindingContext;
  toolFilter?: ProfileToolFilter;
  role?: ToolRole;
  timeoutMs?: number;
}

export type ProfileToolFilter =
  | readonly string[]
  | ((entry: ToolCatalogItem) => boolean)
  | {
      allow?: readonly string[];
      deny?: readonly string[];
    };

export interface ToolBindingContext {
  taskId?: string;
  threadId?: string;
  bindingId?: string;
  sessionId?: string;
  workspaceRoot?: string;
  allowedTaskIds?: readonly string[];
  allowedThreadIds?: readonly string[];
  role?: ToolRole;
  toolFilter?: ProfileToolFilter;
}

export interface ToolDef<A = any> {
  name: string;
  description: string;
  inputSchema: ZodType<A>;
  requiredScopes: string[];
  destructive: boolean;
  handler(args: A, ctx: ToolCallContext): Promise<ToolResultLike>;
  roles?: readonly ToolRole[];
  hidden?: boolean;
  toolKind?: string;
  timeoutMs?: number;
  maxInlineBytes?: number;
}

export interface ToolCatalogItem {
  name: string;
  description: string;
  inputSchema: Record<string, unknown>;
  parameters: Record<string, unknown>;
  requiredScopes: string[];
  destructive: boolean;
  hidden?: boolean;
  roles?: ToolRole[];
  annotations: {
    title?: string;
    readOnlyHint: boolean;
    destructiveHint: boolean;
  };
}

export interface ArtifactPutResult {
  sha256: string;
  sizeBytes?: number;
  bytes?: number;
  relPath?: string;
}

export interface ArtifactSink {
  putText(text: string, opts?: { mimeType?: string }): Promise<ArtifactPutResult> | ArtifactPutResult;
}

export interface PolicyEvaluatorPort {
  evaluate(request: PolicyRequest): PolicyDecision;
}

export interface ToolAuditRecord {
  auditId: string;
  toolName: string;
  principalId: string;
  outcome: 'ok' | 'error' | 'denied' | 'cancelled';
  code?: string;
  durationMs: number;
  at: number;
}

export type ToolGatewayErrorCode =
  | 'FORBIDDEN'
  | 'INVALID_INPUT'
  | 'INVALID_PARAMS'
  | 'TOOL_NOT_FOUND'
  | 'CANCELLED'
  | 'TIMEOUT'
  | 'INTERNAL_ERROR'
  | 'IDEMPOTENCY_CONFLICT';

const DOMAIN_CODE_MAP: Record<ToolGatewayErrorCode, string> = {
  FORBIDDEN: 'POLICY_DENIED',
  INVALID_INPUT: 'INVALID_INPUT',
  INVALID_PARAMS: 'INVALID_PARAMS',
  TOOL_NOT_FOUND: 'NOT_FOUND',
  CANCELLED: 'CANCELLED',
  TIMEOUT: 'TIMEOUT',
  INTERNAL_ERROR: 'INTERNAL_ERROR',
  IDEMPOTENCY_CONFLICT: 'IDEMPOTENCY_CONFLICT',
};

export class ToolGatewayError extends Error {
  readonly code: ToolGatewayErrorCode;
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly details?: Record<string, unknown>;
  readonly retryable: boolean;

  constructor(code: ToolGatewayErrorCode, message: string, opts: { reasonCode?: string; details?: Record<string, unknown>; retryable?: boolean } = {}) {
    super(message);
    this.name = 'ToolGatewayError';
    this.code = code;
    this.domainCode = DOMAIN_CODE_MAP[code];
    this.reasonCode = opts.reasonCode ?? code.toLowerCase();
    this.retryable = opts.retryable ?? false;
    if (opts.details !== undefined) this.details = opts.details;
  }

  toRpcError(): { code: number; message: string; data: { domainCode: string; reasonCode: string; retryable: boolean; gatewayCode: string; details?: Record<string, unknown> } } {
    const rpcCode = this.code === 'INVALID_INPUT' || this.code === 'INVALID_PARAMS' ? -32602 : this.code === 'TOOL_NOT_FOUND' ? -32601 : -32000;
    return {
      code: rpcCode,
      message: this.message,
      data: {
        domainCode: this.domainCode,
        reasonCode: this.reasonCode,
        retryable: this.retryable,
        gatewayCode: this.code,
        ...(this.details !== undefined ? { details: this.details } : {}),
      },
    };
  }
}

export function normalizeToolResultLike(raw: ToolResultLike): ToolResult {
  if (typeof raw === 'string') {
    return { content: [{ type: 'text', text: raw }] };
  }
  if (raw && typeof raw === 'object' && 'content' in raw && Array.isArray(raw.content)) {
    return raw;
  }
  if (raw && typeof raw === 'object' && 'text' in raw && typeof raw.text === 'string') {
    return { content: [{ type: 'text', text: raw.text }], ...('isError' in raw && typeof raw.isError === 'boolean' ? { isError: raw.isError } : {}) };
  }
  return { content: [{ type: 'text', text: JSON.stringify(raw) }], isError: true };
}
