import { UdsClient } from '@wb/protocol/uds-client';
import type { DomainEventLike } from './session-map.js';

export interface ReconnectPolicyOptions {
  maxAttempts?: number;
  totalBudgetMs?: number;
  connectTimeoutMs?: number;
}

export function computeReconnectDelays(maxAttempts = 5, totalBudgetMs = 15_000): number[] {
  const n = Math.max(1, Math.floor(maxAttempts));
  const total = Math.max(100, Math.floor(totalBudgetMs));
  const unit = total / (2 ** n - 1);
  const out: number[] = [];
  let sum = 0;
  for (let i = 0; i < n; i++) {
    if (i === n - 1) {
      out.push(Math.max(1, total - sum));
    } else {
      const d = Math.round(unit * 2 ** i);
      out.push(d);
      sum += d;
    }
  }
  return out;
}

export interface UdsClientLike {
  readonly isConnected: boolean;
  events?: {
    on(event: string, listener: (...args: unknown[]) => void): unknown;
    off?(event: string, listener: (...args: unknown[]) => void): unknown;
  };
  connect(timeoutMs?: number): Promise<void>;
  close(): Promise<void>;
  request<T = unknown>(method: string, params?: unknown, opts?: { timeoutMs?: number }): Promise<T>;
  subscribe<T = unknown>(
    method: string,
    params: unknown,
    onEvent: (ev: T) => void,
    opts?: { timeoutMs?: number }
  ): Promise<{ subscriptionId: string; unsubscribe(): Promise<void> }>;
  startHeartbeat?(intervalMs?: number): void;
}

export interface TrackedSubscription {
  key: string;
  threadId: string;
  lastSeq: number;
  subscriptionId: string | null;
  unsubscribe(): Promise<void>;
}

interface TrackedSubInternal extends TrackedSubscription {
  active: boolean;
  onEvent: (ev: unknown) => void;
  handle: { subscriptionId: string; unsubscribe(): Promise<void> } | null;
}

export interface CoreUdsClientOptions {
  socketPath: string;
  requestTimeoutMs?: number;
  connectTimeoutMs?: number;
  autoReconnect?: boolean;
  reconnect?: ReconnectPolicyOptions;
  clientFactory?: (opts: { socketPath: string; requestTimeoutMs: number }) => UdsClientLike;
  onReconnect?: (info: { attempt: number; durationMs: number; subscriptions: number }) => void;
  onResyncEvents?: (info: { threadId: string; fromSeq: number; count: number }) => void;
  onNotice?: (notice: { type: 'reconnected' | 'reconnect_failed' | 'disconnected' | 'resynced'; message: string }) => void;
  sleep?: (ms: number) => Promise<void>;
  now?: () => number;
}

export class CoreReconnectError extends Error {
  readonly code = 'INFRA_ERROR';
  readonly domainCode = 'INFRA_ERROR';
  readonly reasonCode = 'core_reconnect_exhausted';
  readonly retryable = false;
  readonly attempts: number;
  readonly durationMs: number;
  readonly details: Record<string, unknown>;

  constructor(message: string, info: { attempts: number; durationMs: number; socketPath: string }) {
    super(message);
    this.name = 'CoreReconnectError';
    this.attempts = info.attempts;
    this.durationMs = info.durationMs;
    this.details = { attempts: info.attempts, durationMs: info.durationMs, socketPath: info.socketPath };
  }

  toJSON(): Record<string, unknown> {
    return {
      name: this.name,
      code: this.code,
      domainCode: this.domainCode,
      reasonCode: this.reasonCode,
      message: this.message,
      retryable: this.retryable,
      details: this.details,
    };
  }
}

function defaultSleep(ms: number): Promise<void> {
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    t.unref();
  });
}

export class CoreUdsClient {
  readonly socketPath: string;
  private readonly opts: CoreUdsClientOptions;
  private readonly maxAttempts: number;
  private readonly totalBudgetMs: number;
  private readonly delays: number[];
  private client: UdsClientLike | null = null;
  private readonly subscriptions = new Map<string, TrackedSubInternal>();
  private closedByUser = false;
  private reconnectPromise: Promise<void> | null = null;
  private subSeq = 0;
  private readonly sleepFn: (ms: number) => Promise<void>;
  private readonly nowFn: () => number;
  private readonly onCloseListener = (..._args: unknown[]) => {
    this.handleUnexpectedClose();
  };

  constructor(options: CoreUdsClientOptions) {
    this.opts = options;
    this.socketPath = options.socketPath;
    this.maxAttempts = Math.max(1, options.reconnect?.maxAttempts ?? 5);
    this.totalBudgetMs = Math.max(100, options.reconnect?.totalBudgetMs ?? 15_000);
    this.delays = computeReconnectDelays(this.maxAttempts, this.totalBudgetMs);
    this.sleepFn = options.sleep ?? defaultSleep;
    this.nowFn = options.now ?? (() => Date.now());
  }

  get isConnected(): boolean {
    return this.client?.isConnected === true;
  }

  private makeClient(): UdsClientLike {
    const reqTimeout = this.opts.requestTimeoutMs ?? 15_000;
    const c = this.opts.clientFactory
      ? this.opts.clientFactory({ socketPath: this.socketPath, requestTimeoutMs: reqTimeout })
      : new UdsClient({ socketPath: this.socketPath, requestTimeoutMs: reqTimeout });
    if (c.events && typeof c.events.on === 'function') {
      c.events.on('error', () => undefined);
      c.events.on('close', this.onCloseListener);
    }
    return c;
  }

  async connect(): Promise<void> {
    if (this.closedByUser) throw new CoreReconnectError('CoreUdsClient already closed', { attempts: 0, durationMs: 0, socketPath: this.socketPath });
    if (this.client?.isConnected) return;
    const c = this.makeClient();
    await c.connect(this.opts.connectTimeoutMs ?? 3_000);
    this.client = c;
    this.attachCloseListenerOnly(c);
    c.startHeartbeat?.(15_000);
  }

  private attachCloseListenerOnly(_c: UdsClientLike): void {
    // makeClient already attached listeners before connect so connect failures clean up via close handler
  }

  private handleUnexpectedClose(): void {
    if (this.closedByUser) return;
    this.opts.onNotice?.({ type: 'disconnected', message: 'Core UDS connection closed' });
    if (this.opts.autoReconnect !== false) {
      void this.reconnect().catch(() => undefined);
    }
  }

  reconnect(): Promise<void> {
    if (this.closedByUser) return Promise.reject(new CoreReconnectError('Client closed by caller', { attempts: 0, durationMs: 0, socketPath: this.socketPath }));
    if (this.reconnectPromise) return this.reconnectPromise;
    this.reconnectPromise = this.reconnectLoop().finally(() => {
      this.reconnectPromise = null;
    });
    return this.reconnectPromise;
  }

  private async reconnectLoop(): Promise<void> {
    const start = this.nowFn();
    let lastErr: unknown = null;

    for (let attempt = 1; attempt <= this.maxAttempts; attempt++) {
      const elapsed = this.nowFn() - start;
      const budgetLeft = this.totalBudgetMs - elapsed;
      if (attempt > 1 && budgetLeft <= 0) break;

      const plannedDelay = attempt === 1 ? 0 : this.delays[Math.min(Math.max(0, attempt - 2), this.delays.length - 1)]!;
      const sleepMs = Math.max(0, Math.min(plannedDelay, budgetLeft));
      if (sleepMs > 0) await this.sleepFn(sleepMs);
      if (this.closedByUser) return;

      const candidate = this.makeClient();
      try {
        const perConnectTimeout = Math.max(100, Math.min(this.opts.connectTimeoutMs ?? 1_500, 1_500));
        await candidate.connect(perConnectTimeout);
        if (this.closedByUser) {
          await candidate.close().catch(() => undefined);
          return;
        }
        const old = this.client;
        this.client = candidate;
        candidate.startHeartbeat?.(15_000);
        if (old && old !== candidate) await old.close().catch(() => undefined);

        const activeSubs = [...this.subscriptions.values()].filter((s) => s.active);
        for (const sub of activeSubs) {
          await this.resubscribeOne(sub);
        }
        const durationMs = Math.max(0, this.nowFn() - start);
        this.opts.onReconnect?.({ attempt, durationMs, subscriptions: activeSubs.length });
        this.opts.onNotice?.({ type: 'reconnected', message: `Reconnected to Core UDS after ${attempt} attempt(s)` });
        return;
      } catch (err) {
        lastErr = err;
        await candidate.close().catch(() => undefined);
      }
    }

    const durationMs = Math.max(0, this.nowFn() - start);
    const wrapped = new CoreReconnectError(
      `Failed to reconnect to Core UDS at ${this.socketPath} after ${this.maxAttempts} attempts: ${lastErr instanceof Error ? lastErr.message : String(lastErr ?? 'unknown')}`,
      { attempts: this.maxAttempts, durationMs, socketPath: this.socketPath }
    );
    this.opts.onNotice?.({ type: 'reconnect_failed', message: wrapped.message });
    throw wrapped;
  }

  async ensureConnected(): Promise<void> {
    if (this.client?.isConnected) return;
    if (this.opts.autoReconnect !== false) {
      await this.reconnect();
      if (this.client?.isConnected) return;
    }
    await this.connect();
  }

  async request<T = unknown>(method: string, params?: unknown, opts?: { timeoutMs?: number }): Promise<T> {
    await this.ensureConnected();
    const reqOpts: { timeoutMs?: number } = {};
    if (opts?.timeoutMs !== undefined) reqOpts.timeoutMs = opts.timeoutMs;
    return this.client!.request<T>(method, params, reqOpts);
  }

  private async resubscribeOne(sub: TrackedSubInternal): Promise<void> {
    if (!sub.active) return;
    const fromSeq = sub.lastSeq;
    let receivedAfter = 0;
    const handle = await this.client!.subscribe(
      'thread.events',
      { threadId: sub.threadId, afterSeq: fromSeq, limit: 500 },
      (ev: unknown) => {
        this.dispatchToSub(sub, ev, () => { receivedAfter++; });
      },
      { timeoutMs: 10_000 }
    );
    if (!sub.active) {
      await handle.unsubscribe().catch(() => undefined);
      return;
    }
    sub.handle = handle;
    sub.subscriptionId = handle.subscriptionId;
    if (receivedAfter > 0 || fromSeq >= 0) {
      this.opts.onResyncEvents?.({ threadId: sub.threadId, fromSeq, count: receivedAfter });
      this.opts.onNotice?.({ type: 'resynced', message: `Resubscribed thread.events from seq ${fromSeq} (+${receivedAfter} catch-up)` });
    }
  }

  private dispatchToSub(sub: TrackedSubInternal, ev: unknown, onCounted?: () => void): void {
    if (!sub.active || !ev || typeof ev !== 'object') return;
    const rec = ev as { seq?: unknown; error?: unknown };
    if (rec.error && typeof rec.seq !== 'number') return;
    const seq = typeof rec.seq === 'number' && Number.isFinite(rec.seq) ? rec.seq : undefined;
    if (seq !== undefined) {
      if (seq <= sub.lastSeq) return;
      sub.lastSeq = seq;
    }
    onCounted?.();
    sub.onEvent(ev);
  }

  async subscribeEvents(
    threadId: string,
    onEvent: (ev: DomainEventLike) => void,
    opts: { afterSeq?: number } = {}
  ): Promise<TrackedSubscription> {
    await this.ensureConnected();
    const key = `sub-${++this.subSeq}`;
    const startSeq = opts.afterSeq ?? 0;
    const rec: TrackedSubInternal = {
      key,
      threadId,
      lastSeq: startSeq,
      subscriptionId: null,
      active: true,
      onEvent: onEvent as (ev: unknown) => void,
      handle: null,
      unsubscribe: async () => {
        rec.active = false;
        this.subscriptions.delete(key);
        const h = rec.handle;
        rec.handle = null;
        if (h && this.client?.isConnected) {
          await h.unsubscribe().catch(() => undefined);
        }
      },
    };
    this.subscriptions.set(key, rec);
    try {
      await this.resubscribeOne(rec);
    } catch (err) {
      rec.active = false;
      this.subscriptions.delete(key);
      throw err;
    }
    return {
      key,
      threadId,
      get lastSeq() {
        return rec.lastSeq;
      },
      get subscriptionId() {
        return rec.subscriptionId;
      },
      unsubscribe: rec.unsubscribe,
    };
  }

  async close(): Promise<void> {
    if (this.closedByUser) return;
    this.closedByUser = true;
    for (const sub of this.subscriptions.values()) {
      sub.active = false;
      sub.handle = null;
    }
    this.subscriptions.clear();
    const c = this.client;
    this.client = null;
    if (c) {
      c.events?.off?.('close', this.onCloseListener);
      await c.close().catch(() => undefined);
    }
  }
}

export function createCoreUdsClient(options: CoreUdsClientOptions): CoreUdsClient {
  return new CoreUdsClient(options);
}

export interface UdsBackedSessionPortOptions {
  defaultDriverKind?: string;
}

export function createCoreUdsSessionPort(client: CoreUdsClient, opts: UdsBackedSessionPortOptions = {}) {
  return {
    async openOrAttach(input: Record<string, unknown> & { cwd: string; driverKind?: string }): Promise<Record<string, unknown> & { threadId: string; bindingId: string; driverKind: string }> {
      const allowed: Record<string, unknown> = {
        cwd: input.cwd,
        driverKind: input.driverKind ?? opts.defaultDriverKind ?? 'omp-rpc',
      };
      for (const k of ['threadId', 'taskId', 'model', 'profile', 'mode', 'resumeSessionId', 'resumeSessionFile', 'systemPromptAppend', 'sourceFile', 'sessionId']) {
        if (input[k] !== undefined) allowed[k] = input[k];
      }
      return client.request('thread.open', allowed);
    },
    async prompt(input: Record<string, unknown> & { threadId: string }): Promise<Record<string, unknown>> {
      const allowed: Record<string, unknown> = { threadId: input.threadId };
      for (const k of ['text', 'bindingId', 'localPromptId', 'logicalTurnKey', 'controllerId', 'mode']) {
        if (input[k] !== undefined) allowed[k] = input[k];
      }
      return client.request('thread.prompt', allowed);
    },
    async steer(input: Record<string, unknown> & { threadId: string }): Promise<Record<string, unknown>> {
      const allowed: Record<string, unknown> = { threadId: input.threadId };
      for (const k of ['text', 'bindingId', 'controllerId', 'fallbackToPrompt']) {
        if (input[k] !== undefined) allowed[k] = input[k];
      }
      if (allowed.text === undefined && typeof input.prompt === 'string') allowed.text = input.prompt;
      return client.request('thread.steer', allowed);
    },
    async interrupt(input: { threadId: string; bindingId?: string; reason?: string }): Promise<Record<string, unknown>> {
      const allowed: Record<string, unknown> = { threadId: input.threadId };
      if (input.bindingId !== undefined) allowed.bindingId = input.bindingId;
      if (input.reason !== undefined) allowed.reason = input.reason;
      return client.request('thread.cancel', allowed);
    },
    async close(input?: unknown): Promise<Record<string, unknown>> {
      if (typeof input === 'string') return client.request('thread.close', { threadId: input });
      const allowed: Record<string, unknown> = {};
      const rec = input && typeof input === 'object' ? (input as Record<string, unknown>) : {};
      for (const k of ['threadId', 'bindingId', 'park']) if (rec[k] !== undefined) allowed[k] = rec[k];
      return client.request('thread.close', allowed);
    },
    acquireInteractiveLease(input: { threadId: string; controllerId: string }) {
      return { ok: true, lease: { threadId: input.threadId, controllerId: input.controllerId, delegatedToCore: true, fencingToken: 0 } };
    },
    controllerLeases: {
      release: (_threadId: string, _controllerId?: string) => true,
    },
    getThreadEvents(_input: { threadId: string; afterSeq?: number; beforeSeq?: number; limit?: number }): { events: DomainEventLike[]; nextAfterSeq: number; hasMore: boolean } {
      throw new Error('Synchronous getThreadEvents not supported over async UDS; use getThreadEventsAsync');
    },
    async getThreadEventsAsync(input: { threadId: string; afterSeq?: number; beforeSeq?: number; limit?: number }): Promise<{ events: DomainEventLike[]; nextAfterSeq: number; hasMore: boolean }> {
      const params: Record<string, unknown> = {
        threadId: input.threadId,
        afterSeq: input.afterSeq ?? 0,
        limit: input.limit ?? 200,
      };
      if (input.beforeSeq !== undefined) params.beforeSeq = input.beforeSeq;
      return client.request('context.events', params);
    },
    listThreadsInfo(): { threads: unknown[]; bindings: unknown[] } {
      throw new Error('Synchronous listThreadsInfo not supported over async UDS; use listThreadsInfoAsync');
    },
    async listThreadsInfoAsync(opts: { limit?: number } = {}): Promise<{ threads: unknown[]; bindings: unknown[] }> {
      const res = await client.request<{ threads?: unknown[]; bindings?: unknown[] }>('thread.list', { limit: opts.limit ?? 100 });
      return { threads: res.threads ?? [], bindings: res.bindings ?? [] };
    },
    subscribeThreadEvents(input: { threadId: string; afterSeq?: number; signal?: AbortSignal }): AsyncIterable<DomainEventLike> {
      const queue: DomainEventLike[] = [];
      let wake: (() => void) | null = null;
      let done = false;
      let subHandle: TrackedSubscription | null = null;
      let lastSeq = input.afterSeq ?? 0;

      const start = client.subscribeEvents(input.threadId, (ev) => {
        queue.push(ev);
        const s = typeof ev.seq === 'number' ? ev.seq : undefined;
        if (s !== undefined && s > lastSeq) lastSeq = s;
        if (wake) { const w = wake; wake = null; w(); }
      }, { afterSeq: input.afterSeq ?? 0 }).then((h) => {
        subHandle = h;
        if (done) void h.unsubscribe();
      }).catch(() => {
        done = true;
        if (wake) { const w = wake; wake = null; w(); }
      });

      if (input.signal) {
        input.signal.addEventListener('abort', () => {
          done = true;
          void start.then(() => subHandle?.unsubscribe()).catch(() => undefined);
          if (wake) { const w = wake; wake = null; w(); }
        }, { once: true });
      }

      return {
        [Symbol.asyncIterator]() {
          return {
            async next(): Promise<IteratorResult<DomainEventLike>> {
              while (queue.length === 0) {
                if (done) return { done: true, value: undefined };
                await new Promise<void>((r) => { wake = r; });
              }
              return { done: false, value: queue.shift()! };
            },
            async return(): Promise<IteratorResult<DomainEventLike>> {
              done = true;
              await start.catch(() => undefined);
              await subHandle?.unsubscribe();
              return { done: true, value: undefined };
            },
          };
        },
      };
    },
  };
}
