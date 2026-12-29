import { UdsClient } from '@wb/protocol/uds-client';

export interface CoreBridgeUdsLike {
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

export interface CoreBridgeClientOptions {
  socketPath: string;
  principalToken?: string;
  requestTimeoutMs?: number;
  connectTimeoutMs?: number;
  autoReconnect?: boolean;
  reconnectBaseDelayMs?: number;
  reconnectMaxDelayMs?: number;
  gateListMethod?: string;
  clientFactory?: (opts: { socketPath: string; requestTimeoutMs: number }) => CoreBridgeUdsLike;
}

export interface CoreBridgeSubscription {
  subscriptionId: string;
  readonly lastSeq: number;
  unsubscribe(): Promise<void>;
}

interface TrackedBridgeSub {
  key: string;
  method: string;
  baseParams: Record<string, unknown>;
  lastSeq: number;
  useAfterSeq: boolean;
  active: boolean;
  onEvent: (ev: unknown) => void;
  handle: { subscriptionId: string; unsubscribe(): Promise<void> } | null;
}

export class CoreBridgeClient {
  readonly socketPath: string;
  readonly principalToken: string | undefined;
  private readonly opts: CoreBridgeClientOptions;
  private client: CoreBridgeUdsLike | null = null;
  private closedByCaller = false;
  private connectingPromise: Promise<void> | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private subCounter = 0;
  private readonly subs = new Map<string, TrackedBridgeSub>();

  constructor(opts: CoreBridgeClientOptions) {
    if (!opts || typeof opts.socketPath !== 'string' || !opts.socketPath) {
      throw new Error('CoreBridgeClient requires a non-empty socketPath');
    }
    this.opts = opts;
    this.socketPath = opts.socketPath;
    this.principalToken = opts.principalToken;
  }

  get isConnected(): boolean {
    return !this.closedByCaller && this.client !== null && this.client.isConnected;
  }

  private get requestTimeoutMs(): number {
    return this.opts.requestTimeoutMs ?? 15_000;
  }

  private makeClient(): CoreBridgeUdsLike {
    const reqTimeout = this.requestTimeoutMs;
    const c = this.opts.clientFactory
      ? this.opts.clientFactory({ socketPath: this.socketPath, requestTimeoutMs: reqTimeout })
      : new UdsClient({ socketPath: this.socketPath, requestTimeoutMs: reqTimeout });
    if (c.events && typeof c.events.on === 'function') {
      c.events.on('error', () => undefined);
      c.events.on('close', () => this.onUnexpectedClose(c));
    }
    return c;
  }

  private onUnexpectedClose(c: CoreBridgeUdsLike): void {
    if (this.closedByCaller || this.client !== c) return;
    this.client = null;
    for (const sub of this.subs.values()) sub.handle = null;
    if (this.opts.autoReconnect !== false) {
      void this.connect().catch(() => undefined);
    }
  }

  async connect(): Promise<void> {
    if (this.closedByCaller) throw new Error('CoreBridgeClient is closed');
    if (this.isConnected) return;
    if (this.connectingPromise) return this.connectingPromise;

    const p = this.connectLoop().finally(() => {
      if (this.connectingPromise === p) this.connectingPromise = null;
    });
    this.connectingPromise = p;
    return p;
  }

  private async connectLoop(): Promise<void> {
    const baseDelay = Math.max(20, this.opts.reconnectBaseDelayMs ?? 150);
    const maxDelay = Math.max(baseDelay, this.opts.reconnectMaxDelayMs ?? 2_000);

    let attempt = 0;
    while (!this.closedByCaller && !this.isConnected) {
      const candidate = this.makeClient();
      try {
        await candidate.connect(this.opts.connectTimeoutMs ?? 2_000);
        if (this.closedByCaller) {
          await candidate.close().catch(() => undefined);
          return;
        }
        const old = this.client;
        this.client = candidate;
        candidate.startHeartbeat?.(15_000);
        if (old && old !== candidate) await old.close().catch(() => undefined);

        const subs = [...this.subs.values()].filter((s) => s.active);
        for (const sub of subs) {
          if (this.closedByCaller || this.client !== candidate) break;
          try {
            await this.attachSub(sub, candidate);
          } catch {
            // keep other subscriptions healthy even if one fails to re-attach
          }
        }
        return;
      } catch {
        await candidate.close().catch(() => undefined);
        if (this.closedByCaller) return;
        const delayMs = Math.min(maxDelay, baseDelay * 2 ** Math.min(attempt, 6));
        attempt += 1;
        await new Promise<void>((resolve) => {
          this.reconnectTimer = setTimeout(() => {
            this.reconnectTimer = null;
            resolve();
          }, delayMs);
          this.reconnectTimer.unref?.();
        });
      }
    }
  }

  async close(): Promise<void> {
    if (this.closedByCaller) return;
    this.closedByCaller = true;
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    for (const sub of this.subs.values()) {
      sub.active = false;
      sub.handle = null;
    }
    this.subs.clear();
    const c = this.client;
    this.client = null;
    if (c) await c.close().catch(() => undefined);
  }

  private async ensureConnected(): Promise<void> {
    if (this.isConnected) return;
    await this.connect();
    if (!this.isConnected) throw new Error(`Core UDS at ${this.socketPath} is not connected`);
  }

  async request<T = unknown>(method: string, params?: unknown, opts?: { timeoutMs?: number }): Promise<T> {
    await this.ensureConnected();
    const c = this.client!;
    const reqOpts: { timeoutMs?: number } = {};
    if (opts?.timeoutMs !== undefined) reqOpts.timeoutMs = opts.timeoutMs;
    else reqOpts.timeoutMs = this.requestTimeoutMs;
    return c.request<T>(method, params === undefined ? {} : params, reqOpts);
  }

  private deliver(sub: TrackedBridgeSub, ev: unknown): void {
    if (!sub.active) return;
    if (ev && typeof ev === 'object') {
      const rec = ev as { seq?: unknown; error?: unknown };
      if (rec.error && typeof rec.seq !== 'number') return;
      if (typeof rec.seq === 'number' && Number.isFinite(rec.seq)) {
        if (rec.seq <= sub.lastSeq) return;
        sub.lastSeq = rec.seq;
      }
    }
    sub.onEvent(ev);
  }

  private async attachSub(sub: TrackedBridgeSub, client: CoreBridgeUdsLike): Promise<void> {
    if (!sub.active) return;
    const params: Record<string, unknown> = { ...sub.baseParams };
    if (sub.useAfterSeq) params.afterSeq = sub.lastSeq;
    const handle = await client.subscribe(sub.method, params, (ev: unknown) => this.deliver(sub, ev), {
      timeoutMs: this.requestTimeoutMs,
    });
    if (!sub.active || this.subs.get(sub.key) !== sub || this.client !== client) {
      await handle.unsubscribe().catch(() => undefined);
      return;
    }
    sub.handle = handle;
  }

  async subscribe<T = unknown>(
    method: string,
    params: unknown,
    onEvent: (ev: T) => void,
    opts?: { afterSeq?: number; trackSeq?: boolean }
  ): Promise<CoreBridgeSubscription> {
    const baseParams: Record<string, unknown> = params && typeof params === 'object' && !Array.isArray(params) ? { ...(params as Record<string, unknown>) } : {};
    const initialSeq = opts?.afterSeq ?? (typeof baseParams.afterSeq === 'number' ? (baseParams.afterSeq as number) : 0);
    const useAfterSeq = opts?.trackSeq ?? (baseParams.afterSeq !== undefined || method === 'events.subscribe');
    const key = `tsp-sub-${++this.subCounter}`;
    const sub: TrackedBridgeSub = {
      key,
      method,
      baseParams,
      lastSeq: initialSeq,
      useAfterSeq,
      active: true,
      onEvent: onEvent as (ev: unknown) => void,
      handle: null,
    };
    this.subs.set(key, sub);

    try {
      await this.ensureConnected();
      await this.attachSub(sub, this.client!);
    } catch (err) {
      sub.active = false;
      this.subs.delete(key);
      throw err;
    }

    return {
      subscriptionId: key,
      get lastSeq(): number {
        return sub.lastSeq;
      },
      unsubscribe: async (): Promise<void> => {
        sub.active = false;
        this.subs.delete(key);
        const h = sub.handle;
        sub.handle = null;
        if (h) await h.unsubscribe().catch(() => undefined);
      },
    };
  }

  async listTasks(params?: { status?: string; limit?: number }): Promise<unknown> {
    return this.request('task.list', params ?? { limit: 50 });
  }

  async getTask(taskId: string): Promise<unknown> {
    return this.request('task.get', { taskId });
  }

  async listGates(params?: Record<string, unknown>): Promise<unknown> {
    return this.request(this.opts.gateListMethod ?? 'gate.list', params ?? {});
  }

  async resolveGate(params: { gateId: string; choice: string; note?: string; idempotencyKey?: string }): Promise<unknown> {
    return this.request('gate.resolve', params);
  }

  async gatesResolve(params: { gateId: string; choice: string; note?: string; idempotencyKey?: string }): Promise<unknown> {
    return this.resolveGate(params);
  }
}

export async function connectCoreUds(opts: CoreBridgeClientOptions): Promise<CoreBridgeClient> {
  const client = new CoreBridgeClient(opts);
  await client.connect();
  return client;
}
