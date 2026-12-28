import net from 'node:net';
import fs from 'node:fs';
import path from 'node:path';
import { EventEmitter } from 'node:events';
import { createLocalOwnerCallerScope, type CallerScope } from '@wb/contracts/policy';
import { makeDomainError, ERROR_CODES } from '@wb/contracts/errors';
import { toRpcError } from '@wb/contracts/wire';
import { WIRE_VERSION } from '@wb/contracts/version';
import { createNdjsonLineReader, encodeNdjson, DEFAULT_MAX_LINE_BYTES } from './codec.js';
import { RpcRouter, isAsyncIterable, type RpcRequestContext } from './router.js';

export const DEFAULT_OUTBOUND_HIGH_WATER_BYTES = 4 * 1024 * 1024;

export interface UdsConnection {
  readonly id: string;
  readonly socket: net.Socket;
  readonly callerScope: CallerScope;
  send(obj: unknown): boolean;
}

interface PendingOutboundRequest {
  resolve: (v: unknown) => void;
  reject: (e: unknown) => void;
  timer: ReturnType<typeof setTimeout>;
}

interface ConnectionState {
  id: string;
  socket: net.Socket;
  callerScope: CallerScope;
  seqOut: number;
  reader: ReturnType<typeof createNdjsonLineReader>;
  subscriptions: Map<string, AsyncIterator<unknown>>;
  pendingOutbound: Map<string | number, PendingOutboundRequest>;
  closed: boolean;
  epoch: string;
}

export interface UdsServerOptions {
  socketPath: string;
  router: RpcRouter;
  maxLineBytes?: number;
  outboundHighWaterBytes?: number;
  callerScope?: CallerScope | (() => CallerScope);
  epoch?: string;
  requestTimeoutMs?: number;
}

async function probeLiveSocket(socketPath: string, timeoutMs = 400): Promise<boolean> {
  return new Promise<boolean>((resolve) => {
    const probe = net.createConnection({ path: socketPath });
    let settled = false;
    const finish = (alive: boolean) => {
      if (settled) return;
      settled = true;
      probe.destroy();
      resolve(alive);
    };
    const timer = setTimeout(() => finish(false), timeoutMs);
    timer.unref?.();
    probe.once('connect', () => {
      clearTimeout(timer);
      finish(true);
    });
    probe.once('error', () => {
      clearTimeout(timer);
      finish(false);
    });
  });
}

export class UdsServer {
  private readonly opts: UdsServerOptions;
  private readonly epoch: string;
  private server: net.Server | null = null;
  private readonly connections = new Map<string, ConnectionState>();
  private readonly pendingOutboundAll = new Set<PendingOutboundRequest>();
  private connCounter = 0;
  private ownsSocketFile = false;
  readonly events = new EventEmitter();

  constructor(opts: UdsServerOptions) {
    this.opts = opts;
    this.epoch = opts.epoch ?? `srv-${Date.now().toString(36)}`;
  }

  get socketPath(): string {
    return this.opts.socketPath;
  }

  get clientCount(): number {
    return this.connections.size;
  }

  get pendingRequestCount(): number {
    return this.pendingOutboundAll.size;
  }

  get outboundHighWaterBytes(): number {
    return this.opts.outboundHighWaterBytes ?? DEFAULT_OUTBOUND_HIGH_WATER_BYTES;
  }

  async start(): Promise<void> {
    if (this.server) throw new Error('UdsServer already started');
    const socketPath = this.opts.socketPath;
    const parentDir = path.dirname(path.resolve(socketPath));
    fs.mkdirSync(parentDir, { recursive: true, mode: 0o700 });
    try {
      fs.chmodSync(parentDir, 0o700);
    } catch {}

    if (fs.existsSync(socketPath)) {
      const alive = await probeLiveSocket(socketPath);
      if (alive) {
        throw new Error(`UDS socket path already has a live listener (refusing to unlink): ${socketPath}`);
      }
      try {
        fs.unlinkSync(socketPath);
      } catch (e) {
        if ((e as NodeJS.ErrnoException).code !== 'ENOENT') throw e;
      }
    }

    const srv = net.createServer((sock) => this.handleSocket(sock));
    await new Promise<void>((resolve, reject) => {
      const onErr = (err: Error) => {
        srv.off('listening', onListen);
        reject(err);
      };
      const onListen = () => {
        srv.off('error', onErr);
        this.server = srv;
        resolve();
      };
      srv.once('error', onErr);
      srv.once('listening', onListen);
      srv.listen(socketPath);
    });

    srv.on('error', (err: Error) => this.events.emit('error', err));
    fs.chmodSync(socketPath, 0o600);
    this.ownsSocketFile = true;
  }

  private handleSocket(socket: net.Socket): void {
    const id = `uds-conn-${++this.connCounter}`;
    const scope = typeof this.opts.callerScope === 'function' ? this.opts.callerScope() : this.opts.callerScope ?? createLocalOwnerCallerScope(`local:${id}`);

    const state: ConnectionState = {
      id,
      socket,
      callerScope: scope,
      seqOut: 0,
      reader: undefined as unknown as ReturnType<typeof createNdjsonLineReader>,
      subscriptions: new Map(),
      pendingOutbound: new Map(),
      closed: false,
      epoch: this.epoch,
    };

    state.reader = createNdjsonLineReader({
      maxLineBytes: this.opts.maxLineBytes ?? DEFAULT_MAX_LINE_BYTES,
      onLine: (line) => {
        let msg: unknown;
        try {
          msg = JSON.parse(line);
        } catch {
          this.sendRaw(state, { v: WIRE_VERSION, connectionId: id, epoch: this.epoch, seq: ++state.seqOut, type: 'res', body: { error: { code: -32700, message: 'parse error', data: { domainCode: ERROR_CODES.INVALID_INPUT } } } });
          return;
        }
        void this.handleMessage(state, msg);
      },
      onOverflow: () => {
        // Do not buffer or process oversized malicious frames — terminate this connection only.
        socket.destroy();
        this.cleanupConnection(state);
      },
    });

    this.connections.set(id, state);

    socket.on('data', (chunk) => {
      if (!state.closed) state.reader.push(chunk);
    });
    socket.on('error', () => {
      this.cleanupConnection(state);
    });
    socket.on('close', () => {
      this.cleanupConnection(state);
    });
    socket.on('end', () => {
      state.reader.end();
      this.cleanupConnection(state);
    });
    this.events.emit('connection', { id, socket, callerScope: scope, send: (obj: unknown) => this.sendRaw(state, obj) });
  }

  private async handleMessage(state: ConnectionState, msg: unknown): Promise<void> {
    if (!msg || typeof msg !== 'object' || state.closed) return;
    const m = msg as Record<string, unknown>;

    // WireEnvelope ping/pong & response frames
    if (m.v === WIRE_VERSION && typeof m.type === 'string') {
      if (m.type === 'ping') {
        this.sendRaw(state, { v: WIRE_VERSION, connectionId: state.id, epoch: this.epoch, seq: ++state.seqOut, type: 'pong', ...(m.id !== undefined ? { replyTo: m.id as string } : {}), body: m.body ?? {} });
        return;
      }
      if (m.type === 'pong' || m.type === 'ack') return;
      if (m.type === 'res') {
        this.resolveOutboundResponse(state, toRequestKey(m.replyTo ?? m.id), m.body);
        return;
      }
      if (m.type === 'cmd') {
        await this.handleRpcInvocation(state, toRequestKey(m.id), m.method as string, m.body, 'wire');
        return;
      }
    }

    // Plain JSON-RPC frames
    if (typeof m.method === 'string') {
      await this.handleRpcInvocation(state, toRequestKey(m.id), m.method, m.params ?? m.body ?? {}, 'jsonrpc');
      return;
    }
    if ('result' in m || 'error' in m) {
      this.resolveOutboundResponse(state, toRequestKey(m.id), 'error' in m ? { error: m.error } : { result: m.result });
      return;
    }
  }

  private async handleRpcInvocation(
    state: ConnectionState,
    id: string | number | undefined,
    method: string,
    params: unknown,
    style: 'wire' | 'jsonrpc'
  ): Promise<void> {
    if (typeof method !== 'string') return;

    // Built-in subscription cancel methods
    if (method === 'subscription.unsubscribe' || method === 'rpc.unsubscribe' || method === 'unsubscribe') {
      const subId = (params as { subscriptionId?: string } | undefined)?.subscriptionId;
      if (subId) this.disposeSubscription(state, subId);
      this.replyResult(state, id, style, { ok: true });
      return;
    }

    const ctx: RpcRequestContext = { callerScope: state.callerScope, connectionId: state.id, socket: state.socket };
    const res = await this.opts.router.handleRequest(id ?? null, method, params, ctx);

    if (isAsyncIterable(res)) {
      const subscriptionId = `sub_${id ?? state.seqOut}_${Date.now().toString(36)}`;
      const sub = res[Symbol.asyncIterator]();
      state.subscriptions.set(subscriptionId, sub);
      this.replyResult(state, id, style, { subscribed: true, subscriptionId });

      void (async () => {
        try {
          while (state.subscriptions.get(subscriptionId) === sub && !state.closed) {
            const next = await sub.next();
            if (next.done || state.closed) break;
            if (style === 'wire') {
              this.sendRaw(state, {
                v: WIRE_VERSION,
                connectionId: state.id,
                epoch: this.epoch,
                seq: ++state.seqOut,
                type: 'evt',
                body: { subscriptionId, event: next.value },
              });
            } else {
              this.sendRaw(state, { jsonrpc: '2.0', method: 'subscription.event', params: { subscriptionId, event: next.value } });
            }
          }
        } catch (err) {
          this.pushErrorToSub(state, subscriptionId, style, err);
        } finally {
          state.subscriptions.delete(subscriptionId);
          try {
            await sub.return?.(undefined);
          } catch {}
        }
      })();
      return;
    }

    if ('error' in res) {
      if (style === 'wire') {
        this.sendRaw(state, { v: WIRE_VERSION, connectionId: state.id, epoch: this.epoch, seq: ++state.seqOut, type: 'res', id: id as string, ...(id !== undefined ? { replyTo: id } : {}), body: { error: res.error } });
      } else {
        this.sendRaw(state, { jsonrpc: '2.0', id: id ?? null, error: res.error });
      }
    } else {
      this.replyResult(state, id, style, res.result);
    }
  }

  private replyResult(state: ConnectionState, id: string | number | undefined, style: 'wire' | 'jsonrpc', result: unknown): void {
    if (style === 'wire') {
      this.sendRaw(state, {
        v: WIRE_VERSION,
        connectionId: state.id,
        epoch: this.epoch,
        seq: ++state.seqOut,
        type: 'res',
        ...(id !== undefined ? { id: id as string, replyTo: id } : {}),
        body: { result },
      });
    } else {
      this.sendRaw(state, { jsonrpc: '2.0', id: id ?? null, result });
    }
  }

  private pushErrorToSub(state: ConnectionState, subscriptionId: string, style: 'wire' | 'jsonrpc', err: unknown): void {
    const e = toRpcError(err);
    if (style === 'wire') {
      this.sendRaw(state, { v: WIRE_VERSION, connectionId: state.id, epoch: this.epoch, seq: ++state.seqOut, type: 'evt', body: { subscriptionId, error: e } });
    } else {
      this.sendRaw(state, { jsonrpc: '2.0', method: 'subscription.error', params: { subscriptionId, error: e } });
    }
  }

  private resolveOutboundResponse(state: ConnectionState, key: string | number | undefined, body: unknown): void {
    if (key === undefined) return;
    const pending = state.pendingOutbound.get(key);
    if (!pending) return;
    state.pendingOutbound.delete(key);
    this.pendingOutboundAll.delete(pending);
    clearTimeout(pending.timer);
    const b = body as { result?: unknown; error?: { code?: number; message?: string; data?: { domainCode?: string } } } | undefined;
    if (b && typeof b === 'object' && 'error' in b && b.error) {
      const e = makeDomainError(b.error.data?.domainCode ?? ERROR_CODES.INTERNAL_ERROR, b.error.message ?? 'remote error', {
        ...(b.error.data ? { details: { rpc: b.error.data } } : {}),
      });
      pending.reject(Object.assign(new Error(e.message), e));
    } else {
      pending.resolve(b && typeof b === 'object' && 'result' in b ? b.result : body);
    }
  }

  private disposeSubscription(state: ConnectionState, subscriptionId: string): void {
    const sub = state.subscriptions.get(subscriptionId);
    if (sub) {
      state.subscriptions.delete(subscriptionId);
      void sub.return?.(undefined).catch(() => {});
    }
  }

  private cleanupConnection(state: ConnectionState): void {
    if (state.closed) return;
    state.closed = true;
    this.connections.delete(state.id);

    for (const [subId, sub] of state.subscriptions) {
      state.subscriptions.delete(subId);
      void sub.return?.(undefined).catch(() => {});
    }

    for (const [, p] of state.pendingOutbound) {
      clearTimeout(p.timer);
      this.pendingOutboundAll.delete(p);
      p.reject(makeDomainError(ERROR_CODES.TIMEOUT, 'connection closed while request was pending', { reasonCode: 'connection_closed' }));
    }
    state.pendingOutbound.clear();

    try {
      state.socket.destroy();
    } catch {}
    this.events.emit('disconnect', state.id);
  }

  private sendRaw(state: ConnectionState, obj: unknown): boolean {
    if (state.closed || state.socket.destroyed) return false;
    if (state.socket.writableLength > this.outboundHighWaterBytes) {
      this.events.emit('slow_consumer_disconnect', state.id);
      this.cleanupConnection(state);
      return false;
    }
    // Only disconnect when bytes queued from PREVIOUS writes are still unflushed above high-water.
    // Never check immediately after a synchronous write before the event loop had a chance to drain.
    return state.socket.write(encodeNdjson(obj));
  }

  getConnections(): UdsConnection[] {
    return [...this.connections.values()].map((s) => ({
      id: s.id,
      socket: s.socket,
      callerScope: s.callerScope,
      send: (obj: unknown) => this.sendRaw(s, obj),
    }));
  }

  broadcast(obj: unknown): void {
    for (const state of this.connections.values()) {
      this.sendRaw(state, obj);
    }
  }

  sendRequestToConnection<T = unknown>(connectionId: string, method: string, params: unknown, timeoutMs?: number): Promise<T> {
    const state = this.connections.get(connectionId);
    if (!state || state.closed) return Promise.reject(new Error(`connection ${connectionId} not connected`));
    return this.sendRequestOnState<T>(state, method, params, timeoutMs ?? this.opts.requestTimeoutMs ?? 10_000);
  }

  async broadcastRequest<T = unknown>(method: string, params: unknown, timeoutMs = 10_000): Promise<T[]> {
    return Promise.all([...this.connections.keys()].map((id) => this.sendRequestToConnection<T>(id, method, params, timeoutMs)));
  }

  private sendRequestOnState<T>(state: ConnectionState, method: string, params: unknown, timeoutMs: number): Promise<T> {
    if (state.closed) return Promise.reject(new Error('connection closed'));
    const reqId = `srv_${state.id}_${++state.seqOut}_${Date.now().toString(36)}`;
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        state.pendingOutbound.delete(reqId);
        this.pendingOutboundAll.delete(pending);
        reject(makeDomainError(ERROR_CODES.TIMEOUT, `reverse request ${method} timed out`));
      }, timeoutMs);
      timer.unref?.();
      const pending: PendingOutboundRequest = {
        resolve: (v) => resolve(v as T),
        reject,
        timer,
      };
      state.pendingOutbound.set(reqId, pending);
      this.pendingOutboundAll.add(pending);
      this.sendRaw(state, {
        v: WIRE_VERSION,
        connectionId: state.id,
        epoch: this.epoch,
        seq: ++state.seqOut,
        type: 'cmd',
        id: reqId,
        method,
        body: params,
      });
    });
  }

  async close(): Promise<void> {
    for (const state of [...this.connections.values()]) {
      this.cleanupConnection(state);
    }
    const srv = this.server;
    this.server = null;
    if (srv) {
      await new Promise<void>((resolve) => {
        try {
          srv.close(() => resolve());
        } catch {
          resolve();
        }
      });
    }
    if (this.ownsSocketFile && fs.existsSync(this.opts.socketPath)) {
      try {
        fs.unlinkSync(this.opts.socketPath);
      } catch {}
    }
    this.ownsSocketFile = false;
  }
}

export async function createUdsServer(opts: UdsServerOptions): Promise<UdsServer> {
  const s = new UdsServer(opts);
  await s.start();
  return s;
}

function toRequestKey(v: unknown): string | number | undefined {
  return typeof v === 'string' || typeof v === 'number' ? v : undefined;
}
