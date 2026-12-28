import { randomUUID, createHash } from 'node:crypto';
import { redactSecrets } from '@wb/policy/redact';
import type { ArtifactRef } from '@wb/contracts/evidence';
import { zodToToolJsonSchema } from './json-schema.js';
import {
  assertArgsWithinCallerScope,
  checkRequiredScopes,
  filterCatalogForRole,
  hasGrant,
  isToolPermittedForContext,
} from './scopes.js';
import {
  MAX_TOOL_NAME_LENGTH,
  TOOL_NAME_PATTERN,
  ToolGatewayError,
  normalizeToolResultLike,
  type ArtifactSink,
  type PolicyEvaluatorPort,
  type ProfileToolFilter,
  type ToolAuditRecord,
  type ToolCallContext,
  type ToolCallContextInput,
  type ToolCatalogItem,
  type ToolDef,
  type ToolResult,
  type ToolRole,
} from './types.js';

const DEFAULT_MAX_INLINE_BYTES = 32 * 1024;
const DEFAULT_PREVIEW_HEAD_BYTES = 2 * 1024;
const DEFAULT_PREVIEW_TAIL_BYTES = 1 * 1024;
const NAMESPACE_SEPARATORS = ['__', '.', '/'] as const;

interface RegisteredTool {
  def: ToolDef;
  catalogItem: ToolCatalogItem;
}

export interface ToolRegistryOptions {
  maxInlineBytes?: number;
  previewHeadBytes?: number;
  previewTailBytes?: number;
  defaultTimeoutMs?: number;
  artifactSink?: ArtifactSink;
  policyEngine?: PolicyEvaluatorPort;
  audit?: (record: ToolAuditRecord) => void;
  now?: () => number;
}

function isExplicitlyNamedInFilter(filter: ProfileToolFilter | undefined, name: string): boolean {
  if (!filter) return false;
  if (Array.isArray(filter)) return filter.includes(name);
  if (typeof filter === 'function') return false;
  const objFilter = filter as { allow?: readonly string[]; deny?: readonly string[] };
  const allow = objFilter.allow;
  if (objFilter.deny?.includes(name)) return false;
  return Array.isArray(allow) && allow.includes(name);
}

function nonTextBlocks(content: ToolResult['content']): ToolResult['content'] {
  return content.filter((b) => b.type !== 'text');
}

function utf8ByteLength(s: string): number {
  return Buffer.byteLength(s, 'utf8');
}

export class ToolRegistry {
  private readonly tools = new Map<string, RegisteredTool>();
  private cachedCatalog: ToolCatalogItem[] | null = null;
  private readonly maxInlineBytes: number;
  private readonly previewHeadBytes: number;
  private readonly previewTailBytes: number;
  private readonly defaultTimeoutMs: number;
  private readonly artifactSink?: ArtifactSink;
  private readonly policyEngine?: PolicyEvaluatorPort;
  private readonly auditFn?: (record: ToolAuditRecord) => void;
  private readonly nowFn: () => number;

  constructor(options: ToolRegistryOptions = {}) {
    this.maxInlineBytes = options.maxInlineBytes ?? DEFAULT_MAX_INLINE_BYTES;
    this.previewHeadBytes = options.previewHeadBytes ?? DEFAULT_PREVIEW_HEAD_BYTES;
    this.previewTailBytes = options.previewTailBytes ?? DEFAULT_PREVIEW_TAIL_BYTES;
    this.defaultTimeoutMs = options.defaultTimeoutMs ?? 60_000;
    if (options.artifactSink !== undefined) this.artifactSink = options.artifactSink;
    if (options.policyEngine !== undefined) this.policyEngine = options.policyEngine;
    if (options.audit !== undefined) this.auditFn = options.audit;
    this.nowFn = options.now ?? (() => Date.now());
  }

  register(def: ToolDef, opts: { override?: boolean } = {}): void {
    if (!def || typeof def !== 'object') {
      throw new ToolGatewayError('INVALID_INPUT', 'ToolDef must be an object', { reasonCode: 'invalid_tool_def' });
    }
    if (typeof def.name !== 'string' || def.name.length === 0 || def.name.length > MAX_TOOL_NAME_LENGTH || !TOOL_NAME_PATTERN.test(def.name)) {
      throw new ToolGatewayError('INVALID_INPUT', `tool name '${String(def.name)}' must be <=${MAX_TOOL_NAME_LENGTH} chars and match ${TOOL_NAME_PATTERN}`, {
        reasonCode: 'invalid_tool_name',
      });
    }
    if (typeof def.description !== 'string') {
      throw new ToolGatewayError('INVALID_INPUT', `tool '${def.name}' description must be a string`, { reasonCode: 'invalid_tool_description' });
    }
    if (!def.inputSchema || typeof (def.inputSchema as { safeParse?: unknown }).safeParse !== 'function') {
      throw new ToolGatewayError('INVALID_INPUT', `tool '${def.name}' inputSchema must be a Zod schema`, { reasonCode: 'invalid_input_schema' });
    }
    if (typeof def.handler !== 'function') {
      throw new ToolGatewayError('INVALID_INPUT', `tool '${def.name}' handler must be a function`, { reasonCode: 'invalid_handler' });
    }
    if (this.tools.has(def.name) && !opts.override) {
      throw new ToolGatewayError('IDEMPOTENCY_CONFLICT', `tool '${def.name}' is already registered`, { reasonCode: 'duplicate_tool_name' });
    }

    for (const existingName of this.tools.keys()) {
      if (existingName === def.name) continue;
      for (const sep of NAMESPACE_SEPARATORS) {
        if (def.name.startsWith(`${existingName}${sep}`) || existingName.startsWith(`${def.name}${sep}`)) {
          throw new ToolGatewayError('IDEMPOTENCY_CONFLICT', `tool name '${def.name}' has namespace prefix conflict with '${existingName}'`, {
            reasonCode: 'tool_prefix_conflict',
            details: { existingName },
          });
        }
      }
    }

    const requiredScopes = Array.isArray(def.requiredScopes) ? def.requiredScopes.filter((s) => typeof s === 'string' && s.length > 0) : [];
    if (requiredScopes.length !== (def.requiredScopes?.length ?? 0)) {
      throw new ToolGatewayError('INVALID_INPUT', `tool '${def.name}' requiredScopes must be non-empty strings`, { reasonCode: 'invalid_required_scopes' });
    }

    const parameters = zodToToolJsonSchema(def.inputSchema);

    const catalogItem: ToolCatalogItem = {
      name: def.name,
      description: def.description,
      inputSchema: parameters,
      parameters,
      requiredScopes: [...requiredScopes],
      destructive: def.destructive === true,
      ...(def.hidden !== undefined ? { hidden: def.hidden } : {}),
      ...(def.roles !== undefined ? { roles: [...def.roles] } : {}),
      annotations: {
        readOnlyHint: def.destructive !== true,
        destructiveHint: def.destructive === true,
      },
    };

    const normalizedDef: ToolDef = {
      ...def,
      requiredScopes: [...requiredScopes],
      destructive: def.destructive === true,
    };
    this.tools.set(def.name, { def: normalizedDef, catalogItem });
    this.cachedCatalog = null;
  }

  unregister(name: string): boolean {
    const removed = this.tools.delete(name);
    if (removed) this.cachedCatalog = null;
    return removed;
  }

  has(name: string): boolean {
    return this.tools.has(name);
  }

  get size(): number {
    return this.tools.size;
  }

  get(name: string): ToolDef | undefined {
    return this.tools.get(name)?.def;
  }

  private allCatalogItems(): ToolCatalogItem[] {
    if (!this.cachedCatalog) {
      this.cachedCatalog = [...this.tools.values()].map((r) => r.catalogItem);
    }
    return this.cachedCatalog;
  }

  list(): ToolCatalogItem[] {
    return this.listForRole(undefined, undefined);
  }

  listForRole(profileToolFilter?: ProfileToolFilter, role?: ToolRole): ToolCatalogItem[] {
    const filtered = filterCatalogForRole(this.allCatalogItems(), profileToolFilter, role);
    return filtered.map((item) => ({
      ...item,
      parameters: structuredClone(item.parameters),
      inputSchema: structuredClone(item.inputSchema),
      requiredScopes: [...item.requiredScopes],
      ...(item.roles ? { roles: [...item.roles] } : {}),
      annotations: { ...item.annotations },
    }));
  }

  async execute(name: string, rawArgs: unknown, ctxInput: ToolCallContextInput): Promise<ToolResult> {
    const startedAt = this.nowFn();
    const auditId = ctxInput.auditId ?? `ta_${randomUUID()}`;
    let auditToolName = name;

    const emitAudit = (outcome: ToolAuditRecord['outcome'], code?: string) => {
      if (!this.auditFn) return;
      try {
        this.auditFn({
          auditId,
          toolName: auditToolName,
          principalId: ctxInput.callerScope?.principalId ?? 'unknown',
          outcome,
          ...(code !== undefined ? { code } : {}),
          durationMs: Math.max(0, this.nowFn() - startedAt),
          at: this.nowFn(),
        });
      } catch {
        // Audit sink failures never break tool execution
      }
    };

    try {
      const reg = this.tools.get(name);
      if (!reg) {
        throw new ToolGatewayError('TOOL_NOT_FOUND', `tool '${name}' is not registered`, { reasonCode: 'tool_not_found' });
      }
      auditToolName = reg.def.name;

      const callerScope = ctxInput.callerScope;
      if (!callerScope || typeof callerScope !== 'object' || typeof callerScope.principalId !== 'string' || !Array.isArray(callerScope.scopes)) {
        throw new ToolGatewayError('FORBIDDEN', 'execute requires a host-injected callerScope with principalId and scopes', {
          reasonCode: 'caller_scope_required',
        });
      }

      const scopeCheck = checkRequiredScopes(callerScope, reg.def.requiredScopes);
      if (!scopeCheck.ok) {
        throw new ToolGatewayError('FORBIDDEN', `missing required scopes for tool '${name}': ${scopeCheck.missing.join(', ')}`, {
          reasonCode: 'insufficient_scope',
          details: { missingScopes: scopeCheck.missing },
        });
      }

      const perm = isToolPermittedForContext(reg.catalogItem, ctxInput);
      if (!perm.ok) {
        throw new ToolGatewayError('FORBIDDEN', `tool '${name}' is not permitted for this caller (${perm.reasonCode ?? 'filtered'})`, {
          reasonCode: perm.reasonCode ?? 'tool_forbidden',
        });
      }

      if (reg.def.hidden === true) {
        const explicitGrant = hasGrant(callerScope, `tool:${name}`);
        const explicitFilter =
          isExplicitlyNamedInFilter(ctxInput.toolFilter, name) || isExplicitlyNamedInFilter(ctxInput.bindingContext?.toolFilter, name);
        if (!explicitGrant && !explicitFilter) {
          throw new ToolGatewayError('FORBIDDEN', `hidden tool '${name}' requires explicit scope grant 'tool:${name}'`, {
            reasonCode: 'hidden_tool_requires_grant',
          });
        }
      }

      const parsed = reg.def.inputSchema.safeParse(rawArgs ?? {});
      if (!parsed.success) {
        const issues = parsed.error.issues.slice(0, 10).map((i) => ({ path: i.path.join('.'), message: i.message }));
        throw new ToolGatewayError('INVALID_INPUT', `invalid arguments for tool '${name}': ${parsed.error.issues[0]?.message ?? 'schema mismatch'}`, {
          reasonCode: 'tool_args_schema_invalid',
          details: { issues },
        });
      }

      const timeoutMs = ctxInput.timeoutMs ?? reg.def.timeoutMs ?? this.defaultTimeoutMs;

      const controller = new AbortController();
      const signalSources: AbortSignal[] = [controller.signal];
      if (ctxInput.signal) signalSources.push(ctxInput.signal);
      const combinedSignal = signalSources.length > 1 ? AbortSignal.any(signalSources) : controller.signal;

      let timeoutTriggered = false;
      let timeoutTimer: ReturnType<typeof setTimeout> | undefined;
      if (timeoutMs && timeoutMs > 0) {
        timeoutTimer = setTimeout(() => {
          timeoutTriggered = true;
          controller.abort(new Error(`tool timeout after ${timeoutMs}ms`));
        }, timeoutMs);
        timeoutTimer.unref?.();
      }

      const ctx: ToolCallContext = {
        callerScope,
        signal: combinedSignal,
        reportProgress: (textOrData) => {
          if (combinedSignal.aborted || !ctxInput.reportProgress) return;
          try {
            void Promise.resolve(ctxInput.reportProgress(textOrData)).catch(() => {});
          } catch {
            // Ignore progress callback errors
          }
        },
        auditId,
        now: ctxInput.now ?? (() => Date.now()),
        ...(ctxInput.bindingContext !== undefined ? { bindingContext: ctxInput.bindingContext } : {}),
        ...(ctxInput.toolFilter !== undefined ? { toolFilter: ctxInput.toolFilter } : {}),
        ...(ctxInput.role !== undefined ? { role: ctxInput.role } : {}),
      };

      try {
        if (combinedSignal.aborted) {
          throw new ToolGatewayError('CANCELLED', `tool '${name}' aborted before handler execution`, { reasonCode: 'aborted_before_start' });
        }

        assertArgsWithinCallerScope(parsed.data, ctx);

        if (this.policyEngine) {
          const decision = this.policyEngine.evaluate({
            toolKind: reg.def.toolKind ?? (reg.def.destructive ? 'write' : 'read'),
            toolName: reg.def.name,
            input: (parsed.data && typeof parsed.data === 'object' ? (parsed.data as Record<string, unknown>) : {}),
            callerScope,
            autonomyProfile: 'A2',
            ...(ctx.bindingContext?.workspaceRoot !== undefined ? { worktreeRoot: ctx.bindingContext.workspaceRoot } : {}),
            ...(ctx.bindingContext?.taskId !== undefined ? { taskId: ctx.bindingContext.taskId } : {}),
            ...(ctx.bindingContext?.bindingId !== undefined ? { bindingId: ctx.bindingContext.bindingId } : {}),
          });
          if (decision.decision !== 'allow') {
            throw new ToolGatewayError('FORBIDDEN', `policy denied tool '${name}': ${decision.matchedSummary}`, {
              reasonCode: decision.reasonCode,
            });
          }
        }

        const handlerPromise = Promise.resolve().then(() => reg.def.handler(parsed.data, ctx));
        handlerPromise.catch(() => {});

        const rawResult = await this.raceWithAbort(handlerPromise, combinedSignal, () => timeoutTriggered, name);
        const result = normalizeToolResultLike(rawResult);
        const finalized = await this.finalizeLargeResult(result, reg.def);
        emitAudit(finalized.isError ? 'error' : 'ok', finalized.isError ? 'tool_is_error' : undefined);
        return finalized;
      } finally {
        if (timeoutTimer) clearTimeout(timeoutTimer);
      }
    } catch (err) {
      if (err instanceof ToolGatewayError) {
        emitAudit(err.code === 'CANCELLED' || err.code === 'TIMEOUT' ? 'cancelled' : err.code === 'FORBIDDEN' ? 'denied' : 'error', err.code);
        throw err;
      }
      const safeMsg = String(redactSecrets(err instanceof Error ? err.message : String(err))).slice(0, 500);
      emitAudit('error', 'INTERNAL_ERROR');
      return {
        content: [{ type: 'text', text: `Tool '${name}' failed: ${safeMsg}` }],
        isError: true,
        details: { code: 'INTERNAL_ERROR', error: safeMsg },
      };
    }
  }

  private async raceWithAbort<T>(promise: Promise<T>, signal: AbortSignal, isTimeout: () => boolean, toolName: string): Promise<T> {
    if (signal.aborted) {
      throw new ToolGatewayError(isTimeout() ? 'TIMEOUT' : 'CANCELLED', `tool '${toolName}' cancelled`, { reasonCode: isTimeout() ? 'tool_timeout' : 'tool_aborted' });
    }
    let onAbort: (() => void) | undefined;
    const abortPromise = new Promise<never>((_resolve, reject) => {
      onAbort = () => {
        reject(new ToolGatewayError(isTimeout() ? 'TIMEOUT' : 'CANCELLED', `tool '${toolName}' ${isTimeout() ? 'timed out' : 'aborted'}`, {
          reasonCode: isTimeout() ? 'tool_timeout' : 'tool_aborted',
        }));
      };
      signal.addEventListener('abort', onAbort, { once: true });
    });
    try {
      return await Promise.race([promise, abortPromise]);
    } finally {
      if (onAbort) signal.removeEventListener('abort', onAbort);
    }
  }

  private async finalizeLargeResult(result: ToolResult, def: ToolDef): Promise<ToolResult> {
    const limit = def.maxInlineBytes ?? this.maxInlineBytes;
    const textParts = result.content.filter((b): b is Extract<ToolResult['content'][number], { type: 'text' }> => b.type === 'text').map((b) => b.text);
    if (textParts.length === 0) return result;
    const fullText = textParts.join('\n');
    const totalBytes = utf8ByteLength(fullText);
    if (totalBytes <= limit) return result;

    const computedSha = createHash('sha256').update(fullText, 'utf8').digest('hex');
    const buf = Buffer.from(fullText, 'utf8');
    const head = buf.subarray(0, Math.min(this.previewHeadBytes, Math.max(256, Math.floor(limit / 3)))).toString('utf8');
    const tail = buf.subarray(Math.max(0, buf.length - this.previewTailBytes)).toString('utf8');
    const omittedBytes = Math.max(0, totalBytes - utf8ByteLength(head) - utf8ByteLength(tail));

    let sha = computedSha;
    let artifactRef: ArtifactRef | undefined;
    let storedExternally = false;
    let sinkError: string | undefined;

    if (this.artifactSink) {
      try {
        const put = await this.artifactSink.putText(fullText, { mimeType: 'text/plain; charset=utf-8' });
        sha = put.sha256 || computedSha;
        const sizeBytes = put.sizeBytes ?? put.bytes ?? totalBytes;
        artifactRef = {
          sha256: sha,
          sizeBytes,
          mediaType: 'text/plain',
          kind: 'tool_output',
          preview: head.slice(0, 1000),
        };
        storedExternally = true;
      } catch (err) {
        sinkError = String(redactSecrets(err instanceof Error ? err.message : String(err))).slice(0, 200);
      }
    }

    const locationInfo = storedExternally
      ? `full output stored in CAS artifact sha256:${sha} (read via wb://artifact/${sha})`
      : `full output not persisted to CAS${sinkError ? ` (artifact sink error: ${sinkError})` : ' (no artifactSink configured)'}; sha256:${sha}`;

    const summaryText = `${head}\n\n[... output truncated: ${omittedBytes} of ${totalBytes} bytes omitted; ${locationInfo} ...]\n\n${tail}`;
    const otherBlocks = nonTextBlocks(result.content);
    const prevDetails = result.details && typeof result.details === 'object' && !Array.isArray(result.details) ? (result.details as Record<string, unknown>) : {};

    return {
      ...result,
      content: [{ type: 'text', text: summaryText }, ...otherBlocks],
      truncated: true,
      sha256: sha,
      ...(artifactRef ? { artifacts: [...(result.artifacts ?? []), artifactRef] } : {}),
      details: {
        ...prevDetails,
        truncated: true,
        sha256: sha,
        fullSizeBytes: totalBytes,
        returnedBytes: utf8ByteLength(summaryText),
        storedInArtifact: storedExternally,
        ...(artifactRef ? { artifact: artifactRef } : {}),
      },
    };
  }
}

export function createToolRegistry(options: ToolRegistryOptions = {}): ToolRegistry {
  return new ToolRegistry(options);
}
