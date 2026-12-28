import { redactSecrets } from '@wb/policy/redact';
import type { CallerScope } from '@wb/contracts/policy';
import { ToolGatewayError, type ProfileToolFilter, type ToolCallContextInput, type ToolCatalogItem, type ToolResult, type ToolRole } from './types.js';
import type { ToolRegistry } from './registry.js';
import type { HostUriResultLike, UriRouter } from './uri-router.js';

export interface OmpHostToolDefinition {
  name: string;
  label?: string;
  description: string;
  parameters: Record<string, unknown>;
  hidden?: boolean;
  loadMode?: 'essential' | 'discoverable';
  readsSkillUris?: boolean;
}

export interface OmpHostUriSchemeDefinition {
  scheme: string;
  description?: string;
  writable?: boolean;
  immutable?: boolean;
}

export type OmpHostToolContentBlock =
  | { type: 'text'; text: string }
  | { type: 'image'; data: string; mimeType: string }
  | { type: 'audio'; data: string; mimeType: string };

export interface OmpHostToolResultPayload {
  content: OmpHostToolContentBlock[];
  details?: unknown;
  isError?: boolean;
  useless?: boolean;
  noop?: boolean;
  providerMetadata?: Record<string, unknown>;
}

export interface OmpHostToolCallInput {
  id: string;
  toolCallId: string;
  toolName: string;
  arguments: Record<string, unknown>;
}

export interface OmpHostToolCallContext {
  signal: AbortSignal;
  bindingId: string;
  toolCallId?: string;
  callerScope?: CallerScope;
  onUpdate?: (partial: OmpHostToolResultPayload) => void;
}

export interface OmpHostUriReadContext {
  signal: AbortSignal;
  bindingId: string;
  operation: 'read' | 'write';
  content?: string;
  callerScope?: CallerScope;
}

export interface OmpRpcHostToolBridge {
  listDefinitions(): OmpHostToolDefinition[];
  listUriSchemes(): OmpHostUriSchemeDefinition[];
  call(input: OmpHostToolCallInput, ctx: OmpHostToolCallContext): Promise<OmpHostToolResultPayload>;
  readUri(url: string, ctx: OmpHostUriReadContext): Promise<HostUriResultLike>;
  activeCallCount?(): number;
  cancel?(id: string): void;
  writeUri?(url: string, content: string, ctx: OmpHostUriReadContext): Promise<HostUriResultLike>;
  cancelUri?(id: string): void;
}

export interface HostToolBindingContext {
  bindingId: string;
  callerScope: CallerScope & { grants?: readonly string[] };
  taskId?: string;
  threadId?: string;
  workspaceRoot?: string;
  role?: ToolRole;
  sessionId?: string;
  toolFilter?: ProfileToolFilter;
}

export interface CreateOmpHostBridgeOptions {
  registry: ToolRegistry;
  uriRouter: UriRouter;
  bindingContext: HostToolBindingContext;
  toolFilter?: ProfileToolFilter;
  progressThrottleMs?: number;
}

interface InFlightToolCall {
  id: string;
  toolCallId: string;
  controller: AbortController;
  aborted: boolean;
  done: boolean;
  lastFlushAt: number;
  pendingUpdate: OmpHostToolResultPayload | null;
  timer: ReturnType<typeof setTimeout> | null;
  flushNow: () => void;
}

function toHostToolBlocks(result: ToolResult): OmpHostToolContentBlock[] {
  const blocks: OmpHostToolContentBlock[] = [];
  for (const b of result.content) {
    if (b.type === 'text') blocks.push({ type: 'text', text: b.text });
    else if (b.type === 'image' || b.type === 'audio') blocks.push({ type: b.type, data: b.data, mimeType: b.mimeType });
    else if (b.type === 'resource') blocks.push({ type: 'text', text: b.text ?? b.uri });
  }
  if (blocks.length === 0) blocks.push({ type: 'text', text: '' });
  return blocks;
}

function normalizeProgressPayload(textOrData: string | Record<string, unknown>): OmpHostToolResultPayload {
  const text = typeof textOrData === 'string' ? textOrData : (typeof textOrData.text === 'string' ? String(textOrData.text) : JSON.stringify(textOrData));
  const clean = String(redactSecrets(text)).slice(0, 8_000);
  return { content: [{ type: 'text', text: clean }] };
}

export function createOmpHostToolBridge(options: CreateOmpHostBridgeOptions): OmpRpcHostToolBridge {
  const { registry, uriRouter, bindingContext } = options;
  const throttleMs = options.progressThrottleMs ?? 100;
  const inFlight = new Map<string, InFlightToolCall>();
  let staticCatalog: OmpHostToolDefinition[] | null = null;

  // Compute static handshake tool catalog once (frozen per session handshake)
  staticCatalog = registry.listForRole(bindingContext.toolFilter ?? options.toolFilter, bindingContext.role).map((item: ToolCatalogItem) => ({
    name: item.name,
    description: item.description,
    parameters: structuredClone(item.parameters),
    loadMode: 'essential',
    ...(item.hidden !== undefined ? { hidden: item.hidden } : {}),
  }));

  const effectiveToolFilter = bindingContext.toolFilter ?? options.toolFilter;

  const cancelInFlight = (idOrToolCallId: string) => {
    for (const entry of inFlight.values()) {
      if (entry.id === idOrToolCallId || entry.toolCallId === idOrToolCallId) {
        entry.aborted = true;
        entry.pendingUpdate = null;
        if (entry.timer) { clearTimeout(entry.timer); entry.timer = null; }
        try { entry.controller.abort(new Error('host_tool_cancel')); } catch {}
      }
    }
  };

  const bridge: OmpRpcHostToolBridge = {
    listDefinitions(): OmpHostToolDefinition[] {
      // Return frozen handshake snapshot (deep-cloned parameters so model/host mutations cannot corrupt catalog)
      return (staticCatalog ?? []).map((d) => ({ ...d, parameters: structuredClone(d.parameters) }));
    },

    listUriSchemes(): OmpHostUriSchemeDefinition[] {
      return uriRouter.listSchemes().map((s) => ({ scheme: s.scheme, ...(s.description !== undefined ? { description: s.description } : {}), writable: s.writable, ...(s.immutable !== undefined ? { immutable: s.immutable } : {}) }));
    },

    async call(input: OmpHostToolCallInput, ctx: OmpHostToolCallContext): Promise<OmpHostToolResultPayload> {
      const controller = new AbortController();
      const entry: InFlightToolCall = {
        id: input.id,
        toolCallId: input.toolCallId,
        controller,
        aborted: ctx.signal?.aborted === true,
        done: false,
        lastFlushAt: 0,
        pendingUpdate: null,
        timer: null,
        flushNow: () => {},
      };

      if (ctx.signal) {
        if (ctx.signal.aborted) entry.aborted = true;
        else ctx.signal.addEventListener('abort', () => {
          entry.aborted = true;
          entry.pendingUpdate = null;
          if (entry.timer) { clearTimeout(entry.timer); entry.timer = null; }
          try { controller.abort(); } catch {}
        }, { once: true });
      }

      const emitProgress = (payload: OmpHostToolResultPayload) => {
        if (entry.aborted || entry.done || !ctx.onUpdate) return;
        try { ctx.onUpdate(payload); } catch {}
      };

      entry.flushNow = () => {
        if (entry.timer) { clearTimeout(entry.timer); entry.timer = null; }
        if (entry.aborted || entry.done || !entry.pendingUpdate) return;
        const p = entry.pendingUpdate;
        entry.pendingUpdate = null;
        entry.lastFlushAt = Date.now();
        emitProgress(p);
      };

      const reportProgress = (textOrData: string | Record<string, unknown>) => {
        if (entry.aborted || entry.done) return;
        const payload = normalizeProgressPayload(textOrData);
        const elapsed = Date.now() - entry.lastFlushAt;
        if (entry.lastFlushAt === 0 || elapsed >= throttleMs) {
          if (entry.timer) { clearTimeout(entry.timer); entry.timer = null; }
          entry.pendingUpdate = null;
          entry.lastFlushAt = Date.now();
          emitProgress(payload);
        } else {
          entry.pendingUpdate = payload;
          if (!entry.timer) {
            const delay = Math.max(1, throttleMs - elapsed);
            entry.timer = setTimeout(() => {
              entry.timer = null;
              entry.flushNow();
            }, delay);
            entry.timer.unref?.();
          }
        }
      };

      if (input.id) inFlight.set(input.id, entry);

      try {
        if (entry.aborted || controller.signal.aborted) {
          return { content: [{ type: 'text', text: 'Tool call cancelled before start' }], isError: true, details: { cancelled: true } };
        }

        const execCtx: ToolCallContextInput = {
          // callerScope is ALWAYS fixed from host bindingContext (never from model arguments or ctx override)
          callerScope: bindingContext.callerScope,
          signal: controller.signal,
          reportProgress,
          bindingContext: {
            ...(bindingContext.taskId !== undefined ? { taskId: bindingContext.taskId } : {}),
            ...(bindingContext.threadId !== undefined ? { threadId: bindingContext.threadId } : {}),
            bindingId: bindingContext.bindingId,
            ...(bindingContext.workspaceRoot !== undefined ? { workspaceRoot: bindingContext.workspaceRoot } : {}),
            ...(bindingContext.sessionId !== undefined ? { sessionId: bindingContext.sessionId } : {}),
            ...(bindingContext.role !== undefined ? { role: bindingContext.role } : {}),
            ...(effectiveToolFilter !== undefined ? { toolFilter: effectiveToolFilter } : {}),
          },
          ...(bindingContext.role !== undefined ? { role: bindingContext.role } : {}),
          ...(effectiveToolFilter !== undefined ? { toolFilter: effectiveToolFilter } : {}),
          auditId: `htc_${input.id}`,
        };

        const result = await registry.execute(input.toolName, input.arguments, execCtx);

        // Flush trailing throttled progress BEFORE returning final result (so host_tool_update precedes host_tool_result).
        entry.done = true;
        if (entry.aborted || controller.signal.aborted) {
          return { content: [{ type: 'text', text: 'Tool call cancelled' }], isError: true, details: { cancelled: true } };
        }
        if (entry.pendingUpdate) {
          entry.done = false; // allow flushNow to emit
          entry.flushNow();
          entry.done = true;
        }

        const out: OmpHostToolResultPayload = {
          content: toHostToolBlocks(result),
          isError: result.isError === true,
        };
        if (result.details !== undefined || result.artifacts !== undefined || result.sha256 !== undefined) {
          out.details = redactSecrets({
            ...(result.details && typeof result.details === 'object' && !Array.isArray(result.details) ? result.details as Record<string, unknown> : (result.details !== undefined ? { value: result.details } : {})),
            ...(result.artifacts !== undefined ? { artifacts: result.artifacts } : {}),
            ...(result.sha256 !== undefined ? { sha256: result.sha256 } : {}),
            ...(result.truncated !== undefined ? { truncated: result.truncated } : {}),
          });
        }
        return out;
      } catch (err) {
        entry.done = true;
        if (err instanceof ToolGatewayError) {
          return {
            content: [{ type: 'text', text: String(redactSecrets(err.message)).slice(0, 1_500) }],
            isError: true,
            details: { code: err.code, domainCode: err.domainCode, reasonCode: err.reasonCode },
          };
        }
        return {
          content: [{ type: 'text', text: String(redactSecrets(err instanceof Error ? err.message : String(err))).slice(0, 1_000) }],
          isError: true,
          details: { code: 'INTERNAL_ERROR' },
        };
      } finally {
        if (entry.timer) { clearTimeout(entry.timer); entry.timer = null; }
        entry.done = true;
        entry.pendingUpdate = null;
        if (inFlight.get(input.id) === entry) inFlight.delete(input.id);
      }
    },

    async readUri(url: string, ctx: OmpHostUriReadContext) {
      const callerScope = bindingContext.callerScope;
      return uriRouter.read(url, {
        signal: ctx.signal,
        ...(callerScope !== undefined ? { callerScope } : {}),
        bindingId: bindingContext.bindingId ?? ctx.bindingId,
      });
    },

    async writeUri(url: string, content: string, ctx: OmpHostUriReadContext) {
      const callerScope = bindingContext.callerScope;
      return uriRouter.write(url, content, {
        signal: ctx.signal,
        ...(callerScope !== undefined ? { callerScope } : {}),
        bindingId: bindingContext.bindingId ?? ctx.bindingId,
      });
    },

    activeCallCount(): number {
      return inFlight.size;
    },

    cancel(id: string): void {
      cancelInFlight(id);
    },

    cancelUri(_id: string): void {
      // URI requests carry their own AbortSignal from HostCallRouter; signal abort handles cancellation.
    },
  };

  return bridge;
}
