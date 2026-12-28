import net from 'node:net';
import { EventEmitter } from 'node:events';
import { WIRE_VERSION } from '@wb/contracts/version';
import { ERROR_CODES } from '@wb/contracts/errors';
import { createNdjsonLineReader, encodeNdjson, DEFAULT_MAX_LINE_BYTES } from './codec.js';

export class RpcRemoteError extends Error {
  readonly rpcCode?: number;
  readonly domainCode: string;
  readonly reasonCode?: string;
  readonly retryable?: boolean;
  readonly details?: Record<string, unknown>;

  constructor(info: { rpcCode?: number; domainCode: string; message: string; reasonCode?: string; retryable?: boolean; details?: Record<string, unknown> }) {
    super(info.message);
    this.name = 'RpcRemoteError';
    this.domainCode = info.domainCode;
    if (info.rpcCode !== undefined) this.rpcCode = info.rpcCode;
    if (info.reasonCode !== undefined) this.reasonCode = info.reasonCode;
    if (info.retryable !== undefined) this.retryable = info.retryable;
    if (info.details !== undefined) this.details = info.details;
  }
}

interface PendingCall {
  resolve: (v: unknown) => void;
  reject: (e: Error) => void;
  timer: ReturnType<typeof setTimeout>;
  signal?: AbortSignal;
  onAbort?: () => void;
}

export interface UdsClientOptions {
  socketPath: string;
  maxLineBytes?: number;
  requestTimeoutMs?: number;
  protocol?: 'wire' | 'jsonrpc';
  onServerRequest?: (method: string, params: unknown) => Promise<unknown> | unknown;
}

export class UdsClient {
  private readonly opts: UdsClientOptions;
  readonly events = new EventEmitter();
  private socket: net.Socket | null = null;
  private reader: ReturnType<typeof createNdjsonLineReader> | null = null;
  private connected = false;
  private closedIntentionally = false;
  private seq = 0;
  private epoch = `cli-${Date.now().toString(36)}`;
  private readonly connectionId = `c-${Math.random().toString(36).slice(2, 10)}`;
  private readonly pending = new Map<string | number, PendingCall>();
  private readonly serverEpochByKey = new Map<string | number, unknown>();
  private readonly subCallbacks = new Map<string, (data: unknown) => void>();
  private readonly earlySubDeliveries = new Map<string, unknown[]>();
  private heartbeatTimer: ReturnType<typeof setInterval> | null = null;

  constructor(opts: UdsClientOptions) {
    this.opts = opts;
  }

  get isConnected(): boolean {
    return this.connected && !this.socket?.destroyed;
  }

  get pendingCount(): number {
    return this.pending.size;
  }

  get subscriptionCount(): number {
    return this.subCallbacks.size;
  }

  async connect(timeoutMs = 5_000): Promise<void> {
    if (this.isConnected) return;
    this.closedIntentionally = false;
    await new Promise<void>((resolve, reject) => {
      const socket = net.createConnection({ path: this.opts.socketPath });
      let settled = false;
      const timer = setTimeout(() => {
        if (settled) return;
        settled = true;
        socket.destroy();
        reject(Object.assign(new Error(`UDS connect timeout to ${this.opts.socketPath}`), { code: ERROR_CODES.TIMEOUT }));
      }, timeoutMs);
      timer.unref?.();

      socket.once('connect', () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        this.attachSocket(socket);
        resolve();
      });
      socket.once('error', (err) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        socket.destroy();
        reject(err);
      });
    });
  }

  private attachSocket(socket: net.Socket): void {
    this.socket = socket;
    this.connected = true;
    this.reader = createNdjsonLineReader({
      maxLineBytes: this.opts.maxLineBytes ?? DEFAULT_MAX_LINE_BYTES,
      onLine: (line) => this.handleLine(line),
      onOverflow: () => {
        this.failAllPending('server frame exceeded maxLineBytes');
        socket.destroy();
      },
    });

    socket.on('data', (chunk) => {
      this.reader?.push(chunk);
    });
    socket.on('error', (err) => {
      this.events.emit('error', err);
      this.failAllPending(`socket error: ${err.message}`);
    });
    socket.on('close', () => {
      const wasConnected = this.connected;
      this.connected = false;
      this.reader = null;
      this.failAllPending('connection closed');
      this.subCallbacks.clear();
      this.earlySubDeliveries.clear();
      if (this.heartbeatTimer) {
        clearInterval(this.heartbeatTimer);
        this.heartbeatTimer = null;
      }
      if (!this.closedIntentionally || wasConnected) this.events.emit('close');
    });
    socket.on('end', () => {
      this.reader?.end();
    });
  }

  private failAllPending(reason: string): void {
    const err = Object.assign(new Error(reason), { code: ERROR_CODES.CANCELLED, reasonCode: 'connection_closed' });
    for (const [, p] of this.pending) {
      clearTimeout(p.timer);
      if (p.signal && p.onAbort) p.signal.removeEventListener('abort', p.onAbort);
      p.reject(err);
    }
    this.pending.clear();
    this.serverEpochByKey.clear();
  }

  private handleLine(line: string): void {
    let m: Record<string, unknown>;
    try {
      m = JSON.parse(line) as Record<string, unknown>;
    } catch {
      return;
    }

    if (m.v === WIRE_VERSION && typeof m.type === 'string') {
      if (m.type === 'pong') {
        this.events.emit('pong');
        return;
      }
      if (m.type === 'ping') {
        this.sendRaw({ v: WIRE_VERSION, connectionId: this.connectionId, epoch: this.epoch, seq: ++this.seq, type: 'pong', body: {} });
        return;
      }
      if (m.type === 'res') {
        const key = (m.replyTo ?? m.id) as string | number | undefined;
        if (key !== undefined) this.resolvePending(key, m.body);
        return;
      }
      if (m.type === 'evt') {
        const body = (m.body ?? {}) as { subscriptionId?: string; event?: unknown; error?: unknown };
        if (body.subscriptionId) {
          this.dispatchSubDelivery(body.subscriptionId, body.error ? { error: body.error } : body.event);
        }
        this.events.emit('event', body);
        return;
      }
      if (m.type === 'cmd' && typeof m.method === 'string') {
        void this.handleServerRequest(m.id as string | number | undefined, m.method, m.body, 'wire');
        return;
      }
    }

    // JSON-RPC style frames
    if (typeof m.method === 'string') {
      if (m.method === 'subscription.event' || m.method === 'event') {
        const p = (m.params ?? {}) as { subscriptionId?: string; event?: unknown };
        if (p.subscriptionId) this.dispatchSubDelivery(p.subscriptionId, p.event);
        this.events.emit('event', p.event);
        return;
      }
      if (m.method === 'subscription.error') {
        const p = (m.params ?? {}) as { subscriptionId?: string; error?: unknown };
        if (p.subscriptionId) this.dispatchSubDelivery(p.subscriptionId, { error: p.error });
        return;
      }
      void this.handleServerRequest(m.id as string | number | undefined, m.method, m.params ?? {}, 'jsonrpc');
      return;
    }
    if ('result' in m || 'error' in m) {
      const key = toRequestKey(m.id);
      if (key !== undefined) this.resolvePending(key, m);
    }
  }

  private dispatchSubDelivery(subscriptionId: string, payload: unknown): void {
    const cb = this.subCallbacks.get(subscriptionId);
    if (cb) {
      try { cb(payload); } catch {}
      return;
    }
    // Events pushed by server immediately after subscribe ack can arrive in the same socket chunk before
    // the async subscribe() continuation registers subCallbacks. Buffer them bounded per subscriptionId.
    let arr = this.earlySubDeliveries.get(subscriptionId);
    if (!arr) {
      if (this.earlySubDeliveries.size >= 64) {
        const oldest = this.earlySubDeliveries.keys().next().value;
        if (oldest !== undefined) this.earlySubDeliveries.delete(oldest);
      }
      arr = [];
      this.earlySubDeliveries.set(subscriptionId, arr);
    }
    if (arr.length < 2000) arr.push(payload);
  }

  private resolvePending(key: string | number, payload: unknown): void {
    const p = this.pending.get(key);
    if (!p) return;
    this.pending.delete(key);
    this.serverEpochByKey.delete(key);
    clearTimeout(p.timer);
    if (p.signal && p.onAbort) p.signal.removeEventListener('abort', p.onAbort);

    const b = payload as { result?: unknown; error?: { code?: number; message?: string; data?: Record<string, unknown> } } | undefined;
    if (b && typeof b === 'object' && b.error && typeof b.error === 'object') {
      const errObj = b.error;
      const data = errObj.data ?? {};
      p.reject(
        new RpcRemoteError({
          ...(typeof errObj.code === 'number' ? { rpcCode: errObj.code } : {}),
          domainCode: typeof data.domainCode === 'string' ? data.domainCode : ERROR_CODES.INTERNAL_ERROR,
          message: typeof errObj.message === 'string' ? errObj.message : 'remote error',
          ...(typeof data.reasonCode === 'string' ? { reasonCode: data.reasonCode } : {}),
          ...(typeof data.retryable === 'boolean' ? { retryable: data.retryable } : {}),
          ...(data.details && typeof data.details === 'object' ? { details: data.details as Record<string, unknown> } : {}),
        })
      );
    } else {
      p.resolve(b && typeof b === 'object' && 'result' in b ? b.result : payload);
    }
  }

  private async handleServerRequest(id: string | number | undefined, method: string, params: unknown, style: 'wire' | 'jsonrpc'): Promise<void> {
    let body: Record<string, unknown>;
    if (this.opts.onServerRequest) {
      try {
        body = { result: await this.opts.onServerRequest(method, params) };
      } catch (err) {
        body = { error: { code: -32603, message: err instanceof Error ? err.message : String(err), data: { domainCode: ERROR_CODES.INTERNAL_ERROR } } };
      }
    } else {
      body = { result: null };
    }
    if (style === 'wire') {
      this.sendRaw({ v: WIRE_VERSION, connectionId: this.connectionId, epoch: this.epoch, seq: ++this.seq, type: 'res', ...(id !== undefined ? { id, replyTo: id } : {}), body });
    } else {
      this.sendRaw({ jsonrpc: '2.0', id: id ?? null, ...body });
    }
  }

  private sendRaw(obj: unknown): boolean {
    if (!this.socket || this.socket.destroyed) return false;
    return this.socket.write(encodeNdjson(obj));
  }

  request<T = unknown>(method: string, params?: unknown, opts?: { timeoutMs?: number; signal?: AbortSignal }): Promise<T> {
    if (!this.isConnected || !this.socket) {
      return Promise.reject(Object.assign(new Error(`not connected to ${this.opts.socketPath}`), { code: ERROR_CODES.INFRA_ERROR }));
    }
    const protocol = this.opts.protocol ?? 'wire';
    const id = `req_${++this.seq}_${Date.now().toString(36)}`;
    const timeoutMs = opts?.timeoutMs ?? this.opts.requestTimeoutMs ?? 15_000;

    return new Promise<T>((resolve, reject) => {
      if (opts?.signal?.aborted) {
        reject(Object.assign(new Error('request aborted'), { code: ERROR_CODES.CANCELLED }));
        return;
      }
      const timer = setTimeout(() => {
        this.pending.delete(id);
        if (opts?.signal && onAbort) opts.signal.removeEventListener('abort', onAbort);
        reject(Object.assign(new Error(`request ${method} timed out after ${timeoutMs}ms`), { code: ERROR_CODES.TIMEOUT }));
      }, timeoutMs);
      timer.unref?.();

      const onAbort = opts?.signal
        ? () => {
            this.pending.delete(id);
            clearTimeout(timer);
            reject(Object.assign(new Error(`request ${method} aborted`), { code: ERROR_CODES.CANCELLED }));
          }
        : undefined;

      const entry: PendingCall = {
        resolve: (v) => resolve(v as T),
        reject,
        timer,
        ...(opts?.signal ? { signal: opts.signal } : {}),
        ...(onAbort ? { onAbort } : {}),
      };
      this.pending.set(id, entry);
      if (opts?.signal && onAbort) opts.signal.addEventListener('abort', onAbort, { once: true });

      if (protocol === 'wire') {
        this.sendRaw({ v: WIRE_VERSION, connectionId: this.connectionId, epoch: this.epoch, seq: ++this.seq, type: 'cmd', id, method, body: params ?? {} });
      } else {
        this.sendRaw({ jsonrpc: '2.0', id, method, params: params ?? {} });
      }
    });
  }

  async subscribe<T = unknown>(
    method: string,
    params: unknown,
    onEvent: (event: T) => void,
    opts?: { timeoutMs?: number }
  ): Promise<{ subscriptionId: string; unsubscribe(): Promise<void> }> {
    const ack = await this.request<{ subscriptionId?: string; subscribed?: boolean }>(method, params, opts);
    const subscriptionId = ack?.subscriptionId;
    if (!subscriptionId) {
      throw new Error(`subscription method '${method}' did not return subscriptionId`);
    }
    const cb = onEvent as (e: unknown) => void;
    this.subCallbacks.set(subscriptionId, cb);
    const early = this.earlySubDeliveries.get(subscriptionId);
    if (early) {
      this.earlySubDeliveries.delete(subscriptionId);
      for (const item of early) {
        try { cb(item); } catch {}
      }
    }
    return {
      subscriptionId,
      unsubscribe: async () => {
        this.subCallbacks.delete(subscriptionId);
        this.earlySubDeliveries.delete(subscriptionId);
        if (this.isConnected) {
          try {
            await this.request('subscription.unsubscribe', { subscriptionId }, { timeoutMs: 3_000 });
          } catch {
            // ignore if already closed
          }
        }
      },
    };
  }

  async ping(timeoutMs = 3_000): Promise<boolean> {
    if (!this.isConnected || !this.socket) return false;
    return new Promise<boolean>((resolve) => {
      const timer = setTimeout(() => resolve(false), timeoutMs);
      timer.unref?.();
      const onPong = () => {
        clearTimeout(timer);
        this.events.off('pong', onPong);
        resolve(true);
      };
      this.events.on('pong', onPong);
      this.sendRaw({ v: WIRE_VERSION, connectionId: this.connectionId, epoch: this.epoch, seq: ++this.seq, type: 'ping', body: {} });
    });
  }

  startHeartbeat(intervalMs = 15_000): void {
    if (this.heartbeatTimer) return;
    this.heartbeatTimer = setInterval(() => {
      if (this.isConnected) this.sendRaw({ v: WIRE_VERSION, connectionId: this.connectionId, epoch: this.epoch, seq: ++this.seq, type: 'ping', body: {} });
    }, intervalMs);
    this.heartbeatTimer.unref?.();
  }

  async close(): Promise<void> {
    this.closedIntentionally = true;
    if (this.heartbeatTimer) {
      clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
    const s = this.socket;
    this.socket = null;
    if (s) {
      await new Promise<void>((resolve) => {
        const t = setTimeout(() => {
          s.destroy();
          resolve();
        }, 1000);
        t.unref?.();
        s.once('close', () => {
          clearTimeout(t);
          resolve();
        });
        try {
          s.end();
        } catch {
          s.destroy();
          clearTimeout(t);
          resolve();
        }
      });
    }
    this.connected = false;
    this.earlySubDeliveries.clear();
    this.subCallbacks.clear();
    this.failAllPending('client closed');
  }
}

function toRequestKey(v: unknown): string | number | undefined {
  return typeof v === 'string' || typeof v === 'number' ? v : undefined;
}
