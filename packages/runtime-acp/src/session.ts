import type { ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import type {
  ClientConnection,
  ClientContext,
  InitializeResponse,
  PromptResponse,
  RequestPermissionRequest,
  RequestPermissionResponse,
  SessionConfigOption,
  SessionModeState,
  SessionNotification,
  SessionUpdate,
} from '@agentclientprotocol/sdk';
import {
  promptInputText,
  type AgentSessionHandle,
  type DriverContext,
  type NativeSessionRef,
  type OpenSessionSpec,
  type PermissionOrUserResponse,
  type PromptAck,
  type PromptInput,
  type SessionConfigPatch,
  type SessionConfigState,
  type SteerAck,
} from '@wb/contracts/agent';
import type { AgentCapabilities } from '@wb/contracts/capabilities';
import type { RuntimeEvent, RuntimeEventType } from '@wb/contracts/runtime-event';
import { RuntimeEventSchema, STREAM_ONLY_RUNTIME_EVENTS } from '@wb/contracts/runtime-event';
import {
  deriveConfigStateFromSessionResult,
  extractLegacyModelsState,
  findConfigOptionByQuery,
  legacySetModeRpc,
  legacySetModelRpc,
  optionCurrentValue,
  planConfigUpdates,
  rpcSetConfigOption,
  type LegacyModelsState,
} from './config-options.js';
import {
  AcpChildSessionForbiddenError,
  isMethodNotFoundError,
  AcpRuntimeError,
  isRequestCancelledError,
  makeUnsupportedCapabilityError,
} from './errors.js';
import type { AcpManagedProcess } from './launch.js';

export type RuntimeEventDraft = { type: RuntimeEventType } & Record<string, unknown>;

export interface AcpSessionRuntimeContext {
  readonly nativeSessionId: string;
  readonly bindingId: string;
  readonly isReplaying: boolean;
  readonly pipelineState: Record<string, unknown>;
  readonly configOptions: readonly SessionConfigOption[];
  emit(draft: RuntimeEventDraft): void;
}

export interface AcpSessionControlPort {
  readonly nativeSessionId: string;
  readonly bindingId: string;
  readonly capabilities: AgentCapabilities;
  request(method: string, params?: unknown): Promise<unknown>;
  notify(method: string, params?: unknown): Promise<void>;
  isTurnActive(): boolean;
  holdSettle(key: string): void;
  releaseSettle(key: string): void;
  markChildSession(childSessionId: string): void;
  unmarkChildSession(childSessionId: string): void;
  isChildSession(id: string): boolean;
}

export interface AcpSessionExtension {
  onSessionUpdate?(update: SessionUpdate, sctx: AcpSessionRuntimeContext): RuntimeEventDraft[] | null | undefined;
  onExtensionNotification?(method: string, params: unknown, sctx: AcpSessionRuntimeContext): boolean | void;
  steer?(input: PromptInput, signal: AbortSignal, ctrl: AcpSessionControlPort): Promise<SteerAck>;
  onSessionOpened?(method: 'session/new' | 'session/load' | 'session/resume', result: unknown, ctrl: AcpSessionControlPort): void;
  onPromptSettled?(stopReason: string, ctrl: AcpSessionControlPort): void;
}

const extensionRegistry = new Map<string, AcpSessionExtension>();

export function registerAcpSessionExtension(key: string, ext: AcpSessionExtension): void {
  extensionRegistry.set(key, { ...ext });
}

export function unregisterAcpSessionExtension(key: string): void {
  extensionRegistry.delete(key);
}

export function clearAcpSessionExtensions(): void {
  extensionRegistry.clear();
}

export interface AcpHostRequestBridge {
  onPermissionRequest?: (
    params: RequestPermissionRequest,
    info: { nativeSessionId: string; bindingId: string; signal: AbortSignal; requestId: string },
  ) => Promise<RequestPermissionResponse | PermissionOrUserResponse | null | undefined>;
  onFsReadTextFile?: (
    params: { sessionId: string; path: string; line?: number | null; limit?: number | null },
    info: { nativeSessionId: string; bindingId: string },
  ) => Promise<{ content: string }>;
  onFsWriteTextFile?: (
    params: { sessionId: string; path: string; content: string },
    info: { nativeSessionId: string; bindingId: string },
  ) => Promise<Record<string, unknown>>;
  onTerminalRequest?: (
    method: string,
    params: unknown,
    info: { nativeSessionId: string; bindingId: string },
  ) => Promise<unknown>;
}

let globalHostBridge: Partial<AcpHostRequestBridge> | null = null;

export function registerAcpHostRequestBridge(bridge: Partial<AcpHostRequestBridge> | null): void {
  globalHostBridge = bridge ? { ...bridge } : null;
}

export function getRegisteredAcpHostBridge(): Partial<AcpHostRequestBridge> | null {
  return globalHostBridge;
}

const CHILD_FORBIDDEN_METHODS = new Set([
  'session/prompt',
  'session/load',
  'session/resume',
  'session/close',
  'session/fork',
  'session/set_config_option',
  'session/set_mode',
  'session/set_model',
]);

export function isForbiddenChildSessionMethod(method: string): boolean {
  return CHILD_FORBIDDEN_METHODS.has(method);
}

export function assertSessionMethodAllowed(method: string, params: unknown, isChild: (sessionId: string) => boolean): void {
  if (!isForbiddenChildSessionMethod(method)) return;
  const sid = params && typeof params === 'object' && typeof (params as Record<string, unknown>).sessionId === 'string'
    ? ((params as Record<string, unknown>).sessionId as string)
    : undefined;
  if (sid && isChild(sid)) throw new AcpChildSessionForbiddenError(method, sid);
}

interface HubSubscriber {
  queue: RuntimeEvent[];
  wake: (() => void) | null;
  closed: boolean;
  finished: boolean;
}

class AcpSessionEventHub {
  private readonly history: RuntimeEvent[] = [];
  private readonly subs = new Map<number, HubSubscriber>();
  private nextSubId = 1;
  private closedFlag = false;

  publish(ev: RuntimeEvent): void {
    if (this.closedFlag) return;
    this.history.push(ev);
    for (const sub of this.subs.values()) {
      if (sub.finished || sub.closed) continue;
      if (sub.queue.length >= 2048 && (STREAM_ONLY_RUNTIME_EVENTS as readonly string[]).includes(ev.type)) continue;
      sub.queue.push(ev);
      sub.wake?.();
      sub.wake = null;
    }
  }

  close(): void {
    if (this.closedFlag) return;
    this.closedFlag = true;
    for (const sub of this.subs.values()) {
      sub.closed = true;
      sub.wake?.();
      sub.wake = null;
    }
  }

  subscribe(afterNativeSeq?: number): AsyncIterable<RuntimeEvent> {
    const id = this.nextSubId++;
    const sub: HubSubscriber = {
      queue: this.history.filter((e) => afterNativeSeq === undefined || e.nativeSeq > afterNativeSeq),
      wake: null,
      closed: this.closedFlag,
      finished: false,
    };
    if (!this.closedFlag) this.subs.set(id, sub);
    else sub.closed = true;

    const cleanup = () => {
      sub.finished = true;
      sub.wake = null;
      this.subs.delete(id);
    };

    const it: AsyncIterator<RuntimeEvent> = {
      next: async (): Promise<IteratorResult<RuntimeEvent>> => {
        for (;;) {
          if (sub.queue.length > 0) return { done: false, value: sub.queue.shift()! };
          if (sub.closed) {
            cleanup();
            return { done: true, value: undefined };
          }
          await new Promise<void>((resolve) => {
            sub.wake = resolve;
          });
        }
      },
      return: async () => {
        cleanup();
        return { done: true, value: undefined };
      },
    };
    return {
      [Symbol.asyncIterator]() {
        return it;
      },
    };
  }
}

function sessionCapEnabled(caps: unknown, key: string): boolean {
  if (!caps || typeof caps !== 'object') return false;
  const v = (caps as Record<string, unknown>)[key];
  return v !== undefined && v !== null && v !== false;
}

export function buildAcpSessionCapabilities(
  init: InitializeResponse,
  sessionResult: Record<string, unknown> | undefined,
  opts: { hostToolsEnabled: boolean },
): AgentCapabilities {
  const ac = init.agentCapabilities;
  const sc = ac?.sessionCapabilities;
  const steeringMeta = init._meta && typeof init._meta === 'object' ? (init._meta as Record<string, unknown>).steering : undefined;
  const steeringSupported = Boolean(steeringMeta && typeof steeringMeta === 'object' && (steeringMeta as Record<string, unknown>).supported === true);
  const configOpts = Array.isArray(sessionResult?.configOptions) ? (sessionResult.configOptions as SessionConfigOption[]) : [];
  const hasModelCfg = Boolean(findConfigOptionByQuery(configOpts, { category: 'model', id: 'model' })) || extractLegacyModelsState(sessionResult?.models) !== undefined;
  const hasThinkCfg = Boolean(findConfigOptionByQuery(configOpts, { category: 'thought_level', id: 'thinking' }));
  const hasModeCfg = Boolean(findConfigOptionByQuery(configOpts, { category: 'mode', id: 'mode' })) || Boolean(sessionResult?.modes);
  const canLoad = ac?.loadSession === true;
  const canResume = sessionCapEnabled(sc, 'resume');
  const canFork = sessionCapEnabled(sc, 'fork');
  const mcpHttp = ac?.mcpCapabilities?.http === true;

  return {
    modelSelection: hasModelCfg,
    thinkingSelection: hasThinkCfg,
    modes: hasModeCfg,
    activeSteering: steeringSupported ? 'extension_prompt' : 'none',
    steeringAcceptsImages: steeringSupported && ac?.promptCapabilities?.image === true,
    queuedFollowUp: false,
    interrupt: 'immediate',
    queuedMessagesNative: false,
    nativeFork: canFork ? 'whole' : 'none',
    nativeConversationRewind: false,
    fileOnlyCheckpointRevertSafeAlone: false,
    persistence: canLoad || canResume ? 'session_id' : 'none',
    loadWithReplay: canLoad,
    resumeWithoutReplay: canResume,
    hostFsTerminal: opts.hostToolsEnabled,
    mcpTransports: mcpHttp ? ['stdio', 'http'] : ['stdio'],
    hostTools: opts.hostToolsEnabled,
    hostUriSchemes: false,
    subagentObservation: 'summary_only',
    activeChildCancel: false,
    goalNativeContinuation: false,
    costReporting: 'none',
    usageTokensReporting: true,
    imagePrompt: ac?.promptCapabilities?.image === true,
    embeddedContextPrompt: ac?.promptCapabilities?.embeddedContext === true,
    systemPromptAppend: sessionCapEnabled(sc, 'systemPrompt'),
  };
}

export function toAcpPromptBlocks(input: PromptInput, capabilities: AgentCapabilities): Array<Record<string, unknown>> {
  const out: Array<Record<string, unknown>> = [];
  const blocks = input.content && input.content.length > 0
    ? input.content
    : (() => {
        const b: Array<{ type: 'text'; text: string } | { type: 'image'; mimeType: string; data?: string; artifactId?: string }> = [];
        const t = promptInputText(input);
        if (t) b.push({ type: 'text', text: t });
        for (const im of input.images ?? []) b.push({ type: 'image', mimeType: im.mimeType, ...(im.data !== undefined ? { data: im.data } : {}) });
        return b;
      })();

  for (const b of blocks) {
    if (b.type === 'text') out.push({ type: 'text', text: b.text });
    else if (b.type === 'image' && 'data' in b && b.data && capabilities.imagePrompt) out.push({ type: 'image', data: b.data, mimeType: b.mimeType });
    else if (b.type === 'resource') out.push({ type: 'resource_link', uri: b.uri, name: b.uri });
  }
  return out;
}

function textFromUnknownContent(content: unknown): string {
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) {
    const parts: string[] = [];
    for (const c of content) {
      if (c && typeof c === 'object' && 'content' in c) {
        const inner = (c as { content?: unknown }).content;
        if (inner && typeof inner === 'object' && typeof (inner as { text?: unknown }).text === 'string') parts.push((inner as { text: string }).text);
        else if (typeof inner === 'string') parts.push(inner);
      } else if (c && typeof c === 'object' && typeof (c as { text?: unknown }).text === 'string') {
        parts.push((c as { text: string }).text);
      }
    }
    return parts.join('');
  }
  if (content && typeof content === 'object' && typeof (content as { text?: unknown }).text === 'string') return (content as { text: string }).text;
  return '';
}

export function toAcpWirePermissionResponse(response: PermissionOrUserResponse): RequestPermissionResponse {
  if (response.outcome === 'selected') return { outcome: { outcome: 'selected', optionId: response.optionId } };
  return { outcome: { outcome: 'cancelled' } };
}

interface PendingPermissionRecord {
  resolve: (r: RequestPermissionResponse) => void;
  settled: boolean;
}

interface ActiveTurnState {
  localPromptId: string;
  nativeTurnId: string;
  messageId: string;
  thinkingMessageId: string;
  textParts: string[];
  turnCompletedEmitted: boolean;
  settledEmitted: boolean;
  cancelRequested: boolean;
  abortController: AbortController;
}

export interface AcpSessionHandleDeps {
  conn: ClientConnection;
  proc: AcpManagedProcess;
  initResponse: InitializeResponse;
  sessionMethod: 'session/new' | 'session/load' | 'session/resume';
  sessionResult: Record<string, unknown>;
  nativeSessionId: string;
  bindingId: string;
  spec: OpenSessionSpec;
  ctx: DriverContext;
  hostToolsEnabled: boolean;
  autoApprovePermissions: boolean;
  interruptTimeoutMs: number;
  configureTimeoutMs: number;
  closeGraceMs: number;
  now: () => number;
  fallbackModel?: string;
  hostBridge?: Partial<AcpHostRequestBridge>;
}

export class AcpSessionHandle implements AgentSessionHandle {
  readonly bindingId: string;
  readonly nativeRef: NativeSessionRef;
  readonly capabilities: AgentCapabilities;

  private readonly deps: AcpSessionHandleDeps;
  private readonly conn: ClientConnection;
  private readonly agentCtx: ClientContext;
  private readonly hub = new AcpSessionEventHub();
  private nativeSeq = 0;
  private state: 'open' | 'interrupting' | 'closed' | 'exited' = 'open';
  private isChildHandle = false;
  readonly childSessionIds = new Set<string>();

  private configOptions: SessionConfigOption[];
  private modes: SessionModeState | undefined;
  private models: LegacyModelsState | undefined;
  private configState: SessionConfigState;
  private configureQueue: Promise<unknown> = Promise.resolve();
  private configWaiters: Array<{ configId: string; expected: string | number | boolean; resolve: () => void; timer?: ReturnType<typeof setTimeout> }> = [];

  private activeTurn: ActiveTurnState | null = null;
  private turnDeferredResolve: (() => void) | null = null;
  private turnSettledPromise: Promise<void> = Promise.resolve();
  private settleHolds = new Set<string>();
  private parentTurnSettled = false;

  private interruptInFlight: Promise<void> | null = null;
  private closePromise: Promise<void> | null = null;
  private runtimeExitedEmitted = false;
  private hubClosed = false;
  private isReplayingFlag = false;
  private readonly pipelineState: Record<string, unknown> = {};
  private readonly pendingPermissions = new Map<string, PendingPermissionRecord>();
  private readonly onContextAbort: (() => void) | null = null;

  constructor(deps: AcpSessionHandleDeps) {
    this.deps = deps;
    this.conn = deps.conn;
    this.agentCtx = deps.conn.agent;
    this.bindingId = deps.bindingId;
    const sr = deps.sessionResult;
    this.nativeRef = {
      sessionId: deps.nativeSessionId,
      ...(deps.spec.resumeSessionFile !== undefined ? { sessionFile: deps.spec.resumeSessionFile } : {}),
    };
    this.capabilities = buildAcpSessionCapabilities(deps.initResponse, sr, { hostToolsEnabled: deps.hostToolsEnabled });
    const derived = deriveConfigStateFromSessionResult(sr, undefined, deps.now());
    this.configOptions = derived.configOptions;
    this.modes = derived.modes;
    this.models = derived.models;
    this.configState = derived.state;

    this.turnSettledPromise = Promise.resolve();
    if (deps.ctx.signal) {
      this.onContextAbort = () => {
        if (this.state === 'closed' || this.state === 'exited') return;
        void this.interrupt('driver_context_signal_aborted').catch(() => {});
      };
      deps.ctx.signal.addEventListener('abort', this.onContextAbort, { once: true });
    }
    void deps.proc.exited.then((info) => this.handleProcessExited(info.code, info.signal));
    void deps.conn.closed.then(() => {
      // Transport closed: rely on proc.exited for authoritative exit code; only close stream if process exit also already known or close() runs.
      if (this.state !== 'closed' && this.state !== 'exited') {
        void deps.proc.exited.then((info) => this.handleProcessExited(info.code, info.signal)).catch(() => {});
      }
    }).catch(() => {});
  }

  get stateName(): string {
    return this.state;
  }

  get nativeSessionId(): string {
    return this.nativeRef.sessionId ?? '';
  }

  get configOptionsSnapshot(): readonly SessionConfigOption[] {
    return this.configOptions;
  }

  get configStateSnapshot(): SessionConfigState {
    return { ...this.configState };
  }

  emitNotice(method: string, payload?: unknown): void {
    this.emitRaw('extension_notice', { method, ...(payload !== undefined ? { payload } : {}) });
  }

  get process(): AcpManagedProcess {
    return this.deps.proc;
  }

  get childProcess(): ChildProcess {
    return this.deps.proc.child;
  }

  markAsChildSession(): void {
    this.isChildHandle = true;
  }

  setReplaying(replaying: boolean): void {
    this.isReplayingFlag = replaying;
  }

  flushBufferedUpdate(notification: SessionNotification, isReplay: boolean): void {
    this.handleSessionUpdate(notification.update, isReplay);
  }

  markChildSession(id: string): void {
    this.childSessionIds.add(id);
  }

  unmarkChildSession(id: string): void {
    this.childSessionIds.delete(id);
  }

  isChildSession(id: string): boolean {
    return this.childSessionIds.has(id);
  }

  private now(): number {
    return this.deps.now();
  }

  private emitRaw(type: RuntimeEventType, fields: Record<string, unknown> = {}): RuntimeEvent | null {
    if (this.hubClosed) return null;
    const seq = this.nativeSeq + 1;
    const draft: Record<string, unknown> = {
      ...fields,
      type,
      eventId: `${this.bindingId}_ev_${seq}`,
      bindingId: this.bindingId,
      nativeSeq: seq,
      occurredAt: this.now(),
    };
    if (this.nativeRef.sessionId !== undefined && draft.nativeSessionId === undefined) {
      draft.nativeSessionId = this.nativeRef.sessionId;
    }
    let parsed: RuntimeEvent;
    try {
      parsed = RuntimeEventSchema.parse(draft);
    } catch (err) {
      this.nativeSeq = seq;
      const fallback = RuntimeEventSchema.parse({
        type: 'extension_notice',
        eventId: `${this.bindingId}_ev_${seq}`,
        bindingId: this.bindingId,
        nativeSeq: seq,
        occurredAt: this.now(),
        method: 'wb/event_validation_failed',
        payload: { originalType: type, error: err instanceof Error ? err.message.slice(0, 200) : String(err) },
      });
      this.hub.publish(fallback);
      return fallback;
    }
    this.nativeSeq = seq;
    this.hub.publish(parsed);
    return parsed;
  }

  emitDraft(draft: RuntimeEventDraft): void {
    const { type, ...fields } = draft;
    this.emitRaw(type, fields);
  }

  emitRuntimeReady(): void {
    this.emitRaw('runtime_ready', {
      ...(this.configState.model !== undefined ? { model: this.configState.model } : {}),
      ...(this.configState.mode !== undefined ? { mode: this.configState.mode } : {}),
    });
  }

  handleSessionOpenedNotification(): void {
    const extList = [...extensionRegistry.values()];
    for (const e of extList) {
      e.onSessionOpened?.(this.deps.sessionMethod, this.deps.sessionResult, this.makeControlPort());
    }
  }

  handleSessionUpdate(update: SessionUpdate, isReplay = false): void {
    if (this.hubClosed || this.state === 'closed') return;
    const prevIsReplay = this.isReplayingFlag;
    if (isReplay !== prevIsReplay) this.isReplayingFlag = isReplay;

    const sctx: AcpSessionRuntimeContext = {
      nativeSessionId: this.nativeSessionId,
      bindingId: this.bindingId,
      isReplaying: this.isReplayingFlag,
      pipelineState: this.pipelineState,
      configOptions: this.configOptions,
      emit: (draft) => this.emitDraft(draft),
    };

    const extList = [...extensionRegistry.values()];
    const drafts: RuntimeEventDraft[] = [];
    let anyArray = false;
    for (const ext of extList) {
      if (!ext.onSessionUpdate) continue;
      const res = ext.onSessionUpdate(update, sctx);
      if (Array.isArray(res)) {
        anyArray = true;
        drafts.push(...res);
      }
    }

    if (anyArray) {
      for (const d of drafts) this.emitDraft(d);
    } else {
      const builtin = this.defaultMapSessionUpdate(update);
      for (const d of builtin) this.emitDraft(d);
    }
    this.isReplayingFlag = prevIsReplay;
  }

  handleExtensionNotification(method: string, params: unknown): void {
    if (this.hubClosed || this.state === 'closed') return;
    const sctx: AcpSessionRuntimeContext = {
      nativeSessionId: this.nativeSessionId,
      bindingId: this.bindingId,
      isReplaying: this.isReplayingFlag,
      pipelineState: this.pipelineState,
      configOptions: this.configOptions,
      emit: (draft) => this.emitDraft(draft),
    };
    let handled = false;
    for (const ext of extensionRegistry.values()) {
      if (ext.onExtensionNotification && ext.onExtensionNotification(method, params, sctx) === true) handled = true;
    }
    if (!handled) {
      if (method !== 'session/update' && !method.startsWith('session/')) {
        this.emitRaw('extension_notice', { method, payload: params });
      }
    }
  }

  private defaultMapSessionUpdate(update: SessionUpdate): RuntimeEventDraft[] {
    const u = update as unknown as Record<string, unknown>;
    const kind = typeof u.sessionUpdate === 'string' ? u.sessionUpdate : '';

    switch (kind) {
      case 'agent_message_chunk': {
        const content = u.content as { type?: string; text?: string } | undefined;
        if (content && content.type === 'text' && typeof content.text === 'string' && content.text.length > 0) {
          if (this.activeTurn) {
            this.activeTurn.textParts.push(content.text);
            return [{ type: 'message_delta', messageId: this.activeTurn.messageId, contentIndex: 0, delta: content.text, channel: 'text' }];
          }
          return [{ type: 'message_delta', messageId: String(u.messageId ?? `${this.nativeSessionId}_replay`), contentIndex: 0, delta: content.text, channel: 'text' }];
        }
        return [];
      }
      case 'agent_thought_chunk': {
        const content = u.content as { type?: string; text?: string } | undefined;
        if (content && content.type === 'text' && typeof content.text === 'string' && content.text.length > 0 && this.activeTurn) {
          return [{ type: 'message_delta', messageId: this.activeTurn.thinkingMessageId, contentIndex: 0, delta: content.text, channel: 'thinking' }];
        }
        return [];
      }
      case 'tool_call': {
        const tcId = typeof u.toolCallId === 'string' ? u.toolCallId : '';
        if (!tcId) return [];
        const toolName = (typeof u.name === 'string' && u.name) || (typeof u.title === 'string' && u.title) || 'tool';
        return [{
          type: 'tool_started',
          toolCallId: tcId,
          toolName,
          ...(typeof u.kind === 'string' ? { kind: u.kind } : {}),
          ...(u.rawInput !== undefined ? { input: u.rawInput } : {}),
        }];
      }
      case 'tool_call_update': {
        const tcId = typeof u.toolCallId === 'string' ? u.toolCallId : '';
        if (!tcId) return [];
        const status = typeof u.status === 'string' ? u.status : '';
        if (status === 'completed' || status === 'failed') {
          const summary = textFromUnknownContent(u.content ?? u.rawOutput);
          return [{
            type: 'tool_completed',
            toolCallId: tcId,
            isError: status === 'failed',
            ...(summary ? { outputSummary: summary.slice(0, 4000) } : {}),
          }];
        }
        if (status) return [{ type: 'tool_progress', toolCallId: tcId, progress: { status } }];
        return [];
      }
      case 'plan':
        return [{ type: 'plan_updated', entries: Array.isArray(u.entries) ? u.entries : [] }];
      case 'config_option_update': {
        if (Array.isArray(u.configOptions)) this.configOptions = u.configOptions as SessionConfigOption[];
        this.configState = deriveConfigStateFromSessionResult({ configOptions: this.configOptions, ...(this.modes ? { modes: this.modes } : {}), ...(this.models ? { models: this.models } : {}) }, this.configState, this.now()).state;
        for (const w of this.configWaiters) {
          const opt = this.configOptions.find((o) => o.id === w.configId);
          const cv = optionCurrentValue(opt);
          if (opt && (w.expected === undefined || cv === w.expected)) {
            if (w.timer) clearTimeout(w.timer);
            this.configWaiters = this.configWaiters.filter((x) => x !== w);
            w.resolve();
          }
        }
        return [];
      }
      case 'usage_update': {
        const used = typeof u.used === 'number' ? u.used : undefined;
        if (used !== undefined) {
          return [{ type: 'context_usage', usedTokens: Math.max(0, used), ...(typeof u.size === 'number' ? { maxTokens: Math.max(0, u.size) } : {}) }];
        }
        return [];
      }
      case 'current_mode_update': {
        const modeId = typeof u.currentModeId === 'string' ? u.currentModeId : undefined;
        if (modeId) {
          this.configState = { ...this.configState, mode: modeId, updatedAt: this.now() };
          if (this.modes) this.modes = { ...this.modes, currentModeId: modeId };
          return [{ type: 'mode_changed', mode: modeId }];
        }
        return [];
      }
      default:
        return [];
    }
  }

  private makeControlPort(): AcpSessionControlPort {
    return {
      nativeSessionId: this.nativeSessionId,
      bindingId: this.bindingId,
      capabilities: this.capabilities,
      request: (method, params) => this.guardedRpcRequest(method, params),
      notify: (method, params) => this.agentCtx.notify(method as string, params as never),
      isTurnActive: () => this.activeTurn !== null && !this.parentTurnSettled,
      holdSettle: (key) => { this.settleHolds.add(key); },
      releaseSettle: (key) => {
        this.settleHolds.delete(key);
        this.maybeEmitLogicalSettle('released_hold');
      },
      markChildSession: (id) => this.markChildSession(id),
      unmarkChildSession: (id) => this.unmarkChildSession(id),
      isChildSession: (id) => this.isChildSession(id),
    };
  }

  private guardedRpcRequest(method: string, params: unknown): Promise<unknown> {
    assertSessionMethodAllowed(method, params, (id) => this.childSessionIds.has(id) || (this.isChildHandle && id === this.nativeSessionId));
    return this.agentCtx.request<unknown, unknown>(method, params);
  }

  async send(input: PromptInput, signal: AbortSignal): Promise<PromptAck> {
    const text = promptInputText(input);
    if (this.isChildHandle || this.childSessionIds.has(this.nativeSessionId)) {
      throw new AcpChildSessionForbiddenError('session/prompt', this.nativeSessionId);
    }
    if (this.state === 'closed') throw new AcpRuntimeError('session is closed', { domainCode: 'CANCELLED', reasonCode: 'session_not_open' });
    if (this.state === 'exited') throw new AcpRuntimeError('session process exited', { domainCode: 'INFRA_ERROR', reasonCode: 'session_process_exited' });
    if (this.state === 'interrupting') throw new AcpRuntimeError('Cannot send prompt during interrupt', { domainCode: 'CANCELLED', reasonCode: 'interrupt_in_progress', retryable: true });
    if (signal?.aborted) throw new AcpRuntimeError('Prompt aborted before send', { domainCode: 'CANCELLED', reasonCode: 'send_aborted_before_send' });
    if (this.activeTurn && !this.parentTurnSettled) {
      throw new AcpRuntimeError('session already has an active prompt turn', { domainCode: 'SESSION_LEASED', reasonCode: 'turn_already_active', retryable: true });
    }

    const blocks = toAcpPromptBlocks(input, this.capabilities);
    if (text.trim() === '' && blocks.length === 0) {
      throw new AcpRuntimeError('Prompt text and content cannot both be empty', { domainCode: 'INVALID_INPUT', reasonCode: 'empty_prompt', rpcCode: -32602 });
    }

    const localPromptId = input.localPromptId || `lp_acp_${Math.random().toString(36).slice(2, 10)}`;
    const nativePromptId = `acp_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}`;
    const turnToken = `turn_${nativePromptId}`;

    const turn: ActiveTurnState = {
      localPromptId,
      nativeTurnId: turnToken,
      messageId: `msg_${turnToken}`,
      thinkingMessageId: `th_${turnToken}`,
      textParts: [],
      turnCompletedEmitted: false,
      settledEmitted: false,
      cancelRequested: false,
      abortController: new AbortController(),
    };

    this.activeTurn = turn;
    this.settleHolds = new Set();
    this.parentTurnSettled = false;
    this.turnSettledPromise = new Promise<void>((resolve) => { this.turnDeferredResolve = resolve; });

    this.emitRaw('turn_started', { inputPreview: text.slice(0, 200), nativeTurnId: turnToken });

    const reqPromise = this.agentCtx.request(
      'session/prompt',
      { sessionId: this.nativeSessionId, prompt: blocks as never },
      { cancellationSignal: turn.abortController.signal, stopWaitingOnCancel: true },
    );

    void Promise.resolve(reqPromise).then(
      (resp) => this.onPromptResponse(resp as PromptResponse),
      (err) => this.onPromptError(err),
    );

    return { localPromptId, nativePromptId };
  }

  private onPromptResponse(resp: PromptResponse): void {
    if (!this.activeTurn || this.state === 'closed') return;
    const turn = this.activeTurn;
    if (turn.settledEmitted) return;
    this.parentTurnSettled = true;

    const usage = (resp as unknown as { usage?: Record<string, unknown> }).usage;
    if (usage && typeof usage === 'object') {
      const total = typeof usage.totalTokens === 'number' ? usage.totalTokens : (Number(usage.inputTokens ?? 0) + Number(usage.outputTokens ?? 0));
      if (total > 0) this.emitRaw('context_usage', { usedTokens: total });
    }

    const stopReason = turn.cancelRequested || resp?.stopReason === 'cancelled' ? 'cancelled' : String(resp?.stopReason ?? 'end_turn');
    this.flushAssistantCompletion(stopReason);

    const ctrl = this.makeControlPort();
    for (const ext of extensionRegistry.values()) ext.onPromptSettled?.(stopReason, ctrl);

    this.maybeEmitLogicalSettle(stopReason === 'cancelled' ? 'interrupted' : 'prompt_completed');
  }

  private onPromptError(err: unknown): void {
    if (!this.activeTurn || this.state === 'closed') return;
    const turn = this.activeTurn;
    if (turn.settledEmitted) return;

    const cancelled = turn.cancelRequested || this.state === 'interrupting' || isRequestCancelledError(err);
    this.parentTurnSettled = true;
    if (!turn.turnCompletedEmitted) {
      turn.turnCompletedEmitted = true;
      this.emitRaw('turn_completed', { stopReason: cancelled ? 'cancelled' : 'error' });
    }
    if (cancelled) {
      this.settleHolds.clear();
      this.maybeEmitLogicalSettle('interrupted');
    } else {
      this.emitRaw('extension_notice', { method: 'session/prompt_error', payload: { message: err instanceof Error ? err.message.slice(0, 300) : String(err) } });
      this.settleHolds.clear();
      this.maybeEmitLogicalSettle('prompt_error');
    }
  }

  private flushAssistantCompletion(stopReason: string): void {
    const turn = this.activeTurn;
    if (!turn || turn.turnCompletedEmitted) return;
    turn.turnCompletedEmitted = true;
    const text = turn.textParts.join('');
    this.emitRaw('message_completed', {
      messageId: turn.messageId,
      role: 'assistant',
      blocks: text ? [{ type: 'text', text }] : [],
    });
    this.emitRaw('turn_completed', { stopReason, nativeTurnId: turn.nativeTurnId });
  }

  private maybeEmitLogicalSettle(reason: string): void {
    const turn = this.activeTurn;
    if (!turn || turn.settledEmitted) return;
    if (!this.parentTurnSettled || this.settleHolds.size > 0) return;

    turn.settledEmitted = true;
    if (this.state !== 'exited' && this.state !== 'closed') {
      this.state = 'open';
    }
    this.emitRaw('session_settled', { reason });
    const resolve = this.turnDeferredResolve;
    this.turnDeferredResolve = null;
    this.activeTurn = null;
    this.settleHolds.clear();
    resolve?.();
  }

  async steer(input: PromptInput, signal: AbortSignal): Promise<SteerAck> {
    if (signal?.aborted) throw new AcpRuntimeError('Steer aborted before send', { domainCode: 'CANCELLED', reasonCode: 'steer_aborted' });
    if (this.capabilities.activeSteering !== 'extension_prompt') return { kind: 'unsupported' };

    const extSteer = [...extensionRegistry.values()].find((e) => e.steer)?.steer;
    if (extSteer) return extSteer(input, signal, this.makeControlPort());

    const blocks = toAcpPromptBlocks(input, this.capabilities);
    const res = await this.agentCtx.request<Record<string, unknown>, Record<string, unknown>>(
      '_session/steering',
      { sessionId: this.nativeSessionId, prompt: blocks, _meta: { steering: { queue: 'steering', idleBehavior: 'promptRequired' } } },
    );
    const outcome = typeof res?.outcome === 'string' ? res.outcome : '';
    if (outcome === 'injected' || outcome === 'startedNewTurn') return { kind: 'injected' };
    if (outcome === 'promptRequired') return { kind: 'prompt_required', reason: 'steering_prompt_required' };
    return { kind: 'prompt_required', reason: typeof res?.reason === 'string' ? res.reason : `steering_outcome_${outcome || 'unknown'}` };
  }

  interrupt(reason: string): Promise<void> {
    if (this.state === 'closed' || this.state === 'exited') return Promise.resolve();
    if (this.interruptInFlight) return this.interruptInFlight;

    this.interruptInFlight = this.performInterrupt(reason).finally(() => {
      this.interruptInFlight = null;
    });
    return this.interruptInFlight;
  }

  private async performInterrupt(_reason: string): Promise<void> {
    const turn = this.activeTurn;
    if (!turn || this.parentTurnSettled) {
      if (this.state === 'interrupting') this.state = 'open';
      return;
    }
    this.state = 'interrupting';
    turn.cancelRequested = true;

    try {
      await this.agentCtx.notify('session/cancel', { sessionId: this.nativeSessionId });
    } catch {
      // cancel notification best-effort; timeout guard below still guarantees settle
    }

    await Promise.race([
      this.turnSettledPromise,
      new Promise<void>((resolve) => {
        const t = setTimeout(() => {
          if (this.activeTurn && !this.activeTurn.settledEmitted) {
            turn.abortController.abort(new Error('interrupt_timeout'));
            this.settleHolds.clear();
            this.parentTurnSettled = true;
            if (!turn.turnCompletedEmitted) {
              turn.turnCompletedEmitted = true;
              this.emitRaw('turn_completed', { stopReason: 'cancelled', nativeTurnId: turn.nativeTurnId });
            }
            this.maybeEmitLogicalSettle('interrupt_timeout_forced');
          }
          resolve();
        }, this.deps.interruptTimeoutMs);
        t.unref?.();
      }),
    ]);

    if (this.state === 'interrupting') this.state = 'open';
  }

  configure(patch: SessionConfigPatch): Promise<SessionConfigState> {
    const run = this.configureQueue.then(
      () => this.doConfigure(patch),
      () => this.doConfigure(patch),
    );
    this.configureQueue = run.then(() => undefined, () => undefined);
    return run;
  }

  private async doConfigure(patch: SessionConfigPatch): Promise<SessionConfigState> {
    if (this.state === 'closed' || this.state === 'exited') throw new AcpRuntimeError('cannot configure closed session', { domainCode: 'CANCELLED', reasonCode: 'session_not_open' });
    if (this.isChildHandle) throw new AcpChildSessionForbiddenError('session/set_config_option', this.nativeSessionId);

    const plan = planConfigUpdates(patch, this.configOptions);
    let prevModel = this.configState.model;
    let prevMode = this.configState.mode;

    for (const item of plan.viaConfigOptions) {
      if (!item.configId) continue;
      try {
        const res = await rpcSetConfigOption(this.agentCtx, this.nativeSessionId, item.configId, item.value, item.option);
        if (res.configOptions) {
          this.configOptions = res.configOptions;
          const opt = this.configOptions.find((o) => o.id === item.configId);
          const cv = optionCurrentValue(opt);
          if (cv !== item.value && opt) {
            await this.waitForConfigConfirmation(item.configId, item.value, this.deps.configureTimeoutMs);
          }
        } else {
          await this.waitForConfigConfirmation(item.configId, item.value, this.deps.configureTimeoutMs);
        }
      } catch (err) {
        if (isMethodNotFoundError(err) && item.kind === 'mode' && typeof item.value === 'string') {
          const m = await legacySetModeRpc(this.agentCtx, this.nativeSessionId, item.value, this.modes);
          if (m) this.modes = m;
          continue;
        }
        throw err;
      }
    }

    if (plan.legacyMode !== undefined) {
      const m = await legacySetModeRpc(this.agentCtx, this.nativeSessionId, plan.legacyMode, this.modes);
      if (m) this.modes = m;
      this.configState = { ...this.configState, mode: plan.legacyMode, updatedAt: this.now() };
    }
    if (plan.legacyModel !== undefined) {
      const m = await legacySetModelRpc(this.agentCtx, this.nativeSessionId, plan.legacyModel, this.models);
      if (m) this.models = m;
      this.configState = { ...this.configState, model: plan.legacyModel, updatedAt: this.now() };
    }

    const derived = deriveConfigStateFromSessionResult(
      {
        configOptions: this.configOptions,
        ...(this.modes ? { modes: this.modes } : {}),
        ...(this.models ? { models: this.models } : {}),
      },
      this.configState,
      this.now(),
    );
    this.configState = derived.state;
    if (this.configState.model && this.configState.model !== prevModel) {
      this.emitRaw('model_changed', { model: this.configState.model, ...(prevModel ? { previousModel: prevModel } : {}) });
      prevModel = this.configState.model;
    }
    if (this.configState.mode && this.configState.mode !== prevMode) {
      this.emitRaw('mode_changed', { mode: this.configState.mode, ...(prevMode ? { previousMode: prevMode } : {}) });
      prevMode = this.configState.mode;
    }
    return { ...this.configState };
  }

  private waitForConfigConfirmation(configId: string, expected: string | number | boolean, timeoutMs: number): Promise<void> {
    const existingOpt = this.configOptions.find((o) => o.id === configId);
    if (existingOpt && optionCurrentValue(existingOpt) === expected) return Promise.resolve();
    return new Promise<void>((resolve, reject) => {
      const entry: { configId: string; expected: string | number | boolean; resolve: () => void; timer?: ReturnType<typeof setTimeout> } = {
        configId,
        expected,
        resolve: () => {
          clearTimeout(entry.timer);
          resolve();
        },
      };
      entry.timer = setTimeout(() => {
        this.configWaiters = this.configWaiters.filter((w) => w !== entry);
        reject(new AcpRuntimeError(`config_option_update confirmation timed out for ${configId}`, {
          domainCode: 'TIMEOUT',
          reasonCode: 'config_confirmation_timeout',
          retryable: true,
        }));
      }, timeoutMs);
      entry.timer.unref?.();
      this.configWaiters.push(entry);
    });
  }

  async respondToRequest(requestId: string, response: PermissionOrUserResponse): Promise<void> {
    const rec = this.pendingPermissions.get(requestId);
    if (!rec || rec.settled) return;
    rec.settled = true;
    this.pendingPermissions.delete(requestId);
    this.emitRaw('request_resolved', { requestId, outcome: response.outcome });
    rec.resolve(toAcpWirePermissionResponse(response));
  }

  async handlePermissionRequest(params: RequestPermissionRequest, requestId: string, signal: AbortSignal): Promise<RequestPermissionResponse> {
    if (this.pendingPermissions.has(requestId)) {
      // Duplicate id should never happen; guard defensively
    }
    const toolCall = params.toolCall as unknown as { toolCallId?: string; title?: string } | undefined;
    const optionsArr = Array.isArray(params.options) ? params.options.map((o) => ({ optionId: o.optionId, ...(o.name !== undefined ? { label: o.name } : {}), ...(o.kind !== undefined ? { kind: o.kind } : {}) })) : [];

    this.emitRaw('permission_requested', {
      requestId,
      ...(toolCall?.toolCallId ? { toolCallId: toolCall.toolCallId } : {}),
      ...(params.toolCall !== undefined ? { toolCall: params.toolCall } : {}),
      options: optionsArr,
      ...(toolCall?.title ? { title: toolCall.title } : {}),
    });

    const response = await new Promise<RequestPermissionResponse>((resolve) => {
      const rec: PendingPermissionRecord = {
        settled: false,
        resolve: (r) => {
          this.emitRaw('request_resolved', { requestId, outcome: r.outcome.outcome });
          resolve(r);
        },
      };
      this.pendingPermissions.set(requestId, rec);

      const info = { nativeSessionId: this.nativeSessionId, bindingId: this.bindingId, signal, requestId };
      const bridge = this.deps.hostBridge ?? globalHostBridge ?? undefined;

      const runAuto = async (): Promise<RequestPermissionResponse | PermissionOrUserResponse | null | undefined> => {
        if (bridge?.onPermissionRequest) return bridge.onPermissionRequest(params, info);
        if (this.deps.ctx.onRequest) {
          return this.deps.ctx.onRequest({
            kind: 'permission',
            request: {
              requestId,
              ...(toolCall?.title !== undefined ? { title: toolCall.title } : {}),
              toolCall: params.toolCall,
              options: optionsArr.map((o) => ({ optionId: o.optionId, ...(o.label !== undefined ? { label: o.label } : {}), ...(o.kind !== undefined ? { kind: o.kind } : {}) })),
            },
          });
        }
        if (this.deps.autoApprovePermissions) {
          const opts = params.options ?? [];
          const chosen = opts.find((o) => o.kind === 'allow_once') || opts.find((o) => /allow/i.test(o.optionId));
          return chosen ? { outcome: 'selected', optionId: chosen.optionId } : { outcome: 'cancelled' };
        }
        return { outcome: 'cancelled' };
      };

      runAuto()
        .then((r) => {
          if (rec.settled) return;
          if (r && typeof r === 'object' && 'outcome' in r && (r.outcome as { outcome?: unknown }).outcome !== undefined) {
            rec.settled = true;
            this.pendingPermissions.delete(requestId);
            rec.resolve(r as RequestPermissionResponse);
          } else if (r && typeof r === 'object' && 'outcome' in r) {
            void this.respondToRequest(requestId, r as PermissionOrUserResponse);
          }
        })
        .catch(() => {
          if (rec.settled) return;
          void this.respondToRequest(requestId, { outcome: 'cancelled' });
        });

      signal.addEventListener('abort', () => {
        if (!rec.settled) void this.respondToRequest(requestId, { outcome: 'cancelled' });
      }, { once: true });
    });

    return response;
  }

  cancelAllPendingPermissions(): void {
    for (const id of this.pendingPermissions.keys()) {
      void this.respondToRequest(id, { outcome: 'cancelled' });
    }
  }

  async handleFsReadTextFile(params: { sessionId: string; path: string; line?: number | null; limit?: number | null }): Promise<{ content: string }> {
    const bridge = this.deps.hostBridge ?? globalHostBridge ?? undefined;
    if (bridge?.onFsReadTextFile) {
      return bridge.onFsReadTextFile(params, { nativeSessionId: this.nativeSessionId, bindingId: this.bindingId });
    }
    const content = fs.readFileSync(params.path, 'utf8');
    if (params.line != null || params.limit != null) {
      const lines = content.split(/\r?\n/);
      const start = (params.line ?? 1) - 1;
      const end = params.limit != null ? start + params.limit : lines.length;
      return { content: lines.slice(Math.max(0, start), end).join('\n') };
    }
    return { content };
  }

  async handleFsWriteTextFile(params: { sessionId: string; path: string; content: string }): Promise<Record<string, unknown>> {
    const bridge = this.deps.hostBridge ?? globalHostBridge ?? undefined;
    if (bridge?.onFsWriteTextFile) {
      return bridge.onFsWriteTextFile(params, { nativeSessionId: this.nativeSessionId, bindingId: this.bindingId });
    }
    fs.writeFileSync(params.path, params.content, 'utf8');
    return {};
  }

  async handleTerminalRequest(method: string, params: unknown): Promise<unknown> {
    const bridge = this.deps.hostBridge ?? globalHostBridge ?? undefined;
    if (!bridge?.onTerminalRequest) {
      throw Object.assign(new Error(`terminal method not bridged: ${method}`), { code: -32601 });
    }
    return bridge.onTerminalRequest(method, params, { nativeSessionId: this.nativeSessionId, bindingId: this.bindingId });
  }

  async fork(atCursor?: { nativeSeq?: number; turnId?: string; leafId?: string }): Promise<OpenSessionSpec> {
    if (this.capabilities.nativeFork === 'none') throw makeUnsupportedCapabilityError('sessionCapabilities.fork', 'session/fork');
    const mcp = Array.isArray(this.deps.spec.mcpServers) ? this.deps.spec.mcpServers.map((m) => ({ name: m.name, command: m.command ?? '', args: m.args ?? [], env: [] })) : [];
    const res = await this.agentCtx.request<Record<string, unknown>, Record<string, unknown>>('session/fork', {
      sessionId: this.nativeSessionId,
      cwd: this.deps.spec.cwd,
      mcpServers: mcp,
      ...(atCursor ? { _meta: { cursor: atCursor } } : {}),
    });
    const newSid = typeof res?.sessionId === 'string' ? res.sessionId : undefined;
    if (!newSid) throw makeUnsupportedCapabilityError('sessionCapabilities.fork', 'session/fork returned no sessionId');
    return {
      cwd: this.deps.spec.cwd,
      ...(this.configState.model !== undefined ? { model: this.configState.model } : {}),
      resumeSessionId: newSid,
      metadata: { forkedFromNativeSessionId: this.nativeSessionId },
    };
  }

  close(opts: { park?: boolean }): Promise<void> {
    if (this.closePromise) return this.closePromise;
    this.closePromise = this.performClose(opts.park === true).catch(() => {});
    return this.closePromise;
  }

  private async performClose(park: boolean): Promise<void> {
    if (this.hubClosed) return;
    this.cancelAllPendingPermissions();

    if (this.activeTurn && !this.parentTurnSettled) {
      try { await this.agentCtx.notify('session/cancel', { sessionId: this.nativeSessionId }); } catch {}
      await Promise.race([this.turnSettledPromise, new Promise<void>((r) => { const t = setTimeout(r, 1_000); t.unref?.(); })]);
      if (this.activeTurn && !this.activeTurn.settledEmitted) {
        this.activeTurn.settledEmitted = true;
        this.activeTurn = null;
      }
    }

    if (!park && this.capabilities && sessionCapEnabled(this.deps.initResponse.agentCapabilities?.sessionCapabilities, 'close') && this.nativeSessionId) {
      try {
        await Promise.race([
          this.agentCtx.request('session/close', { sessionId: this.nativeSessionId }),
          new Promise((r) => { const t = setTimeout(r, Math.min(this.deps.closeGraceMs, 1_500)); t.unref?.(); }),
        ]);
      } catch {
        // best-effort session/close (capability-gated)
      }
    }

    this.state = 'closed';
    if (this.deps.ctx.signal && this.onContextAbort) this.deps.ctx.signal.removeEventListener('abort', this.onContextAbort);

    try { this.conn.close(); } catch {}
    await this.deps.proc.terminate(this.deps.closeGraceMs);

    if (!this.runtimeExitedEmitted) {
      this.runtimeExitedEmitted = true;
      this.emitRaw('runtime_exited', { exitCode: 0 });
    }
    this.hubClosed = true;
    this.hub.close();
  }

  handleProcessExited(code: number | null, signal: NodeJS.Signals | string | null): void {
    if (this.hubClosed || this.state === 'closed') return;
    this.state = 'exited';
    this.settleHolds.clear();
    this.parentTurnSettled = true;
    if (this.activeTurn && !this.activeTurn.settledEmitted) {
      this.activeTurn.settledEmitted = true;
      this.emitRaw('session_settled', { reason: 'process_exit' });
      this.activeTurn = null;
      this.turnDeferredResolve?.();
      this.turnDeferredResolve = null;
    }
    this.cancelAllPendingPermissions();
    if (!this.runtimeExitedEmitted) {
      this.runtimeExitedEmitted = true;
      this.emitRaw('runtime_exited', { exitCode: code, ...(signal ? { signal: String(signal) } : {}) });
    }
    this.hubClosed = true;
    this.hub.close();
  }

  subscribe(afterNativeSeq?: number): AsyncIterable<RuntimeEvent> {
    return this.hub.subscribe(afterNativeSeq);
  }

}
