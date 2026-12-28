import { randomUUID } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { ERROR_CODES, makeDomainError } from '@wb/contracts/errors';
import {
  cancelledResponse,
  promptInputText,
  type AgentDriver,
  type AgentSessionHandle,
  type DriverContext,
  type DriverHostRequest,
  type DriverInstanceConfig,
  type McpServerSpec,
  type NativeCursor,
  type OpenSessionSpec,
  type PermissionOrUserResponse,
  type PromptInput,
} from '@wb/contracts/agent';
import { createLocalOwnerCallerScope, type CallerScope } from '@wb/contracts/policy';
import { CONSERVATIVE_CAPABILITIES, type AgentCapabilities } from '@wb/contracts/capabilities';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import type { DomainEvent } from '@wb/contracts/events';
import type { LiveStreamFrame } from '@wb/contracts/control/core';
import { SCHEMA_VERSION } from '@wb/contracts/version';
import { inTransaction } from '@wb/storage/tx';
import { EventStore } from '@wb/storage/event-store';
import { computeWorktreeTreeHash } from '@wb/workspace/tree';
import type { ToolRegistry } from '@wb/tool-gateway/registry';
import { ContextStore } from '@wb/context/store';
import { ContextRecordsRepo } from '@wb/context/records-repo';
import { compileCapsule, type CompileCapsuleInput } from '@wb/context/capsule';
import type { CapsuleHistoricalItem, ContextStrategy } from '@wb/context/capsule-types';
import { DeliveryRepo, type DeliveryRepoOptions } from '@wb/context/delivery-repo';
import { DeliveryMachine } from '@wb/context/delivery-machine';
import { reconcilePendingDeliveries } from '@wb/context/delivery-reconcile';
import { redactContextSecrets } from '@wb/context/blocks';
import { ObservedSessionObserver } from '@wb/context/observed-sessions';
import { BindingRepo, ensureThreadAndTaskInTx, threadWriterKey, type SessionBindingRow } from './binding-repo.js';
import { ControllerLeaseManager, type AcquireInteractiveLeaseResult } from './controller-lease.js';
import { decideSwitchStrategy } from './context-strategy.js';

export interface SessionOpenSpec extends OpenSessionSpec {
  hostToolBridge?: unknown;
}

export interface SessionDriverContext extends DriverContext {
  hostToolBridge?: unknown;
  toolRegistry?: ToolRegistry;
}

export interface DriverFactoryContext {
  driverKind: string;
  instanceConfig?: DriverInstanceConfig;
  toolRegistry?: ToolRegistry;
  hostToolBridge?: unknown;
  mcpServers?: McpServerSpec[];
}

export type DriverFactory = (ctx: DriverFactoryContext) => AgentDriver | Promise<AgentDriver>;

export class DriverFactoryRegistry {
  private readonly factories = new Map<string, DriverFactory>();
  private readonly instances = new Map<string, AgentDriver>();

  registerFactory(driverKind: string, factory: DriverFactory): void {
    this.factories.set(driverKind, factory);
    for (const key of this.instances.keys()) {
      if (key === driverKind || key.startsWith(`${driverKind}::`)) this.instances.delete(key);
    }
  }

  register(driverKind: string, driverOrFactory: AgentDriver | DriverFactory): void {
    if (typeof driverOrFactory === 'function') this.registerFactory(driverKind, driverOrFactory as DriverFactory);
    else {
      this.factories.set(driverKind, () => driverOrFactory as AgentDriver);
      for (const key of this.instances.keys()) {
        if (key === driverKind || key.startsWith(`${driverKind}::`)) this.instances.delete(key);
      }
    }
  }

  has(driverKind: string): boolean {
    return this.factories.has(driverKind);
  }

  registeredKinds(): string[] {
    return [...this.factories.keys()].sort();
  }

  async getDriver(driverKind: string, ctx: Partial<DriverFactoryContext> = {}): Promise<AgentDriver> {
    const key = ctx.instanceConfig?.id ? `${driverKind}::${ctx.instanceConfig.id}` : driverKind;
    const cached = this.instances.get(key);
    if (cached) return cached;
    const factory = this.factories.get(driverKind);
    if (!factory) {
      throw makeDomainError(ERROR_CODES.INVALID_INPUT, `no driver factory registered for driverKind '${driverKind}'`, {
        reasonCode: 'driver_kind_not_registered',
      });
    }
    const fullCtx: DriverFactoryContext = { driverKind, ...ctx };
    const driver = await factory(fullCtx);
    this.instances.set(key, driver);
    return driver;
  }
}

type ArtifactStorePort = NonNullable<DeliveryRepoOptions['artifactStore']>;
type CapsuleArtifactStore = NonNullable<CompileCapsuleInput['artifactStore']>;

export interface LiveStreamHubPort {
  offer(binding: { bindingId: string; taskId: string; runId: string; threadId: string }, ev: RuntimeEvent): void;
  flushBinding?(bindingId: string): void;
}

interface SessionHandleExtras {
  canYieldWriter?: () => boolean | Promise<boolean>;
  isBackgroundWriterActive?: () => boolean | Promise<boolean>;
  backgroundWriterActive?: boolean;
  rewindConversation?: (cursor?: NativeCursor) => Promise<unknown>;
  state?: string;
}

interface ManagedSession {
  bindingId: string;
  threadId: string;
  taskId?: string;
  cwd: string;
  driverKind: string;
  mode: 'managed' | 'observed';
  handle: AgentSessionHandle;
  caps: AgentCapabilities;
  openedAt: number;
  turnActive: boolean;
  closed: boolean;
  pumpToken: { active: boolean };
  lastNativeSeq: number;
  lastPersistedNativeSessionId?: string | undefined;
  lastPersistedSessionFile?: string | undefined;
}

interface AsyncQueue<T> {
  push(item: T): void;
  close(): void;
  iterable(): AsyncIterable<T>;
}

function createAsyncQueue<T>(): AsyncQueue<T> {
  const items: T[] = [];
  const waiters: Array<(r: IteratorResult<T>) => void> = [];
  let closed = false;
  return {
    push(item: T) {
      if (closed) return;
      const w = waiters.shift();
      if (w) w({ value: item, done: false });
      else items.push(item);
    },
    close() {
      if (closed) return;
      closed = true;
      for (const w of waiters.splice(0)) w({ value: undefined as unknown as T, done: true });
    },
    iterable() {
      return {
        [Symbol.asyncIterator]() {
          return {
            next(): Promise<IteratorResult<T>> {
              if (items.length > 0) return Promise.resolve({ value: items.shift()!, done: false });
              if (closed) return Promise.resolve({ value: undefined as unknown as T, done: true });
              return new Promise<IteratorResult<T>>((resolve) => waiters.push(resolve));
            },
            async return(): Promise<IteratorResult<T>> {
              closed = true;
              for (const w of waiters.splice(0)) w({ value: undefined as unknown as T, done: true });
              return { value: undefined as unknown as T, done: true };
            },
          };
        },
      };
    },
  };
}

export interface OpenOrAttachInput {
  threadId?: string;
  taskId?: string;
  cwd: string;
  driverKind: string;
  model?: string;
  profile?: string;
  mode?: 'managed' | 'observed';
  resumeSessionId?: string;
  resumeSessionFile?: string;
  systemPromptAppend?: string;
  sourceFile?: string;
  sessionId?: string;
  mcpServers?: McpServerSpec[];
  reuseExisting?: boolean;
}

export interface OpenOrAttachResult {
  threadId: string;
  bindingId: string;
  driverKind: string;
  mode: 'managed' | 'observed';
  status: string;
  activeWriter: boolean;
  attached: boolean;
  nativeSessionId?: string;
  capabilities: AgentCapabilities;
  binding: SessionBindingRow;
}

export interface SessionPromptInput {
  threadId: string;
  text?: string;
  prompt?: string;
  content?: PromptInput['content'];
  bindingId?: string;
  localPromptId?: string;
  logicalTurnKey?: string;
  controllerId?: string;
  mode?: 'auto' | 'steer' | 'interrupt';
  fallbackToPrompt?: boolean;
}

export interface SwitchDriverInput {
  threadId: string;
  targetDriverKind: string;
  strategy?: string;
  model?: string;
  profile?: string;
  cwd?: string;
  tokenBudget?: number;
  interruptIfRunning?: boolean;
  explicitForeignImport?: boolean;
  treeHash?: string;
}

export interface SwitchDriverResult {
  ok: true;
  threadId: string;
  fromBindingId: string | null;
  toBindingId: string;
  oldBindingId: string | null;
  newBindingId: string;
  bindingId: string;
  targetDriverKind: string;
  strategy: ContextStrategy;
  reason: string;
  capsuleHash?: string;
  estimatedTokens?: number;
  deliveryId?: string;
  treeHash: string;
}

export interface ForkThreadInput {
  threadId: string;
  targetDriverKind?: string;
  driverKind?: string;
  strategy?: string;
  atCursor?: NativeCursor;
  cwd?: string;
  model?: string;
  title?: string;
  tokenBudget?: number;
}

export interface CapsulePreviewInput {
  threadId: string;
  targetDriverKind: string;
  strategy?: string;
  tokenBudget?: number;
  cwd?: string;
  treeHash?: string;
}

export interface SessionServiceOptions {
  db: DatabaseSync;
  now?: () => number;
  epoch?: string;
  callerScope?: CallerScope;
  eventStore?: EventStore;
  driverRegistry?: DriverFactoryRegistry;
  drivers?: Record<string, AgentDriver | DriverFactory>;
  driverFactory?: (driverKind: string) => AgentDriver | undefined;
  instanceConfigFor?: (driverKind: string) => DriverInstanceConfig | undefined;
  toolRegistry?: ToolRegistry;
  artifactStore?: DeliveryRepoOptions['artifactStore'];
  liveStreamHub?: LiveStreamHubPort;
  buildMcpServers?: (info: { threadId: string; bindingId: string; driverKind: string }) => McpServerSpec[] | Promise<McpServerSpec[]>;
  buildOmpHostBridge?: (info: { threadId: string; bindingId: string; driverKind: string; cwd: string }) => unknown;
  computeTreeHash?: (cwd: string) => Promise<string>;
  onDomainEvent?: (ev: DomainEvent) => void;
  onDriverRequest?: (info: { threadId: string; bindingId: string; driverKind: string }, req: DriverHostRequest) => Promise<PermissionOrUserResponse>;
  onPolicyCheck?: DriverContext['onPolicyCheck'];
  autoApprovePermissions?: boolean;
  isBackgroundWriterActive?: (info: { threadId: string; bindingId: string; cwd: string }) => boolean | Promise<boolean>;
  prepareTargetWorkspace?: (info: { threadId: string; cwd: string; sourceBindingId?: string; targetDriverKind: string }) => Promise<{ cwd?: string; treeHash?: string }>;
  restoreFilesToTree?: (cwd: string, treeHash: string) => Promise<void>;
  collectVerificationState?: (threadId: string) => Partial<CompileCapsuleInput['verificationAndFailures'] & object> | undefined;
  observedObserver?: ObservedSessionObserver;
  allowedObservedRoots?: string[];
  tokenBudgetDefault?: number;
}

function safeRedactedText(text: string): string {
  const r = redactContextSecrets(text);
  return typeof r === 'string' ? r : text;
}

function textFromBlocks(blocks: unknown): string {
  if (typeof blocks === 'string') return blocks;
  if (!Array.isArray(blocks)) return '';
  const parts: string[] = [];
  for (const b of blocks) {
    if (typeof b === 'string') parts.push(b);
    else if (b && typeof b === 'object') {
      const rec = b as Record<string, unknown>;
      if (typeof rec.text === 'string') parts.push(rec.text);
      else if (typeof rec.content === 'string') parts.push(rec.content);
    }
  }
  return parts.join('\n');
}

function mapEventRow(r: Record<string, unknown>): DomainEvent {
  const out: Record<string, unknown> = {
    eventId: String(r.event_id),
    seq: Number(r.seq),
    epoch: String(r.epoch),
    type: String(r.type),
    schemaVersion: Number(r.schema_version ?? SCHEMA_VERSION),
    occurredAt: Number(r.occurred_at),
    payload: JSON.parse(String(r.payload_json ?? '{}')) as Record<string, unknown>,
  };
  if (r.thread_id != null) out.threadId = String(r.thread_id);
  if (r.run_id != null) out.runId = String(r.run_id);
  if (r.work_unit_id != null) out.workUnitId = String(r.work_unit_id);
  if (r.dedupe_key != null) out.dedupeKey = String(r.dedupe_key);
  if (r.causation_id != null) out.causationId = String(r.causation_id);
  if (r.tree_hash != null) out.treeHash = String(r.tree_hash);
  return out as unknown as DomainEvent;
}

export class SessionService {
  readonly db: DatabaseSync;
  readonly bindings: BindingRepo;
  readonly controllerLeases: ControllerLeaseManager;
  readonly driverRegistry: DriverFactoryRegistry;
  readonly eventStore: EventStore;
  readonly deliveryRepo: DeliveryRepo;
  readonly deliveryMachine: DeliveryMachine;
  readonly contextStore: ContextStore;
  readonly recordsRepo: ContextRecordsRepo;
  readonly observedObserver: ObservedSessionObserver;

  private readonly opts: SessionServiceOptions;
  private readonly nowFn: () => number;
  private readonly epoch: string;
  private readonly artifactStore?: ArtifactStorePort;
  private readonly managed = new Map<string, ManagedSession>();
  private readonly pumps = new Set<Promise<void>>();
  private readonly threadEventListeners = new Map<string, Set<(ev: DomainEvent) => void>>();
  private readonly liveListeners = new Set<{ threadId?: string; bindingId?: string; queue: AsyncQueue<LiveStreamFrame> }>();
  private readonly settledWaiters = new Map<string, Array<() => void>>();
  private readonly threadLocks = new Map<string, Promise<unknown>>();
  private closedAll = false;

  constructor(options: SessionServiceOptions) {
    this.opts = options;
    this.db = options.db;
    this.nowFn = options.now ?? Date.now;
    this.epoch = options.epoch ?? 'wb-orc';
    if (options.artifactStore) this.artifactStore = options.artifactStore;
    this.bindings = new BindingRepo(this.db, { now: this.nowFn });
    this.eventStore = options.eventStore ?? new EventStore(this.db, { epoch: this.epoch });
    this.contextStore = new ContextStore(this.db, { now: this.nowFn });
    this.recordsRepo = new ContextRecordsRepo(this.db, { now: this.nowFn });
    this.deliveryRepo = new DeliveryRepo(this.db, {
      now: this.nowFn,
      ...(options.artifactStore ? { artifactStore: options.artifactStore } : {}),
    });
    this.deliveryMachine = new DeliveryMachine(this.deliveryRepo, { now: this.nowFn });
    this.driverRegistry = options.driverRegistry ?? new DriverFactoryRegistry();
    if (options.drivers) {
      for (const [kind, d] of Object.entries(options.drivers)) {
        this.driverRegistry.register(kind, d);
      }
    }
    this.observedObserver = options.observedObserver ?? new ObservedSessionObserver({ db: this.db, now: this.nowFn });
    this.controllerLeases = new ControllerLeaseManager(this.db, {
      now: this.nowFn,
      onAuditEvent: (ev) => {
        this.emitDomain(ev.type, ev.payload, { threadId: ev.threadId });
      },
    });
  }

  get activeManagedBindingCount(): number {
    let n = 0;
    for (const m of this.managed.values()) if (!m.closed) n += 1;
    return n;
  }

  listLiveHandles(): Array<{ bindingId: string; threadId: string; driverKind: string }> {
    return [...this.managed.values()].filter((m) => !m.closed).map((m) => ({ bindingId: m.bindingId, threadId: m.threadId, driverKind: m.driverKind }));
  }

  private async withThreadLock<T>(threadId: string, fn: () => Promise<T>): Promise<T> {
    const prev = this.threadLocks.get(threadId) ?? Promise.resolve();
    const run = prev.catch(() => {}).then(fn);
    this.threadLocks.set(threadId, run);
    try {
      return await run;
    } finally {
      if (this.threadLocks.get(threadId) === run) this.threadLocks.delete(threadId);
    }
  }

  emitDomain(
    type: string,
    payload: Record<string, unknown>,
    refs: { threadId?: string; taskId?: string; runId?: string; workUnitId?: string; dedupeKey?: string; causationId?: string; treeHash?: string } = {},
  ): DomainEvent | undefined {
    if (refs.dedupeKey) {
      const existing = this.db.prepare('SELECT * FROM events WHERE dedupe_key = ?').get(refs.dedupeKey) as Record<string, unknown> | undefined;
      if (existing) return mapEventRow(existing);
    }
    let saved: DomainEvent;
    try {
      saved = this.eventStore.appendEvent({
        type,
        payload,
        epoch: this.epoch,
        occurredAt: this.nowFn(),
        ...(refs.threadId !== undefined ? { threadId: refs.threadId } : {}),
        ...(refs.taskId !== undefined ? { taskId: refs.taskId } : {}),
        ...(refs.runId !== undefined ? { runId: refs.runId } : {}),
        ...(refs.workUnitId !== undefined ? { workUnitId: refs.workUnitId } : {}),
        ...(refs.dedupeKey !== undefined ? { dedupeKey: refs.dedupeKey } : {}),
        ...(refs.causationId !== undefined ? { causationId: refs.causationId } : {}),
        ...(refs.treeHash !== undefined ? { treeHash: refs.treeHash } : {}),
      });
    } catch (err) {
      if (refs.dedupeKey) {
        const existing = this.db.prepare('SELECT * FROM events WHERE dedupe_key = ?').get(refs.dedupeKey) as Record<string, unknown> | undefined;
        if (existing) return mapEventRow(existing);
      }
      throw err;
    }

    const enriched: DomainEvent = {
      ...saved,
      ...(refs.taskId !== undefined && saved.taskId === undefined ? { taskId: refs.taskId } : {}),
    } as DomainEvent;
    const listeners = refs.threadId ? this.threadEventListeners.get(refs.threadId) : undefined;
    if (listeners) {
      for (const fn of listeners) {
        try { fn(enriched); } catch {}
      }
    }
    try { this.opts.onDomainEvent?.(enriched); } catch {}
    return enriched;
  }

  private resolveCallerScope(): CallerScope {
    return this.opts.callerScope ?? createLocalOwnerCallerScope('workbench-orchestration');
  }

  private async buildOpenSpec(
    input: { threadId: string; bindingId: string; driverKind: string; cwd: string; model?: string; mode?: string; resumeSessionId?: string; resumeSessionFile?: string; systemPromptAppend?: string; mcpServers?: McpServerSpec[]; taskId?: string },
    extra?: Partial<OpenSessionSpec>,
  ): Promise<{ spec: SessionOpenSpec; bridge?: unknown }> {
    let mcpServers: McpServerSpec[] = [...(input.mcpServers ?? [])];
    if (this.opts.buildMcpServers) {
      const built = await this.opts.buildMcpServers({ threadId: input.threadId, bindingId: input.bindingId, driverKind: input.driverKind });
      if (built && built.length > 0) mcpServers = [...mcpServers, ...built];
    }
    const bridge = this.opts.buildOmpHostBridge && input.driverKind.startsWith('omp')
      ? this.opts.buildOmpHostBridge({ threadId: input.threadId, bindingId: input.bindingId, driverKind: input.driverKind, cwd: input.cwd })
      : undefined;

    const spec: SessionOpenSpec = {
      cwd: input.cwd,
      bindingId: input.bindingId,
      threadId: input.threadId,
      ...(input.taskId !== undefined ? { taskId: input.taskId } : {}),
      ...(input.model !== undefined ? { model: input.model } : {}),
      ...(input.mode !== undefined ? { mode: input.mode } : {}),
      ...(input.resumeSessionId !== undefined ? { resumeSessionId: input.resumeSessionId } : {}),
      ...(input.resumeSessionFile !== undefined ? { resumeSessionFile: input.resumeSessionFile } : {}),
      ...(input.systemPromptAppend !== undefined ? { systemPromptAppend: input.systemPromptAppend } : {}),
      mcpServers,
      ...(bridge !== undefined ? { hostToolBridge: bridge } : {}),
    };
    if (extra) Object.assign(spec, extra);
    return { spec, ...(bridge !== undefined ? { bridge } : {}) };
  }

  private buildDriverContext(input: { threadId: string; bindingId: string; driverKind: string; cwd: string }, bridge?: unknown): SessionDriverContext {
    const ctx: SessionDriverContext = {
      principalId: this.resolveCallerScope().principalId,
      callerScope: this.resolveCallerScope(),
      worktreeRoot: input.cwd,
      onRequest: async (req: DriverHostRequest): Promise<PermissionOrUserResponse> => {
        if (this.opts.onDriverRequest) return this.opts.onDriverRequest({ threadId: input.threadId, bindingId: input.bindingId, driverKind: input.driverKind }, req);
        if (this.opts.autoApprovePermissions && req.kind === 'permission') {
          const opts = req.request.options ?? [];
          const chosen = opts.find((o) => o.kind === 'allow_once') ?? opts[0];
          if (chosen) return { outcome: 'selected', optionId: chosen.optionId };
        }
        return cancelledResponse();
      },
    };
    if (this.opts.onPolicyCheck) ctx.onPolicyCheck = this.opts.onPolicyCheck;
    if (bridge !== undefined) ctx.hostToolBridge = bridge;
    if (this.opts.toolRegistry) ctx.toolRegistry = this.opts.toolRegistry;
    return ctx;
  }

  private async resolveDriver(driverKind: string, ctx: Partial<DriverFactoryContext>): Promise<AgentDriver> {
    if (this.driverRegistry.has(driverKind)) return this.driverRegistry.getDriver(driverKind, ctx);
    if (this.opts.driverFactory) {
      const d = this.opts.driverFactory(driverKind);
      if (d) {
        this.driverRegistry.register(driverKind, d);
        return this.driverRegistry.getDriver(driverKind, ctx);
      }
    }
    throw makeDomainError(ERROR_CODES.INVALID_INPUT, `no driver available for driverKind '${driverKind}'`, { reasonCode: 'driver_kind_not_registered' });
  }

  private attachManagedEntry(
    binding: SessionBindingRow,
    handle: AgentSessionHandle,
    mode: 'managed' | 'observed',
    opts: { resumeAfterSeq?: number } = {},
  ): ManagedSession {
    const caps = mergeCaps(handle.capabilities);
    const entry: ManagedSession = {
      bindingId: binding.id,
      threadId: binding.threadId,
      ...(binding.taskId !== null ? { taskId: binding.taskId } : {}),
      cwd: String(binding.config.cwd ?? ''),
      driverKind: binding.driverKind,
      mode,
      handle,
      caps,
      openedAt: this.nowFn(),
      turnActive: false,
      closed: false,
      pumpToken: { active: true },
      lastNativeSeq: binding.lastNativeSeq,
      ...(handle.nativeRef?.sessionId !== undefined ? { lastPersistedNativeSessionId: handle.nativeRef.sessionId } : {}),
      ...(handle.nativeRef?.sessionFile !== undefined ? { lastPersistedSessionFile: handle.nativeRef.sessionFile } : {}),
    };
    this.managed.set(binding.id, entry);
    this.bindings.updateNativeRef(binding.id, {
      ...(handle.nativeRef?.sessionId !== undefined ? { sessionId: handle.nativeRef.sessionId } : {}),
      ...(handle.nativeRef?.sessionFile !== undefined ? { sessionFile: handle.nativeRef.sessionFile } : {}),
      capabilities: caps as unknown as Record<string, unknown>,
    });
    this.startPump(entry, opts.resumeAfterSeq);
    return entry;
  }

  private startPump(entry: ManagedSession, afterSeq?: number): void {
    const pump = (async () => {
      try {
        const iter = entry.handle.subscribe(afterSeq);
        for await (const ev of iter) {
          if (!entry.pumpToken.active || entry.closed) break;
          try {
            this.handleRuntimeEvent(entry, ev);
          } catch (evErr) {
            // Isolate a single event mapping failure so the subscription stream stays alive.
            (this as SessionService & { lastPumpEventError?: string }).lastPumpEventError = evErr instanceof Error ? evErr.message : String(evErr);
          }
        }
      } catch {
        // Stream closed/aborted; close path cleans status.
      } finally {
        if (entry.pumpToken.active && !entry.closed) {
          entry.turnActive = false;
          this.bindings.updateBindingStatus(entry.bindingId, 'exited', { clearWriter: true });
          this.emitDomain('binding_state_changed', { eventKind: 'stream_ended', status: 'exited', bindingId: entry.bindingId, driverKind: entry.driverKind }, { threadId: entry.threadId });
          this.notifySettled(entry.bindingId, entry.threadId);
        }
      }
    })();
    this.pumps.add(pump);
    void pump.finally(() => this.pumps.delete(pump));
  }

  private handleRuntimeEvent(entry: ManagedSession, ev: RuntimeEvent): void {
    if (entry.closed || !entry.pumpToken.active) return;
    const raw = ev as unknown as Record<string, unknown>;
    const rtype = typeof raw.type === 'string' ? raw.type : '';
    const nativeSeq = typeof raw.nativeSeq === 'number' ? raw.nativeSeq : 0;
    if (nativeSeq > entry.lastNativeSeq) entry.lastNativeSeq = nativeSeq;

    const basePayload: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(raw)) {
      if (k === 'type' || k === 'eventId' || k === 'bindingId' || k === 'occurredAt' || k === '_meta' || k === 'nativeSeq') continue;
      basePayload[k] = v;
    }
    basePayload.bindingId = entry.bindingId;
    basePayload.threadId = entry.threadId;
    basePayload.runtimeType = rtype;
    if (nativeSeq > 0) basePayload.nativeSeq = nativeSeq;

    const refs = {
      threadId: entry.threadId,
      ...(entry.taskId !== undefined ? { taskId: entry.taskId } : {}),
      ...(typeof raw.eventId === 'string' && raw.eventId.length > 0 ? { dedupeKey: `rt:${entry.bindingId}:${raw.eventId}` } : {}),
    };

    if (rtype === 'message_delta' || rtype === 'tool_progress') {
      if (rtype === 'message_delta') {
        const frame: LiveStreamFrame = {
          kind: 'message_delta',
          bindingId: entry.bindingId,
          occurredAt: typeof raw.occurredAt === 'number' ? raw.occurredAt : this.nowFn(),
          messageId: String(raw.messageId ?? 'msg'),
          contentIndex: typeof raw.contentIndex === 'number' ? raw.contentIndex : 0,
          channel: raw.channel === 'thinking' ? 'thinking' : 'text',
          delta: String(raw.delta ?? ''),
          coalescedCount: 1,
        };
        this.publishLiveFrame(frame);
      } else {
        const frame: LiveStreamFrame = {
          kind: 'tool_progress',
          bindingId: entry.bindingId,
          occurredAt: typeof raw.occurredAt === 'number' ? raw.occurredAt : this.nowFn(),
          toolCallId: String(raw.toolCallId ?? 'tool'),
          ...(raw.toolName !== undefined ? { toolName: String(raw.toolName) } : {}),
          delta: typeof raw.outputDelta === 'string' ? raw.outputDelta : JSON.stringify(raw.progress ?? ''),
          coalescedCount: 1,
        };
        this.publishLiveFrame(frame);
      }
      if (this.opts.liveStreamHub) {
        try {
          this.opts.liveStreamHub.offer(
            { bindingId: entry.bindingId, taskId: entry.taskId ?? '', runId: '', threadId: entry.threadId },
            ev,
          );
        } catch {}
      }
      return;
    }

    switch (rtype) {
      case 'turn_started':
        entry.turnActive = true;
        this.emitDomain('turn_started', basePayload, refs);
        break;
      case 'turn_completed':
        entry.turnActive = false;
        this.emitDomain('turn_completed', basePayload, refs);
        this.confirmPendingDeliveriesForBinding(entry);
        this.notifySettled(entry.bindingId, entry.threadId);
        break;
      case 'session_settled':
        entry.turnActive = false;
        this.bindings.updateBindingStatus(entry.bindingId, 'idle', { clearWriter: false });
        this.emitDomain('session_settled', basePayload, refs);
        this.confirmPendingDeliveriesForBinding(entry);
        this.notifySettled(entry.bindingId, entry.threadId);
        break;
      case 'message_completed': {
        this.emitDomain('message_completed', basePayload, refs);
        break;
      }
      case 'tool_started':
        this.emitDomain('tool_started', basePayload, refs);
        break;
      case 'tool_completed':
        this.emitDomain('tool_completed', basePayload, refs);
        break;
      case 'plan_updated':
      case 'todos_updated':
        this.emitDomain('plan_updated', { ...basePayload, sourceRuntimeType: rtype }, refs);
        break;
      case 'permission_requested':
        this.emitDomain('permission_requested', basePayload, refs);
        break;
      case 'user_input_requested':
        this.emitDomain('user_input_requested', basePayload, refs);
        break;
      case 'request_resolved':
        this.emitDomain('request_resolved', basePayload, refs);
        break;
      case 'context_usage':
      case 'cost_updated':
        this.emitDomain('budget_spent', { ...basePayload, budgetKind: rtype }, refs);
        break;
      case 'context_compaction':
        this.emitDomain('binding_state_changed', { ...basePayload, eventKind: 'context_compaction' }, refs);
        break;
      case 'runtime_exited':
        entry.turnActive = false;
        entry.closed = true;
        entry.pumpToken.active = false;
        this.bindings.updateBindingStatus(entry.bindingId, 'exited', { clearWriter: true });
        this.emitDomain('binding_state_changed', { ...basePayload, eventKind: 'runtime_exited', status: 'exited' }, refs);
        this.notifySettled(entry.bindingId, entry.threadId);
        break;
      case 'raw_extension_observed':
      case 'extension_notice':
        break;
      default:
        this.emitDomain('binding_state_changed', { ...basePayload, eventKind: rtype }, refs);
        break;
    }

    const nativeId = typeof raw.nativeSessionId === 'string' ? raw.nativeSessionId : entry.handle.nativeRef?.sessionId;
    const nativeFile = entry.handle.nativeRef?.sessionFile;
    if ((nativeId && nativeId !== entry.lastPersistedNativeSessionId) || (nativeFile && nativeFile !== entry.lastPersistedSessionFile)) {
      entry.lastPersistedNativeSessionId = nativeId;
      entry.lastPersistedSessionFile = nativeFile;
      this.bindings.updateNativeRef(entry.bindingId, {
        ...(nativeId !== undefined ? { sessionId: nativeId } : {}),
        ...(nativeFile !== undefined ? { sessionFile: nativeFile } : {}),
        lastNativeSeq: entry.lastNativeSeq,
      });
    }

    // Feed delivery marker observer for prompt_delivered tracking.
    try {
      this.observeDeliveriesForRuntimeEvent(entry.bindingId, raw);
    } catch {}
  }

  private observeDeliveriesForRuntimeEvent(bindingId: string, raw: Record<string, unknown>): void {
    const pending = this.deliveryRepo.listByBinding(bindingId, { statuses: ['sent_awaiting_ack', 'uncertain'] });
    if (pending.length === 0) return;
    const tid = this.bindings.getBinding(bindingId)?.threadId;
    const refs = tid !== undefined ? { threadId: tid } : {};
    for (const rec of pending) {
      const before = rec.status;
      const after = this.deliveryMachine.observeRuntimeEvent(rec.deliveryId, raw);
      if (after && before !== 'delivered' && after.status === 'delivered') {
        this.emitDomain('delivery_delivered', { deliveryId: rec.deliveryId, bindingId, marker: after.marker }, refs);
        this.emitDomain('prompt_delivered', { deliveryId: rec.deliveryId, bindingId, logicalTurnKey: after.logicalTurnKey }, refs);
      }
    }
  }

  private confirmPendingDeliveriesForBinding(entry: ManagedSession): void {
    const pending = this.deliveryRepo.listByBinding(entry.bindingId, { statuses: ['sent_awaiting_ack', 'uncertain'] });
    for (const before of pending) {
      if (before.status === 'delivered' || before.status === 'superseded') continue;
      const rec = this.deliveryMachine.confirmDelivery(before.deliveryId, { eventSeq: 0 });
      if (rec.status === 'delivered') {
        const payload = { deliveryId: rec.deliveryId, bindingId: entry.bindingId, logicalTurnKey: rec.logicalTurnKey };
        this.emitDomain('delivery_delivered', payload, { threadId: entry.threadId });
        this.emitDomain('prompt_delivered', payload, { threadId: entry.threadId });
      }
    }
  }

  private publishLiveFrame(frame: LiveStreamFrame): void {
    let threadIdForFrame: string | undefined;
    if ([...this.liveListeners].some((l) => l.threadId !== undefined)) {
      threadIdForFrame = this.bindings.getBinding(frame.bindingId)?.threadId;
    }
    for (const l of this.liveListeners) {
      if (l.bindingId !== undefined && l.bindingId !== frame.bindingId) continue;
      if (l.threadId !== undefined && l.threadId !== threadIdForFrame) continue;
      l.queue.push(frame);
    }
  }

  subscribeLive(filter: { threadId?: string; bindingId?: string; signal?: AbortSignal } = {}): AsyncIterable<LiveStreamFrame> {
    const q = createAsyncQueue<LiveStreamFrame>();
    const entry = { ...(filter.threadId !== undefined ? { threadId: filter.threadId } : {}), ...(filter.bindingId !== undefined ? { bindingId: filter.bindingId } : {}), queue: q };
    this.liveListeners.add(entry);
    const remove = () => this.liveListeners.delete(entry);
    if (filter.signal) {
      if (filter.signal.aborted) remove();
      else filter.signal.addEventListener('abort', remove, { once: true });
    }
    const base = q.iterable()[Symbol.asyncIterator]();
    return {
      [Symbol.asyncIterator]() {
        return {
          next: () => base.next(),
          async return() {
            remove();
            await base.return?.(undefined);
            return { value: undefined, done: true as const };
          },
        };
      },
    };
  }

  getThreadEvents(input: { threadId: string; afterSeq?: number; beforeSeq?: number; limit?: number }): { events: DomainEvent[]; nextAfterSeq: number; hasMore: boolean } {
    const limit = Math.min(500, Math.max(1, input.limit ?? 100));
    const afterSeq = Math.max(0, input.afterSeq ?? 0);
    const params: Array<string | number> = [input.threadId, afterSeq];
    let sql = 'SELECT * FROM events WHERE thread_id = ? AND seq > ?';
    if (input.beforeSeq !== undefined) {
      sql += ' AND seq < ?';
      params.push(input.beforeSeq);
    }
    sql += ' ORDER BY seq ASC LIMIT ?';
    params.push(limit + 1);
    const rows = this.db.prepare(sql).all(...params) as Array<Record<string, unknown>>;
    const hasMore = rows.length > limit;
    const slice = hasMore ? rows.slice(0, limit) : rows;
    const events = slice.map(mapEventRow);
    const nextAfterSeq = events.length > 0 ? Number((events[events.length - 1] as unknown as { seq: number }).seq) : afterSeq;
    return { events, nextAfterSeq, hasMore };
  }

  subscribeThreadEvents(input: { threadId: string; afterSeq?: number; signal?: AbortSignal; limit?: number }): AsyncIterable<DomainEvent> {
    return createThreadEventIterable(this, input);
  }

  private notifySettled(bindingId: string, threadId: string): void {
    for (const key of [bindingId, threadId]) {
      const arr = this.settledWaiters.get(key);
      if (arr && arr.length > 0) {
        this.settledWaiters.delete(key);
        for (const fn of arr) fn();
      }
    }
  }

  waitForSettled(input: { threadId: string; bindingId?: string; timeoutMs?: number }): Promise<{ settled: boolean }> {
    const m = input.bindingId
      ? this.managed.get(input.bindingId)
      : [...this.managed.values()].find((x) => x.threadId === input.threadId && !x.closed && x.mode === 'managed');
    if (!m || !m.turnActive) return Promise.resolve({ settled: true });
    const timeoutMs = input.timeoutMs ?? 10_000;
    return new Promise<{ settled: boolean }>((resolve) => {
      const key = m.bindingId;
      const list = this.settledWaiters.get(key) ?? [];
      let done = false;
      const finish = () => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        resolve({ settled: true });
      };
      const timer = setTimeout(() => {
        if (done) return;
        done = true;
        resolve({ settled: false });
      }, timeoutMs);
      timer.unref?.();
      list.push(finish);
      this.settledWaiters.set(key, list);
    });
  }

  private getLiveManaged(bindingId: string): ManagedSession | undefined {
    const m = this.managed.get(bindingId);
    return m && !m.closed ? m : undefined;
  }

  private async openDriverHandle(
    row: SessionBindingRow,
    opts: { model?: string; resumeSessionId?: string; resumeSessionFile?: string; systemPromptAppend?: string; mcpServers?: McpServerSpec[]; openOverrides?: Partial<OpenSessionSpec>; mode?: string },
  ): Promise<ManagedSession> {
    const cwd = String(row.config.cwd ?? '');
    const { spec, bridge } = await this.buildOpenSpec(
      {
        threadId: row.threadId,
        bindingId: row.id,
        driverKind: row.driverKind,
        cwd,
        ...(opts.model !== undefined ? { model: opts.model } : {}),
        ...(opts.mode !== undefined ? { mode: opts.mode } : {}),
        ...(opts.resumeSessionId !== undefined ? { resumeSessionId: opts.resumeSessionId } : {}),
        ...(opts.resumeSessionFile !== undefined ? { resumeSessionFile: opts.resumeSessionFile } : {}),
        ...(opts.systemPromptAppend !== undefined ? { systemPromptAppend: opts.systemPromptAppend } : {}),
        ...(opts.mcpServers !== undefined ? { mcpServers: opts.mcpServers } : {}),
        ...(row.taskId !== null ? { taskId: row.taskId } : {}),
      },
      opts.openOverrides,
    );
    const instanceConfig = this.opts.instanceConfigFor?.(row.driverKind);
    const factoryCtx: Partial<DriverFactoryContext> = {};
    if (instanceConfig) factoryCtx.instanceConfig = instanceConfig;
    if (this.opts.toolRegistry) factoryCtx.toolRegistry = this.opts.toolRegistry;
    if (bridge !== undefined) factoryCtx.hostToolBridge = bridge;
    if (spec.mcpServers) factoryCtx.mcpServers = spec.mcpServers;

    const driver = await this.resolveDriver(row.driverKind, factoryCtx);
    const dctx = this.buildDriverContext({ threadId: row.threadId, bindingId: row.id, driverKind: row.driverKind, cwd }, bridge);
    const handle = await driver.open(spec, dctx);
    const attached = this.attachManagedEntry(row, handle, 'managed');
    return attached;
  }

  private async ensureLiveHandle(row: SessionBindingRow): Promise<ManagedSession> {
    const existing = this.getLiveManaged(row.id);
    if (existing) return existing;
    const managed = await this.openDriverHandle(row, {
      ...(row.nativeSessionId ? { resumeSessionId: row.nativeSessionId } : {}),
      ...(row.sessionFilePath ? { resumeSessionFile: row.sessionFilePath } : {}),
      ...(row.config.model !== undefined ? { model: String(row.config.model) } : {}),
      ...(row.config.mode !== undefined ? { mode: String(row.config.mode) } : {}),
    });
    try {
      await reconcilePendingDeliveries({
        bindingId: row.id,
        driverHandle: managed.handle as unknown as Parameters<typeof reconcilePendingDeliveries>[0]['driverHandle'],
        machine: this.deliveryMachine,
        repo: this.deliveryRepo,
        db: this.db,
        ...(this.artifactStore ? { artifactStore: this.artifactStore } : {}),
        isIdle: () => !managed.turnActive,
      });
    } catch {}
    return managed;
  }

  async openOrAttach(input: OpenOrAttachInput): Promise<OpenOrAttachResult> {
    if (this.closedAll) throw makeDomainError(ERROR_CODES.CANCELLED, 'SessionService is closed', { reasonCode: 'session_service_closed' });
    if (!input.cwd || !input.driverKind) throw makeDomainError(ERROR_CODES.INVALID_INPUT, 'cwd and driverKind are required');

    if (input.mode === 'observed') {
      return this.openObservedInternal(input);
    }

    const threadId = input.threadId ?? `thr_${randomUUID().slice(0, 12)}`;
    const now = this.nowFn();
    inTransaction(this.db, () => {
      ensureThreadAndTaskInTx(this.db, threadId, input.taskId, now);
    });

    const liveIds = new Set([...this.managed.values()].filter((m) => !m.closed).map((m) => m.bindingId));
    this.bindings.reclaimStaleWriterLeasesForThread(threadId, liveIds);

    const existingWriter = this.bindings.getActiveWriterBinding(threadId);
    if (existingWriter && input.reuseExisting !== false) {
      if (existingWriter.driverKind === input.driverKind) {
        const m = await this.ensureLiveHandle(existingWriter);
        const row = this.bindings.getBindingOrThrow(existingWriter.id);
        return {
          threadId,
          bindingId: row.id,
          driverKind: row.driverKind,
          mode: 'managed',
          status: row.status,
          activeWriter: true,
          attached: true,
          ...(m.handle.nativeRef?.sessionId !== undefined ? { nativeSessionId: m.handle.nativeRef.sessionId } : {}),
          capabilities: mergeCaps(m.handle.capabilities),
          binding: row,
        };
      }
      throw makeDomainError(ERROR_CODES.WORKTREE_BUSY, `thread ${threadId} already has an active writer on driver '${existingWriter.driverKind}'; use switchDriver`, {
        reasonCode: 'active_writer_exists',
        details: { activeBindingId: existingWriter.id, activeDriverKind: existingWriter.driverKind },
      });
    }

    return this.withThreadLock(threadId, async () => {
      // Re-check inside lock
      const writerNow = this.bindings.getActiveWriterBinding(threadId);
      if (writerNow && this.getLiveManaged(writerNow.id)) {
        if (writerNow.driverKind === input.driverKind && input.reuseExisting !== false) {
          const m = await this.ensureLiveHandle(writerNow);
          return {
            threadId,
            bindingId: writerNow.id,
            driverKind: writerNow.driverKind,
            mode: 'managed',
            status: writerNow.status,
            activeWriter: true,
            attached: true,
            ...(m.handle.nativeRef?.sessionId !== undefined ? { nativeSessionId: m.handle.nativeRef.sessionId } : {}),
            capabilities: mergeCaps(m.handle.capabilities),
            binding: this.bindings.getBindingOrThrow(writerNow.id),
          };
        }
        throw makeDomainError(ERROR_CODES.WORKTREE_BUSY, 'another active writer holds thread', { reasonCode: 'active_writer_exists' });
      }

      const bindingId = `bind_${randomUUID().slice(0, 16)}`;
      // Reserve writer slot atomically via unique partial index on active_writer_key.
      let row: SessionBindingRow;
      try {
        row = this.bindings.createBinding({
          id: bindingId,
          threadId,
          ...(input.taskId !== undefined ? { taskId: input.taskId } : {}),
          driverKind: input.driverKind,
          status: 'opening',
          activeWriter: true,
          config: {
            cwd: input.cwd,
            mode: 'managed',
            ...(input.model !== undefined ? { model: input.model } : {}),
            ...(input.profile !== undefined ? { profile: input.profile } : {}),
          },
        });
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        if (msg.includes('UNIQUE') || msg.includes('constraint')) {
          throw makeDomainError(ERROR_CODES.WORKTREE_BUSY, 'active writer lease already held for thread', { reasonCode: 'writer_lease_unique_conflict' });
        }
        throw err;
      }

      try {
        const managed = await this.openDriverHandle(row, {
          ...(input.model !== undefined ? { model: input.model } : {}),
          ...(input.resumeSessionId !== undefined ? { resumeSessionId: input.resumeSessionId } : {}),
          ...(input.resumeSessionFile !== undefined ? { resumeSessionFile: input.resumeSessionFile } : {}),
          ...(input.systemPromptAppend !== undefined ? { systemPromptAppend: input.systemPromptAppend } : {}),
          ...(input.mcpServers !== undefined ? { mcpServers: input.mcpServers } : {}),
        });
        this.bindings.updateBindingStatus(bindingId, 'active', { clearWriter: false });
        const finalRow = this.bindings.getBindingOrThrow(bindingId);
        this.emitDomain(
          'binding_opened',
          { bindingId, threadId, driverKind: input.driverKind, mode: 'managed', nativeSessionId: managed.handle.nativeRef?.sessionId ?? null },
          { threadId, ...(input.taskId !== undefined ? { taskId: input.taskId } : {}) },
        );
        return {
          threadId,
          bindingId,
          driverKind: input.driverKind,
          mode: 'managed',
          status: 'active',
          activeWriter: true,
          attached: false,
          ...(managed.handle.nativeRef?.sessionId !== undefined ? { nativeSessionId: managed.handle.nativeRef.sessionId } : {}),
          capabilities: mergeCaps(managed.handle.capabilities),
          binding: finalRow,
        };
      } catch (err) {
        this.bindings.updateBindingStatus(bindingId, 'open_failed', { clearWriter: true });
        this.emitDomain('binding_state_changed', { eventKind: 'open_failed', bindingId, driverKind: input.driverKind, status: 'open_failed' }, { threadId });
        throw err;
      }
    });
  }

  private confineObservedPath(filePath: string): string {
    let real: string;
    try {
      real = fs.realpathSync(filePath);
    } catch {
      throw makeDomainError(ERROR_CODES.INVALID_INPUT, `observed session path does not exist: ${filePath}`, { reasonCode: 'observed_path_missing' });
    }
    if (this.opts.allowedObservedRoots && this.opts.allowedObservedRoots.length > 0) {
      const ok = this.opts.allowedObservedRoots.some((r) => {
        let rootReal: string;
        try { rootReal = fs.realpathSync(r); } catch { return false; }
        return real === rootReal || real.startsWith(rootReal.endsWith(path.sep) ? rootReal : rootReal + path.sep);
      });
      if (!ok) {
        throw makeDomainError(ERROR_CODES.POLICY_DENIED, 'observed session path is outside allowed omp session roots', { reasonCode: 'observed_path_outside_roots' });
      }
    }
    return real;
  }

  private async openObservedInternal(input: OpenOrAttachInput): Promise<OpenOrAttachResult> {
    const sourceFile = input.sourceFile ? this.confineObservedPath(input.sourceFile) : undefined;
    const threadId = input.threadId ?? `thr_obs_${randomUUID().slice(0, 10)}`;
    const now = this.nowFn();
    inTransaction(this.db, () => {
      ensureThreadAndTaskInTx(this.db, threadId, input.taskId, now);
    });
    const binding = this.bindings.createBinding({
      threadId,
      ...(input.taskId !== undefined ? { taskId: input.taskId } : {}),
      driverKind: input.driverKind,
      driverInstanceId: 'observed',
      status: 'observed',
      activeWriter: false,
      ...(input.sessionId !== undefined ? { nativeSessionId: input.sessionId } : {}),
      ...(sourceFile !== undefined ? { sessionFilePath: sourceFile } : {}),
      config: {
        originKind: 'observed',
        leaseOwner: 'unknown',
        mode: 'observed',
        ...(sourceFile !== undefined ? { sourceFile } : {}),
      },
    });

    let sessionId = input.sessionId;
    if (sourceFile) {
      const res = await this.observedObserver.observeFile(sourceFile, { threadId, bindingId: binding.id, ...(sessionId !== undefined ? { sessionId } : {}) });
      sessionId = res.sessionId;
    }
    this.emitDomain('binding_opened', { bindingId: binding.id, threadId, driverKind: input.driverKind, mode: 'observed', originKind: 'observed' }, { threadId });
    const finalRow = this.bindings.getBindingOrThrow(binding.id);
    return {
      threadId,
      bindingId: binding.id,
      driverKind: input.driverKind,
      mode: 'observed',
      status: 'observed',
      activeWriter: false,
      attached: false,
      ...(sessionId !== undefined ? { nativeSessionId: sessionId } : {}),
      capabilities: mergeCaps(undefined),
      binding: finalRow,
    };
  }

  async attachObserved(input: { path: string; threadId?: string; sessionId?: string }): Promise<OpenOrAttachResult> {
    return this.openOrAttach({
      ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
      cwd: path.dirname(input.path),
      driverKind: 'omp-rpc',
      mode: 'observed',
      sourceFile: input.path,
      ...(input.sessionId !== undefined ? { sessionId: input.sessionId } : {}),
    });
  }

  private resolveTargetWriterBinding(input: { threadId: string; bindingId?: string }): SessionBindingRow {
    const b = input.bindingId ? this.bindings.getBindingOrThrow(input.bindingId) : this.bindings.getActiveWriterBinding(input.threadId);
    if (!b) {
      throw makeDomainError(ERROR_CODES.SESSION_LEASED, `thread ${input.threadId} has no active writer binding (observed sessions are read-only)`, {
        reasonCode: 'no_active_writer_binding',
      });
    }
    if (b.threadId !== input.threadId) {
      throw makeDomainError(ERROR_CODES.POLICY_DENIED, 'bindingId does not belong to threadId', { reasonCode: 'binding_thread_mismatch' });
    }
    return b;
  }

  async prompt(inputOrThreadId: SessionPromptInput | string, textArg?: string, opts: Partial<SessionPromptInput> = {}): Promise<Record<string, unknown>> {
    const input: SessionPromptInput = typeof inputOrThreadId === 'string'
      ? { threadId: inputOrThreadId, text: textArg ?? '', ...opts }
      : inputOrThreadId;
    const text = input.text ?? input.prompt ?? textFromBlocks(input.content);
    if (!text) throw makeDomainError(ERROR_CODES.INVALID_INPUT, 'prompt text must be non-empty');

    if (input.mode === 'steer') return this.steer({ threadId: input.threadId, text, ...(input.bindingId !== undefined ? { bindingId: input.bindingId } : {}), ...(input.controllerId !== undefined ? { controllerId: input.controllerId } : {}), ...(input.fallbackToPrompt !== undefined ? { fallbackToPrompt: input.fallbackToPrompt } : {}) });

    const leaseCheck = this.controllerLeases.assertCallerAllowed(input.threadId, input.controllerId);
    if (!leaseCheck.ok) throw makeDomainError(ERROR_CODES.SESSION_LEASED, 'another controller holds interactive lease', { reasonCode: leaseCheck.reasonCode });

    const row = this.resolveTargetWriterBinding({ threadId: input.threadId, ...(input.bindingId !== undefined ? { bindingId: input.bindingId } : {}) });
    if (row.status === 'observed' || row.config.originKind === 'observed') {
      throw makeDomainError(ERROR_CODES.POLICY_DENIED, 'observed session is read-only and cannot be prompted', { reasonCode: 'observed_read_only' });
    }
    const managed = await this.ensureLiveHandle(row);

    const logicalTurnKey = input.logicalTurnKey ?? `lt:${managed.bindingId}:${input.localPromptId ?? randomUUID().slice(0, 12)}`;
    const prepared = await this.deliveryMachine.prepareDelivery({
      threadId: managed.threadId,
      bindingId: managed.bindingId,
      logicalTurnKey,
      payloadText: text,
    });

    if (prepared.delivery.status === 'delivered') {
      return {
        localPromptId: prepared.deliveryId,
        deliveryId: prepared.deliveryId,
        bindingId: managed.bindingId,
        threadId: managed.threadId,
        status: 'delivered',
        deduplicated: true,
      };
    }

    if (prepared.created) {
      this.emitDomain(
        'prompt_sent',
        { bindingId: managed.bindingId, text: safeRedactedText(text), logicalTurnKey, deliveryId: prepared.deliveryId, localPromptId: prepared.deliveryId, source: 'user_or_client' },
        { threadId: managed.threadId },
      );
      this.emitDomain('delivery_prepared', { deliveryId: prepared.deliveryId, bindingId: managed.bindingId, logicalTurnKey }, { threadId: managed.threadId });
    }

    managed.turnActive = true;
    const sendRes = await this.deliveryMachine.sendPreparedDelivery({
      deliveryId: prepared.deliveryId,
      driverHandle: {
        send: (prompt, signal) => managed.handle.send(prompt as PromptInput, signal ?? new AbortController().signal),
      },
    });

    if (sendRes.status === 'uncertain' || sendRes.error !== undefined) {
      this.emitDomain('prompt_uncertain', { deliveryId: prepared.deliveryId, bindingId: managed.bindingId, error: sendRes.error ?? 'send_uncertain', logicalTurnKey }, { threadId: managed.threadId });
      return { localPromptId: prepared.deliveryId, deliveryId: prepared.deliveryId, bindingId: managed.bindingId, threadId: managed.threadId, status: 'uncertain', error: sendRes.error ?? 'send_uncertain' };
    }

    this.bindings.updateBindingStatus(managed.bindingId, 'running', { clearWriter: false });
    this.emitDomain('delivery_sent', { deliveryId: prepared.deliveryId, bindingId: managed.bindingId, logicalTurnKey }, { threadId: managed.threadId });
    return {
      localPromptId: prepared.deliveryId,
      deliveryId: prepared.deliveryId,
      bindingId: managed.bindingId,
      threadId: managed.threadId,
      status: 'sent',
      sent: true,
      ack: sendRes.ack ?? null,
    };
  }

  async steer(inputOrThreadId: SessionPromptInput | string, textArg?: string, opts: Partial<SessionPromptInput> = {}): Promise<Record<string, unknown>> {
    const input: SessionPromptInput = typeof inputOrThreadId === 'string'
      ? { threadId: inputOrThreadId, text: textArg ?? '', ...opts }
      : inputOrThreadId;
    const text = input.text ?? input.prompt ?? '';
    if (!text) throw makeDomainError(ERROR_CODES.INVALID_INPUT, 'steer text must be non-empty');

    const leaseCheck = this.controllerLeases.assertCallerAllowed(input.threadId, input.controllerId);
    if (!leaseCheck.ok) throw makeDomainError(ERROR_CODES.SESSION_LEASED, 'another controller holds interactive lease', { reasonCode: leaseCheck.reasonCode });

    const row = this.resolveTargetWriterBinding({ threadId: input.threadId, ...(input.bindingId !== undefined ? { bindingId: input.bindingId } : {}) });
    const managed = await this.ensureLiveHandle(row);
    const signal = new AbortController().signal;
    try {
      const ack = await managed.handle.steer({ text }, signal);
      if (ack.kind === 'injected') {
        this.emitDomain('prompt_sent', { bindingId: managed.bindingId, text: safeRedactedText(text), mode: 'steer', steerOutcome: 'injected' }, { threadId: managed.threadId });
        return { status: 'steered', kind: 'injected', bindingId: managed.bindingId, threadId: managed.threadId };
      }
      if (input.fallbackToPrompt === false) {
        return { status: ack.kind === 'unsupported' ? 'unsupported' : 'prompt_required', kind: ack.kind, steerAck: ack, bindingId: managed.bindingId, threadId: managed.threadId };
      }
      const p = await this.prompt({ threadId: managed.threadId, text, bindingId: managed.bindingId });
      return { status: 'fallback_prompt', steerAck: ack, prompt: p, bindingId: managed.bindingId, threadId: managed.threadId };
    } catch (err) {
      if (input.fallbackToPrompt === false) throw err;
      const p = await this.prompt({ threadId: managed.threadId, text, bindingId: managed.bindingId });
      return { status: 'fallback_prompt', kind: 'prompt_required', prompt: p, bindingId: managed.bindingId, threadId: managed.threadId };
    }
  }

  async interrupt(inputOrThreadId: string | { threadId: string; bindingId?: string; reason?: string }, reasonArg?: string): Promise<Record<string, unknown>> {
    const input = typeof inputOrThreadId === 'string' ? { threadId: inputOrThreadId, ...(reasonArg !== undefined ? { reason: reasonArg } : {}) } : inputOrThreadId;
    const row = this.resolveTargetWriterBinding({ threadId: input.threadId, ...(input.bindingId !== undefined ? { bindingId: input.bindingId } : {}) });
    const managed = await this.ensureLiveHandle(row);
    const reason = input.reason ?? 'user_interrupt';
    await managed.handle.interrupt(reason);
    managed.turnActive = false;
    this.bindings.updateBindingStatus(managed.bindingId, 'idle', { clearWriter: false });
    this.emitDomain('binding_state_changed', { eventKind: 'interrupt', status: 'idle', reason, bindingId: managed.bindingId }, { threadId: managed.threadId });
    this.notifySettled(managed.bindingId, managed.threadId);
    return { ok: true, interrupted: true, bindingId: managed.bindingId, threadId: managed.threadId };
  }

  acquireInteractiveLease(input: { threadId: string; controllerId: string; ttlMs?: number; takeover?: boolean; reason?: string }): AcquireInteractiveLeaseResult {
    return this.controllerLeases.acquire(input);
  }

  async rollbackConversationAndFiles(input: {
    threadId: string;
    bindingId?: string;
    targetTreeHash?: string;
    nativeCursor?: NativeCursor;
    fallback?: 'none' | 'file_only' | 'conversation_only';
    allowFileOnlyFallback?: boolean;
  }): Promise<Record<string, unknown>> {
    const row = input.bindingId ? this.bindings.getBindingOrThrow(input.bindingId) : this.resolveTargetWriterBinding({ threadId: input.threadId });
    const managed = await this.ensureLiveHandle(row);
    const caps = mergeCaps(managed.handle.capabilities);
    const extras = managed.handle as unknown as SessionHandleExtras;
    const canRewindConversation = caps.nativeConversationRewind === true && typeof extras.rewindConversation === 'function';
    const fallback = input.fallback ?? (input.allowFileOnlyFallback ? 'file_only' : 'none');

    if (!canRewindConversation) {
      if (fallback === 'file_only' && input.targetTreeHash && this.opts.restoreFilesToTree) {
        const cwd = String(row.config.cwd ?? managed.cwd);
        await this.opts.restoreFilesToTree(cwd, input.targetTreeHash);
        this.emitDomain('checkpoint_restored', { mode: 'file_only_fallback', treeHash: input.targetTreeHash, conversationRewound: false, bindingId: managed.bindingId }, { threadId: managed.threadId });
        return { ok: true, mode: 'file_only', conversationRewound: false, filesRestored: true, fallbackUsed: true, options: ['file_only', 'fork_thread_from_point'] };
      }
      throw makeDomainError(
        ERROR_CODES.UNSUPPORTED_CAPABILITY,
        'provider does not support native conversation rewind; explicit fallback option required (fallback: "file_only" or forkThread)',
        {
          reasonCode: 'conversation_rollback_unsupported',
          details: {
            options: ['file_only', 'fork_thread'],
            nativeConversationRewind: caps.nativeConversationRewind,
            filesTouched: false,
          },
        },
      );
    }

    await extras.rewindConversation!(input.nativeCursor);
    let filesRestored = false;
    if (fallback !== 'conversation_only' && input.targetTreeHash && this.opts.restoreFilesToTree) {
      const cwd = String(row.config.cwd ?? managed.cwd);
      await this.opts.restoreFilesToTree(cwd, input.targetTreeHash);
      filesRestored = true;
    }
    this.emitDomain('checkpoint_restored', { mode: filesRestored ? 'conversation_and_files' : 'conversation_only', conversationRewound: true, filesRestored, bindingId: managed.bindingId }, { threadId: managed.threadId });
    return { ok: true, mode: filesRestored ? 'conversation_and_files' : 'conversation_only', conversationRewound: true, filesRestored, fallbackUsed: false };
  }

  private buildCandidates(threadId: string): CapsuleHistoricalItem[] {
    const rows = this.db
      .prepare("SELECT event_id, seq, type, payload_json FROM events WHERE thread_id = ? AND type IN ('prompt_sent','message_completed') ORDER BY seq ASC LIMIT 2000")
      .all(threadId) as Array<{ event_id: string; seq: number; type: string; payload_json: string }>;
    const items: CapsuleHistoricalItem[] = [];
    for (const r of rows) {
      const p = JSON.parse(r.payload_json) as Record<string, unknown>;
      if (r.type === 'prompt_sent') {
        const text = typeof p.text === 'string' ? p.text : '';
        if (text.trim()) items.push({ itemId: r.event_id, role: 'user', kind: 'user_message', text, seq: r.seq, automatedPrompt: false, usageLimitResume: false, compactionCommand: false });
      } else {
        const text = typeof p.text === 'string' && p.text.trim() ? p.text : textFromBlocks(p.blocks ?? p.content);
        if (text.trim()) {
          const roleRaw = typeof p.role === 'string' ? p.role : 'assistant';
          const role = roleRaw === 'user' || roleRaw === 'assistant' || roleRaw === 'system' || roleRaw === 'tool' ? roleRaw : 'assistant';
          items.push({ itemId: r.event_id, role, kind: 'message', text, seq: r.seq, automatedPrompt: false, usageLimitResume: false, compactionCommand: false });
        }
      }
    }
    return items;
  }

  async previewCapsule(input: CapsulePreviewInput): Promise<Record<string, unknown>> {
    const strategyDecision = decideSwitchStrategy({ targetDriverKind: input.targetDriverKind, ...(input.strategy !== undefined ? { strategy: input.strategy } : {}) });
    const blocks = this.contextStore.listActiveBlocks(input.threadId);
    const findBlockText = (kinds: string[]): string | undefined => {
      for (const k of kinds) {
        const b = blocks.find((x) => x.kind === k);
        if (!b) continue;
        if (typeof b.content === 'string' && b.content.trim()) return b.content;
        if (b.content && typeof b.content === 'object') {
          const o = b.content as Record<string, unknown>;
          for (const key of ['text', 'objective', 'goal', 'summary']) if (typeof o[key] === 'string' && (o[key] as string).trim()) return o[key] as string;
        }
      }
      return undefined;
    };
    const candidates = this.buildCandidates(input.threadId);
    const firstUserText = candidates.find((c) => c.role === 'user')?.text;
    const thRow = this.db.prepare('SELECT title FROM threads WHERE id = ?').get(input.threadId) as { title: string | null } | undefined;
    const objective = findBlockText(['objective', 'goal', 'brief']) ?? firstUserText ?? thRow?.title ?? 'Continue cross-harness task';
    const acceptanceText = findBlockText(['acceptance', 'acceptance_criteria']);
    const acceptanceCriteria = acceptanceText
      ? [{ id: 'acc_1', text: acceptanceText, checkKind: 'manual', required: true }]
      : this.acceptanceCriteriaFromTask(input.threadId);
    const constraints = this.constraintsFromBlocks(blocks);
    const planBlock = this.contextStore.getLatestBlock(input.threadId, 'plan_proposal');
    const planContent = planBlock?.content as { steps?: unknown[]; summary?: string } | undefined;
    const remainingSteps = Array.isArray(planContent?.steps)
      ? planContent!.steps!.map((s, i) => ({ id: `step_${i + 1}`, title: typeof s === 'string' ? s : JSON.stringify(s), status: 'pending' }))
      : [];

    const cwd = input.cwd ?? this.defaultCwdForThread(input.threadId);
    const treeHash = input.treeHash ?? await this.safeComputeTreeHash(cwd);
    const contextBoundarySeq = this.getContextBoundarySeq(input.threadId);
    const capKind = this.toCapsuleDriverKind(input.targetDriverKind);
    const tokenBudget = input.tokenBudget ?? this.opts.tokenBudgetDefault ?? 16_000;

    // IMPORTANT: preview passes NO artifactStore so compileCapsule never writes CAS blobs, and never creates bindings/deliveries.
    const compiled = await compileCapsule({
      threadId: input.threadId,
      strategy: input.strategy && input.strategy !== 'auto' ? strategyDecision.strategy : strategyDecision.needsCapsule ? strategyDecision.strategy : 'structured_capsule_delta',
      handoffKind: input.strategy && input.strategy !== 'auto' ? strategyDecision.handoffKind : 'full_summary',
      source: {
        fromBindings: this.bindings.listBindingsForThread(input.threadId).map((b) => ({ driverKind: b.driverKind, ...(b.nativeSessionId !== null ? { nativeSessionId: b.nativeSessionId } : {}) })),
        eventSeqRange: { from: contextBoundarySeq, to: candidates.reduce((m, c) => Math.max(m, c.seq ?? 0), contextBoundarySeq) },
      },
      target: {
        bindingId: `preview_${input.threadId}`,
        driverKind: capKind,
        tokenBudget,
        configuredCapTokens: tokenBudget,
      },
      hardContract: {
        objective,
        originalUserRequestText: firstUserText ?? objective,
        ...(constraints.length > 0 ? { constraints } : {}),
        ...(acceptanceCriteria.length > 0 ? { acceptanceCriteria } : {}),
      },
      workspace: {
        repoRootOrWorktree: cwd,
        treeHash,
      },
      candidates,
      contextBoundarySeq,
      ...(remainingSteps.length > 0 ? { planAndProgress: { remainingSteps } } : {}),
      ...(input.threadId && this.opts.collectVerificationState ? { verificationAndFailures: this.opts.collectVerificationState(input.threadId) ?? {} } : {}),
      contextStore: this.contextStore,
      recordsRepo: this.recordsRepo,
    });

    const omittedCount = compiled.capsule.delta.omittedCount;
    return {
      threadId: input.threadId,
      targetDriverKind: input.targetDriverKind,
      strategy: compiled.capsule.strategy,
      handoffKind: compiled.capsule.source.handoffKind,
      capsuleHash: compiled.hash,
      hash: compiled.hash,
      estimatedTokens: compiled.estimatedTokens,
      tokenBudget,
      omittedCount,
      omittedItemIds: compiled.capsule.delta.omittedItemIds,
      renderedMarkdown: compiled.renderedMarkdown,
      capsule: compiled.capsule,
    };
  }

  async capsulePreview(input: CapsulePreviewInput): Promise<Record<string, unknown>> {
    return this.previewCapsule(input);
  }

  private acceptanceCriteriaFromTask(threadId: string): Array<{ id: string; text: string; checkKind: string; required: boolean }> {
    const r = this.db.prepare('SELECT t.spec_json FROM threads th JOIN tasks t ON t.id = th.task_id WHERE th.id = ?').get(threadId) as { spec_json: string } | undefined;
    if (!r) return [];
    try {
      const spec = JSON.parse(r.spec_json) as { acceptanceCriteria?: unknown; acceptance?: unknown };
      const list = Array.isArray(spec.acceptanceCriteria) ? spec.acceptanceCriteria : Array.isArray(spec.acceptance) ? spec.acceptance : [];
      return list.filter((x): x is string => typeof x === 'string').map((s, i) => ({ id: `acc_${i + 1}`, text: s, checkKind: 'manual', required: true }));
    } catch {
      return [];
    }
  }

  private constraintsFromBlocks(blocks: Array<{ kind: string; version: number; content: unknown }>): Array<{ id: string; version: number; summary: string }> {
    const b = blocks.find((x) => x.kind === 'constraints');
    if (!b) return [];
    if (typeof b.content === 'string') return [{ id: 'c_constraints', version: b.version, summary: b.content }];
    if (b.content && typeof b.content === 'object') {
      const items = (b.content as { items?: unknown }).items;
      if (Array.isArray(items)) return items.filter((x): x is string => typeof x === 'string').map((s, i) => ({ id: `c_${i + 1}`, version: b.version, summary: s }));
      if (typeof (b.content as { text?: unknown }).text === 'string') return [{ id: 'c_constraints', version: b.version, summary: (b.content as { text: string }).text }];
    }
    return [];
  }

  private getContextBoundarySeq(threadId: string): number {
    const r = this.db.prepare('SELECT context_boundary_seq FROM thread_heads WHERE thread_id = ?').get(threadId) as { context_boundary_seq: number } | undefined;
    return r ? Number(r.context_boundary_seq) : 0;
  }

  private defaultCwdForThread(threadId: string): string {
    const b = this.bindings.listBindingsForThread(threadId).find((x) => typeof x.config.cwd === 'string');
    return b ? String(b.config.cwd) : process.cwd();
  }

  private toCapsuleDriverKind(driverKind: string): 'omp-rpc' | 'acp-v1' | 'replay' {
    if (driverKind === 'replay') return 'replay';
    if (driverKind.startsWith('omp')) return 'omp-rpc';
    if (driverKind === 'acp-v1') return 'acp-v1';
    return 'acp-v1';
  }

  private async safeComputeTreeHash(cwd: string): Promise<string> {
    if (this.opts.computeTreeHash) return this.opts.computeTreeHash(cwd);
    try {
      return await computeWorktreeTreeHash(cwd);
    } catch {
      return '0'.repeat(40);
    }
  }

  async switchDriver(input: SwitchDriverInput): Promise<SwitchDriverResult> {
    return this.withThreadLock(input.threadId, async () => {
      const oldBinding = this.bindings.getActiveWriterBinding(input.threadId);
      let oldManaged = oldBinding ? this.getLiveManaged(oldBinding.id) : undefined;
      if (oldBinding && !oldManaged) {
        try { oldManaged = await this.ensureLiveHandle(oldBinding); } catch { oldManaged = undefined; }
      }

      // 1. Writer mutual exclusion check BEFORE any side effects on bindings/files.
      if (oldBinding && oldManaged) {
        const extras = oldManaged.handle as unknown as SessionHandleExtras;
        let bgBusy = false;
        if (typeof extras.isBackgroundWriterActive === 'function') bgBusy = Boolean(await extras.isBackgroundWriterActive());
        else if (typeof extras.backgroundWriterActive === 'boolean') bgBusy = extras.backgroundWriterActive;
        if (this.opts.isBackgroundWriterActive) {
          bgBusy = bgBusy || Boolean(await this.opts.isBackgroundWriterActive({ threadId: input.threadId, bindingId: oldBinding.id, cwd: String(oldBinding.config.cwd ?? input.cwd ?? '') }));
        }
        const busy = oldManaged.turnActive || bgBusy;
        if (busy) {
          let canYield = false;
          if (typeof extras.canYieldWriter === 'function') {
            canYield = Boolean(await extras.canYieldWriter());
          }
          if (!canYield && input.interruptIfRunning === true) {
            try {
              await oldManaged.handle.interrupt('switch_driver_preempt');
              oldManaged.turnActive = false;
              canYield = true;
            } catch {
              canYield = false;
            }
          }
          if (!canYield) {
            this.emitDomain(
              'binding_state_changed',
              {
                eventKind: 'switch_failed',
                noticeType: 'switch_failed',
                status: 'switch_rejected',
                reasonCode: ERROR_CODES.WORKTREE_BUSY,
                oldBindingId: oldBinding.id,
                targetDriverKind: input.targetDriverKind,
                message: 'active writer is busy and refused to yield',
              },
              { threadId: input.threadId },
            );
            throw makeDomainError(ERROR_CODES.WORKTREE_BUSY, `cannot switch driver for thread ${input.threadId}: current writer is busy and refuses to yield`, {
              reasonCode: 'active_writer_refused_yield',
              details: { oldBindingId: oldBinding.id, targetDriverKind: input.targetDriverKind },
            });
          }
        }
      }

      const oldCwd = oldBinding && typeof oldBinding.config.cwd === 'string' ? String(oldBinding.config.cwd) : undefined;
      let cwd = input.cwd ?? oldCwd ?? process.cwd();
      let treeHash = input.treeHash ?? await this.safeComputeTreeHash(cwd);
      if (this.opts.prepareTargetWorkspace) {
        const prep = await this.opts.prepareTargetWorkspace({
          threadId: input.threadId,
          cwd,
          ...(oldBinding ? { sourceBindingId: oldBinding.id } : {}),
          targetDriverKind: input.targetDriverKind,
        });
        if (prep.cwd) cwd = prep.cwd;
        if (prep.treeHash) treeHash = prep.treeHash;
      }

      const oldCaps = oldManaged ? mergeCaps(oldManaged.handle.capabilities) : undefined;
      const forkAvailable = oldCaps ? oldCaps.nativeFork !== 'none' && typeof oldManaged?.handle.fork === 'function' : false;
      const decision = decideSwitchStrategy({
        targetDriverKind: input.targetDriverKind,
        ...(input.strategy !== undefined ? { strategy: input.strategy } : {}),
        ...(oldBinding !== undefined
          ? {
              oldBinding: {
                ...(oldBinding.status !== undefined ? { status: oldBinding.status } : {}),
                lastDeliveredEventSeq: oldBinding.lastDeliveredEventSeq,
                lastNativeSeq: oldBinding.lastNativeSeq,
                ...(oldBinding.nativeSessionId !== null ? { nativeSessionId: oldBinding.nativeSessionId } : {}),
                driverKind: oldBinding.driverKind,
              },
            }
          : {}),
        currentContextBoundarySeq: this.getContextBoundarySeq(input.threadId),
        nativePersistenceAvailable: Boolean(oldBinding?.nativeSessionId || oldBinding?.sessionFilePath),
        nativeForkAvailable: forkAvailable,
        forkRequested: input.strategy === 'native_fork',
        explicitForeignImport: input.explicitForeignImport ?? false,
      });

      const newBindingId = `bind_${randomUUID().slice(0, 16)}`;
      let newRow = this.bindings.createBinding({
        id: newBindingId,
        threadId: input.threadId,
        ...(oldBinding?.taskId !== null && oldBinding?.taskId !== undefined ? { taskId: oldBinding.taskId } : {}),
        driverKind: input.targetDriverKind,
        status: 'preparing',
        activeWriter: false,
        config: {
          cwd,
          treeHash,
          switchedFrom: oldBinding?.id ?? null,
          strategy: decision.strategy,
          ...(input.model !== undefined ? { model: input.model } : {}),
          ...(input.profile !== undefined ? { profile: input.profile } : {}),
        },
      });

      let newManaged: ManagedSession | undefined;
      const rollbackToOldBinding = async (stage: string, message: string): Promise<void> => {
        if (newManaged) {
          newManaged.closed = true;
          newManaged.pumpToken.active = false;
          try { await newManaged.handle.close({ park: false }); } catch {}
        }
        this.managed.delete(newBindingId);
        this.bindings.updateBindingStatus(newBindingId, 'closed', { clearWriter: true });
        this.emitDomain(
          'binding_state_changed',
          {
            eventKind: 'switch_failed',
            noticeType: 'switch_failed',
            status: 'switch_failed',
            stage,
            message,
            oldBindingId: oldBinding?.id ?? null,
            attemptedBindingId: newBindingId,
            targetDriverKind: input.targetDriverKind,
          },
          { threadId: input.threadId },
        );
      };

      try {
        let openOverrides: Partial<OpenSessionSpec> = {};
        let resumeSessionId: string | undefined;
        let resumeSessionFile: string | undefined;
        if (decision.resumeNative && oldBinding) {
          resumeSessionId = oldBinding.nativeSessionId ?? undefined;
          resumeSessionFile = oldBinding.sessionFilePath ?? undefined;
        }
        if (decision.useNativeFork && oldManaged?.handle.fork && input.strategy === 'native_fork') {
          try {
            const forkSpec = await oldManaged.handle.fork();
            if (forkSpec && typeof forkSpec === 'object') {
              const { mcpServers: _mcp, ...rest } = forkSpec;
              openOverrides = { ...rest, cwd, threadId: input.threadId, bindingId: newBindingId };
            }
          } catch {
            openOverrides = {};
          }
        }

        newManaged = await this.openDriverHandle(newRow, {
          ...(input.model !== undefined ? { model: input.model } : oldBinding?.config.model !== undefined ? { model: String(oldBinding.config.model) } : {}),
          ...(resumeSessionId !== undefined ? { resumeSessionId } : {}),
          ...(resumeSessionFile !== undefined ? { resumeSessionFile } : {}),
          openOverrides,
        });
        newRow = this.bindings.getBindingOrThrow(newBindingId);

        let capsuleHash: string | undefined;
        let estimatedTokens: number | undefined;
        let deliveryId: string | undefined;

        if (decision.needsCapsule) {
          const compiled = await compileCapsule({
            threadId: input.threadId,
            strategy: decision.strategy,
            handoffKind: decision.handoffKind,
            source: {
              fromBindings: this.bindings.listBindingsForThread(input.threadId).filter((b) => b.id !== newBindingId).map((b) => ({ driverKind: b.driverKind, ...(b.nativeSessionId !== null ? { nativeSessionId: b.nativeSessionId } : {}) })),
              eventSeqRange: {
                from: this.getContextBoundarySeq(input.threadId),
                to: this.buildCandidates(input.threadId).reduce((m, c) => Math.max(m, c.seq ?? 0), this.getContextBoundarySeq(input.threadId)),
              },
            },
            target: {
              bindingId: newBindingId,
              driverKind: this.toCapsuleDriverKind(input.targetDriverKind),
              tokenBudget: input.tokenBudget ?? this.opts.tokenBudgetDefault ?? 16_000,
              configuredCapTokens: input.tokenBudget ?? this.opts.tokenBudgetDefault ?? 16_000,
            },
            hardContract: {
              objective: this.objectiveForThread(input.threadId),
              ...(this.acceptanceCriteriaFromTask(input.threadId).length > 0 ? { acceptanceCriteria: this.acceptanceCriteriaFromTask(input.threadId) } : {}),
            },
            workspace: { repoRootOrWorktree: cwd, treeHash },
            candidates: this.buildCandidates(input.threadId),
            contextBoundarySeq: this.getContextBoundarySeq(input.threadId),
            ...(this.artifactStore ? { artifactStore: this.artifactStore as unknown as CapsuleArtifactStore } : {}),
            ...(this.opts.collectVerificationState ? { verificationAndFailures: this.opts.collectVerificationState(input.threadId) ?? {} } : {}),
            contextStore: this.contextStore,
            recordsRepo: this.recordsRepo,
          });
          capsuleHash = compiled.hash;
          estimatedTokens = compiled.estimatedTokens;

          const logicalTurnKey = `switch-capsule:${input.threadId}:${newBindingId}`;
          const prepared = await this.deliveryMachine.prepareDelivery({
            threadId: input.threadId,
            bindingId: newBindingId,
            logicalTurnKey,
            payloadText: compiled.renderedMarkdown,
            capsuleMeta: {
              capsuleHash,
              strategy: decision.strategy,
              eventFromSeq: this.getContextBoundarySeq(input.threadId),
            },
          });
          deliveryId = prepared.deliveryId;

          // Persist capsule hash on binding config BEFORE send for crash auditability.
          const cfg = newRow.config.capsuleHistory && Array.isArray(newRow.config.capsuleHistory) ? newRow.config.capsuleHistory : [];
          this.bindings.mergeConfig(newBindingId, { capsuleHash, capsuleHistory: [...cfg, { capsuleHash, deliveryId, at: this.nowFn() }] });

          newManaged.turnActive = true;
          const sendRes = await this.deliveryMachine.sendPreparedDelivery({
            deliveryId,
            driverHandle: {
              send: (prompt, signal) => newManaged!.handle.send(prompt as PromptInput, signal ?? new AbortController().signal),
            },
          });
          this.emitDomain('delivery_prepared', { deliveryId, bindingId: newBindingId, capsuleHash }, { threadId: input.threadId });
          if (sendRes.status === 'uncertain' || sendRes.error !== undefined) {
            throw new Error(`initial capsule delivery uncertain: ${sendRes.error ?? 'unknown error'}`);
          }
          this.emitDomain('delivery_sent', { deliveryId, bindingId: newBindingId, logicalTurnKey, capsuleHash }, { threadId: input.threadId });
        }

        // 2. Atomic writer lease swap in DB only after target open + first prompt send succeeded.
        this.bindings.swapActiveWriterInTx({
          threadId: input.threadId,
          nextBindingId: newBindingId,
          expectedCurrentBindingId: oldBinding?.id ?? null,
        });

        // 3. Park old handle AFTER handoff (kept non-writing before handoff by idle pre-check).
        if (oldManaged) {
          oldManaged.closed = true;
          oldManaged.pumpToken.active = false;
          this.managed.delete(oldManaged.bindingId);
          try { await oldManaged.handle.close({ park: true }); } catch {}
          if (this.opts.liveStreamHub?.flushBinding) {
            try { this.opts.liveStreamHub.flushBinding(oldManaged.bindingId); } catch {}
          }
        }

        this.emitDomain(
          'binding_opened',
          { bindingId: newBindingId, threadId: input.threadId, driverKind: input.targetDriverKind, mode: 'managed', switchedFrom: oldBinding?.id ?? null, strategy: decision.strategy },
          { threadId: input.threadId },
        );
        this.emitDomain(
          'binding_state_changed',
          {
            eventKind: 'driver_switched',
            fromBindingId: oldBinding?.id ?? null,
            toBindingId: newBindingId,
            strategy: decision.strategy,
            ...(capsuleHash !== undefined ? { capsuleHash } : {}),
            treeHash,
          },
          { threadId: input.threadId },
        );

        return {
          ok: true as const,
          threadId: input.threadId,
          fromBindingId: oldBinding?.id ?? null,
          toBindingId: newBindingId,
          oldBindingId: oldBinding?.id ?? null,
          newBindingId,
          bindingId: newBindingId,
          targetDriverKind: input.targetDriverKind,
          strategy: decision.strategy,
          reason: decision.reason,
          ...(capsuleHash !== undefined ? { capsuleHash } : {}),
          ...(estimatedTokens !== undefined ? { estimatedTokens } : {}),
          ...(deliveryId !== undefined ? { deliveryId } : {}),
          treeHash,
        };
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        await rollbackToOldBinding('switch_driver', message);
        if ((err as { code?: string } | null)?.code) throw err;
        throw makeDomainError(ERROR_CODES.INFRA_ERROR, `switchDriver failed; old binding preserved: ${message}`, {
          reasonCode: 'switch_driver_failed',
          details: { oldBindingId: oldBinding?.id ?? null, attemptedBindingId: newBindingId, preservedOldBinding: true },
        });
      }
    });
  }

  private objectiveForThread(threadId: string): string {
    for (const k of ['objective', 'goal', 'brief']) {
      const b = this.contextStore.getLatestBlock(threadId, k);
      if (!b) continue;
      if (typeof b.content === 'string' && b.content.trim()) return b.content;
      if (b.content && typeof b.content === 'object') {
        const o = b.content as Record<string, unknown>;
        for (const key of ['objective', 'text', 'goal', 'summary']) if (typeof o[key] === 'string' && (o[key] as string).trim()) return o[key] as string;
      }
    }
    const firstUser = this.buildCandidates(threadId).find((c) => c.role === 'user');
    if (firstUser) return firstUser.text;
    const t = this.db.prepare('SELECT title FROM threads WHERE id = ?').get(threadId) as { title: string | null } | undefined;
    return t?.title ?? 'Continue cross-harness task';
  }

  async forkThread(input: ForkThreadInput): Promise<Record<string, unknown>> {
    const parentThreadId = input.threadId;
    const parentThread = this.db.prepare('SELECT id, task_id, title FROM threads WHERE id = ?').get(parentThreadId) as
      | { id: string; task_id: string | null; title: string | null }
      | undefined;
    if (!parentThread) throw makeDomainError(ERROR_CODES.NOT_FOUND, `thread ${parentThreadId} not found`);

    const oldActive = this.bindings.getActiveWriterBinding(parentThreadId);
    const targetDriverKind = input.targetDriverKind ?? input.driverKind ?? oldActive?.driverKind ?? 'omp-rpc';
    const cwd = input.cwd ?? (oldActive && typeof oldActive.config.cwd === 'string' ? String(oldActive.config.cwd) : process.cwd());
    const newThreadId = `thr_${randomUUID().slice(0, 12)}`;
    const now = this.nowFn();
    const title = input.title ?? (parentThread.title ? `${parentThread.title} (fork)` : `Fork of ${parentThreadId}`);

    inTransaction(this.db, () => {
      ensureThreadAndTaskInTx(this.db, newThreadId, parentThread.task_id ?? undefined, now, title, parentThreadId);
    });
    this.db.prepare('UPDATE threads SET parent_thread_id = ?, title = ? WHERE id = ?').run(parentThreadId, title, newThreadId);

    const oldManaged = oldActive ? this.getLiveManaged(oldActive.id) : undefined;
    const wantNativeFork = input.strategy === 'native_fork' || (!input.strategy && targetDriverKind === oldActive?.driverKind && oldManaged?.handle.fork && mergeCaps(oldManaged.handle.capabilities).nativeFork !== 'none');

    const opened = await this.openOrAttach({
      threadId: newThreadId,
      ...(parentThread.task_id !== null ? { taskId: parentThread.task_id } : {}),
      cwd,
      driverKind: targetDriverKind,
      ...(input.model !== undefined ? { model: input.model } : {}),
      reuseExisting: false,
    });
    const managed = this.managed.get(opened.bindingId)!;
    let usedStrategy: ContextStrategy = 'fresh_from_capsule';
    let capsuleHash: string | undefined;
    let deliveryId: string | undefined;

    if (wantNativeFork && oldManaged?.handle.fork) {
      try {
        const forkSpec = await oldManaged.handle.fork(input.atCursor);
        usedStrategy = 'native_fork';
        void forkSpec;
        this.emitDomain('binding_state_changed', { eventKind: 'thread_forked', strategy: 'native_fork', parentThreadId, childThreadId: newThreadId, bindingId: opened.bindingId }, { threadId: newThreadId });
        return {
          threadId: newThreadId,
          childThreadId: newThreadId,
          parentThreadId,
          bindingId: opened.bindingId,
          strategy: usedStrategy,
          nativeSessionId: managed.handle.nativeRef?.sessionId ?? null,
        };
      } catch {
        usedStrategy = 'fresh_from_capsule';
      }
    }

    if (input.strategy === 'native_fork' && wantNativeFork) {
      // Native fork failed on provider: fall back to capsule explicitly
      usedStrategy = 'fresh_from_capsule';
    }

    const compiled = await compileCapsule({
      threadId: parentThreadId,
      strategy: usedStrategy,
      handoffKind: 'fork_prefix',
      target: {
        bindingId: opened.bindingId,
        driverKind: this.toCapsuleDriverKind(targetDriverKind),
        tokenBudget: input.tokenBudget ?? this.opts.tokenBudgetDefault ?? 16_000,
        configuredCapTokens: input.tokenBudget ?? this.opts.tokenBudgetDefault ?? 16_000,
      },
      hardContract: {
        objective: this.objectiveForThread(parentThreadId),
      },
      workspace: { repoRootOrWorktree: cwd, treeHash: await this.safeComputeTreeHash(cwd) },
      candidates: this.buildCandidates(parentThreadId),
      ...(this.artifactStore ? { artifactStore: this.artifactStore as unknown as CapsuleArtifactStore } : {}),
      contextStore: this.contextStore,
      recordsRepo: this.recordsRepo,
    });
    // Capsule compiled from parentThread history: deliver to child binding with threadId = newThreadId for event ledger.
    capsuleHash = compiled.hash;
    const logicalTurnKey = `fork-capsule:${parentThreadId}:${opened.bindingId}`;
    const prepared = await this.deliveryMachine.prepareDelivery({
      threadId: newThreadId,
      bindingId: opened.bindingId,
      logicalTurnKey,
      payloadText: compiled.renderedMarkdown,
      capsuleMeta: { capsuleHash, sourceThreadId: parentThreadId },
    });
    deliveryId = prepared.deliveryId;
    managed.turnActive = true;
    const sendRes = await this.deliveryMachine.sendPreparedDelivery({
      deliveryId,
      driverHandle: { send: (p, s) => managed.handle.send(p as PromptInput, s ?? new AbortController().signal) },
    });
    if (sendRes.status === 'uncertain' || sendRes.error) {
      throw makeDomainError(ERROR_CODES.INFRA_ERROR, `fork capsule delivery failed: ${sendRes.error ?? 'uncertain'}`, { reasonCode: 'fork_delivery_failed' });
    }
    this.bindings.mergeConfig(opened.bindingId, { capsuleHash, forkedFromThreadId: parentThreadId });
    this.emitDomain('binding_state_changed', { eventKind: 'thread_forked', strategy: usedStrategy, parentThreadId, childThreadId: newThreadId, bindingId: opened.bindingId, capsuleHash }, { threadId: newThreadId });

    return {
      threadId: newThreadId,
      childThreadId: newThreadId,
      parentThreadId,
      bindingId: opened.bindingId,
      strategy: usedStrategy,
      capsuleHash,
      estimatedTokens: compiled.estimatedTokens,
      deliveryId,
      nativeSessionId: managed.handle.nativeRef?.sessionId ?? null,
    };
  }

  async close(input: string | { threadId?: string; bindingId?: string; park?: boolean } = {}): Promise<Record<string, unknown>> {
    const opts = typeof input === 'string' ? { threadId: input } : input;
    const park = opts.park ?? false;
    const targets = [...this.managed.values()].filter((m) => {
      if (m.closed) return false;
      if (opts.bindingId !== undefined && m.bindingId !== opts.bindingId) return false;
      if (opts.threadId !== undefined && m.threadId !== opts.threadId) return false;
      return true;
    });

    // Also close persisted active writer rows for target thread even if handle not in memory (crash/restart).
    const bindingIds = new Set(targets.map((m) => m.bindingId));
    if (opts.threadId && opts.bindingId === undefined) {
      for (const r of this.bindings.listBindingsForThread(opts.threadId)) {
        if (r.activeWriterKey) bindingIds.add(r.id);
      }
    }

    const closedIds: string[] = [];
    for (const bid of bindingIds) {
      const m = this.managed.get(bid);
      const row = this.bindings.getBinding(bid);
      if (m) {
        m.closed = true;
        m.pumpToken.active = false;
        try { await m.handle.close({ park }); } catch {}
        try { this.opts.liveStreamHub?.flushBinding?.(bid); } catch {}
        this.managed.delete(bid);
      }
      if (!row || row.status !== 'closed') {
        this.bindings.updateBindingStatus(bid, park ? 'parked' : 'closed', { clearWriter: true });
        this.emitDomain('binding_closed', { bindingId: bid, threadId: row?.threadId ?? null, status: park ? 'parked' : 'closed', parked: park }, row?.threadId !== undefined ? { threadId: row.threadId } : {});
      }
      closedIds.push(bid);
    }
    return { ok: true, closedBindings: closedIds, closedCount: closedIds.length, park };
  }

  async closeAll(opts: { park?: boolean } = {}): Promise<void> {
    if (this.closedAll) return;
    await this.close({ park: opts.park ?? false });
    this.closedAll = true;
    for (const l of this.liveListeners) l.queue.close();
    this.liveListeners.clear();
  }

  getContextSummary(threadId: string, byteBudget = 32_768): Record<string, unknown> {
    const blocks = this.contextStore.listActiveBlocks(threadId);
    const adrs = this.recordsRepo.listAdrs(threadId).filter((a) => a.status !== 'superseded');
    const hypotheses = this.recordsRepo.listHypotheses(threadId);
    const bindings = this.bindings.listBindingsForThread(threadId);
    const payload: Record<string, unknown> = { ok: true, threadId, blocks, adrs, hypotheses, bindings, truncated: false };
    while (Buffer.byteLength(JSON.stringify(payload), 'utf8') > byteBudget) {
      const hList = payload.hypotheses as unknown[];
      const bList = payload.blocks as unknown[];
      if (hList.length > 0) hList.pop();
      else if (bList.length > 0) bList.pop();
      else break;
      payload.truncated = true;
    }
    return payload;
  }

  listThreadsInfo(opts: { taskId?: string; limit?: number } = {}): { threads: Array<Record<string, unknown>>; bindings: SessionBindingRow[] } {
    const threads = this.bindings.listThreads(opts);
    const bindings = threads.flatMap((t) => this.bindings.listBindingsForThread(String(t.id)));
    return { threads, bindings };
  }

  getPromptTextFromInput(input: PromptInput): string {
    return promptInputText(input);
  }
}

function createThreadEventIterable(svc: SessionService, input: { threadId: string; afterSeq?: number; signal?: AbortSignal; limit?: number }): AsyncIterable<DomainEvent> {
  const threadId = input.threadId;
  const db = svc.db;
  return {
    [Symbol.asyncIterator]() {
      const q = createAsyncQueue<DomainEvent>();
      let lastSentSeq = Math.max(0, input.afterSeq ?? 0);
      const maxBuffered = Math.min(5000, Math.max(100, input.limit ?? 1000));
      let liveMode = false;
      let buffered: DomainEvent[] = [];
      const listener = (ev: DomainEvent) => {
        if (!liveMode) buffered.push(ev);
        else q.push(ev);
      };
      const internal = svc as unknown as { threadEventListeners: Map<string, Set<(ev: DomainEvent) => void>> };
      const set = internal.threadEventListeners.get(threadId) ?? new Set<(ev: DomainEvent) => void>();
      internal.threadEventListeners.set(threadId, set);
      set.add(listener);
      const cleanup = () => {
        set.delete(listener);
        q.close();
      };
      if (input.signal) {
        if (input.signal.aborted) cleanup();
        else input.signal.addEventListener('abort', cleanup, { once: true });
      }

      const maxRow = db.prepare('SELECT COALESCE(MAX(seq), 0) AS m FROM events WHERE thread_id = ?').get(threadId) as { m: number };
      const maxSeqAtStart = Number(maxRow.m);
      const rows = db
        .prepare('SELECT * FROM events WHERE thread_id = ? AND seq > ? AND seq <= ? ORDER BY seq ASC LIMIT ?')
        .all(threadId, lastSentSeq, maxSeqAtStart, maxBuffered) as Array<Record<string, unknown>>;
      liveMode = true;

      const replayItems: DomainEvent[] = rows.map(mapEventRow);
      const coveredMaxSeq = replayItems.reduce((m, ev) => Math.max(m, Number((ev as unknown as { seq?: number }).seq ?? 0)), maxSeqAtStart);
      buffered.sort((a, b) => Number((a as unknown as { seq?: number }).seq ?? 0) - Number((b as unknown as { seq?: number }).seq ?? 0));
      for (const ev of buffered) {
        const s = Number((ev as unknown as { seq?: number }).seq ?? 0);
        if (s <= maxSeqAtStart || s <= coveredMaxSeq) continue;
        replayItems.push(ev);
      }
      buffered = [];
      for (const ev of replayItems) q.push(ev);

      const inner = q.iterable()[Symbol.asyncIterator]();
      return {
        async next(): Promise<IteratorResult<DomainEvent>> {
          for (;;) {
            const r = await inner.next();
            if (r.done || !r.value) return r;
            const s = Number((r.value as unknown as { seq?: number }).seq ?? 0);
            if (s > lastSentSeq) {
              lastSentSeq = s;
              return r;
            }
          }
        },
        async return(): Promise<IteratorResult<DomainEvent>> {
          cleanup();
          await inner.return?.(undefined);
          return { value: undefined, done: true as const };
        },
      };
    },
  };
}

function mergeCaps(caps: AgentCapabilities | undefined): AgentCapabilities {
  return { ...CONSERVATIVE_CAPABILITIES, ...caps };
}

export { threadWriterKey };
