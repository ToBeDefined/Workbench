import type { Readable, Writable } from 'node:stream';
import process from 'node:process';
import { pathToFileURL } from 'node:url';
import path from 'node:path';
import { UdsClient } from './uds-client.js';

export type BridgeId = string | number;

export interface BridgeRequest {
  id?: BridgeId;
  method: string;
  params?: unknown;
}

export interface BridgeErrorPayload {
  message: string;
  code?: number | string;
  domainCode?: string;
  reasonCode?: string;
  retryable?: boolean;
}

export interface BridgePush {
  type: 'push';
  channel: string;
  data: unknown;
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

export interface StdioBridgeOptions {
  socketPath: string;
  input?: Readable;
  output?: Writable;
  stderr?: Writable;
  requestTimeoutMs?: number;
  connectTimeoutMs?: number;
  ensureConnectedBudgetMs?: number;
  reconnectBaseDelayMs?: number;
  reconnectMaxDelayMs?: number;
  statusChannel?: string;
  defaultSnapshotMethod?: string;
  maxLineBytes?: number;
  maxPushStringChars?: number;
  maxPushBytes?: number;
  clientFactory?: (opts: { socketPath: string; requestTimeoutMs: number }) => UdsClientLike;
  setTimeoutFn?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimeoutFn?: (t: ReturnType<typeof setTimeout>) => void;
}

interface LogicalSubscription {
  key: string;
  channel: string;
  coreMethod: string;
  baseParams: Record<string, unknown>;
  lastSeq: number;
  useAfterSeq: boolean;
  afterSeqParam: string;
  snapshotMethod: string | undefined;
  snapshotParams: Record<string, unknown>;
  snapshotParamsExplicit: boolean;
  active: boolean;
  handle: { subscriptionId: string; unsubscribe(): Promise<void> } | null;
}

interface PendingInFlight {
  timer: ReturnType<typeof setTimeout>;
  reject: (err: Error) => void;
}

const FORBIDDEN_STDIO_METHODS = new Set(['bridge.subscribe', 'bridge.unsubscribe', 'bridge.ping', 'bridge.status', 'bridge.resync']);

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return !!v && typeof v === 'object' && !Array.isArray(v);
}

function sleepMs(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

function extractSeq(ev: unknown): number | undefined {
  if (!isPlainObject(ev)) return undefined;
  if (typeof ev.seq === 'number' && Number.isFinite(ev.seq)) return ev.seq;
  if (isPlainObject(ev.event) && typeof ev.event.seq === 'number' && Number.isFinite(ev.event.seq)) return ev.event.seq;
  if (isPlainObject(ev.envelope) && typeof ev.envelope.seq === 'number' && Number.isFinite(ev.envelope.seq)) return ev.envelope.seq;
  return undefined;
}

export function pruneBridgePayload(value: unknown, maxStringChars = 8192, maxArrayItems = 200, depth = 0): unknown {
  if (typeof value === 'string') {
    return value.length > maxStringChars ? `${value.slice(0, maxStringChars)}…` : value;
  }
  if (value === null || typeof value !== 'object') return value;
  if (depth >= 8) return null;
  if (Array.isArray(value)) {
    return value.slice(0, maxArrayItems).map((item) => pruneBridgePayload(item, maxStringChars, maxArrayItems, depth + 1));
  }
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value)) {
    if (v !== undefined) out[k] = pruneBridgePayload(v, maxStringChars, maxArrayItems, depth + 1);
  }
  return out;
}

export function toBridgeError(err: unknown): BridgeErrorPayload {
  if (err instanceof Error) {
    const rec = err as Error & { code?: unknown; domainCode?: unknown; reasonCode?: unknown; retryable?: unknown; rpcCode?: unknown };
    const out: BridgeErrorPayload = { message: err.message || 'bridge error' };
    if (typeof rec.rpcCode === 'number') out.code = rec.rpcCode;
    else if (typeof rec.code === 'number' || typeof rec.code === 'string') out.code = rec.code;
    if (typeof rec.domainCode === 'string') out.domainCode = rec.domainCode;
    if (typeof rec.reasonCode === 'string') out.reasonCode = rec.reasonCode;
    if (typeof rec.retryable === 'boolean') out.retryable = rec.retryable;
    return out;
  }
  return { message: String(err ?? 'unknown error') };
}

export class StdioBridge {
  private readonly opts: StdioBridgeOptions;
  private readonly input: Readable;
  private readonly output: Writable;
  private readonly stderr: Writable | null;
  private readonly requestTimeoutMs: number;
  private readonly connectTimeoutMs: number;
  private readonly ensureBudgetMs: number;
  private readonly reconnectBaseDelayMs: number;
  private readonly reconnectMaxDelayMs: number;
  private readonly statusChannel: string;
  private readonly maxLineBytes: number;
  private readonly setTimeoutFn: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  private readonly clearTimeoutFn: (t: ReturnType<typeof setTimeout>) => void;

  private client: UdsClientLike | null = null;
  private started = false;
  private closedByCaller = false;
  private everConnected = false;
  private connectingPromise: Promise<void> | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private reconnectAttempts = 0;
  private lineBuffer = '';
  private subCounter = 0;
  private readonly subs = new Map<string, LogicalSubscription>();
  private readonly inFlight = new Set<PendingInFlight>();
  private closeResolve: () => void = () => {};
  readonly closed: Promise<void>;

  constructor(options: StdioBridgeOptions) {
    if (!options || typeof options.socketPath !== 'string' || !options.socketPath) {
      throw new Error('StdioBridge requires a non-empty socketPath');
    }
    this.opts = options;
    this.input = options.input ?? process.stdin;
    this.output = options.output ?? process.stdout;
    this.stderr = options.stderr === undefined ? process.stderr : options.stderr;
    this.requestTimeoutMs = options.requestTimeoutMs ?? 15_000;
    this.connectTimeoutMs = options.connectTimeoutMs ?? 3_000;
    this.ensureBudgetMs = options.ensureConnectedBudgetMs ?? Math.max(this.requestTimeoutMs, 5_000);
    this.reconnectBaseDelayMs = Math.max(20, options.reconnectBaseDelayMs ?? 200);
    this.reconnectMaxDelayMs = Math.max(this.reconnectBaseDelayMs, options.reconnectMaxDelayMs ?? 2_000);
    this.statusChannel = options.statusChannel ?? '__bridge__';
    this.maxLineBytes = options.maxLineBytes ?? 8 * 1024 * 1024;
    this.setTimeoutFn =
      options.setTimeoutFn ??
      ((fn, ms) => setTimeout(fn, ms));
    this.clearTimeoutFn =
      options.clearTimeoutFn ??
      ((t) => clearTimeout(t));
    this.closed = new Promise<void>((resolve) => {
      this.closeResolve = resolve;
    });
  }

  get isConnected(): boolean {
    return !this.closedByCaller && this.client !== null && this.client.isConnected;
  }

  get subscriptionCount(): number {
    return this.subs.size;
  }

  private log(message: string): void {
    if (!this.stderr) return;
    try {
      this.stderr.write(`[wb-stdio-bridge] ${message}\n`);
    } catch {
      // ignore logging failures
    }
  }

  private writeLine(obj: unknown): void {
    if (this.closedByCaller) return;
    try {
      this.output.write(`${JSON.stringify(obj)}\n`);
    } catch (err) {
      this.log(`failed to write stdout frame: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  private writePush(channel: string, data: unknown): void {
    const msg: BridgePush = { type: 'push', channel, data };
    const maxBytes = this.opts.maxPushBytes ?? 512 * 1024;
    const line = JSON.stringify(msg);
    if (Buffer.byteLength(line, 'utf8') > maxBytes) {
      this.writeLine({
        type: 'push',
        channel,
        data: { kind: 'truncated', reason: 'push_bytes_budget', bytes: Buffer.byteLength(line, 'utf8') },
      });
      return;
    }
    this.writeLine(msg);
  }

  private writeBridgeStatus(state: 'connected' | 'disconnected' | 'reconnected'): void {
    if (!this.statusChannel) return;
    this.writePush(this.statusChannel, {
      kind: 'status',
      state,
      connected: this.isConnected,
      subscriptions: this.subs.size,
      ts: Date.now(),
    });
  }

  private onData = (chunk: Buffer | string): void => {
    if (this.closedByCaller) return;
    const text = typeof chunk === 'string' ? chunk : chunk.toString('utf8');
    this.lineBuffer += text;
    if (this.lineBuffer.length > this.maxLineBytes) {
      this.log(`stdin line buffer exceeded ${this.maxLineBytes} bytes without newline; resetting buffer`);
      this.lineBuffer = '';
      return;
    }
    let idx = this.lineBuffer.indexOf('\n');
    while (idx >= 0) {
      const line = this.lineBuffer.slice(0, idx);
      this.lineBuffer = this.lineBuffer.slice(idx + 1);
      void this.handleLine(line);
      idx = this.lineBuffer.indexOf('\n');
    }
  };

  private onInputEnd = (): void => {
    if (this.closedByCaller) return;
    if (this.lineBuffer.trim()) {
      const tail = this.lineBuffer;
      this.lineBuffer = '';
      void this.handleLine(tail).finally(() => {
        void this.close();
      });
      return;
    }
    void this.close();
  };

  async start(): Promise<void> {
    if (this.started || this.closedByCaller) return;
    this.started = true;
    this.input.on('data', this.onData);
    this.input.on('end', this.onInputEnd);
    this.input.on('close', this.onInputEnd);
    if (typeof this.input.resume === 'function') this.input.resume();
    void this.startConnectLoop();
  }

  async close(): Promise<void> {
    if (this.closedByCaller) return this.closed;
    this.closedByCaller = true;
    this.input.off('data', this.onData);
    this.input.off('end', this.onInputEnd);
    this.input.off('close', this.onInputEnd);
    if (typeof this.input.pause === 'function') this.input.pause();

    if (this.reconnectTimer) {
      this.clearTimeoutFn(this.reconnectTimer);
      this.reconnectTimer = null;
    }

    for (const sub of this.subs.values()) {
      sub.active = false;
      sub.handle = null;
    }
    this.subs.clear();

    const c = this.client;
    this.client = null;
    if (c) {
      try {
        await c.close();
      } catch {
        // ignore close failure
      }
    }

    this.inFlight.clear();
    this.closeResolve();
  }

  async handleLine(line: string): Promise<void> {
    const trimmed = line.trim();
    if (!trimmed) return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(trimmed) as unknown;
    } catch (err) {
      this.log(`invalid JSON on stdin ignored: ${err instanceof Error ? err.message : String(err)}`);
      return;
    }
    if (Array.isArray(parsed)) {
      await Promise.all(parsed.map((item) => this.dispatchIncoming(item)));
      return;
    }
    await this.dispatchIncoming(parsed);
  }

  private async dispatchIncoming(raw: unknown): Promise<void> {
    if (!isPlainObject(raw) || typeof raw.method !== 'string' || !raw.method) {
      const badId = isPlainObject(raw) && (typeof raw.id === 'string' || typeof raw.id === 'number') ? raw.id : undefined;
      if (badId !== undefined) {
        this.writeLine({ id: badId, error: { message: 'request requires non-empty string method', code: 'INVALID_PARAMS' } });
      } else {
        this.log('ignored malformed stdin request without id');
      }
      return;
    }

    const hasId = typeof raw.id === 'string' || typeof raw.id === 'number';
    const id: BridgeId = hasId ? (raw.id as BridgeId) : '';
    const method = raw.method;
    const params = raw.params;

    try {
      const result = await this.invokeMethod(method, params);
      if (hasId) {
        this.writeLine({ id, result: result === undefined ? null : result });
      }
    } catch (err) {
      if (hasId) {
        this.writeLine({ id, error: toBridgeError(err) });
      } else {
        this.log(`notification ${method} failed: ${err instanceof Error ? err.message : String(err)}`);
      }
    }
  }

  private async invokeMethod(method: string, params: unknown): Promise<unknown> {
    switch (method) {
      case 'bridge.ping':
      case 'bridge.status':
        return {
          ok: true,
          connected: this.isConnected,
          subscriptions: this.subs.size,
          activeHandles: this.countActiveHandles(),
        };
      case 'bridge.subscribe':
        return this.handleBridgeSubscribe(params);
      case 'bridge.unsubscribe':
        return this.handleBridgeUnsubscribe(params);
      case 'bridge.resync':
        return this.handleBridgeResync(params);
      default:
        break;
    }

    if (method === 'subscription.unsubscribe' || method === 'rpc.unsubscribe' || method === 'unsubscribe') {
      const p = isPlainObject(params) ? params : {};
      const target = p.channel ?? p.subscriptionId ?? p.id;
      if (typeof target === 'string' && (this.subs.has(target) || [...this.subs.values()].some((s) => s.channel === target))) {
        return this.unsubscribeLogical(target);
      }
    }

    if (method.endsWith('.subscribe')) {
      const p = isPlainObject(params) ? { ...params } : {};
      const channelRaw = p.channel ?? p.subscriptionId;
      delete p.channel;
      const channel = typeof channelRaw === 'string' && channelRaw ? channelRaw : `sub-${++this.subCounter}`;
      return this.createAndMaybeActivateSubscription({
        key: typeof p.subscriptionId === 'string' && p.subscriptionId ? p.subscriptionId : channel,
        channel,
        coreMethod: method,
        baseParams: p,
        initialAfterSeq: typeof p.afterSeq === 'number' ? p.afterSeq : 0,
        useAfterSeq: typeof p.afterSeq === 'number' || method === 'events.subscribe',
        afterSeqParam: 'afterSeq',
        snapshotMethod: this.opts.defaultSnapshotMethod,
        snapshotParams: {},
        snapshotParamsExplicit: false,
      });
    }

    await this.ensureConnected();
    const c = this.client!;
    return c.request(method, params === undefined ? {} : params, { timeoutMs: this.requestTimeoutMs });
  }

  private countActiveHandles(): number {
    let n = 0;
    for (const sub of this.subs.values()) if (sub.handle !== null) n += 1;
    return n;
  }

  private findSub(idOrChannel: string): LogicalSubscription | undefined {
    const direct = this.subs.get(idOrChannel);
    if (direct) return direct;
    for (const sub of this.subs.values()) {
      if (sub.channel === idOrChannel) return sub;
    }
    return undefined;
  }

  private async handleBridgeSubscribe(params: unknown): Promise<unknown> {
    const p = isPlainObject(params) ? params : {};
    const channel = typeof p.channel === 'string' && p.channel ? p.channel : typeof p.subscriptionId === 'string' && p.subscriptionId ? p.subscriptionId : `sub-${++this.subCounter}`;
    const key = typeof p.subscriptionId === 'string' && p.subscriptionId ? p.subscriptionId : channel;
    const existing = this.subs.get(key);
    if (existing) {
      await this.teardownSubscription(existing);
    }

    const coreMethod = typeof p.method === 'string' && p.method ? p.method : typeof p.subscribeMethod === 'string' && p.subscribeMethod ? p.subscribeMethod : 'events.subscribe';
    if (FORBIDDEN_STDIO_METHODS.has(coreMethod)) {
      throw Object.assign(new Error(`cannot subscribe using bridge-local method '${coreMethod}'`), { code: 'INVALID_PARAMS' });
    }
    const baseParams = isPlainObject(p.params) ? { ...p.params } : isPlainObject(p.subscribeParams) ? { ...p.subscribeParams } : {};
    const initialAfterSeq = typeof p.afterSeq === 'number' ? p.afterSeq : typeof baseParams.afterSeq === 'number' ? baseParams.afterSeq : 0;
    const useAfterSeq = p.trackSeq === true || typeof p.afterSeq === 'number' || typeof baseParams.afterSeq === 'number' || coreMethod === 'events.subscribe';
    const afterSeqParam = typeof p.afterSeqParam === 'string' && p.afterSeqParam ? p.afterSeqParam : 'afterSeq';
    const snapshotMethod = typeof p.snapshotMethod === 'string' && p.snapshotMethod ? p.snapshotMethod : this.opts.defaultSnapshotMethod;
    const snapshotParamsExplicit = isPlainObject(p.snapshotParams);
    const snapshotParams = snapshotParamsExplicit ? { ...(p.snapshotParams as Record<string, unknown>) } : {};

    return this.createAndMaybeActivateSubscription({
      key,
      channel,
      coreMethod,
      baseParams,
      initialAfterSeq,
      useAfterSeq,
      afterSeqParam,
      snapshotMethod,
      snapshotParams,
      snapshotParamsExplicit,
    });
  }

  private async createAndMaybeActivateSubscription(input: {
    key: string;
    channel: string;
    coreMethod: string;
    baseParams: Record<string, unknown>;
    initialAfterSeq: number;
    useAfterSeq: boolean;
    afterSeqParam: string;
    snapshotMethod: string | undefined;
    snapshotParams: Record<string, unknown>;
    snapshotParamsExplicit: boolean;
  }): Promise<unknown> {
    const sub: LogicalSubscription = {
      key: input.key,
      channel: input.channel,
      coreMethod: input.coreMethod,
      baseParams: input.baseParams,
      lastSeq: input.initialAfterSeq,
      useAfterSeq: input.useAfterSeq,
      afterSeqParam: input.afterSeqParam,
      snapshotMethod: input.snapshotMethod,
      snapshotParams: input.snapshotParams,
      snapshotParamsExplicit: input.snapshotParamsExplicit,
      active: true,
      handle: null,
    };
    this.subs.set(sub.key, sub);

    if (this.isConnected) {
      try {
        await this.activateSubscription(sub, 'initial');
      } catch (err) {
        sub.active = false;
        this.subs.delete(sub.key);
        throw err;
      }
      return { ok: true, subscribed: true, subscriptionId: sub.key, channel: sub.channel, afterSeq: sub.lastSeq, active: true };
    }

    void this.startConnectLoop();
    return { ok: true, subscribed: true, subscriptionId: sub.key, channel: sub.channel, afterSeq: sub.lastSeq, active: false, pending: true };
  }

  private async activateSubscription(sub: LogicalSubscription, reason: 'initial' | 'reconnect'): Promise<void> {
    if (!sub.active || this.closedByCaller || !this.client || !this.client.isConnected) return;
    const client = this.client;
    const cursorBefore = sub.lastSeq;

    // Emit snapshot at cursorBefore BEFORE subscribing so consumers apply snapshot then replay deltas > cursorBefore.
    if (reason === 'reconnect' || sub.snapshotMethod || sub.snapshotParamsExplicit) {
      await this.pushSnapshot(sub, reason, client, cursorBefore);
      if (!sub.active || this.closedByCaller || this.subs.get(sub.key) !== sub || this.client !== client) return;
    }

    const params: Record<string, unknown> = { ...sub.baseParams };
    if (sub.useAfterSeq) params[sub.afterSeqParam] = cursorBefore;

    const handle = await client.subscribe(sub.coreMethod, params, (ev: unknown) => {
      this.deliverSubscriptionEvent(sub, ev);
    }, { timeoutMs: this.requestTimeoutMs });

    if (!sub.active || this.closedByCaller || this.subs.get(sub.key) !== sub || this.client !== client) {
      await handle.unsubscribe().catch(() => {});
      return;
    }
    sub.handle = handle;
  }

  private async pushSnapshot(
    sub: LogicalSubscription,
    reason: 'initial' | 'reconnect' | 'manual',
    client?: UdsClientLike,
    atSeq?: number
  ): Promise<void> {
    const c = client ?? this.client;
    let snapshot: unknown = null;
    let errorMessage: string | undefined;
    const method = sub.snapshotMethod ?? this.opts.defaultSnapshotMethod;
    if (method && c && c.isConnected) {
      const params = sub.snapshotParamsExplicit ? sub.snapshotParams : Object.fromEntries(Object.entries(sub.baseParams).filter(([k]) => k !== sub.afterSeqParam));
      try {
        snapshot = await c.request(method, params, { timeoutMs: this.requestTimeoutMs });
      } catch (err) {
        errorMessage = err instanceof Error ? err.message : String(err);
      }
    }
    const data: Record<string, unknown> = {
      kind: 'snapshot',
      reason,
      afterSeq: atSeq ?? sub.lastSeq,
      snapshot: snapshot === undefined ? null : snapshot,
    };
    if (errorMessage !== undefined) data.snapshotError = errorMessage;
    this.writePush(sub.channel, data);
  }

  private deliverSubscriptionEvent(sub: LogicalSubscription, ev: unknown): void {
    if (!sub.active || this.closedByCaller || this.subs.get(sub.key) !== sub) return;
    if (isPlainObject(ev) && ev.error && typeof ev.seq !== 'number') {
      this.writePush(sub.channel, { kind: 'subscription_error', error: ev.error });
      return;
    }
    const seq = extractSeq(ev);
    if (seq !== undefined) {
      if (seq <= sub.lastSeq) return;
      sub.lastSeq = seq;
    }
    const pruned = pruneBridgePayload(ev, this.opts.maxPushStringChars ?? 8192);
    this.writePush(sub.channel, pruned);
  }

  private async teardownSubscription(sub: LogicalSubscription): Promise<void> {
    sub.active = false;
    this.subs.delete(sub.key);
    const h = sub.handle;
    sub.handle = null;
    if (h) {
      try {
        await h.unsubscribe();
      } catch {
        // ignore unsubscribe failures on dead connections
      }
    }
  }

  private async unsubscribeLogical(target: string): Promise<unknown> {
    const sub = this.findSub(target);
    if (!sub) return { ok: true, unsubscribed: false };
    await this.teardownSubscription(sub);
    return { ok: true, unsubscribed: true, channel: sub.channel, subscriptionId: sub.key };
  }

  private async handleBridgeUnsubscribe(params: unknown): Promise<unknown> {
    const p = isPlainObject(params) ? params : {};
    const target = p.subscriptionId ?? p.channel ?? p.id;
    if (typeof target !== 'string' || !target) {
      throw Object.assign(new Error('bridge.unsubscribe requires channel or subscriptionId'), { code: 'INVALID_PARAMS' });
    }
    return this.unsubscribeLogical(target);
  }

  private async handleBridgeResync(params: unknown): Promise<unknown> {
    const p = isPlainObject(params) ? params : {};
    const target = p.subscriptionId ?? p.channel;
    let count = 0;
    for (const sub of this.subs.values()) {
      if (target !== undefined && sub.key !== target && sub.channel !== target) continue;
      if (!sub.active) continue;
      await this.pushSnapshot(sub, 'manual');
      count += 1;
    }
    return { ok: true, resynced: count };
  }

  private startConnectLoop(): Promise<void> {
    if (this.closedByCaller) return Promise.resolve();
    if (this.isConnected) return Promise.resolve();
    if (this.connectingPromise) return this.connectingPromise;

    const p = this.runConnectLoop().finally(() => {
      if (this.connectingPromise === p) this.connectingPromise = null;
    });
    this.connectingPromise = p;
    return p;
  }

  private async runConnectLoop(): Promise<void> {
    while (!this.closedByCaller && !this.isConnected) {
      if (this.reconnectTimer) {
        const t = this.reconnectTimer;
        this.reconnectTimer = null;
        this.clearTimeoutFn(t);
      }

      const candidate = this.makeClient();
      try {
        await candidate.connect(this.connectTimeoutMs);
        if (this.closedByCaller) {
          await candidate.close().catch(() => {});
          return;
        }
        const old = this.client;
        this.client = candidate;
        this.reconnectAttempts = 0;
        candidate.startHeartbeat?.(15_000);
        if (old && old !== candidate) await old.close().catch(() => {});

        const state: 'connected' | 'reconnected' = this.everConnected ? 'reconnected' : 'connected';
        this.everConnected = true;
        const subs = [...this.subs.values()].filter((s) => s.active);
        for (const sub of subs) {
          if (this.closedByCaller || this.client !== candidate) break;
          try {
            await this.activateSubscription(sub, 'reconnect');
          } catch (err) {
            this.log(`failed to restore subscription ${sub.key} (${sub.coreMethod}): ${err instanceof Error ? err.message : String(err)}`);
            if (sub.active) {
              this.writePush(sub.channel, {
                kind: 'subscription_error',
                error: { message: err instanceof Error ? err.message : String(err), phase: 'resubscribe' },
              });
            }
          }
        }
        this.writeBridgeStatus(state);
        return;
      } catch (err) {
        await candidate.close().catch(() => {});
        if (this.closedByCaller) return;
        const delayMs = Math.min(this.reconnectMaxDelayMs, this.reconnectBaseDelayMs * 2 ** Math.min(this.reconnectAttempts, 8));
        this.reconnectAttempts += 1;
        if (this.reconnectAttempts <= 3 || this.reconnectAttempts % 10 === 0) {
          this.log(`Core UDS connect attempt ${this.reconnectAttempts} failed (${err instanceof Error ? err.message : String(err)}); retry in ${delayMs}ms`);
        }
        await new Promise<void>((resolve) => {
          this.reconnectTimer = this.setTimeoutFn(() => {
            this.reconnectTimer = null;
            resolve();
          }, delayMs);
        });
      }
    }
  }

  private makeClient(): UdsClientLike {
    const reqTimeout = this.requestTimeoutMs;
    const c: UdsClientLike = this.opts.clientFactory
      ? this.opts.clientFactory({ socketPath: this.opts.socketPath, requestTimeoutMs: reqTimeout })
      : new UdsClient({ socketPath: this.opts.socketPath, requestTimeoutMs: reqTimeout });
    if (c.events && typeof c.events.on === 'function') {
      c.events.on('error', () => undefined);
      c.events.on('close', () => this.handleUnexpectedClose(c));
    }
    return c;
  }

  private handleUnexpectedClose(c: UdsClientLike): void {
    if (this.closedByCaller || this.client !== c) return;
    this.client = null;
    for (const sub of this.subs.values()) sub.handle = null;
    this.writeBridgeStatus('disconnected');
    void this.startConnectLoop();
  }

  async ensureConnected(budgetMs?: number): Promise<void> {
    if (this.isConnected) return;
    const budget = budgetMs ?? this.ensureBudgetMs;
    const startedAt = Date.now();
    while (!this.isConnected && !this.closedByCaller && Date.now() - startedAt < budget) {
      void this.startConnectLoop();
      await sleepMs(50);
    }
    if (!this.isConnected) {
      throw Object.assign(new Error(`Core UDS at ${this.opts.socketPath} is not connected`), {
        code: 'INFRA_ERROR',
        reasonCode: 'core_disconnected',
        retryable: true,
      });
    }
  }
}

export function createStdioBridge(options: StdioBridgeOptions): StdioBridge {
  return new StdioBridge(options);
}

export function parseBridgeArgv(argv: readonly string[]): { socketPath: string | null } {
  let socketPath: string | null = null;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--socket') {
      socketPath = argv[i + 1] ?? null;
      i += 1;
    } else if (a.startsWith('--socket=')) {
      socketPath = a.slice('--socket='.length);
    }
  }
  if (!socketPath) {
    socketPath = process.env.WORKBENCH_CORE_SOCKET || process.env.WB_CORE_SOCKET || process.env.WORKBENCH_SOCKET || null;
  }
  return { socketPath: socketPath || null };
}

async function main(): Promise<void> {
  const { socketPath } = parseBridgeArgv(process.argv.slice(2));
  if (!socketPath) {
    process.stderr.write('usage: stdio-bridge --socket <core-uds.sock> (or WORKBENCH_CORE_SOCKET env)\n');
    process.exitCode = 2;
    return;
  }
  const bridge = new StdioBridge({ socketPath, input: process.stdin, output: process.stdout });
  const shutdown = () => {
    void bridge.close().then(() => {
      process.exit(0);
    });
  };
  process.once('SIGINT', shutdown);
  process.once('SIGTERM', shutdown);
  process.once('SIGHUP', shutdown);
  await bridge.start();
  await bridge.closed;
}

const invokedDirectly = (() => {
  const entry = process.argv[1];
  if (!entry) return false;
  return import.meta.url === pathToFileURL(path.resolve(entry)).href;
})();

if (invokedDirectly) {
  void main().catch((err) => {
    process.stderr.write(`[wb-stdio-bridge] fatal: ${err instanceof Error ? err.message : String(err)}\n`);
    process.exit(1);
  });
}
