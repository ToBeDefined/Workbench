import type { z } from 'zod';
import {
  CapabilityManifestSchema,
  CapabilitySummarySchema,
  type CapabilityContext,
  type CapabilityManifest,
  type CapabilityPack,
  type CapabilitySummary,
} from '@wb/contracts/capability';
import { ToolRegistry } from '@wb/tool-gateway/registry';
import type { ToolCallContext, ToolDef, ToolResult, ToolResultLike } from '@wb/tool-gateway/types';
import { ScopeContainer } from './scope.js';
import {
  computeAllowedNamespaces,
  createPackContext,
  defaultPackShortId,
  normalizeAndValidatePackTools,
  type PackContext,
  type PackLogger,
  type PackToolRegistration,
  type NormalizedPackTool,
} from './pack-context.js';
import { SidecarProcess, SidecarUnavailableError, SIDECAR_RPC_METHODS } from './sidecar-host.js';

export interface CapabilityPackHostOptions {
  toolRegistry?: ToolRegistry | undefined;
  logger?: PackLogger | undefined;
  enqueueJob?: ((kind: string, spec: unknown) => Promise<unknown>) | undefined;
  reservedToolNames?: string[] | undefined;
  onDeclaredToolInvoke?: ((packId: string, toolName: string, args: unknown, ctx: ToolCallContext) => Promise<unknown>) | undefined;
}

export interface RegisterLocalPackOptions {
  config?: Record<string, unknown> | undefined;
  configSchema?: z.ZodType | undefined;
  toolNamespaces?: readonly string[] | undefined;
  replace?: boolean | undefined;
}

export interface LoadSidecarPackOptions {
  command: string;
  args?: string[] | undefined;
  cwd?: string | undefined;
  env?: Record<string, string> | undefined;
  packId?: string | undefined;
  manifest?: Partial<CapabilityManifest> | undefined;
  config?: Record<string, unknown> | undefined;
  toolNamespaces?: readonly string[] | undefined;
  timeoutMs?: number | undefined;
}

export type CapabilityPackWithMeta = CapabilityPack & {
  toolNamespaces?: readonly string[] | undefined;
  config?: Record<string, unknown> | undefined;
};

interface PackEntry {
  packId: string;
  packShort: string;
  manifest: CapabilityManifest;
  source: 'local' | 'sidecar';
  enabled: boolean;
  status: 'activating' | 'active' | 'disabled' | 'failed';
  scope: ScopeContainer;
  storage: Map<string, unknown>;
  toolNames: string[];
  pack?: CapabilityPack;
  configData: Record<string, unknown>;
  configSchema?: z.ZodType | undefined;
  allowedNamespaces: string[];
  context: PackContext;
  sidecar?: SidecarProcess;
  intentionalStop?: boolean;
}

interface EventSubscriber {
  packId: string;
  eventType: string;
  handler: (event: unknown) => void | Promise<void>;
  queue: unknown[];
  draining: boolean;
  stopped: boolean;
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return Boolean(v && typeof v === 'object' && !Array.isArray(v));
}

function errorText(err: unknown): string {
  return String(err instanceof Error ? err.message : String(err)).slice(0, 1_000);
}

function makeToolResult(payload: Record<string, unknown>, isError = false): ToolResult {
  return {
    content: [{ type: 'text', text: JSON.stringify(payload) }],
    ...(isError ? { isError: true } : {}),
    details: payload,
    structuredContent: payload,
  };
}

function packUnavailableResult(packId: string, detail?: string): ToolResult {
  return makeToolResult({
    ok: false,
    code: 'PACK_UNAVAILABLE',
    domainCode: 'PACK_UNAVAILABLE',
    reasonCode: 'pack_unavailable',
    packId,
    error: detail ? `Pack ${packId} unavailable: ${detail}` : `Pack ${packId} sidecar unavailable`,
  }, true);
}

function packDisabledResult(packId: string): ToolResult {
  return makeToolResult({
    ok: false,
    code: 'PACK_DISABLED',
    reasonCode: 'pack_disabled',
    packId,
    error: `Pack ${packId} is disabled`,
  }, true);
}

function toToolResultFromHandler(raw: unknown): ToolResult {
  if (raw && typeof raw === 'object' && Array.isArray((raw as { content?: unknown }).content)) {
    return raw as ToolResult;
  }
  if (typeof raw === 'string') return { content: [{ type: 'text', text: raw }], ...(raw.includes('PACK_UNAVAILABLE') ? { isError: true } : {}) } as ToolResult;
  const obj = isPlainObject(raw) ? raw : { value: raw ?? null };
  return makeToolResult(obj, obj.ok === false);
}

export class CapabilityPackHost {
  readonly toolRegistry: ToolRegistry;
  private readonly logger?: PackLogger | undefined;
  private readonly enqueueJob?: ((kind: string, spec: unknown) => Promise<unknown>) | undefined;
  private readonly reservedToolNames: string[];
  private readonly onDeclaredToolInvoke?: CapabilityPackHostOptions['onDeclaredToolInvoke'];
  private readonly entries = new Map<string, PackEntry>();
  private readonly eventSubs = new Map<string, Set<EventSubscriber>>();

  constructor(options: CapabilityPackHostOptions = {}) {
    this.toolRegistry = options.toolRegistry ?? new ToolRegistry();
    this.logger = options.logger;
    this.enqueueJob = options.enqueueJob;
    this.reservedToolNames = options.reservedToolNames ?? [];
    this.onDeclaredToolInvoke = options.onDeclaredToolInvoke;
  }

  get tools(): ToolRegistry {
    return this.toolRegistry;
  }

  private getReservedSet(): ReadonlySet<string> {
    return new Set(this.reservedToolNames);
  }

  private baseLoggerForPack(packId: string): PackLogger | undefined {
    if (!this.logger) return undefined;
    void packId;
    return this.logger;
  }

  private createContextForEntry(entry: PackEntry): PackContext {
    return createPackContext({
      packId: entry.packId,
      allowedNamespaces: entry.allowedNamespaces,
      scope: entry.scope,
      storage: entry.storage,
      configData: entry.configData,
      ...(entry.configSchema !== undefined ? { configSchema: entry.configSchema } : {}),
      ...(this.baseLoggerForPack(entry.packId) !== undefined ? { logger: this.baseLoggerForPack(entry.packId) } : {}),
      reservedToolNames: () => this.getReservedSet(),
      isToolRegistered: (name) => this.toolRegistry.has(name),
      registerToolInGateway: (_packId, tool) => this.registerWrappedTool(entry, tool),
      unregisterToolInGateway: (name) => {
        this.toolRegistry.unregister(name);
        const idx = entry.toolNames.indexOf(name);
        if (idx >= 0) entry.toolNames.splice(idx, 1);
      },
      ...(this.enqueueJob !== undefined ? { enqueueJob: this.enqueueJob } : {}),
      subscribeEvent: (packId, eventType, handler) => this.subscribeEventInternal(packId, eventType, handler),
    });
  }

  private registerWrappedTool(entry: PackEntry, t: NormalizedPackTool): string {
    const def: ToolDef = {
      name: t.fullName,
      description: t.description,
      inputSchema: t.zodSchema as ToolDef['inputSchema'],
      requiredScopes: t.requiredScopes,
      destructive: false,
      ...(t.roles && t.roles.length > 0 ? { roles: t.roles } : {}),
      handler: async (args: unknown, ctx: ToolCallContext): Promise<ToolResultLike> => {
        // Live sidecar pack -> proxy via JSON-RPC 'tool' method; tombstone on crash -> PACK_UNAVAILABLE.
        if (entry.source === 'sidecar') {
          const sp = entry.sidecar;
          if (entry.intentionalStop || entry.status === 'disabled' || entry.scope.signal.aborted) return packDisabledResult(entry.packId);
          if (entry.status === 'failed' || !sp || !sp.isAlive()) return packUnavailableResult(entry.packId, 'sidecar process is not running');
          try {
            const raw = await this.raceWithScopeAbort(
              sp.call(SIDECAR_RPC_METHODS.tool, { name: t.fullName, args }, 30_000),
              entry.scope.signal,
            );
            return toToolResultFromHandler(raw);
          } catch (err) {
            if (err instanceof SidecarUnavailableError || this.entries.get(entry.packId)?.status === 'failed' || !sp.isAlive()) {
              return packUnavailableResult(entry.packId, errorText(err));
            }
            return makeToolResult({ ok: false, code: 'PACK_TOOL_ERROR', error: errorText(err) }, true);
          }
        }

        // Local pack handler with pack-scope abort signal + race cancellation on disable.
        if (!entry.enabled || entry.scope.signal.aborted || entry.status === 'disabled') {
          return packDisabledResult(entry.packId);
        }
        try {
          let out: unknown;
          if (t.userHandler) {
            const combinedSignal = AbortSignal.any([ctx.signal, entry.scope.signal]);
            const wrappedCtx: ToolCallContext = { ...ctx, signal: combinedSignal };
            out = await this.raceWithScopeAbort(Promise.resolve(t.userHandler(args, wrappedCtx)), entry.scope.signal);
          } else if (this.onDeclaredToolInvoke) {
            out = await this.raceWithScopeAbort(this.onDeclaredToolInvoke(entry.packId, t.fullName, args, ctx), entry.scope.signal);
          } else {
            return makeToolResult({ ok: false, code: 'TOOL_HANDLER_MISSING', error: `tool '${t.fullName}' declared without handler` }, true);
          }
          return toToolResultFromHandler(out);
        } catch (err) {
          if (entry.scope.signal.aborted || String((err as Error)?.message ?? err).includes('PACK_DISABLED')) {
            return makeToolResult({ ok: false, code: 'PACK_DISABLED', reasonCode: 'pack_disabled_cancelled', error: `in-flight call cancelled: ${entry.packId}` }, true);
          }
          return makeToolResult({ ok: false, code: 'PACK_TOOL_ERROR', error: errorText(err) }, true);
        }
      },
    };

    this.toolRegistry.register(def);
    if (!entry.toolNames.includes(def.name)) entry.toolNames.push(def.name);
    entry.scope.add(() => {
      this.toolRegistry.unregister(def.name);
    });
    return def.name;
  }

  private raceWithScopeAbort<T>(p: Promise<T>, signal: AbortSignal): Promise<T> {
    if (signal.aborted) return Promise.reject(new Error('PACK_DISABLED scope aborted'));
    let onAbort: (() => void) | undefined;
    const abortP = new Promise<never>((_res, rej) => {
      onAbort = () => rej(new Error('PACK_DISABLED scope aborted'));
      signal.addEventListener('abort', onAbort, { once: true });
    });
    return Promise.race([p, abortP]).finally(() => {
      if (onAbort) signal.removeEventListener('abort', onAbort);
    });
  }

  private buildNewEntry(input: {
    manifest: CapabilityManifest;
    source: 'local' | 'sidecar';
    pack?: CapabilityPack;
    configData: Record<string, unknown>;
    configSchema?: z.ZodType | undefined;
    toolNamespaces?: readonly string[] | undefined;
    sidecar?: SidecarProcess;
  }): PackEntry {
    const packShort = defaultPackShortId(input.manifest.id);
    const allowedNamespaces = computeAllowedNamespaces(
      input.manifest.id,
      input.toolNamespaces ?? (input.pack as CapabilityPackWithMeta | undefined)?.toolNamespaces,
    );
    const entry: PackEntry = {
      packId: input.manifest.id,
      packShort,
      manifest: input.manifest,
      source: input.source,
      enabled: false,
      status: 'activating',
      scope: new ScopeContainer(),
      storage: new Map(),
      toolNames: [],
      ...(input.pack !== undefined ? { pack: input.pack } : {}),
      configData: input.configData,
      ...(input.configSchema !== undefined ? { configSchema: input.configSchema } : {}),
      allowedNamespaces,
      ...(input.sidecar !== undefined ? { sidecar: input.sidecar } : {}),
      context: undefined as unknown as PackContext,
    };
    entry.context = this.createContextForEntry(entry);
    return entry;
  }

  private toSummary(entry: PackEntry): CapabilitySummary {
    return CapabilitySummarySchema.parse({
      id: entry.manifest.id,
      version: entry.manifest.version,
      displayName: entry.manifest.displayName,
      enabled: entry.enabled,
      requiredScopes: [...entry.manifest.requiredScopes],
      source: entry.source,
      tools: [...entry.toolNames],
    });
  }

  async registerLocal(pack: CapabilityPackWithMeta, opts: RegisterLocalPackOptions = {}): Promise<CapabilitySummary> {
    if (!pack || typeof pack.activate !== 'function') throw new Error('registerLocal requires a CapabilityPack with activate()');
    const manifest = CapabilityManifestSchema.parse(pack.manifest);
    const existing = this.entries.get(manifest.id);
    if (existing && opts.replace !== true) {
      throw new Error(`CapabilityPack '${manifest.id}' already registered (pass replace:true or disable first)`);
    }
    if (existing) await this.disable(manifest.id);

    const configData = opts.config ?? (isPlainObject(pack.config) ? (pack.config as Record<string, unknown>) : {});
    const entry = this.buildNewEntry({
      manifest,
      source: 'local',
      pack,
      configData,
      ...(opts.configSchema !== undefined ? { configSchema: opts.configSchema } : {}),
      ...(opts.toolNamespaces !== undefined ? { toolNamespaces: opts.toolNamespaces } : {}),
    });
    entry.enabled = false;
    entry.status = 'activating';
    this.entries.set(manifest.id, entry);

    try {
      await pack.activate(entry.context as unknown as CapabilityContext);
      if (entry.scope.isDisposed) throw new Error(`pack '${manifest.id}' scope was disposed during activate`);
      entry.enabled = true;
      entry.status = 'active';
      return this.toSummary(entry);
    } catch (err) {
      entry.intentionalStop = true;
      entry.enabled = false;
      entry.status = 'failed';
      try { await entry.scope.dispose(); } catch { /* ignore cleanup errors */ }
      this.entries.delete(manifest.id);
      throw err;
    }
  }

  async loadSidecarPack(opts: LoadSidecarPackOptions): Promise<CapabilitySummary> {
    const command = String(opts.command ?? '');
    if (!command.trim()) throw new Error('loadSidecarPack requires command');

    const sp = new SidecarProcess({
      command,
      args: opts.args,
      cwd: opts.cwd,
      env: opts.env,
      defaultRpcTimeoutMs: opts.timeoutMs ?? 15_000,
      onNotification: (method, params) => {
        if (method === 'tools/register' || method === 'pack.tools') {
          const p = params as { tools?: Array<Record<string, unknown>>; packId?: string };
          const pid = p?.packId;
          const entry = pid ? this.entries.get(pid) : Array.from(this.entries.values()).find((e) => e.sidecar === sp);
          if (entry && Array.isArray(p?.tools)) {
            try { this.registerToolsForEntry(entry, p.tools as Array<Record<string, unknown>>); } catch { /* reject namespace violation safely */ }
          }
        }
      },
      onExit: (info) => {
        const entry = Array.from(this.entries.values()).find((e) => e.sidecar === sp);
        if (!entry) return;
        if (info.expected || entry.intentionalStop || entry.scope.isDisposed || entry.status === 'disabled') return;
        entry.status = 'failed';
        entry.enabled = false;
        this.logger?.warn?.(`[${entry.packId}] sidecar exited unexpectedly (code=${String(info.code)}); tools now return PACK_UNAVAILABLE`, {});
      },
    });

    await sp.start();
    const activateResp = (await sp.call(SIDECAR_RPC_METHODS.activate, { config: opts.config ?? {}, hostApiVersion: 1 }, opts.timeoutMs ?? 10_000).catch((err) => {
      if (err instanceof SidecarUnavailableError) throw err;
      // Method-not-found on optional activate handshake -> tolerate if manifest supplied by caller.
      if (err && typeof (err as { rpcCode?: number }).rpcCode === 'number' && (err as { rpcCode: number }).rpcCode === -32601) {
        return {};
      }
      throw err;
    })) as Record<string, unknown> | null;

    const respObj = activateResp && typeof activateResp === 'object' ? activateResp : {};
    const childManifest = isPlainObject(respObj.manifest) ? respObj.manifest : {};
    const mergedManifestRaw: Record<string, unknown> = {
      apiVersion: 1,
      version: '1.0.0',
      displayName: opts.packId ?? opts.manifest?.id ?? 'sidecar-pack',
      requiredScopes: [],
      ...childManifest,
      ...opts.manifest,
    };
    const explicitId = opts.packId ?? opts.manifest?.id ?? (typeof (childManifest as { id?: unknown }).id === 'string' ? String((childManifest as { id: string }).id) : undefined);
    if (explicitId) mergedManifestRaw.id = explicitId;
    else if (typeof mergedManifestRaw.id !== 'string' || !mergedManifestRaw.id) mergedManifestRaw.id = 'sidecar_' + Math.random().toString(36).slice(2, 8);

    const manifest = CapabilityManifestSchema.parse(mergedManifestRaw);
    const existing = this.entries.get(manifest.id);
    if (existing) await this.disable(manifest.id);

    const entry = this.buildNewEntry({
      manifest,
      source: 'sidecar',
      configData: opts.config ?? {},
      ...(opts.toolNamespaces !== undefined ? { toolNamespaces: opts.toolNamespaces } : {}),
      sidecar: sp,
    });
    entry.status = 'active';
    entry.enabled = true;
    entry.intentionalStop = false;

    entry.scope.add(async () => {
      entry.intentionalStop = true;
      await sp.stop({ graceMs: 1_200, sendDeactivateRpc: true });
    });

    const respTools = Array.isArray(respObj.tools) ? respObj.tools : [];
    this.entries.set(manifest.id, entry);

    try {
      if (respTools.length > 0) this.registerToolsForEntry(entry, respTools);
      const manifestTools = Array.isArray(manifest.mcpTools) ? manifest.mcpTools : [];
      if (respTools.length === 0 && manifestTools.length > 0) this.registerToolsForEntry(entry, manifestTools as unknown as Array<Record<string, unknown>>);
      return this.toSummary(entry);
    } catch (err) {
      entry.intentionalStop = true;
      entry.status = 'failed';
      entry.enabled = false;
      await entry.scope.dispose();
      this.entries.delete(manifest.id);
      throw err;
    }
  }

  private registerToolsForEntry(entry: PackEntry, rawTools: Array<Record<string, unknown>>): string[] {
    const isRegistered = (name: string) => this.toolRegistry.has(name);
    const normalized = normalizeAndValidatePackTools(
      rawTools as unknown as ReadonlyArray<PackToolRegistration>,
      entry.packId,
      entry.allowedNamespaces,
      isRegistered,
      this.getReservedSet(),
    );
    const out: string[] = [];
    try {
      for (const t of normalized) out.push(this.registerWrappedTool(entry, t));
    } catch (err) {
      for (const name of out.reverse()) this.toolRegistry.unregister(name);
      throw err;
    }
    return out;
  }

  async callSidecarJob(packId: string, kind: string, spec: unknown, timeoutMs = 30_000): Promise<unknown> {
    const entry = this.entries.get(packId);
    if (!entry || !entry.sidecar || !entry.enabled || entry.status === 'failed' || !entry.sidecar.isAlive()) {
      throw new SidecarUnavailableError(`sidecar pack '${packId}' is not available for job '${kind}'`);
    }
    return entry.sidecar.call(SIDECAR_RPC_METHODS.job, { kind, spec }, timeoutMs);
  }

  getSidecarPid(packId: string): number | undefined {
    return this.entries.get(packId)?.sidecar?.pid;
  }

  async disable(packId: string): Promise<boolean> {
    const entry = this.entries.get(packId);
    if (!entry) return false;
    if (entry.status === 'disabled' && entry.scope.isDisposed) return false;

    entry.enabled = false;
    entry.status = 'disabled';
    entry.intentionalStop = true;
    entry.scope.abortSignalNow(); // immediately cancels in-flight local tool calls

    if (entry.pack && typeof entry.pack.deactivate === 'function') {
      try {
        await Promise.race([
          Promise.resolve(entry.pack.deactivate()),
          new Promise<void>((resolve) => {
            const t = setTimeout(resolve, 1_500);
            t.unref?.();
          }),
        ]);
      } catch { /* pack deactivate error must never block deterministic cleanup */ }
    }

    await entry.scope.dispose();
    return true;
  }

  async enable(packId: string): Promise<CapabilitySummary> {
    const entry = this.entries.get(packId);
    if (!entry) throw new Error(`unknown packId '${packId}'`);
    if (entry.enabled && entry.status === 'active') return this.toSummary(entry);
    if (entry.source !== 'local' || !entry.pack) throw new Error(`cannot re-enable non-local pack '${packId}' via enable(); call registerLocal or reload`);
    const rebuilt = this.buildNewEntry({
      manifest: entry.manifest,
      source: 'local',
      pack: entry.pack,
      configData: entry.configData,
      ...(entry.configSchema !== undefined ? { configSchema: entry.configSchema } : {}),
      toolNamespaces: entry.allowedNamespaces,
    });
    rebuilt.status = 'activating';
    this.entries.set(packId, rebuilt);
    await rebuilt.pack!.activate(rebuilt.context as unknown as CapabilityContext);
    rebuilt.enabled = true;
    rebuilt.status = 'active';
    return this.toSummary(rebuilt);
  }

  list(opts: { includeDisabled?: boolean | undefined } = {}): CapabilitySummary[] {
    const includeDisabled = opts.includeDisabled === true;
    const out: CapabilitySummary[] = [];
    for (const entry of this.entries.values()) {
      if (!includeDisabled && !entry.enabled) continue;
      out.push(this.toSummary(entry));
    }
    out.sort((a, b) => a.id.localeCompare(b.id));
    return out;
  }

  listSummaries(opts: { includeDisabled?: boolean | undefined } = {}): CapabilitySummary[] {
    return this.list(opts);
  }

  get(packId: string): CapabilitySummary | undefined {
    const e = this.entries.get(packId);
    return e ? this.toSummary(e) : undefined;
  }

  has(packId: string): boolean {
    return this.entries.has(packId);
  }

  getPackStatus(packId: string): string | undefined {
    return this.entries.get(packId)?.status;
  }

  /**
   * Synchronous, non-blocking event fanout into per-subscriber FIFO queues.
   * NEVER awaits plugin callbacks in the caller (safe to call inside Kernel mutation critical sections).
   */
  emit(eventType: string, payload: unknown): void {
    this.emitEvent(eventType, payload);
  }

  emitEvent(eventType: string, payload: unknown): void {
    const deliverTo = (key: string) => {
      const subs = this.eventSubs.get(key);
      if (!subs) return;
      for (const sub of subs) {
        if (sub.stopped) continue;
        const entry = this.entries.get(sub.packId);
        if (entry && !entry.enabled) continue;
        if (sub.queue.length >= 1000) sub.queue.shift(); // bounded queue: drop oldest under overload
        sub.queue.push(payload);
        if (!sub.draining) {
          sub.draining = true;
          queueMicrotask(() => { void this.drainSubscriber(sub); });
        }
      }
    };
    deliverTo(eventType);
    deliverTo('*');
  }

  private async drainSubscriber(sub: EventSubscriber): Promise<void> {
    try {
      while (!sub.stopped && sub.queue.length > 0) {
        const entry = this.entries.get(sub.packId);
        if (entry && !entry.enabled) {
          sub.queue.length = 0;
          break;
        }
        const item = sub.queue.shift();
        try {
          await sub.handler(item);
        } catch (err) {
          this.logger?.warn?.(`[${sub.packId}] event handler error for '${sub.eventType}': ${errorText(err)}`, {});
        }
      }
    } finally {
      sub.draining = false;
    }
  }

  private subscribeEventInternal(packId: string, eventType: string, handler: (event: unknown) => void | Promise<void>): () => void {
    const sub: EventSubscriber = { packId, eventType, handler, queue: [], draining: false, stopped: false };
    let set = this.eventSubs.get(eventType);
    if (!set) {
      set = new Set();
      this.eventSubs.set(eventType, set);
    }
    set.add(sub);
    let active = true;
    return () => {
      if (!active) return;
      active = false;
      sub.stopped = true;
      sub.queue.length = 0;
      const s = this.eventSubs.get(eventType);
      if (s) {
        s.delete(sub);
        if (s.size === 0) this.eventSubs.delete(eventType);
      }
    };
  }

  async close(): Promise<void> {
    const ids = Array.from(this.entries.keys());
    for (const id of ids) await this.disable(id);
    this.eventSubs.clear();
  }
}

export { ScopeContainer } from './scope.js';
