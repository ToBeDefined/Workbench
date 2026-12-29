import { z, type ZodType } from 'zod';
import type { CapabilityToolSpec } from '@wb/contracts/capability';
import type { RiskClass } from '@wb/contracts/policy';
import { MAX_TOOL_NAME_LENGTH, TOOL_NAME_PATTERN, type ToolCallContext, type ToolRole } from '@wb/tool-gateway/types';
import type { ScopeContainer } from './scope.js';

export interface PackLogger {
  info(message: string, meta?: Record<string, unknown>): void;
  warn(message: string, meta?: Record<string, unknown>): void;
  error(message: string, meta?: Record<string, unknown>): void;
  debug?(message: string, meta?: Record<string, unknown>): void;
}

export interface ScopedStorageFacade {
  get(key: string): unknown;
  set(key: string, value: unknown): void;
  delete(key: string): void;
}

export type PackToolHandler = (args: unknown, ctx: ToolCallContext) => unknown | Promise<unknown>;

export interface PackToolRegistration {
  name: string;
  description?: string | undefined;
  inputSchema?: ZodType | Record<string, unknown> | undefined;
  handler?: PackToolHandler | undefined;
  requiredScopes?: string[] | undefined;
  requiredScope?: string | undefined;
  riskClass?: RiskClass | undefined;
  roles?: readonly ToolRole[] | undefined;
}

export type RegisterToolsInput = ReadonlyArray<PackToolRegistration | CapabilityToolSpec>;

export interface PackJobsFacade {
  enqueue(kind: string, spec: unknown): Promise<unknown>;
  setTimeout(fn: () => void, ms: number): ReturnType<typeof setTimeout>;
  setInterval(fn: () => void, ms: number): ReturnType<typeof setInterval>;
  clearTimeout(handle: ReturnType<typeof setTimeout>): void;
  clearInterval(handle: ReturnType<typeof setInterval>): void;
}

export interface PackEventsFacade {
  subscribe(eventType: string, handler: (event: unknown) => void | Promise<void>): () => void;
}

export interface PackContext {
  readonly logger: PackLogger;
  readonly scopedStorage: ScopedStorageFacade;
  readonly registerTools: (tools: RegisterToolsInput) => string[];
  readonly jobs: PackJobsFacade;
  readonly events: PackEventsFacade;
  readonly config: () => Record<string, unknown>;
}

export class ToolNamespaceError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.name = 'ToolNamespaceError';
    this.code = code;
  }
}

export interface NormalizedPackTool {
  fullName: string;
  description: string;
  zodSchema: ZodType;
  requiredScopes: string[];
  roles?: readonly ToolRole[] | undefined;
  userHandler?: PackToolHandler | undefined;
}

export interface PackContextDeps {
  packId: string;
  allowedNamespaces: readonly string[];
  scope: ScopeContainer;
  storage: Map<string, unknown>;
  configData: Record<string, unknown>;
  configSchema?: ZodType | undefined;
  logger?: PackLogger | undefined;
  reservedToolNames?: () => ReadonlySet<string>;
  isToolRegistered?: ((name: string) => boolean) | undefined;
  registerToolInGateway: (packId: string, tool: NormalizedPackTool) => string;
  unregisterToolInGateway?: ((name: string) => void) | undefined;
  enqueueJob?: ((kind: string, spec: unknown) => Promise<unknown>) | undefined;
  subscribeEvent: (packId: string, eventType: string, handler: (event: unknown) => void | Promise<void>) => () => void;
}

const SECRET_CONFIG_KEY_RE = /token|secret|password|passwd|api_?key|cookie|credential|private_?key|session_?token/i;

export function stripSecretConfigFields(value: unknown, depth = 0): unknown {
  if (depth > 8 || value === null || value === undefined) return value;
  if (Array.isArray(value)) return value.map((v) => stripSecretConfigFields(v, depth + 1));
  if (typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      if (SECRET_CONFIG_KEY_RE.test(k)) continue;
      out[k] = stripSecretConfigFields(v, depth + 1);
    }
    return out;
  }
  if (typeof value === 'string') return value;
  if (typeof value === 'number' || typeof value === 'boolean') return value;
  return String(value);
}

function cloneNonSecretConfig(data: Record<string, unknown>): Record<string, unknown> {
  const stripped = stripSecretConfigFields(data) as Record<string, unknown>;
  return structuredClone(stripped ?? {});
}

export function defaultPackShortId(manifestId: string): string {
  const short = manifestId.replace(/[^a-zA-Z0-9_]/g, '_').replace(/_+/g, '_').replace(/^_+|_+$/g, '');
  return short || 'pack';
}

export function computeAllowedNamespaces(manifestId: string, explicit?: readonly string[] | undefined): string[] {
  const short = defaultPackShortId(manifestId);
  const base = [`${short}_`, `${manifestId.replace(/-/g, '.')}_`];
  const all = [...(explicit ?? []), ...base];
  const out = new Set<string>();
  for (const raw of all) {
    const clean = raw.endsWith('_') ? raw : `${raw}_`;
    if (!clean.startsWith('wb_')) out.add(clean);
  }
  return Array.from(out);
}

export function normalizeAndValidatePackTools(
  tools: RegisterToolsInput,
  packId: string,
  allowedNamespaces: readonly string[],
  isRegistered: (name: string) => boolean,
  reservedNames: ReadonlySet<string>,
): NormalizedPackTool[] {
  if (!Array.isArray(tools)) throw new ToolNamespaceError('INVALID_TOOL_LIST', 'registerTools requires an array');
  const out: NormalizedPackTool[] = [];
  const seenInBatch = new Set<string>();

  for (const item of tools) {
    if (!item || typeof item !== 'object') throw new ToolNamespaceError('INVALID_TOOL_DEF', 'tool entry must be an object');
    const rec = item as PackToolRegistration & CapabilityToolSpec & { handler?: PackToolHandler; inputSchema?: unknown; requiredScopes?: string[] };
    const name = rec.name;
    if (typeof name !== 'string' || !TOOL_NAME_PATTERN.test(name) || name.length > MAX_TOOL_NAME_LENGTH) {
      throw new ToolNamespaceError('INVALID_TOOL_NAME', `invalid tool name '${String(name)}'`);
    }
    if (name.startsWith('wb_')) {
      throw new ToolNamespaceError('TOOL_NAMESPACE_RESERVED', `tool name '${name}' uses reserved built-in prefix 'wb_'`);
    }
    const matchesNamespace = allowedNamespaces.some((ns) => name.startsWith(ns));
    if (!matchesNamespace) {
      throw new ToolNamespaceError(
        'TOOL_NAMESPACE_REQUIRED',
        `tool '${name}' of pack '${packId}' must start with pack namespace prefix (${allowedNamespaces.join(' or ')})`,
      );
    }
    if (seenInBatch.has(name)) throw new ToolNamespaceError('TOOL_DUPLICATE_IN_BATCH', `duplicate tool '${name}' in registerTools batch`);
    seenInBatch.add(name);
    if (reservedNames.has(name) || isRegistered(name)) {
      throw new ToolNamespaceError('TOOL_NAME_CONFLICT', `tool '${name}' collides with an already registered or built-in tool`);
    }

    const zodSchema: ZodType =
      rec.inputSchema && typeof (rec.inputSchema as { safeParse?: unknown }).safeParse === 'function'
        ? (rec.inputSchema as ZodType)
        : z.object({}).passthrough();

    const requiredScopes = Array.isArray(rec.requiredScopes)
      ? rec.requiredScopes
      : typeof rec.requiredScope === 'string' && rec.requiredScope
        ? [rec.requiredScope]
        : [];

    out.push({
      fullName: name,
      description: rec.description ?? `${packId} tool ${name}`,
      zodSchema,
      requiredScopes,
      ...(rec.roles !== undefined ? { roles: rec.roles } : {}),
      ...(typeof rec.handler === 'function' ? { userHandler: rec.handler } : {}),
    });
  }
  return out;
}

export function createPackContext(deps: PackContextDeps): PackContext {
  const validatedConfig = deps.configSchema
    ? (deps.configSchema.parse(deps.configData) as Record<string, unknown>)
    : cloneNonSecretConfig(deps.configData);

  const prefix = `[${deps.packId}] `;
  const baseLogger = deps.logger ?? {
    info: (m: string, meta?: Record<string, unknown>) => console.info(m, meta ?? ''),
    warn: (m: string, meta?: Record<string, unknown>) => console.warn(m, meta ?? ''),
    error: (m: string, meta?: Record<string, unknown>) => console.error(m, meta ?? ''),
    debug: (m: string, meta?: Record<string, unknown>) => console.debug(m, meta ?? ''),
  };

  const logger: PackLogger = Object.freeze({
    info: (message: string, meta?: Record<string, unknown>) => baseLogger.info(`${prefix}${message}`, meta),
    warn: (message: string, meta?: Record<string, unknown>) => baseLogger.warn(`${prefix}${message}`, meta),
    error: (message: string, meta?: Record<string, unknown>) => baseLogger.error(`${prefix}${message}`, meta),
    debug: (message: string, meta?: Record<string, unknown>) => baseLogger.debug?.(`${prefix}${message}`, meta),
  });

  const scopedStorage: ScopedStorageFacade = Object.freeze({
    get(key: string): unknown {
      if (!deps.storage.has(key)) return undefined;
      return structuredClone(deps.storage.get(key));
    },
    set(key: string, value: unknown): void {
      deps.scope.assertActive();
      deps.storage.set(key, structuredClone(value));
    },
    delete(key: string): void {
      deps.storage.delete(key);
    },
  });

  const registerTools = (tools: RegisterToolsInput): string[] => {
    deps.scope.assertActive();
    const isRegistered = deps.isToolRegistered ?? (() => false);
    const reserved = deps.reservedToolNames?.() ?? new Set<string>();
    // Validate ALL tools in batch first (atomic: no partial registration on namespace/collision failure).
    const normalized = normalizeAndValidatePackTools(tools, deps.packId, deps.allowedNamespaces, isRegistered, reserved);
    const registeredNames: string[] = [];
    try {
      for (const t of normalized) {
        const fullName = deps.registerToolInGateway(deps.packId, t);
        registeredNames.push(fullName);
      }
    } catch (err) {
      // Roll back any already registered in this failed batch.
      for (const name of registeredNames.reverse()) {
        deps.unregisterToolInGateway?.(name);
      }
      throw err;
    }
    return registeredNames;
  };

  const jobs: PackJobsFacade = Object.freeze({
    enqueue: async (kind: string, spec: unknown): Promise<unknown> => {
      deps.scope.assertActive();
      if (!deps.enqueueJob) return { enqueued: false, reasonCode: 'job_queue_not_configured', kind };
      return deps.enqueueJob(kind, spec);
    },
    setTimeout: (fn: () => void, ms: number) => deps.scope.setTimeout(fn as never, ms),
    setInterval: (fn: () => void, ms: number) => deps.scope.setInterval(fn as never, ms),
    clearTimeout: (handle: ReturnType<typeof setTimeout>) => clearTimeout(handle),
    clearInterval: (handle: ReturnType<typeof setInterval>) => clearInterval(handle),
  });

  const events: PackEventsFacade = Object.freeze({
    subscribe: (eventType: string, handler: (event: unknown) => void | Promise<void>) => {
      deps.scope.assertActive();
      const unsub = deps.subscribeEvent(deps.packId, eventType, handler);
      deps.scope.onDispose(unsub);
      return unsub;
    },
  });

  return Object.freeze({
    logger,
    scopedStorage,
    registerTools,
    jobs,
    events,
    config: () => cloneNonSecretConfig(validatedConfig),
  });
}
