import {
  promptInputText,
  type AgentDriver,
  type AgentSessionHandle,
  type ContentBlock,
  type DriverContext,
  type DriverHealth,
  type DriverInstanceConfig,
  type MessageEntry,
  type MessagePage,
  type NativeSessionRef,
  type OpenSessionSpec,
  type PermissionOrUserResponse,
  type PromptAck,
  type PromptInput,
  type SessionConfigPatch,
  type SessionConfigState,
  type SteerAck,
} from '@wb/contracts/agent';
import { CONSERVATIVE_CAPABILITIES, normalizeCapabilities, type AgentCapabilities, type DriverKind } from '@wb/contracts/capabilities';
import { STREAM_ONLY_RUNTIME_EVENTS, RuntimeEventSchema, type RuntimeEvent, type RuntimeEventType } from '@wb/contracts/runtime-event';

export type ScriptedEventInput = { type: RuntimeEventType } & Record<string, unknown>;

export type ScriptedStep =
  | { type: 'emit'; event: ScriptedEventInput }
  | { type: 'waitForCommand'; command: string; timeoutMs?: number }
  | { type: 'failNextPrompt'; message?: string; code?: string }
  | { type: 'crashProcess'; exitCode?: number; signal?: string }
  | { type: 'delayResponse'; ms: number };

export interface RecordedCommand {
  seq: number;
  command: string;
  at: number;
  detail?: unknown;
}

export interface ScriptedDriverOptions {
  kind?: DriverKind;
  capabilities?: Partial<AgentCapabilities>;
  steps?: ScriptedStep[];
  script?: ScriptedStep[];
  turnMode?: 'auto' | 'manual';
  holdTurns?: boolean;
  responseText?: string;
  interruptNeverSettles?: boolean;
  interruptWithoutSettle?: boolean;
  now?: () => number;
  idPrefix?: string;
  autoEmitRuntimeReady?: boolean;
}

export class ScriptedDriverError extends Error {
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly retryable: boolean;
  constructor(domainCode: string, reasonCode: string, message: string, retryable = false) {
    super(message);
    this.name = 'ScriptedDriverError';
    this.domainCode = domainCode;
    this.reasonCode = reasonCode;
    this.retryable = retryable;
  }
}

interface Subscriber {
  queue: RuntimeEvent[];
  wake: (() => void) | null;
  closed: boolean;
  error: Error | null;
  finished: boolean;
}

class ScriptedEventHub {
  private readonly history: RuntimeEvent[] = [];
  private readonly subs = new Map<number, Subscriber>();
  private nextSubId = 1;
  private closedFlag = false;

  get size(): number {
    return this.history.length;
  }

  publish(event: RuntimeEvent): void {
    if (this.closedFlag) return;
    this.history.push(event);
    for (const sub of this.subs.values()) {
      if (sub.finished || sub.closed) continue;
      if (sub.queue.length >= 4096 && (STREAM_ONLY_RUNTIME_EVENTS as readonly string[]).includes(event.type)) continue;
      sub.queue.push(event);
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
    const sub: Subscriber = {
      queue: this.history.filter((e) => afterNativeSeq === undefined || e.nativeSeq > afterNativeSeq),
      wake: null,
      closed: this.closedFlag,
      error: null,
      finished: false,
    };
    if (!this.closedFlag) this.subs.set(id, sub);
    else sub.closed = true;

    const cleanup = () => {
      sub.finished = true;
      sub.wake = null;
      this.subs.delete(id);
    };

    const iterator: AsyncIterator<RuntimeEvent> = {
      next: async (): Promise<IteratorResult<RuntimeEvent>> => {
        for (;;) {
          if (sub.queue.length > 0) return { done: false, value: sub.queue.shift()! };
          if (sub.error) {
            const err = sub.error;
            sub.error = null;
            cleanup();
            throw err;
          }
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
        return iterator;
      },
    };
  }
}

interface PendingTurnTimer {
  handle: ReturnType<typeof setTimeout>;
  cancelled: boolean;
}

export class ScriptedSessionHandle implements AgentSessionHandle {
  readonly bindingId: string;
  readonly nativeRef: NativeSessionRef;
  readonly capabilities: AgentCapabilities;
  readonly driver: ScriptedDriver;
  readonly hub = new ScriptedEventHub();
  readonly messages: MessageEntry[] = [];
  readonly steeredMessages: string[] = [];
  readonly responses: Array<{ requestId: string; response: PermissionOrUserResponse }> = [];

  readonly spec: OpenSessionSpec;
  private readonly ctx: DriverContext;
  private nextNativeSeq = 0;
  private nextMessageId = 1;
  private nextPromptId = 1;
  private state: 'open' | 'interrupting' | 'closed' | 'exited' = 'open';
  private activeTurns = 0;
  private interruptInFlight: Promise<void> | null = null;
  private closePromise: Promise<void> | null = null;
  private failNextPromptSpec: { message: string; code: string } | null = null;
  private configState: SessionConfigState;
  private readonly timers = new Set<PendingTurnTimer>();
  private readonly commandWaiters = new Set<{ command: string; afterCommandSeq: number; resolve: (c: RecordedCommand) => void; reject: (e: Error) => void; timer?: ReturnType<typeof setTimeout> }>();

  constructor(driver: ScriptedDriver, bindingId: string, spec: OpenSessionSpec, ctx: DriverContext, capabilities: AgentCapabilities) {
    this.driver = driver;
    this.bindingId = bindingId;
    this.spec = spec;
    this.ctx = ctx;
    this.capabilities = capabilities;
    const sessionId = spec.resumeSessionId ?? `${driver.idPrefix}_native_${bindingId}`;
    this.nativeRef = {
      sessionId,
      ...(capabilities.persistence === 'session_file' ? { sessionFile: `${spec.cwd}/${sessionId}.jsonl` } : {}),
    };
    this.configState = {
      ...(spec.model !== undefined ? { model: spec.model } : {}),
      ...(spec.thinkingLevel !== undefined ? { thinkingLevel: spec.thinkingLevel } : {}),
      ...(spec.mode !== undefined ? { mode: spec.mode } : {}),
      ...(spec.configOptions !== undefined ? { configOptions: { ...spec.configOptions } } : {}),
      updatedAt: driver.now(),
    };
    if (driver.autoEmitRuntimeReady) {
      this.emit('runtime_ready', {
        ...(spec.model !== undefined ? { model: spec.model } : {}),
        ...(spec.mode !== undefined ? { mode: spec.mode } : {}),
      });
    }
  }

  get isClosed(): boolean {
    return this.state === 'closed';
  }

  get isExited(): boolean {
    return this.state === 'exited';
  }

  get isActive(): boolean {
    return this.activeTurns > 0 && this.state === 'open';
  }

  get stateName(): string {
    return this.state;
  }

  private now(): number {
    return this.driver.now();
  }

  emit<T extends RuntimeEventType>(type: T, fields: Record<string, unknown> = {}): RuntimeEvent {
    if (this.hubIsClosed()) {
      throw new ScriptedDriverError('CANCELLED', 'session_closed', `cannot emit ${type} on closed handle ${this.bindingId}`);
    }
    this.nextNativeSeq += 1;
    const draft = {
      ...fields,
      type,
      eventId: `${this.driver.idPrefix}_evt_${this.bindingId}_${this.nextNativeSeq}`,
      bindingId: this.bindingId,
      nativeSeq: this.nextNativeSeq,
      occurredAt: this.now(),
      ...(this.nativeRef.sessionId !== undefined ? { nativeSessionId: this.nativeRef.sessionId } : {}),
    };
    const parsed = RuntimeEventSchema.parse(draft);
    this.hub.publish(parsed);
    if (type === 'message_completed') {
      const f = parsed as RuntimeEvent & { messageId: string; role: string; blocks: unknown[] };
      this.messages.push({
        role: f.role,
        content: f.blocks as ContentBlock[],
        messageId: f.messageId,
        nativeSeq: f.nativeSeq,
        timestamp: f.occurredAt,
      });
    }
    return parsed;
  }

  emitStep(event: ScriptedEventInput): RuntimeEvent {
    const { type, ...rest } = event;
    return this.emit(type, rest);
  }

  private recordAndNotify(command: string, detail?: unknown): void {
    const rec = this.driver.recordCommand(command, detail);
    this.notifyCommand(rec);
  }

  private hubIsClosed(): boolean {
    return this.state === 'closed';
  }

  private schedule(fn: () => void, delayMs = 0): void {
    const rec: PendingTurnTimer = { handle: setTimeout(() => {
      this.timers.delete(rec);
      if (!rec.cancelled && this.state !== 'closed' && this.state !== 'exited') fn();
    }, delayMs), cancelled: false };
    this.timers.add(rec);
  }

  private clearTimers(): void {
    for (const t of this.timers) {
      t.cancelled = true;
      clearTimeout(t.handle);
    }
    this.timers.clear();
  }

  private notifyCommand(rec: RecordedCommand): void {
    for (const w of this.commandWaiters) {
      if ((w.command !== rec.command && w.command !== '*') || rec.seq <= w.afterCommandSeq) continue;
      if (w.timer) clearTimeout(w.timer);
      this.commandWaiters.delete(w);
      w.resolve(rec);
    }
  }

  waitForCommand(command: string, timeoutMs = 2_000, afterCommandSeq = 0): Promise<RecordedCommand> {
    const existing = this.driver.commands.find((c) => c.command === command && c.seq > afterCommandSeq);
    if (existing) return Promise.resolve(existing);
    return new Promise<RecordedCommand>((resolve, reject) => {
      const waiter: { command: string; afterCommandSeq: number; resolve: (c: RecordedCommand) => void; reject: (e: Error) => void; timer?: ReturnType<typeof setTimeout> } = {
        command,
        afterCommandSeq,
        resolve: (c) => {
          this.commandWaiters.delete(waiter);
          resolve(c);
        },
        reject: (e) => {
          this.commandWaiters.delete(waiter);
          reject(e);
        },
      };
      waiter.timer = setTimeout(() => {
        this.commandWaiters.delete(waiter);
        reject(new Error(`ScriptedSessionHandle.waitForCommand timed out after ${timeoutMs}ms waiting for '${command}'`));
      }, timeoutMs);
      this.commandWaiters.add(waiter);
    });
  }

  armFailNextPrompt(message = 'scripted prompt failure', code = 'INFRA_ERROR'): void {
    this.failNextPromptSpec = { message, code };
  }

  completeTurn(responseText?: string, stopReason = 'end_turn'): void {
    if (this.state === 'closed' || this.state === 'exited' || this.activeTurns <= 0) return;
    const text = responseText ?? this.driver.responseText;
    const messageId = `msg_${this.bindingId}_${this.nextMessageId++}`;
    this.emit('message_delta', { messageId, contentIndex: 0, delta: text, channel: 'text' });
    this.emit('message_completed', { messageId, role: 'assistant', blocks: [{ type: 'text', text }] });
    this.emit('turn_completed', { stopReason });
    this.activeTurns = Math.max(0, this.activeTurns - 1);
    if (this.activeTurns === 0) this.emit('session_settled', { reason: 'prompt_completed' });
  }

  async send(input: PromptInput, signal: AbortSignal): Promise<PromptAck> {
    const text = promptInputText(input);
    this.recordAndNotify('send', { bindingId: this.bindingId, text });

    if (this.state === 'closed') throw new ScriptedDriverError('CANCELLED', 'session_not_open', 'session is closed');
    if (this.state === 'exited') throw new ScriptedDriverError('INFRA_ERROR', 'session_process_exited', 'session process exited');
    if (this.state === 'interrupting') throw new ScriptedDriverError('CANCELLED', 'interrupt_in_progress', 'Cannot send new prompt during interrupt', true);
    if (signal?.aborted) throw new ScriptedDriverError('CANCELLED', 'send_aborted_before_send', 'Prompt aborted before send');

    const blocks = input.content ?? [];
    const hasImage = blocks.some((b) => b.type === 'image') || (input.images && input.images.length > 0);
    if (!text.trim() && !hasImage) throw new ScriptedDriverError('INVALID_INPUT', 'empty_prompt', 'Prompt text and images cannot both be empty');

    if (this.failNextPromptSpec) {
      const f = this.failNextPromptSpec;
      this.failNextPromptSpec = null;
      throw new ScriptedDriverError(f.code, 'scripted_prompt_failure', f.message, true);
    }

    const localPromptId = input.localPromptId || `lp_${this.driver.idPrefix}_${this.nextPromptId}`;
    const nativePromptId = `np_${this.driver.idPrefix}_${this.nextPromptId}`;
    this.nextPromptId += 1;

    this.messages.push({ role: 'user', content: text, messageId: `umsg_${this.bindingId}_${localPromptId}`, timestamp: this.now() });
    this.activeTurns += 1;
    this.emit('turn_started', { inputPreview: text.slice(0, 200), nativeTurnId: `turn_${nativePromptId}` });

    if (this.driver.turnMode === 'auto' && !this.driver.holdTurns) {
      this.schedule(() => {
        if (this.state !== 'open') return;
        this.completeTurn();
      }, 0);
    }
    return { localPromptId, nativePromptId };
  }

  async steer(input: PromptInput, signal: AbortSignal): Promise<SteerAck> {
    this.recordAndNotify('steer', { bindingId: this.bindingId, text: promptInputText(input) });
    if (signal?.aborted) throw new ScriptedDriverError('CANCELLED', 'steer_aborted', 'Steer aborted before send');
    if (this.capabilities.activeSteering === 'none') return { kind: 'unsupported' };
    if (this.state === 'closed' || this.state === 'exited') return { kind: 'prompt_required', reason: `session_state_${this.state}` };
    if (this.state === 'interrupting') return { kind: 'prompt_required', reason: 'interrupt_in_progress' };
    if (!this.isActive) return { kind: 'prompt_required', reason: 'session_idle_not_streaming' };
    this.steeredMessages.push(promptInputText(input));
    return { kind: 'injected' };
  }

  interrupt(reason: string): Promise<void> {
    this.recordAndNotify('interrupt', { bindingId: this.bindingId, reason });
    if (this.state === 'closed' || this.state === 'exited') return Promise.resolve();
    if (this.driver.interruptNeverSettles) return new Promise<void>(() => {});
    if (this.interruptInFlight) return this.interruptInFlight;

    this.state = 'interrupting';
    this.interruptInFlight = (async () => {
      await Promise.resolve();
      this.clearTimers();
      if (!this.driver.interruptWithoutSettle) {
        if (this.activeTurns > 0) this.emit('turn_completed', { stopReason: 'cancelled' });
        this.activeTurns = 0;
        this.emit('session_settled', { reason: `interrupted:${reason}` });
      } else {
        this.activeTurns = 0;
      }
      this.state = 'open';
    })().finally(() => {
      this.interruptInFlight = null;
    });
    return this.interruptInFlight;
  }

  async configure(patch: SessionConfigPatch): Promise<SessionConfigState> {
    this.recordAndNotify('configure', { bindingId: this.bindingId, patch });
    const prevModel = this.configState.model;
    const prevMode = this.configState.mode;
    this.configState = {
      ...this.configState,
      ...(patch.model !== undefined ? { model: patch.model } : {}),
      ...(patch.thinkingLevel !== undefined ? { thinkingLevel: patch.thinkingLevel } : {}),
      ...(patch.mode !== undefined ? { mode: patch.mode } : {}),
      ...(patch.configOptions !== undefined ? { configOptions: { ...this.configState.configOptions, ...patch.configOptions } } : {}),
      updatedAt: this.now(),
    };
    if (patch.model !== undefined && patch.model !== prevModel) this.emit('model_changed', { model: patch.model, ...(prevModel !== undefined ? { previousModel: prevModel } : {}) });
    if (patch.mode !== undefined && patch.mode !== prevMode) this.emit('mode_changed', { mode: patch.mode, ...(prevMode !== undefined ? { previousMode: prevMode } : {}) });
    return { ...this.configState };
  }

  async respondToRequest(requestId: string, response: PermissionOrUserResponse): Promise<void> {
    this.responses.push({ requestId, response });
    this.emit('request_resolved', { requestId, outcome: response.outcome });
  }

  async compact(instructions?: string): Promise<void> {
    this.emit('context_compaction', { summary: instructions ?? 'scripted compaction' });
  }

  async fork(_atCursor?: { nativeSeq?: number; turnId?: string; leafId?: string }): Promise<OpenSessionSpec> {
    if (this.capabilities.nativeFork === 'none') throw new ScriptedDriverError('UNSUPPORTED_CAPABILITY', 'native_fork_none', 'nativeFork not supported');
    return {
      cwd: this.spec.cwd,
      ...(this.spec.model !== undefined ? { model: this.spec.model } : {}),
      ...(this.spec.thinkingLevel !== undefined ? { thinkingLevel: this.spec.thinkingLevel } : {}),
      ...(this.spec.mode !== undefined ? { mode: this.spec.mode } : {}),
      ...(this.nativeRef.sessionId !== undefined ? { resumeSessionId: this.nativeRef.sessionId } : {}),
      metadata: { forkedFromBindingId: this.bindingId },
    };
  }

  async readMessages(cursor?: string, limit?: number): Promise<MessagePage> {
    const start = cursor ? Math.max(0, Number.parseInt(cursor, 10) || 0) : 0;
    const pageSize = limit !== undefined && limit > 0 ? Math.floor(limit) : 50;
    const slice = this.messages.slice(start, start + pageSize);
    const nextIdx = start + slice.length;
    const hasMore = nextIdx < this.messages.length;
    return {
      messages: slice,
      hasMore,
      ...(hasMore ? { nextCursor: String(nextIdx) } : {}),
    };
  }

  crashProcess(exitCode = 1, signal?: string): void {
    if (this.state === 'closed' || this.state === 'exited') return;
    this.clearTimers();
    this.activeTurns = 0;
    this.state = 'exited';
    this.emit('runtime_exited', { exitCode, ...(signal !== undefined ? { signal } : {}) });
    this.hub.close();
    for (const w of this.commandWaiters) {
      if (w.timer) clearTimeout(w.timer);
      w.reject(new ScriptedDriverError('INFRA_ERROR', 'session_process_exited', 'session crashed while waiting for command'));
    }
  }

  close(opts: { park?: boolean }): Promise<void> {
    if (this.closePromise) return this.closePromise;
    this.closePromise = (async () => {
      this.recordAndNotify('close', { bindingId: this.bindingId, park: opts.park === true });
      this.clearTimers();
      for (const w of this.commandWaiters) {
        if (w.timer) clearTimeout(w.timer);
        w.reject(new ScriptedDriverError('CANCELLED', 'session_closed', 'session closed'));
      }
      this.activeTurns = 0;
      this.state = 'closed';
      this.hub.close();
      this.driver.handleClosed(this);
    })();
    return this.closePromise;
  }

  subscribe(afterNativeSeq?: number): AsyncIterable<RuntimeEvent> {
    return this.hub.subscribe(afterNativeSeq);
  }

  handleContextSignalAborted(): void {
    void this.interrupt('driver_context_signal_aborted').catch(() => {});
  }

  get contextSignal(): AbortSignal | undefined {
    return this.ctx.signal;
  }
}

export class ScriptedDriver implements AgentDriver {
  readonly kind: DriverKind;
  readonly capabilities: AgentCapabilities;
  readonly idPrefix: string;
  readonly responseText: string;
  readonly turnMode: 'auto' | 'manual';
  readonly holdTurns: boolean;
  readonly interruptNeverSettles: boolean;
  readonly interruptWithoutSettle: boolean;
  readonly autoEmitRuntimeReady: boolean;
  readonly commands: RecordedCommand[] = [];
  readonly scriptErrors: Error[] = [];
  readonly handles: ScriptedSessionHandle[] = [];

  private readonly nowFn: () => number;
  private readonly stepsQueue: ScriptedStep[] = [];
  private driverLevelFailNext: { message: string; code: string } | null = null;
  private pumpScheduled = false;
  private stepCursor = 0;
  private lastConsumedCommandSeq = 0;
  private nextHandleNum = 1;
  private liveHandleCount = 0;
  private commandCounter = 0;

  constructor(options: ScriptedDriverOptions = {}) {
    this.kind = options.kind ?? 'replay';
    this.capabilities = normalizeCapabilities({
      ...CONSERVATIVE_CAPABILITIES,
      activeSteering: 'native',
      interrupt: 'immediate',
      queuedFollowUp: true,
      nativeFork: 'whole',
      persistence: 'session_file',
      ...options.capabilities,
    });
    this.idPrefix = options.idPrefix ?? 'sd';
    this.responseText = options.responseText ?? 'scripted response';
    this.turnMode = options.turnMode ?? 'auto';
    this.holdTurns = options.holdTurns ?? false;
    this.interruptNeverSettles = options.interruptNeverSettles ?? false;
    this.interruptWithoutSettle = options.interruptWithoutSettle ?? false;
    this.autoEmitRuntimeReady = options.autoEmitRuntimeReady ?? true;
    this.nowFn = options.now ?? (() => Date.now());
    const initial = options.steps ?? options.script ?? [];
    this.stepsQueue.push(...initial);
  }

  now(): number {
    return this.nowFn();
  }

  get liveSessionCount(): number {
    return this.liveHandleCount;
  }

  get openedSessionCount(): number {
    return this.handles.length;
  }

  pushStep(step: ScriptedStep): void {
    this.stepsQueue.push(step);
    this.schedulePump();
  }

  enqueue(step: ScriptedStep): void {
    this.pushStep(step);
  }

  failNextPrompt(message?: string, code?: string): void {
    const spec = { message: message ?? 'scripted prompt failure', code: code ?? 'INFRA_ERROR' };
    const live = this.handles.filter((h) => !h.isClosed && !h.isExited);
    if (live.length === 0) {
      this.driverLevelFailNext = spec;
      return;
    }
    for (const h of live) h.armFailNextPrompt(spec.message, spec.code);
  }

  crashProcess(exitCode = 1, signal?: string): void {
    this.pushStep({ type: 'crashProcess', exitCode, ...(signal !== undefined ? { signal } : {}) });
  }

  recordCommand(command: string, detail?: unknown): RecordedCommand {
    this.commandCounter += 1;
    const rec: RecordedCommand = { seq: this.commandCounter, command, at: this.now(), ...(detail !== undefined ? { detail } : {}) };
    this.commands.push(rec);
    return rec;
  }

  async probe(_instance: DriverInstanceConfig): Promise<DriverHealth> {
    return {
      ok: true,
      status: 'healthy',
      version: 'scripted-1.0.0',
      message: 'ScriptedDriver in-memory probe (no session created)',
      capabilities: this.capabilities,
      checkedAt: this.now(),
    };
  }

  async open(spec: OpenSessionSpec, ctx: DriverContext): Promise<AgentSessionHandle> {
    this.recordCommand('open', { cwd: spec.cwd, resumeSessionId: spec.resumeSessionId });
    const bindingId = spec.bindingId ?? `${this.idPrefix}_b_${this.nextHandleNum}`;
    this.nextHandleNum += 1;
    const handle = new ScriptedSessionHandle(this, bindingId, spec, ctx, this.capabilities);
    if (this.driverLevelFailNext) {
      handle.armFailNextPrompt(this.driverLevelFailNext.message, this.driverLevelFailNext.code);
      this.driverLevelFailNext = null;
    }
    this.handles.push(handle);
    this.liveHandleCount += 1;
    this.schedulePump();
    return handle;
  }

  handleClosed(_handle: ScriptedSessionHandle): void {
    this.liveHandleCount = Math.max(0, this.liveHandleCount - 1);
  }

  private schedulePump(): void {
    if (this.pumpScheduled) return;
    this.pumpScheduled = true;
    queueMicrotask(() => {
      void this.runPump();
    });
  }

  private async runPump(): Promise<void> {
    try {
      while (this.stepCursor < this.stepsQueue.length) {
        const step = this.stepsQueue[this.stepCursor]!;
        if (step.type === 'emit') {
          this.stepCursor += 1;
          const target = [...this.handles].reverse().find((h) => !h.isClosed && !h.isExited);
          if (!target) throw new Error(`ScriptedDriver emit step '${step.event.type}' has no open session handle`);
          target.emitStep(step.event);
          continue;
        }
        if (step.type === 'failNextPrompt') {
          this.stepCursor += 1;
          const target = [...this.handles].reverse().find((h) => !h.isClosed && !h.isExited);
          if (!target) throw new Error('ScriptedDriver failNextPrompt has no open session handle');
          target.armFailNextPrompt(step.message, step.code);
          continue;
        }
        if (step.type === 'crashProcess') {
          this.stepCursor += 1;
          const targets = this.handles.filter((h) => !h.isClosed && !h.isExited);
          for (const h of targets) h.crashProcess(step.exitCode ?? 1, step.signal);
          continue;
        }
        if (step.type === 'delayResponse') {
          this.stepCursor += 1;
          await new Promise<void>((resolve) => setTimeout(resolve, Math.max(0, step.ms)));
          continue;
        }
        if (step.type === 'waitForCommand') {
          this.stepCursor += 1;
          const target = [...this.handles].reverse().find((h) => !h.isClosed && !h.isExited);
          if (target) {
            const rec = await target.waitForCommand(step.command, step.timeoutMs ?? 5_000, this.lastConsumedCommandSeq);
            this.lastConsumedCommandSeq = Math.max(this.lastConsumedCommandSeq, rec.seq);
          } else {
            const found = this.commands.find((c) => c.command === step.command && c.seq > this.lastConsumedCommandSeq);
            if (found) {
              this.lastConsumedCommandSeq = found.seq;
            } else {
              await new Promise<never>((_r, reject) => setTimeout(() => reject(new Error(`waitForCommand '${step.command}' timed out`)), step.timeoutMs ?? 5_000));
            }
          }
          continue;
        }
      }
    } catch (err) {
      this.scriptErrors.push(err instanceof Error ? err : new Error(String(err)));
    } finally {
      this.pumpScheduled = false;
      if (this.stepCursor < this.stepsQueue.length) this.schedulePump();
    }
  }

  async closeAll(): Promise<void> {
    await Promise.all(this.handles.map((h) => h.close({})));
  }
}
