import { randomUUID } from 'node:crypto';
import {
  promptInputText,
  type AgentSessionHandle,
  type DriverContext,
  type MessageEntry,
  type MessagePage,
  type NativeCursor,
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
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import { RuntimeEventSchema, STREAM_ONLY_RUNTIME_EVENTS } from '@wb/contracts/runtime-event';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import { OmpRpcClient } from './client.js';
import { OmpRpcError, frameTooLargeError } from './errors.js';
import { OmpEventMapper, type RuntimeEventDraft } from './event-map.js';
import { HostCallRouter } from './host-calls.js';
import type { HostToolBridge } from './host-port.js';
import type { OmpManagedProcess } from './launch.js';
import { SettleTracker } from './settle.js';
import type { WireLogger } from './wire-log.js';

export type OmpHandleState = 'initializing' | 'open' | 'interrupting' | 'closing' | 'closed' | 'exited';

interface SubscriberRecord {
  id: string;
  queue: RuntimeEvent[];
  wake: (() => void) | null;
  closed: boolean;
  error: unknown;
  finished: boolean;
}

/**
 * Per-binding canonical RuntimeEvent hub with bounded history replay (nativeSeq cursor) and
 * bounded per-subscriber queues (drops stream-only deltas first under lag, terminates extreme laggards).
 */
export class SessionEventHub {
  private readonly history: RuntimeEvent[] = [];
  private readonly subs = new Map<string, SubscriberRecord>();
  private readonly historyLimit: number;
  private readonly subscriberBufferLimit: number;
  private closedFlag = false;

  constructor(options: { historyLimit?: number; subscriberBufferLimit?: number } = {}) {
    this.historyLimit = options.historyLimit ?? 4000;
    this.subscriberBufferLimit = options.subscriberBufferLimit ?? 5000;
  }

  get historyLength(): number {
    return this.history.length;
  }

  get subscriberCount(): number {
    return this.subs.size;
  }

  publish(event: RuntimeEvent): void {
    this.history.push(event);
    if (this.history.length > this.historyLimit) this.history.splice(0, this.history.length - this.historyLimit);

    for (const sub of this.subs.values()) {
      if (sub.finished) continue;
      if (sub.queue.length >= this.subscriberBufferLimit) {
        if ((STREAM_ONLY_RUNTIME_EVENTS as readonly string[]).includes(event.type)) continue; // drop delta stream events under lag
      }
      if (sub.queue.length >= this.subscriberBufferLimit * 2) {
        sub.error = new OmpRpcError({
          domainCode: 'INFRA_ERROR',
          reasonCode: 'subscriber_buffer_overflow',
          retryable: false,
          message: `Subscriber ${sub.id} exceeded bounded buffer (${this.subscriberBufferLimit * 2} events) without consuming`,
        });
        sub.closed = true;
        sub.wake?.();
        sub.wake = null;
        continue;
      }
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
    const id = `sub_${randomUUID().slice(0, 8)}`;
    const sub: SubscriberRecord = {
      id,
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
          await new Promise<void>((resolve) => { sub.wake = resolve; });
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

export interface OmpSessionHandleOptions {
  bindingId: string;
  spec: OpenSessionSpec;
  ctx: DriverContext;
  client: OmpRpcClient;
  proc: OmpManagedProcess;
  bridge: HostToolBridge;
  capabilities: AgentCapabilities;
  policyEngine?: { evaluate(req: PolicyRequest): PolicyDecision };
  mapper?: OmpEventMapper;
  settle?: SettleTracker;
  now?: () => number;
  nextEventId?: () => string;
  getStateConfirmOnSettled?: boolean;
  getStateConfirmTimeoutMs?: number;
  interruptTimeoutMs?: number;
  closeGraceMs?: number;
  wireLogger?: WireLogger;
  ownsWireLogger?: boolean;
}

function isObj(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function extractImages(input: PromptInput): Array<{ type: 'image'; data: string; mimeType: string }> {
  const out: Array<{ type: 'image'; data: string; mimeType: string }> = [];
  if (Array.isArray(input.images) && input.images.length > 0) {
    for (const img of input.images) {
      if (img && typeof img.data === 'string' && img.data.length > 0) {
        out.push({ type: 'image', data: img.data, mimeType: img.mimeType || 'image/png' });
      }
    }
    return out;
  }
  for (const b of input.content ?? []) {
    if (b.type === 'image' && b.data) out.push({ type: 'image', data: b.data, mimeType: b.mimeType });
  }
  return out;
}

export class OmpSessionHandle implements AgentSessionHandle {
  readonly bindingId: string;
  readonly capabilities: AgentCapabilities;

  private readonly opts: OmpSessionHandleOptions;
  private readonly spec: OpenSessionSpec;
  private readonly ctx: DriverContext;
  private readonly client: OmpRpcClient;
  private readonly proc: OmpManagedProcess;
  private readonly mapper: OmpEventMapper;
  private readonly settle: SettleTracker;
  private readonly eventHub = new SessionEventHub();
  private readonly nowFn: () => number;
  private readonly nextEventIdFn: () => string;
  private readonly getStateConfirmOnSettled: boolean;
  private readonly getStateConfirmTimeoutMs: number;
  private readonly interruptTimeoutMs: number;
  private readonly closeGraceMs: number;
  private readonly wireLogger?: WireLogger;
  private readonly ownsWireLogger: boolean;
  private readonly hostCalls: HostCallRouter;

  private stateValue: OmpHandleState = 'initializing';
  private nativeRefValue: NativeSessionRef = {};
  private nativeSeqCounter = 0;
  private runStreaming = false;
  private interruptFlag = false;
  private interruptInFlight: Promise<void> | null = null;
  private closeInFlight: Promise<void> | null = null;
  private userClosed = false;
  private finalizedExit = false;
  private configQueue: Promise<unknown> = Promise.resolve();
  private frameChain: Promise<void> = Promise.resolve();
  private unsubscribeFrames: (() => void) | null = null;
  private unsubscribeClose: (() => void) | null = null;
  private onContextAbort: (() => void) | null = null;
  private modelProvider = '';
  private modelId = '';
  private thinkingLevel?: string;
  private mode?: string;
  private configOptions: Record<string, unknown> = {};

  constructor(options: OmpSessionHandleOptions) {
    this.opts = options;
    this.bindingId = options.bindingId;
    this.capabilities = options.capabilities;
    this.spec = options.spec;
    this.ctx = options.ctx;
    this.client = options.client;
    this.proc = options.proc;
    this.mapper = options.mapper ?? new OmpEventMapper();
    this.settle = options.settle ?? new SettleTracker();
    this.nowFn = options.now ?? (() => Date.now());
    this.nextEventIdFn = options.nextEventId ?? (() => `re_${randomUUID()}`);
    this.getStateConfirmOnSettled = options.getStateConfirmOnSettled ?? true;
    this.getStateConfirmTimeoutMs = options.getStateConfirmTimeoutMs ?? 800;
    this.interruptTimeoutMs = options.interruptTimeoutMs ?? 10_000;
    this.closeGraceMs = options.closeGraceMs ?? 2_000;
    if (options.wireLogger !== undefined) this.wireLogger = options.wireLogger;
    this.ownsWireLogger = options.ownsWireLogger ?? false;

    this.hostCalls = new HostCallRouter({
      bindingId: this.bindingId,
      bridge: options.bridge,
      sendInbound: (f) => this.sendInboundFrame(f),
      emitDraft: (d) => this.emitDraft(d),
      ctx: options.ctx,
      ...(options.policyEngine !== undefined ? { policyEngine: options.policyEngine } : {}),
      cwd: options.spec.cwd,
      ...(options.ctx.worktreeRoot !== undefined ? { worktreeRoot: options.ctx.worktreeRoot } : {}),
    });

    this.unsubscribeFrames = this.client.onFrame((frame) => {
      this.frameChain = this.frameChain.then(() => this.processFrame(frame)).catch(() => {});
    });
    this.unsubscribeClose = this.client.onClose(() => {
      // Process exit handler (proc.exited) provides exitCode/signal; if stdout closed while process
      // still lingers, mark closed shortly after via finalize.
      queueMicrotask(() => {
        if (this.finalizedExit) return;
        void this.proc.exited.then((e) => this.finalizeExit(e.code, e.signal ?? null));
      });
    });
    void this.proc.exited.then((e) => {
      this.finalizeExit(e.code, e.signal ?? null);
    });

    if (this.ctx.signal) {
      this.onContextAbort = () => {
        void this.interrupt('driver_context_signal_aborted').catch(() => {});
      };
      this.ctx.signal.addEventListener('abort', this.onContextAbort, { once: true });
    }
  }

  get state(): OmpHandleState {
    return this.stateValue;
  }

  get nativeRef(): NativeSessionRef {
    return { ...this.nativeRefValue };
  }

  get hostCallRouter(): HostCallRouter {
    return this.hostCalls;
  }

  get settleTracker(): SettleTracker {
    return this.settle;
  }

  async initialize(): Promise<void> {
    // One-shot static configuration sequence after ready + negotiate_protocol(v2).
    const bridgeDefs = this.opts.bridge.listDefinitions();
    const uriSchemes = this.opts.bridge.listUriSchemes();
    const configSteps: Array<{ name: string; frame: Record<string, unknown> }> = [
      { name: 'set_event_filter', frame: { type: 'set_event_filter', events: null, messageUpdates: 'full' } },
      { name: 'set_subagent_subscription', frame: { type: 'set_subagent_subscription', level: 'progress' } },
      { name: 'set_host_tools', frame: { type: 'set_host_tools', tools: bridgeDefs } },
      { name: 'set_host_uri_schemes', frame: { type: 'set_host_uri_schemes', schemes: uriSchemes } },
      { name: 'set_ask_dialog', frame: { type: 'set_ask_dialog', enabled: true } },
    ];
    for (const step of configSteps) {
      const resp = await this.client.request(step.frame, { timeoutMs: 15_000 });
      if (!resp.success) {
        throw new OmpRpcError({
          domainCode: 'INFRA_ERROR',
          reasonCode: 'static_config_failed',
          retryable: false,
          message: `omp static configuration "${step.name}" failed: ${resp.error || resp.code || 'unknown error'}`,
          details: { step: step.name, code: resp.code, error: resp.error },
        });
      }
    }

    // Read initial state to align nativeRef and config before declaring ready (also aligns resume).
    const stateResp = await this.client.request({ type: 'get_state' }, { timeoutMs: 15_000 });
    if (stateResp.success && isObj(stateResp.data)) {
      const d = stateResp.data;
      if (typeof d.sessionId === 'string' && d.sessionId) this.nativeRefValue = { ...this.nativeRefValue, sessionId: d.sessionId };
      if (typeof d.sessionFile === 'string' && d.sessionFile) this.nativeRefValue = { ...this.nativeRefValue, sessionFile: d.sessionFile };
      if (isObj(d.model)) {
        if (typeof d.model.provider === 'string') this.modelProvider = d.model.provider;
        if (typeof d.model.id === 'string') this.modelId = d.model.id;
      }
      if (typeof d.thinkingLevel === 'string') this.thinkingLevel = d.thinkingLevel;
      if (d.isStreaming === true) {
        this.runStreaming = true;
        this.settle.noteActivityStarted();
      }
    }

    this.stateValue = 'open';
    const modelStr = this.modelId ? (this.modelProvider ? `${this.modelProvider}/${this.modelId}` : this.modelId) : undefined;
    this.emitDraft(this.mapper.buildRuntimeReady(
      modelStr,
      this.mode,
      (this.spec.resumeSessionId || this.spec.resumeSessionFile) ? { resumed: true } : undefined,
    ));
  }

  private async processFrame(frame: Record<string, unknown>): Promise<void> {
    if (this.finalizedExit) return;

    if (this.hostCalls.handleFrame(frame)) return;

    if (frame.type === 'session_info_update' && typeof frame.sessionId === 'string') {
      this.nativeRefValue = { ...this.nativeRefValue, sessionId: frame.sessionId };
    }

    if (frame.type === 'prompt_result') {
      const out = await this.settle.handleFrame(frame);
      const status = out.promptResult?.status || 'completed';
      const promptId = out.promptResult?.id;
      const sessionSettled = out.promptResult?.sessionSettled === true;
      this.emitDraft(this.mapper.buildTurnCompleted(status, undefined, undefined, {
        promptStatus: status,
        sessionSettled,
        ...(promptId ? { promptId } : {}),
        ...(out.promptResult?.error !== undefined ? { promptError: out.promptResult.error } : {}),
      }));
      if (out.becameLogicalIdle) {
        this.runStreaming = false;
        this.emitDraft(this.mapper.buildSessionSettled('prompt_result_settled', { via: 'prompt_result' }));
      }
      return;
    }

    if (frame.type === 'session_settled') {
      const confirmIdle = this.getStateConfirmOnSettled
        ? async () => {
          const r = await this.client.request({ type: 'get_state' }, { timeoutMs: this.getStateConfirmTimeoutMs });
          const d = isObj(r.data) ? r.data : {};
          return {
            isSettled: d.isSettled === true,
            hasPendingAsyncWork: d.hasPendingAsyncWork === true,
            isStreaming: d.isStreaming === true,
            isCompacting: d.isCompacting === true,
            queuedMessageCount: typeof d.queuedMessageCount === 'number' ? d.queuedMessageCount : 0,
          };
        }
        : undefined;
      const out = await this.settle.handleFrame(frame, confirmIdle);
      if (out.settledNow) {
        this.runStreaming = false;
        if (out.becameLogicalIdle) this.emitDraft(this.mapper.buildSessionSettled('session_settled_frame'));
      }
      return;
    }

    if (frame.type === 'agent_start') this.runStreaming = true;
    if (frame.type === 'agent_end') this.runStreaming = false;

    const drafts = this.mapper.mapFrame(frame);
    for (const d of drafts) this.emitDraft(d);
  }

  private emitDraft(draft: RuntimeEventDraft): void {
    this.nativeSeqCounter += 1;
    const candidate: Record<string, unknown> = {
      ...draft,
      eventId: this.nextEventIdFn(),
      bindingId: this.bindingId,
      nativeSeq: this.nativeSeqCounter,
      occurredAt: this.nowFn(),
      ...(this.nativeRefValue.sessionId ? { nativeSessionId: this.nativeRefValue.sessionId } : {}),
    };
    const parsed = RuntimeEventSchema.safeParse(candidate);
    if (parsed.success) {
      this.eventHub.publish(parsed.data);
    } else {
      this.ctx.logger?.warn('RuntimeEvent draft failed schema validation; publishing sanitized raw object', {
        issues: parsed.error.issues.slice(0, 3).map((i) => `${i.path.join('.')}: ${i.message}`),
      });
      this.eventHub.publish(candidate as unknown as RuntimeEvent);
    }
  }

  private sendInboundFrame(frame: Record<string, unknown>): void {
    if (this.userClosed || this.finalizedExit) return;
    const json = JSON.stringify(frame);
    const byteLength = Buffer.byteLength(json, 'utf8');
    if (byteLength >= this.client.maxFrameBytes) throw frameTooLargeError(byteLength, this.client.maxFrameBytes);
    this.proc.stdin.write(json + '\n', 'utf8');
    try { this.wireLogger?.record('out', frame); } catch {}
  }

  async send(input: PromptInput, signal: AbortSignal): Promise<PromptAck> {
    if (this.interruptFlag || this.stateValue === 'interrupting') {
      throw new OmpRpcError({
        domainCode: 'CANCELLED',
        reasonCode: 'interrupt_in_progress',
        retryable: true,
        message: `Cannot send new prompt during interrupt (${this.bindingId})`,
      });
    }
    if (this.stateValue !== 'open') {
      throw new OmpRpcError({
        domainCode: this.stateValue === 'exited' ? 'INFRA_ERROR' : 'CANCELLED',
        reasonCode: this.stateValue === 'exited' ? 'session_process_exited' : 'session_not_open',
        retryable: false,
        message: `Cannot send prompt in session state ${this.stateValue} (binding ${this.bindingId})`,
      });
    }
    if (signal?.aborted) {
      throw new OmpRpcError({ domainCode: 'CANCELLED', reasonCode: 'send_aborted_before_send', retryable: false, message: 'Prompt aborted before send' });
    }

    const message = promptInputText(input);
    const images = extractImages(input);
    if (!message.trim() && images.length === 0) {
      throw new OmpRpcError({ domainCode: 'INVALID_INPUT', reasonCode: 'empty_prompt', retryable: false, message: 'Prompt text and images cannot both be empty' });
    }

    const localPromptId = input.localPromptId || `lp_${randomUUID().slice(0, 12)}`;
    const nativePromptId = input.localPromptId || `omp_p_${randomUUID().slice(0, 12)}`;
    const streamingBehavior = input.metadata?.streamingBehavior === 'steer' || input.metadata?.streamingBehavior === 'followUp'
      ? input.metadata.streamingBehavior
      : undefined;

    this.mapper.notePromptSubmitted(message);
    this.settle.notePromptTracked(nativePromptId, localPromptId);

    let resp;
    try {
      resp = await this.client.request({
        type: 'prompt',
        id: nativePromptId,
        message,
        ...(images.length ? { images } : {}),
        ...(streamingBehavior ? { streamingBehavior } : {}),
      }, { signal, timeoutMs: 30_000 });
    } catch (err) {
      this.settle.untrackPrompt(nativePromptId);
      throw err;
    }

    if (!resp.success) {
      this.settle.untrackPrompt(nativePromptId);
      throw new OmpRpcError({
        domainCode: resp.code === 'session_busy' ? 'SESSION_LEASED' : 'INFRA_ERROR',
        reasonCode: resp.code || 'prompt_rejected',
        retryable: resp.code === 'session_busy',
        message: `omp prompt rejected: ${resp.error || resp.code || 'unknown error'}`,
        details: { code: resp.code ?? null, error: resp.error ?? null },
      });
    }

    return { localPromptId, nativePromptId: resp.id || nativePromptId };
  }

  async steer(input: PromptInput, signal: AbortSignal): Promise<SteerAck> {
    if (signal?.aborted) {
      throw new OmpRpcError({ domainCode: 'CANCELLED', reasonCode: 'steer_aborted', retryable: false, message: 'Steer aborted before send' });
    }
    // Never silently lose text by queuing into an idle session: tell caller a new prompt turn is required.
    if (this.stateValue !== 'open') {
      return { kind: 'prompt_required', reason: `session_state_${this.stateValue}` };
    }
    if (this.interruptFlag) {
      return { kind: 'prompt_required', reason: 'interrupt_in_progress' };
    }
    if (!this.runStreaming) {
      return { kind: 'prompt_required', reason: 'session_idle_not_streaming' };
    }

    const message = promptInputText(input);
    const images = extractImages(input);
    if (!message.trim() && images.length === 0) {
      return { kind: 'prompt_required', reason: 'empty_steer_input' };
    }

    try {
      const resp = await this.client.request({
        type: 'steer',
        message,
        ...(images.length ? { images } : {}),
      }, { ...(signal ? { signal } : {}), timeoutMs: 10_000 });
      if (resp.success) {
        this.settle.noteActivityStarted();
        return { kind: 'injected' };
      }
      return { kind: 'prompt_required', reason: resp.error || resp.code || 'steer_rejected_by_runtime' };
    } catch (err) {
      if (signal?.aborted) throw err;
      return { kind: 'prompt_required', reason: 'steer_delivery_failed_check_before_retry' };
    }
  }

  async followUp(input: PromptInput, signal?: AbortSignal): Promise<PromptAck> {
    const message = promptInputText(input);
    const images = extractImages(input);
    const resp = await this.client.request({
      type: 'follow_up',
      message,
      ...(images.length ? { images } : {}),
    }, { ...(signal ? { signal } : {}), timeoutMs: 15_000 });
    if (!resp.success) {
      throw new OmpRpcError({ domainCode: 'INFRA_ERROR', reasonCode: 'follow_up_rejected', retryable: true, message: `follow_up failed: ${resp.error || ''}` });
    }
    this.settle.notePromptTracked(resp.id || `fu_${randomUUID().slice(0, 8)}`);
    return { localPromptId: `fu_${randomUUID().slice(0, 8)}`, nativePromptId: resp.id || '' };
  }

  async interrupt(reason: string): Promise<void> {
    if (this.stateValue === 'closed' || this.stateValue === 'exited' || this.finalizedExit) return;
    if (this.interruptInFlight) return this.interruptInFlight;

    this.interruptInFlight = this.performInterrupt(reason).finally(() => {
      this.interruptInFlight = null;
    });
    return this.interruptInFlight;
  }

  private async performInterrupt(_reason: string): Promise<void> {
    this.interruptFlag = true;
    if (this.stateValue !== 'closed' && this.stateValue !== 'exited') this.stateValue = 'interrupting';
    try {
      try {
        await this.client.request({ type: 'abort' }, { timeoutMs: Math.min(this.interruptTimeoutMs, 10_000) });
      } catch {
        // abort command response may be lost if process dies; wait for settle/exit below.
      }

      if (this.finalizedExit || (this.stateValue as OmpHandleState) === 'closed' || (this.stateValue as OmpHandleState) === 'exited') return;
      const settled = await this.settle.waitForIdle(this.interruptTimeoutMs);
      if (!settled && !this.finalizedExit) {
        // Escalate to terminating hung omp child process group so interrupt never resolves prematurely or hangs forever.
        await this.proc.terminate(Math.min(2000, this.closeGraceMs));
        await Promise.race([
          this.proc.exited,
          new Promise<void>((r) => { const t = setTimeout(r, 2000); t.unref?.(); }),
        ]);
        this.settle.markAllSettled('interrupt_escalated_terminate');
      }
    } finally {
      this.interruptFlag = false;
      if (this.stateValue === 'interrupting') this.stateValue = this.finalizedExit ? 'exited' : 'open';
    }
  }

  async configure(patch: SessionConfigPatch): Promise<SessionConfigState> {
    const run = this.configQueue.then(() => this.applyConfig(patch));
    this.configQueue = run.catch(() => {});
    return run;
  }

  private async applyConfig(patch: SessionConfigPatch): Promise<SessionConfigState> {
    if (this.stateValue !== 'open') {
      throw new OmpRpcError({ domainCode: 'CANCELLED', reasonCode: 'configure_session_not_open', retryable: false, message: `Cannot configure session in state ${this.stateValue}` });
    }

    let modelChangedStr: string | undefined;
    const prevModelStr = this.modelId ? (this.modelProvider ? `${this.modelProvider}/${this.modelId}` : this.modelId) : undefined;

    if (patch.model) {
      const slashIdx = patch.model.indexOf('/');
      const provider = slashIdx > 0 ? patch.model.slice(0, slashIdx) : (this.modelProvider || 'demo');
      const modelId = slashIdx > 0 ? patch.model.slice(slashIdx + 1) : patch.model;
      const resp = await this.client.request({
        type: 'set_model',
        provider,
        modelId,
        ...(patch.thinkingLevel ? { thinkingLevel: patch.thinkingLevel } : {}),
      }, { timeoutMs: 15_000 });
      if (!resp.success) {
        throw new OmpRpcError({ domainCode: 'INFRA_ERROR', reasonCode: 'set_model_failed', retryable: true, message: `omp set_model failed: ${resp.error || ''}` });
      }
      this.modelProvider = provider;
      this.modelId = modelId;
      modelChangedStr = `${provider}/${modelId}`;
    }

    if (patch.thinkingLevel && !patch.model) {
      const resp = await this.client.request({ type: 'set_thinking_level', level: patch.thinkingLevel }, { timeoutMs: 15_000 });
      if (!resp.success) {
        throw new OmpRpcError({ domainCode: 'INFRA_ERROR', reasonCode: 'set_thinking_level_failed', retryable: true, message: `omp set_thinking_level failed: ${resp.error || ''}` });
      }
      this.thinkingLevel = patch.thinkingLevel;
    } else if (patch.thinkingLevel && patch.model) {
      this.thinkingLevel = patch.thinkingLevel;
    }

    if (patch.mode !== undefined) {
      const prevMode = this.mode;
      this.mode = patch.mode;
      if (prevMode !== patch.mode) {
        this.emitDraft({
          type: 'mode_changed',
          mode: patch.mode,
          ...(prevMode ? { previousMode: prevMode } : {}),
        });
      }
    }
    if (patch.configOptions) {
      this.configOptions = { ...this.configOptions, ...patch.configOptions };
    }

    if (modelChangedStr) {
      this.emitDraft({
        type: 'model_changed',
        model: modelChangedStr,
        ...(prevModelStr && prevModelStr !== modelChangedStr ? { previousModel: prevModelStr } : {}),
      });
    }

    return {
      ...(this.modelId ? { model: modelChangedStr || `${this.modelProvider}/${this.modelId}` } : {}),
      ...(this.thinkingLevel !== undefined ? { thinkingLevel: this.thinkingLevel } : {}),
      ...(this.mode !== undefined ? { mode: this.mode } : {}),
      configOptions: { ...this.configOptions },
      updatedAt: this.nowFn(),
    };
  }

  async respondToRequest(requestId: string, response: PermissionOrUserResponse): Promise<void> {
    await this.hostCalls.respondToRequest(requestId, response);
  }

  async compact(instructions?: string): Promise<void> {
    const resp = await this.client.request({
      type: 'compact',
      ...(instructions ? { customInstructions: instructions } : {}),
    }, { timeoutMs: 180_000 });
    if (!resp.success) {
      throw new OmpRpcError({ domainCode: 'INFRA_ERROR', reasonCode: 'compact_failed', retryable: true, message: `omp compact failed: ${resp.error || ''}` });
    }
  }

  async fork(atCursor?: NativeCursor): Promise<OpenSessionSpec> {
    const resp = await this.client.request({
      type: 'fork',
      ...(atCursor?.leafId ? { entryId: atCursor.leafId } : {}),
    }, { timeoutMs: 30_000 });
    if (!resp.success) {
      throw new OmpRpcError({ domainCode: 'INFRA_ERROR', reasonCode: 'fork_failed', retryable: true, message: `omp fork failed: ${resp.error || ''}` });
    }
    const d = isObj(resp.data) ? resp.data : {};
    const sessionFile = typeof d.sessionFile === 'string' ? d.sessionFile : (typeof d.path === 'string' ? d.path : undefined);
    const sessionId = typeof d.sessionId === 'string' ? d.sessionId : (typeof d.id === 'string' ? d.id : undefined);
    return {
      cwd: this.spec.cwd,
      ...(sessionFile ? { resumeSessionFile: sessionFile } : {}),
      ...(sessionId ? { resumeSessionId: sessionId } : {}),
      ...(this.spec.model ? { model: this.spec.model } : {}),
    };
  }

  async readMessages(cursor?: string, limit?: number): Promise<MessagePage> {
    const doFetch = async (cur: string | undefined) => this.client.request({
      type: 'get_messages_page',
      ...(cur ? { cursor: cur } : {}),
      ...(limit !== undefined ? { limit } : {}),
    }, { timeoutMs: 20_000 });

    let resp = await doFetch(cursor);
    if (!resp.success) {
      const codeStr = String(resp.code || '');
      const isStaleCursor = /stale/i.test(codeStr) || /stale_cursor|cursor.*stale/i.test(String(resp.error || ''));
      if (isStaleCursor) {
        // Stale cursor refetch from head ("stale_cursor 重拉")
        resp = await doFetch(undefined);
      }
      if (!resp.success) {
        throw new OmpRpcError({
          domainCode: isStaleCursor ? 'VERSION_CONFLICT' : 'INFRA_ERROR',
          reasonCode: codeStr || (isStaleCursor ? 'stale_cursor' : 'get_messages_page_failed'),
          retryable: true,
          message: `get_messages_page failed: ${resp.error || codeStr}`,
          details: { code: resp.code ?? null },
        });
      }
    }

    const d = isObj(resp.data) ? resp.data : {};
    const rawList = Array.isArray(d.messages) ? d.messages : (Array.isArray(resp.data) ? resp.data : []);
    const messages: MessageEntry[] = rawList.map((m, idx) => {
      const mo: Record<string, unknown> = isObj(m) ? m : { content: m };
      return {
        role: typeof mo.role === 'string' ? mo.role : 'unknown',
        content: mo.content !== undefined ? mo.content : null,
        ...(typeof mo.messageId === 'string' ? { messageId: mo.messageId } : (typeof mo.id === 'string' ? { messageId: mo.id } : {})),
        nativeSeq: typeof mo.seq === 'number' ? mo.seq : idx,
        ...(typeof mo.timestamp === 'number' ? { timestamp: mo.timestamp } : {}),
      };
    });
    const nextCursorRaw = typeof d.nextCursor === 'string' ? d.nextCursor : (typeof d.cursor === 'string' ? d.cursor : undefined);
    const hasMore = typeof d.hasMore === 'boolean' ? d.hasMore : Boolean(nextCursorRaw);
    return {
      messages,
      ...(nextCursorRaw !== undefined ? { nextCursor: nextCursorRaw } : {}),
      hasMore,
    };
  }

  close(opts: { park?: boolean }): Promise<void> {
    if (this.closeInFlight) return this.closeInFlight;
    this.closeInFlight = this.performClose(opts.park === true);
    return this.closeInFlight;
  }

  private async performClose(park: boolean): Promise<void> {
    if (park) {
      // Park detaches this view/handle without killing the omp child process. Keep transport draining stdout.
      this.stateValue = 'closed';
      this.userClosed = true;
      this.unsubscribeFrames?.();
      this.unsubscribeFrames = null;
      this.hostCalls.close();
      this.settle.markAllSettled('parked');
      this.eventHub.close();
      if (this.onContextAbort && this.ctx.signal) this.ctx.signal.removeEventListener('abort', this.onContextAbort);
      return;
    }

    this.userClosed = true;
    if (this.stateValue !== 'closed' && this.stateValue !== 'exited') this.stateValue = 'closing';
    if (!this.finalizedExit) {
      if (this.runStreaming || this.settle.activePromptCount > 0) {
        try {
          await this.client.request({ type: 'abort' }, { timeoutMs: Math.min(this.closeGraceMs, 1500) });
        } catch {}
        await this.settle.waitForIdle(this.closeGraceMs);
      }

      this.hostCalls.close();
      try { await this.client.close({ endStdin: true }); } catch {}

      await Promise.race([
        this.proc.exited,
        new Promise<void>((r) => { const t = setTimeout(r, this.closeGraceMs); t.unref?.(); }),
      ]);
      if (!this.finalizedExit) {
        try { await this.proc.terminate(this.closeGraceMs); } catch {}
        await Promise.race([
          this.proc.exited,
          new Promise<void>((r) => { const t = setTimeout(r, 1500); t.unref?.(); }),
        ]);
      }
    }

    this.hostCalls.close();
    this.stateValue = 'closed';
    this.settle.markAllSettled('closed');
    this.unsubscribeClose?.();
    this.unsubscribeClose = null;
    if (this.onContextAbort && this.ctx.signal) this.ctx.signal.removeEventListener('abort', this.onContextAbort);
    if (!this.finalizedExit) this.finalizeExit(null, null);
    if (this.ownsWireLogger && this.wireLogger) {
      try { await this.wireLogger.close(); } catch {}
    }
  }

  private finalizeExit(code: number | null, signal: NodeJS.Signals | null): void {
    if (this.finalizedExit) return;
    this.finalizedExit = true;
    this.runStreaming = false;
    this.hostCalls.close();
    this.settle.markAllSettled('process_exit');
    this.stateValue = this.userClosed ? 'closed' : 'exited';

    this.emitDraft({
      type: 'runtime_exited',
      exitCode: code,
      ...(signal ? { signal } : {}),
      _meta: { stderrTail: this.client.stderrTail.slice(-2000) },
    });
    this.eventHub.close();
  }

  async whenFramesDrained(): Promise<void> {
    await this.frameChain;
  }

  subscribe(afterNativeSeq?: number): AsyncIterable<RuntimeEvent> {
    return this.eventHub.subscribe(afterNativeSeq);
  }
}
