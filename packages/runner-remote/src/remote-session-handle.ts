import { randomUUID } from 'node:crypto';
import type {
  AgentSessionHandle,
  MessagePage,
  NativeCursor,
  NativeSessionRef,
  OpenSessionSpec,
  PermissionOrUserResponse,
  PromptAck,
  PromptInput,
  SessionConfigPatch,
  SessionConfigState,
  SteerAck,
} from '@wb/contracts/agent';
import type { AgentCapabilities } from '@wb/contracts/capabilities';
import { CONSERVATIVE_CAPABILITIES } from '@wb/contracts/capabilities';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import type { DomainError } from '@wb/contracts/errors';
import {
  asDomainErrorInstance,
  parseHostMessage,
  type HostProtocolMessage,
  type SessionHostChannel,
  type SessionRequestMessage,
} from './host-protocol.js';

interface PendingCall {
  resolve: (value: unknown) => void;
  reject: (err: Error) => void;
  timer: ReturnType<typeof setTimeout>;
  kind: string;
}

interface EventSubscriber {
  queue: Array<RuntimeEvent | typeof STREAM_DONE>;
  waiters: Array<(v: IteratorResult<RuntimeEvent>) => void>;
  done: boolean;
  afterNativeSeq?: number | undefined;
  lastBindingSeq: number;
}

const STREAM_DONE = Symbol('stream_done');

export interface RemoteAgentSessionHandleOptions {
  bindingId: string;
  channel?: SessionHostChannel | undefined;
  send?: ((frame: HostProtocolMessage) => void | Promise<void>) | undefined;
  generation?: number | undefined;
  principalId?: string | undefined;
  nativeRef?: NativeSessionRef | undefined;
  capabilities?: AgentCapabilities | undefined;
  rpcTimeoutMs?: number | undefined;
  interruptTimeoutMs?: number | undefined;
  afterBindingSeq?: number | undefined;
  onHostRequest?: ((req: { kind: string; request: unknown; requestId: string; bindingId: string }) => Promise<PermissionOrUserResponse | undefined | void>) | undefined;
  onSessionClosed?: ((frame: { reason: string; code?: string | undefined; detail?: string | undefined }) => void) | undefined;
  onRespondToRequest?: ((requestId: string, response: PermissionOrUserResponse) => void) | undefined;
}

export class RemoteAgentSessionHandle implements AgentSessionHandle {
  readonly bindingId: string;
  nativeRef: NativeSessionRef;
  capabilities: AgentCapabilities;
  readonly generation: number;

  private readonly opts: RemoteAgentSessionHandleOptions;
  private readonly principalId: string;
  private readonly pendingCalls = new Map<string, PendingCall>();
  private readonly subscribers = new Set<EventSubscriber>();
  private readonly requestListeners = new Set<(req: SessionRequestMessage) => void>();
  private readonly closedListeners = new Set<(reason: string) => void>();
  private readonly frameListeners = new Set<(frame: HostProtocolMessage) => void>();
  private lastSeenBindingSeq: number;
  private closedFlag = false;
  private closeReason: string | null = null;
  private closedCode = 'SESSION_CLOSED';
  private unsubChannel: (() => void) | undefined;

  compact?: (instructions?: string) => Promise<void>;
  handoff?: (instructions?: string) => Promise<{ artifactId?: string }>;
  fork?: (atCursor?: NativeCursor) => Promise<OpenSessionSpec>;
  readMessages?: (cursor?: string, limit?: number) => Promise<MessagePage>;

  constructor(options: RemoteAgentSessionHandleOptions) {
    this.opts = options;
    this.bindingId = options.bindingId;
    this.generation = options.generation ?? 1;
    this.principalId = options.principalId ?? 'principal-local-owner';
    this.nativeRef = options.nativeRef ?? {};
    this.capabilities = options.capabilities ?? CONSERVATIVE_CAPABILITIES;
    this.lastSeenBindingSeq = options.afterBindingSeq ?? 0;

    if (options.channel) {
      this.unsubChannel = options.channel.onMessage((raw) => {
        try {
          this.handleFrame(parseHostMessage(raw));
        } catch { /* ignore malformed frames */ }
      });
    }

    const c = this.capabilities;
    if (c.nativeConversationRewind || c.persistence !== 'none') {
      this.compact = (instructions?: string) => this.callRemote('compact', [instructions]) as Promise<void>;
    }
    if (c.persistence !== 'none') {
      this.handoff = (instructions?: string) => this.callRemote('handoff', [instructions]) as Promise<{ artifactId?: string }>;
      this.readMessages = (cursor?: string, limit?: number) => this.callRemote('readMessages', [cursor, limit]) as Promise<MessagePage>;
    }
    if (c.nativeFork !== 'none') {
      this.fork = (atCursor?: NativeCursor) => this.callRemote('fork', [atCursor]) as Promise<OpenSessionSpec>;
    }
  }

  get isClosed(): boolean {
    return this.closedFlag;
  }

  get closedReasonText(): string | null {
    return this.closeReason;
  }

  private emit(frame: HostProtocolMessage): void {
    if (this.opts.channel) {
      void this.opts.channel.send(frame);
    } else if (this.opts.send) {
      void this.opts.send(frame);
    }
  }

  private nextCallId(): string {
    return `call-${randomUUID()}`;
  }

  private request<T>(frame: HostProtocolMessage & { callId: string }, kind: string, timeoutMs: number, signal?: AbortSignal): Promise<T> {
    if (this.closedFlag && kind !== 'close') {
      return Promise.reject(asDomainErrorInstance(this.closedCode, `remote session closed: ${this.closeReason ?? 'closed'}`));
    }
    const callId = frame.callId;
    return new Promise<T>((resolve, reject) => {
      let onAbort: (() => void) | undefined;
      const cleanup = () => {
        clearTimeout(timer);
        if (onAbort && signal) signal.removeEventListener('abort', onAbort);
      };
      const timer = setTimeout(() => {
        this.pendingCalls.delete(callId);
        cleanup();
        reject(asDomainErrorInstance('TIMEOUT', `remote ${kind} timed out after ${timeoutMs}ms`));
      }, timeoutMs);
      timer.unref?.();

      if (signal) {
        if (signal.aborted) {
          clearTimeout(timer);
          reject(asDomainErrorInstance('CANCELLED', `${kind} aborted before send`));
          return;
        }
        onAbort = () => {
          this.pendingCalls.delete(callId);
          cleanup();
          reject(asDomainErrorInstance('CANCELLED', `${kind} aborted by signal`));
        };
        signal.addEventListener('abort', onAbort, { once: true });
      }

      this.pendingCalls.set(callId, {
        resolve: (v) => { cleanup(); resolve(v as T); },
        reject: (e) => { cleanup(); reject(e); },
        timer,
        kind,
      });

      try {
        this.emit(frame);
      } catch (err) {
        this.pendingCalls.delete(callId);
        cleanup();
        reject(err instanceof Error ? err : new Error(String(err)));
      }
    });
  }

  private rejectAllPending(reason: string): void {
    for (const p of this.pendingCalls.values()) {
      p.reject(asDomainErrorInstance(this.closedCode, `remote session closed (${reason})`));
    }
    this.pendingCalls.clear();
  }

  addInternalFrameListener(fn: (frame: HostProtocolMessage) => void): () => void {
    this.frameListeners.add(fn);
    return () => this.frameListeners.delete(fn);
  }

  disposeLocalOnly(): void {
    this.closedFlag = true;
    this.rejectAllPending('disposed');
    this.finishAllSubscribers();
    this.unsubChannel?.();
  }

  handleFrame(rawFrame: unknown): void {
    const msg = parseHostMessage(rawFrame);
    for (const fn of this.frameListeners) {
      try { fn(msg); } catch { /* isolate */ }
    }

    switch (msg.type) {
      case 'session.opened': {
        if (msg.ok) {
          if (msg.nativeRef) this.nativeRef = msg.nativeRef as NativeSessionRef;
          if (msg.capabilities) this.capabilities = msg.capabilities as unknown as AgentCapabilities;
          this.refreshOptionalMethods();
        }
        this.settleCall(msg.callId, msg.ok, msg.ok ? msg : msg.error);
        return;
      }
      case 'session.send_ack':
        this.settleCall(msg.callId, msg.ok, msg.ok ? msg.ack : msg.error);
        return;
      case 'session.steer_ack':
        this.settleCall(msg.callId, msg.ok, msg.ok ? msg.ack : msg.error);
        return;
      case 'session.interrupt_settled':
        this.settleCall(msg.callId, msg.ok, msg.ok ? msg.settledAt : msg.error);
        return;
      case 'session.close_ack':
        this.settleCall(msg.callId, msg.ok, msg.ok ? undefined : msg.error);
        return;
      case 'session.call_result':
        this.settleCall(msg.callId, msg.ok, msg.ok ? msg.result : msg.error);
        return;
      case 'session.event': {
        if (msg.bindingSeq <= this.lastSeenBindingSeq) return; // idempotent dedupe on replay
        this.lastSeenBindingSeq = msg.bindingSeq;
        const ev = msg.event as unknown as RuntimeEvent;
        for (const sub of this.subscribers) {
          if (sub.done) continue;
          if (sub.afterNativeSeq !== undefined && typeof ev.nativeSeq === 'number' && ev.nativeSeq <= sub.afterNativeSeq) continue;
          this.pushToSubscriber(sub, ev);
        }
        return;
      }
      case 'session.request': {
        for (const fn of this.requestListeners) {
          try { fn(msg); } catch { /* isolate */ }
        }
        if (this.opts.onHostRequest) {
          void Promise.resolve(this.opts.onHostRequest({
            kind: msg.kind,
            request: msg.request,
            requestId: msg.requestId,
            bindingId: msg.bindingId,
          })).then((res) => {
            if (res !== undefined && res !== null) void this.respondToRequest(msg.requestId, res);
          }).catch(() => {
            void this.respondToRequest(msg.requestId, { outcome: 'cancelled' });
          });
        }
        return;
      }
      case 'session.closed': {
        const wasClosed = this.closedFlag;
        this.closedFlag = true;
        this.closeReason = msg.reason;
        if (msg.code === 'SESSION_MOVED' || msg.reason === 'moved') this.closedCode = 'SESSION_MOVED';
        else this.closedCode = 'SESSION_CLOSED';
        this.rejectAllPending(`reason=${msg.reason}`);
        this.opts.onSessionClosed?.({ reason: msg.reason, code: msg.code, detail: msg.detail });
        for (const fn of this.closedListeners) {
          try { fn(msg.reason); } catch { /* isolate */ }
        }
        if (!wasClosed) {
          for (const sub of this.subscribers) {
            this.pushToSubscriber(sub, {
              type: 'runtime_exited',
              eventId: `closed-${this.bindingId}-${Date.now()}`,
              bindingId: this.bindingId,
              nativeSeq: 999999999,
              occurredAt: Date.now(),
              exitCode: msg.reason === 'crashed' ? 1 : 0,
            } as RuntimeEvent);
          }
          this.finishAllSubscribers();
        }
        return;
      }
      default:
        return;
    }
  }

  private refreshOptionalMethods(): void {
    const c = this.capabilities;
    if (c.nativeFork !== 'none' && !this.fork) {
      this.fork = (atCursor?: NativeCursor) => this.callRemote('fork', [atCursor]) as Promise<OpenSessionSpec>;
    }
  }

  private pushToSubscriber(sub: EventSubscriber, ev: RuntimeEvent): void {
    const waiter = sub.waiters.shift();
    if (waiter) waiter({ value: ev, done: false });
    else sub.queue.push(ev);
  }

  private finishAllSubscribers(): void {
    for (const sub of this.subscribers) {
      sub.done = true;
      for (const w of sub.waiters.splice(0)) w({ value: undefined as unknown as RuntimeEvent, done: true });
    }
  }

  private settleCall(callId: string, ok: boolean, payload: unknown): void {
    const p = this.pendingCalls.get(callId);
    if (!p) return;
    this.pendingCalls.delete(callId);
    if (ok) p.resolve(payload);
    else {
      const errObj = payload as Partial<DomainError> | undefined;
      p.reject(asDomainErrorInstance(errObj?.code ?? 'INTERNAL_ERROR', errObj?.message ?? 'remote call failed', errObj?.retryable !== undefined ? { retryable: errObj.retryable } : undefined));
    }
  }

  private callRemote<T>(method: 'configure' | 'compact' | 'handoff' | 'fork' | 'readMessages', args: unknown[]): Promise<T> {
    const callId = this.nextCallId();
    return this.request<T>({ type: 'session.call', callId, bindingId: this.bindingId, generation: this.generation, method, args }, method, this.rpcTimeout());
  }

  private rpcTimeout(): number {
    return this.opts.rpcTimeoutMs ?? 15_000;
  }

  async send(input: PromptInput, signal?: AbortSignal): Promise<PromptAck> {
    const callId = this.nextCallId();
    return this.request<PromptAck>({
      type: 'session.send',
      callId,
      bindingId: this.bindingId,
      generation: this.generation,
      input: input as Record<string, unknown> & PromptInput,
      principalId: this.principalId,
    }, 'send', this.rpcTimeout(), signal);
  }

  async steer(input: PromptInput, signal?: AbortSignal): Promise<SteerAck> {
    const callId = this.nextCallId();
    const ack = await this.request<SteerAck>({
      type: 'session.steer',
      callId,
      bindingId: this.bindingId,
      generation: this.generation,
      input: input as Record<string, unknown> & PromptInput,
    }, 'steer', this.rpcTimeout(), signal);
    return ack;
  }

  async interrupt(reason: string): Promise<void> {
    const callId = this.nextCallId();
    await this.request<unknown>({
      type: 'session.interrupt',
      callId,
      bindingId: this.bindingId,
      generation: this.generation,
      reason,
    }, 'interrupt', this.opts.interruptTimeoutMs ?? 20_000);
  }

  async configure(patch: SessionConfigPatch): Promise<SessionConfigState> {
    return this.callRemote<SessionConfigState>('configure', [patch]);
  }

  async respondToRequest(requestId: string, response: PermissionOrUserResponse): Promise<void> {
    this.opts.onRespondToRequest?.(requestId, response);
    this.emit({
      type: 'session.respond',
      callId: `resp-${randomUUID()}`,
      bindingId: this.bindingId,
      generation: this.generation,
      requestId,
      response,
      principalId: this.principalId,
    });
  }

  onRequest(fn: (req: SessionRequestMessage) => void): () => void {
    this.requestListeners.add(fn);
    return () => this.requestListeners.delete(fn);
  }

  onClosed(fn: (reason: string) => void): () => void {
    this.closedListeners.add(fn);
    return () => this.closedListeners.delete(fn);
  }

  async close(opts: { park?: boolean } = { park: false }): Promise<void> {
    if (this.closedFlag) return;
    const callId = this.nextCallId();
    try {
      await this.request<unknown>({
        type: 'session.close',
        callId,
        bindingId: this.bindingId,
        generation: this.generation,
        park: opts.park,
      }, 'close', 5_000);
    } catch {
      // close is best-effort once remote already closed.
    } finally {
      this.closedFlag = true;
      this.rejectAllPending('client close');
      this.finishAllSubscribers();
      this.unsubChannel?.();
    }
  }

  subscribe(afterNativeSeq?: number): AsyncIterable<RuntimeEvent> {
    const sub: EventSubscriber = {
      queue: [],
      waiters: [],
      done: this.closedFlag,
      ...(afterNativeSeq !== undefined ? { afterNativeSeq } : {}),
      lastBindingSeq: 0,
    };
    this.subscribers.add(sub);

    return {
      [Symbol.asyncIterator](): AsyncIterator<RuntimeEvent> {
        const owner = this as unknown as { subscribers?: Set<EventSubscriber> };
        void owner;
        return {
          next: (): Promise<IteratorResult<RuntimeEvent>> => {
            if (sub.queue.length > 0) {
              const value = sub.queue.shift()!;
              if (value === STREAM_DONE) return Promise.resolve({ value: undefined as unknown as RuntimeEvent, done: true });
              return Promise.resolve({ value, done: false });
            }
            if (sub.done) return Promise.resolve({ value: undefined as unknown as RuntimeEvent, done: true });
            return new Promise<IteratorResult<RuntimeEvent>>((resolve) => sub.waiters.push(resolve));
          },
          return: (): Promise<IteratorResult<RuntimeEvent>> => {
            sub.done = true;
            for (const w of sub.waiters.splice(0)) w({ value: undefined as unknown as RuntimeEvent, done: true });
            return Promise.resolve({ value: undefined as unknown as RuntimeEvent, done: true });
          },
        };
      },
    };
  }
}

export interface OpenRemoteSessionOptions {
  bindingId: string;
  driverKind: string;
  sessionSpec: OpenSessionSpec | Record<string, unknown>;
  generation?: number;
  principalId?: string;
  afterBindingSeq?: number;
  openTimeoutMs?: number;
  onHostRequest?: RemoteAgentSessionHandleOptions['onHostRequest'];
  onSessionClosed?: RemoteAgentSessionHandleOptions['onSessionClosed'];
}

export async function openRemoteAgentSession(channel: SessionHostChannel, options: OpenRemoteSessionOptions): Promise<RemoteAgentSessionHandle> {
  const handle = new RemoteAgentSessionHandle({
    bindingId: options.bindingId,
    channel,
    ...(options.generation !== undefined ? { generation: options.generation } : {}),
    ...(options.principalId !== undefined ? { principalId: options.principalId } : {}),
    ...(options.afterBindingSeq !== undefined ? { afterBindingSeq: options.afterBindingSeq } : {}),
    ...(options.onHostRequest !== undefined ? { onHostRequest: options.onHostRequest } : {}),
    ...(options.onSessionClosed !== undefined ? { onSessionClosed: options.onSessionClosed } : {}),
  });

  const callId = `open-${randomUUID()}`;
  const opened = new Promise<Record<string, unknown>>((resolve, reject) => {
    const timeoutMs = options.openTimeoutMs ?? 10_000;
    const timer = setTimeout(() => {
      handle.disposeLocalOnly();
      reject(asDomainErrorInstance('TIMEOUT', `session.open timed out after ${timeoutMs}ms`));
    }, timeoutMs);
    timer.unref?.();
    const offClosed = handle.onClosed((reason) => {
      clearTimeout(timer);
      offRaw();
      reject(asDomainErrorInstance('SESSION_CLOSED', `session closed during open: ${reason}`));
    });
    const offRaw = handle.addInternalFrameListener((frame) => {
      if (frame.type === 'session.opened' && frame.callId === callId) {
        clearTimeout(timer);
        offClosed();
        offRaw();
        if (frame.ok !== true) {
          const e = frame.error as Partial<DomainError> | undefined;
          reject(asDomainErrorInstance(e?.code ?? 'INTERNAL_ERROR', e?.message ?? 'session.open failed'));
        } else {
          resolve(frame as unknown as Record<string, unknown>);
        }
      }
    });
  });

  channel.send({
    type: 'session.open',
    callId,
    bindingId: options.bindingId,
    generation: options.generation ?? 1,
    driverKind: options.driverKind,
    sessionSpec: options.sessionSpec as Record<string, unknown>,
    ...(options.principalId !== undefined ? { principalId: options.principalId } : {}),
    ...(options.afterBindingSeq !== undefined ? { afterBindingSeq: options.afterBindingSeq } : {}),
  });

  await opened;
  return handle;
}

export function createRemoteAgentSessionHandle(options: RemoteAgentSessionHandleOptions): RemoteAgentSessionHandle {
  return new RemoteAgentSessionHandle(options);
}
