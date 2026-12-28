import { randomUUID } from 'node:crypto';
import path from 'node:path';
import type { Writable } from 'node:stream';
import { RequestError } from '@agentclientprotocol/sdk';
import { ReplayBuffer } from './replay-buffer.js';
import {
  domainEventKey,
  domainEventSeq,
  mapAcpMcpServersToCore,
  mapDomainEventToSessionUpdates,
  summarizeMcpServersSafe,
} from './session-map.js';
import type { DomainEventLike, SessionNotificationFrame } from './session-map.js';

export interface OpenOrAttachInputLike {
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
  mcpServers?: ReturnType<typeof mapAcpMcpServersToCore>;
  reuseExisting?: boolean;
}

export interface OpenOrAttachResultLike {
  threadId: string;
  bindingId: string;
  driverKind: string;
  status?: string;
  nativeSessionId?: string;
  capabilities?: unknown;
  binding?: unknown;
}

export interface InteractiveLeaseAcquireResultLike {
  ok: boolean;
  lease?: unknown;
  takeover?: boolean;
  code?: string;
  reasonCode?: string;
  holderControllerId?: string;
}

export interface FacadeCorePort {
  openOrAttach(input: OpenOrAttachInputLike): Promise<OpenOrAttachResultLike>;
  acquireInteractiveLease(input: { threadId: string; controllerId: string; ttlMs?: number; takeover?: boolean; reason?: string }): InteractiveLeaseAcquireResultLike;
  getThreadEvents(input: { threadId: string; afterSeq?: number; beforeSeq?: number; limit?: number }): {
    events: DomainEventLike[];
    nextAfterSeq: number;
    hasMore: boolean;
  };
  subscribeThreadEvents(input: { threadId: string; afterSeq?: number; signal?: AbortSignal; limit?: number }): AsyncIterable<DomainEventLike>;
  listThreadsInfo?(opts?: { taskId?: string; limit?: number }): { threads: readonly unknown[]; bindings: readonly unknown[] };
  close?(input?: unknown): Promise<unknown>;
  getThreadHeadSeq?(threadId: string): number;
  controllerLeases?: {
    release?(threadId: string, controllerId?: string): boolean;
    getLease?(threadId: string): unknown;
  };
}

export interface SessionListItem {
  sessionId: string;
  cwd: string;
  title?: string;
  updatedAt: string;
  _meta?: Record<string, unknown>;
}

export interface ConnectionSessionInfo {
  threadId: string;
  bindingId: string;
  role: 'controller' | 'observer';
  controllerId: string;
  fencingToken?: number;
  gateOpen: boolean;
  detached: boolean;
}

export interface SessionRequestOutcome<T = unknown> {
  response: T;
  afterResponseSent: () => Promise<void>;
}

export interface FacadeSessionsOptions {
  core: FacadeCorePort;
  emitNotification?: (connectionId: string, method: string, params: unknown) => void;
  notificationSink?: { sendNotification(connectionId: string, method: string, params: unknown): void } | ((connectionId: string, method: string, params: unknown) => void);
  defaultDriverKind?: string;
  pageSize?: number;
  leaseTtlMs?: number;
  replayMaxItems?: number;
  replayMaxBytes?: number;
  logger?: {
    debug?(message: string, meta?: Record<string, unknown>): void;
    warn?(message: string, meta?: Record<string, unknown>): void;
  };
  getSessionExtras?: (threadId: string) => { configOptions?: unknown[]; modes?: unknown } | undefined;
  shouldSuppressEvent?: (ev: DomainEventLike, info: { connectionId: string; threadId: string }) => boolean;
  onReplayOverflow?: (info: { connectionId: string; threadId: string; reason: string }) => void;
  onSlowConsumerDrop?: (info: { connectionId: string; threadId: string; reason: string }) => void;
}

interface SessionView {
  threadId: string;
  bindingId: string;
  role: 'controller' | 'observer';
  controllerId: string;
  fencingToken?: number;
  abort: AbortController;
  iterator: AsyncIterator<DomainEventLike> | null;
  pumpPromise: Promise<void> | null;
  replayBuffer: ReplayBuffer<DomainEventLike>;
  historyIds: Set<string>;
  deliveredKeys: Set<string>;
  deliveredKeyOrder: string[];
  lastDeliveredSeq: number;
  pendingLive: DomainEventLike[];
  gateOpen: boolean;
  gatePromise: Promise<void>;
  releaseGateFn: () => void;
  drainChain: Promise<void>;
  detached: boolean;
  overflowNotified: boolean;
  replayOverflowed: boolean;
  connId: string;
}

interface ConnectionState {
  connId: string;
  controllerId: string;
  views: Map<string, SessionView>;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function asRecord(v: unknown): Record<string, unknown> {
  return isRecord(v) ? v : {};
}

function bindingConfigCwd(binding: Record<string, unknown>): string | undefined {
  if (typeof binding.cwd === 'string' && binding.cwd) return binding.cwd;
  let cfg: unknown = binding.config;
  if (typeof binding.config_json === 'string') {
    try { cfg = JSON.parse(binding.config_json); } catch { cfg = undefined; }
  }
  if (isRecord(cfg) && typeof cfg.cwd === 'string') return cfg.cwd;
  return undefined;
}

const MAX_TRACKED_DELIVERED_KEYS = 20_000;

export function createStdioNotificationSink(output: Writable): (connectionId: string, method: string, params: unknown) => void {
  return (_connId: string, method: string, params: unknown) => {
    if (output.destroyed || !output.writable) return;
    output.write(JSON.stringify({ jsonrpc: '2.0', method, params }) + '\n', 'utf8');
  };
}

export class FacadeSessionsManager {
  readonly core: FacadeCorePort;
  private readonly emitNotification: (connectionId: string, method: string, params: unknown) => void;
  private readonly opts: FacadeSessionsOptions;
  private readonly conns = new Map<string, ConnectionState>();
  private disposed = false;

  constructor(options: FacadeSessionsOptions) {
    this.core = options.core;
    this.opts = options;
    if (options.emitNotification) {
      this.emitNotification = options.emitNotification;
    } else if (typeof options.notificationSink === 'function') {
      this.emitNotification = options.notificationSink;
    } else if (options.notificationSink) {
      const sinkObj = options.notificationSink as { sendNotification(connectionId: string, method: string, params: unknown): void };
      this.emitNotification = (c, m, p) => sinkObj.sendNotification(c, m, p);
    } else {
      this.emitNotification = () => undefined;
    }
  }

  private ensureConn(connId: string): ConnectionState {
    let c = this.conns.get(connId);
    if (!c) {
      c = {
        connId,
        controllerId: `facade-ctrl-${connId.slice(0, 24)}-${randomUUID().slice(0, 8)}`,
        views: new Map(),
      };
      this.conns.set(connId, c);
    }
    return c;
  }

  getControllerId(connId: string): string {
    return this.ensureConn(connId).controllerId;
  }

  getSessionInfo(connId: string, threadId: string): ConnectionSessionInfo | undefined {
    const v = this.conns.get(connId)?.views.get(threadId);
    if (!v) return undefined;
    return this.viewInfo(v);
  }

  listConnectionSessions(connId: string): ConnectionSessionInfo[] {
    const c = this.conns.get(connId);
    if (!c) return [];
    return [...c.views.values()].map((v) => this.viewInfo(v));
  }

  private viewInfo(v: SessionView): ConnectionSessionInfo {
    return {
      threadId: v.threadId,
      bindingId: v.bindingId,
      role: v.role,
      controllerId: v.controllerId,
      ...(v.fencingToken !== undefined ? { fencingToken: v.fencingToken } : {}),
      gateOpen: v.gateOpen,
      detached: v.detached,
    };
  }

  canPrompt(connId: string, threadId: string): { allowed: boolean; role: 'controller' | 'observer' | 'unknown'; reason?: string; controllerId: string } {
    const c = this.ensureConn(connId);
    const v = c.views.get(threadId);
    if (!v || v.detached) {
      return { allowed: false, role: 'unknown', reason: 'thread_not_attached_on_connection', controllerId: c.controllerId };
    }
    if (v.role === 'controller') return { allowed: true, role: 'controller', controllerId: v.controllerId };
    return { allowed: false, role: 'observer', reason: 'interactive_lease_held_by_other_connection', controllerId: v.controllerId };
  }

  private resolveDriverKindForThread(threadId: string, params: Record<string, unknown>): string {
    const metaDriver = isRecord(params._meta) && typeof params._meta.driverKind === 'string' ? params._meta.driverKind : undefined;
    if (metaDriver) return metaDriver;
    if (this.core.listThreadsInfo) {
      try {
        const info = this.core.listThreadsInfo({ limit: 500 });
        for (const bRaw of info.bindings) {
          const b = asRecord(bRaw);
          if (String(b.threadId ?? b.thread_id) === threadId && typeof b.driverKind === 'string' && b.driverKind) {
            return b.driverKind;
          }
        }
      } catch {
        // fall back to default driver kind
      }
    }
    return this.opts.defaultDriverKind ?? 'omp-rpc';
  }

  private createViewBase(conn: ConnectionState, threadId: string, bindingId: string, role: 'controller' | 'observer', fencingToken?: number): SessionView {
    const existing = conn.views.get(threadId);
    if (existing && !existing.detached) this.detachView(existing);

    let releaseGateFn!: () => void;
    const gatePromise = new Promise<void>((resolve) => {
      releaseGateFn = resolve;
    });

    const view: SessionView = {
      threadId,
      bindingId,
      role,
      controllerId: conn.controllerId,
      ...(fencingToken !== undefined ? { fencingToken } : {}),
      abort: new AbortController(),
      iterator: null,
      pumpPromise: null,
      replayBuffer: new ReplayBuffer<DomainEventLike>({
        ...(this.opts.replayMaxItems !== undefined ? { maxItems: this.opts.replayMaxItems } : {}),
        ...(this.opts.replayMaxBytes !== undefined ? { maxBytes: this.opts.replayMaxBytes } : {}),
      }),
      historyIds: new Set(),
      deliveredKeys: new Set(),
      deliveredKeyOrder: [],
      lastDeliveredSeq: 0,
      pendingLive: [],
      gateOpen: false,
      gatePromise,
      releaseGateFn,
      drainChain: Promise.resolve(),
      detached: false,
      overflowNotified: false,
      replayOverflowed: false,
      connId: conn.connId,
    };
    conn.views.set(threadId, view);
    return view;
  }

  private startViewPump(view: SessionView, afterSeq = 0): void {
    const sub = this.core.subscribeThreadEvents({
      threadId: view.threadId,
      signal: view.abort.signal,
      afterSeq,
    });
    const it = sub[Symbol.asyncIterator]();
    view.iterator = it;
    view.pumpPromise = (async () => {
      try {
        while (!view.detached && !view.abort.signal.aborted) {
          const r = await it.next();
          if (r.done) break;
          if (view.detached) break;
          this.onCoreEvent(view, r.value);
        }
      } catch {
        // aborted or detached subscription
      }
    })();
  }

  private rememberDelivered(view: SessionView, key: string): void {
    if (view.deliveredKeys.has(key)) return;
    view.deliveredKeys.add(key);
    view.deliveredKeyOrder.push(key);
    if (view.deliveredKeyOrder.length > MAX_TRACKED_DELIVERED_KEYS) {
      const oldest = view.deliveredKeyOrder.shift();
      if (oldest !== undefined) view.deliveredKeys.delete(oldest);
    }
  }

  private onCoreEvent(view: SessionView, ev: DomainEventLike): void {
    if (view.detached || !ev || typeof ev.type !== 'string') return;
    if (view.replayBuffer.mode === 'buffering') {
      const ok = view.replayBuffer.push(ev);
      if (!ok || view.replayBuffer.overflowed) {
        this.handleReplayOverflow(view, 'replay buffer limit exceeded');
      }
      return;
    }
    view.pendingLive.push(ev);
    void this.scheduleDrain(view);
  }

  private handleReplayOverflow(view: SessionView, reason: string): void {
    view.replayOverflowed = true;
    const info = { connectionId: view.connId, threadId: view.threadId, reason };
    try {
      this.opts.onReplayOverflow?.(info);
    } catch {
      // ignore hook errors
    }
    this.detachView(view);
    const c = this.conns.get(view.connId);
    if (c && c.views.get(view.threadId) === view) c.views.delete(view.threadId);
    try {
      this.opts.onSlowConsumerDrop?.(info);
    } catch {
      // ignore drop hook errors
    }
    view.overflowNotified = true;
  }

  private async scheduleDrain(view: SessionView): Promise<void> {
    const next = view.drainChain.then(async () => {
      await view.gatePromise;
      if (view.detached) return;
      this.drainPendingNow(view);
    });
    view.drainChain = next.catch(() => undefined);
    await next.catch(() => undefined);
  }

  private drainPendingNow(view: SessionView): void {
    if (view.detached || !view.gateOpen || view.pendingLive.length === 0) return;
    const batch = view.pendingLive.splice(0);
    for (const ev of batch) {
      this.emitLiveCanonicalEvent(view, ev);
    }
  }

  private emitLiveCanonicalEvent(view: SessionView, ev: DomainEventLike): void {
    if (view.detached) return;
    const key = domainEventKey(ev);
    if (view.historyIds.has(key) || view.deliveredKeys.has(key)) return;
    const seq = domainEventSeq(ev);
    if (seq !== undefined && seq <= view.lastDeliveredSeq) return;

    if (this.opts.shouldSuppressEvent?.(ev, { connectionId: view.connId, threadId: view.threadId })) {
      this.rememberDelivered(view, key);
      if (seq !== undefined && seq > view.lastDeliveredSeq) view.lastDeliveredSeq = seq;
      return;
    }

    const notifications = mapDomainEventToSessionUpdates(ev, view.threadId);
    for (const n of notifications) {
      this.emitNotification(view.connId, 'session/update', n);
    }
    this.rememberDelivered(view, key);
    if (seq !== undefined && seq > view.lastDeliveredSeq) view.lastDeliveredSeq = seq;
  }

  private releaseGateAndFlush(view: SessionView): Promise<void> {
    if (!view.gateOpen) {
      view.gateOpen = true;
      view.releaseGateFn();
    }
    void this.scheduleDrain(view);
    return view.drainChain.then(() => {
      this.drainPendingNow(view);
    });
  }

  private async resolveHeadSeq(threadId: string): Promise<number> {
    if (this.core.getThreadHeadSeq) {
      const v = this.core.getThreadHeadSeq(threadId);
      if (Number.isFinite(v) && v >= 0) return v;
    }
    let afterSeq = 0;
    let maxSeq = 0;
    for (let page = 0; page < 1000; page++) {
      const res = this.core.getThreadEvents({ threadId, afterSeq, limit: 500 });
      for (const ev of res.events) {
        const s = domainEventSeq(ev);
        if (s !== undefined && s > maxSeq) maxSeq = s;
      }
      if (!res.hasMore) break;
      if (res.nextAfterSeq <= afterSeq) break;
      afterSeq = res.nextAfterSeq;
    }
    return maxSeq;
  }

  private async fetchHistoryUpToSeq(threadId: string, headSeq: number, pageSize = 200): Promise<DomainEventLike[]> {
    const out: DomainEventLike[] = [];
    let afterSeq = 0;
    const beforeSeq = headSeq + 1;
    for (let page = 0; page < 2000; page++) {
      const res = this.core.getThreadEvents({ threadId, afterSeq, beforeSeq, limit: pageSize });
      for (const ev of res.events) {
        const s = domainEventSeq(ev);
        if (s !== undefined && s <= headSeq) out.push(ev);
      }
      if (!res.hasMore) break;
      if (res.nextAfterSeq <= afterSeq) break;
      afterSeq = res.nextAfterSeq;
      if ((page + 1) % 4 === 0) {
        await new Promise<void>((resolve) => setImmediate(resolve));
      }
    }
    out.sort((a, b) => (domainEventSeq(a) ?? 0) - (domainEventSeq(b) ?? 0));
    return out;
  }

  private emitHistoryBatch(view: SessionView, history: DomainEventLike[]): void {
    for (const ev of history) {
      const key = domainEventKey(ev);
      view.historyIds.add(key);
      this.rememberDelivered(view, key);
      const seq = domainEventSeq(ev);
      if (seq !== undefined && seq > view.lastDeliveredSeq) view.lastDeliveredSeq = seq;
      const frames = mapDomainEventToSessionUpdates(ev, view.threadId);
      for (const f of frames) {
        this.emitNotification(view.connId, 'session/update', f);
      }
    }
  }

  async handleSessionRpc(connId: string, method: string, params: unknown): Promise<SessionRequestOutcome<unknown>> {
    if (this.disposed) throw new RequestError(-32600, 'Invalid request: facade session manager is disposed');
    const p = isRecord(params) ? params : {};

    switch (method) {
      case 'session/new':
        return this.doNew(connId, p);
      case 'session/load':
        return this.doLoad(connId, p);
      case 'session/resume':
        return this.doResume(connId, p);
      case 'session/list':
        return this.doList(connId, p);
      case 'session/close':
        return this.doClose(connId, p);
      default:
        throw new RequestError(-32601, `Method not found: ${method}`);
    }
  }

  private requireString(v: unknown, field: string): string {
    if (typeof v !== 'string' || v.length === 0) {
      throw new RequestError(-32602, `Invalid params: ${field} must be a non-empty string`);
    }
    return v;
  }

  private async doNew(connId: string, params: Record<string, unknown>): Promise<SessionRequestOutcome> {
    const cwd = this.requireString(params.cwd, 'cwd');
    const meta = isRecord(params._meta) ? params._meta : {};
    const driverKind = typeof meta.driverKind === 'string' && meta.driverKind ? meta.driverKind : this.opts.defaultDriverKind ?? 'omp-rpc';
    const mcpServers = mapAcpMcpServersToCore(params.mcpServers);
    const mcpSummary = summarizeMcpServersSafe(params.mcpServers);
    this.opts.logger?.debug?.('session/new openOrAttach', { driverKind, mcpServers: mcpSummary });

    const preThreadId = `thr_${randomUUID().slice(0, 12)}`;
    const conn = this.ensureConn(connId);
    const view = this.createViewBase(conn, preThreadId, '', 'controller');
    view.replayBuffer.startBuffering();
    this.startViewPump(view, 0);

    let openRes: OpenOrAttachResultLike;
    try {
      openRes = await this.core.openOrAttach({
        threadId: preThreadId,
        cwd,
        driverKind,
        mode: 'managed',
        ...(mcpServers.length > 0 ? { mcpServers } : {}),
        ...(typeof meta.model === 'string' ? { model: meta.model } : {}),
      });
    } catch (err) {
      this.detachView(view);
      conn.views.delete(preThreadId);
      throw err;
    }

    if (openRes.threadId !== preThreadId) {
      // Core returned a different canonical thread id: rebind view cleanly
      this.detachView(view);
      conn.views.delete(preThreadId);
      const v2 = this.createViewBase(conn, openRes.threadId, openRes.bindingId, 'controller');
      v2.replayBuffer.startBuffering();
      this.startViewPump(v2, 0);
      return this.finishNewAfterOpen(conn, v2, openRes.threadId, openRes.bindingId, true);
    }
    return this.finishNewAfterOpen(conn, view, openRes.threadId, openRes.bindingId, false);
  }

  private async finishNewAfterOpen(conn: ConnectionState, view: SessionView, threadId: string, bindingId: string, captureLedger: boolean): Promise<SessionRequestOutcome> {
    view.bindingId = bindingId;
    const lease = this.core.acquireInteractiveLease({
      threadId,
      controllerId: conn.controllerId,
      ...(this.opts.leaseTtlMs !== undefined ? { ttlMs: this.opts.leaseTtlMs } : {}),
      reason: 'session/new',
    });
    view.role = lease.ok ? 'controller' : 'observer';
    if (lease.ok && isRecord(lease.lease) && typeof lease.lease.fencingToken === 'number') {
      view.fencingToken = lease.lease.fencingToken;
    }

    // Catch any startup events already committed to ledger during openOrAttach; deliver AFTER response via live queue
    if (captureLedger && !view.detached) {
      const headSeq = await this.resolveHeadSeq(threadId);
      const startupHistory = await this.fetchHistoryUpToSeq(threadId, headSeq);
      for (const ev of startupHistory) {
        view.historyIds.add(domainEventKey(ev));
      }
      const switched = view.replayBuffer.switchToLive();
      const combined = [...startupHistory, ...switched.filter((ev) => !view.historyIds.has(domainEventKey(ev)))];
      view.historyIds.clear();
      combined.sort((a, b) => {
        const sa = domainEventSeq(a);
        const sb = domainEventSeq(b);
        if (sa !== undefined && sb !== undefined && sa !== sb) return sa - sb;
        return 0;
      });
      view.pendingLive.push(...combined);
    } else {
      view.replayBuffer.switchToLive();
    }

    const extras = this.opts.getSessionExtras?.(threadId);
    const response: Record<string, unknown> = { sessionId: threadId };
    if (extras?.configOptions) response.configOptions = extras.configOptions;
    if (extras?.modes) response.modes = extras.modes;

    return {
      response,
      afterResponseSent: async () => {
        await this.releaseGateAndFlush(view);
      },
    };
  }

  private async doLoad(connId: string, params: Record<string, unknown>): Promise<SessionRequestOutcome> {
    const threadId = this.requireString(params.sessionId, 'sessionId');
    const cwd = this.requireString(params.cwd, 'cwd');
    const mcpServers = mapAcpMcpServersToCore(params.mcpServers);
    const mcpSummary = summarizeMcpServersSafe(params.mcpServers);
    this.opts.logger?.debug?.('session/load attach', { threadId, mcpServers: mcpSummary });

    const driverKind = this.resolveDriverKindForThread(threadId, params);
    const openRes = await this.core.openOrAttach({
      threadId,
      cwd,
      driverKind,
      mode: 'managed',
      reuseExisting: true,
      ...(mcpServers.length > 0 ? { mcpServers } : {}),
    });

    const conn = this.ensureConn(connId);
    const takeover = isRecord(params._meta) && params._meta.takeover === true;
    const lease = this.core.acquireInteractiveLease({
      threadId,
      controllerId: conn.controllerId,
      takeover,
      ...(this.opts.leaseTtlMs !== undefined ? { ttlMs: this.opts.leaseTtlMs } : {}),
      reason: takeover ? 'session/load explicit takeover' : 'session/load',
    });
    const role: 'controller' | 'observer' = lease.ok ? 'controller' : 'observer';
    const fencingToken = lease.ok && isRecord(lease.lease) && typeof lease.lease.fencingToken === 'number' ? lease.lease.fencingToken : undefined;

    const view = this.createViewBase(conn, threadId, openRes.bindingId, role, fencingToken);

    // Step 1: record cursor & subscribe to buffer live events before pulling history
    view.replayBuffer.startBuffering();
    const headSeq = await this.resolveHeadSeq(threadId);
    this.startViewPump(view, headSeq);

    // Step 2: fetch <= headSeq canonical history and emit updates
    if (!view.detached) {
      const history = await this.fetchHistoryUpToSeq(threadId, headSeq);
      if (!view.detached) this.emitHistoryBatch(view, history);
    }
    await new Promise<void>((resolve) => setImmediate(resolve));

    if (view.replayOverflowed || view.detached || view.replayBuffer.overflowed) {
      if (!view.overflowNotified) {
        const info = { connectionId: connId, threadId, reason: view.replayBuffer.overflowed ? 'replay buffer limit exceeded' : 'detached_during_load' };
        try { this.opts.onReplayOverflow?.(info); } catch { /* ignore */ }
        try { this.opts.onSlowConsumerDrop?.(info); } catch { /* ignore */ }
        view.overflowNotified = true;
      }
      if (!view.detached) this.detachView(view);
      throw new RequestError(-32000, 'session/load replay buffer overflowed or detached; client must resync snapshot');
    }

    // Atomically switch to live: move only non-history, seq > headSeq items into FIFO pendingLive
    const buffered = view.replayBuffer.switchToLive();
    const liveFromBuffer = buffered.filter((ev) => {
      const key = domainEventKey(ev);
      if (view.historyIds.has(key) || view.deliveredKeys.has(key)) return false;
      const seq = domainEventSeq(ev);
      if (seq !== undefined && seq <= headSeq) return false;
      return true;
    });
    liveFromBuffer.sort((a, b) => {
      const sa = domainEventSeq(a);
      const sb = domainEventSeq(b);
      if (sa !== undefined && sb !== undefined && sa !== sb) return sa - sb;
      return 0;
    });
    view.pendingLive.push(...liveFromBuffer);

    // Step 3: return response object; Step 4: flush seq > headSeq live after response written
    return {
      response: {},
      afterResponseSent: async () => {
        await this.releaseGateAndFlush(view);
      },
    };
  }

  private async doResume(connId: string, params: Record<string, unknown>): Promise<SessionRequestOutcome> {
    const threadId = this.requireString(params.sessionId, 'sessionId');
    const cwd = this.requireString(params.cwd, 'cwd');
    const mcpServers = mapAcpMcpServersToCore(params.mcpServers);
    const driverKind = this.resolveDriverKindForThread(threadId, params);
    const openRes = await this.core.openOrAttach({
      threadId,
      cwd,
      driverKind,
      mode: 'managed',
      reuseExisting: true,
      ...(mcpServers.length > 0 ? { mcpServers } : {}),
    });

    const conn = this.ensureConn(connId);
    const takeover = isRecord(params._meta) && params._meta.takeover === true;
    const lease = this.core.acquireInteractiveLease({
      threadId,
      controllerId: conn.controllerId,
      takeover,
      ...(this.opts.leaseTtlMs !== undefined ? { ttlMs: this.opts.leaseTtlMs } : {}),
      reason: 'session/resume',
    });
    const role: 'controller' | 'observer' = lease.ok ? 'controller' : 'observer';
    const fencingToken = lease.ok && isRecord(lease.lease) && typeof lease.lease.fencingToken === 'number' ? lease.lease.fencingToken : undefined;

    const view = this.createViewBase(conn, threadId, openRes.bindingId, role, fencingToken);
    view.replayBuffer.startBuffering();
    view.replayBuffer.switchToLive();
    const resumeCursor = await this.resolveHeadSeq(threadId);
    this.startViewPump(view, resumeCursor);

    return {
      response: {},
      afterResponseSent: async () => {
        await this.releaseGateAndFlush(view);
      },
    };
  }

  private async doList(_connId: string, params: Record<string, unknown>): Promise<SessionRequestOutcome> {
    const cwdFilter = typeof params.cwd === 'string' && params.cwd.length > 0 ? path.resolve(params.cwd) : undefined;
    const meta = isRecord(params._meta) ? params._meta : {};
    const limitRaw = typeof meta.limit === 'number' ? meta.limit : this.opts.pageSize ?? 50;
    const limit = Math.max(1, Math.min(500, Math.floor(limitRaw)));

    let offset = 0;
    if (typeof params.cursor === 'string' && params.cursor.length > 0) {
      try {
        const decoded = JSON.parse(Buffer.from(params.cursor, 'base64url').toString('utf8')) as { offset?: unknown };
        if (typeof decoded.offset === 'number' && Number.isInteger(decoded.offset) && decoded.offset >= 0) {
          offset = decoded.offset;
        }
      } catch {
        throw new RequestError(-32602, 'Invalid params: invalid session/list cursor');
      }
    }

    const collected: SessionListItem[] = [];
    if (this.core.listThreadsInfo) {
      const info = this.core.listThreadsInfo({ limit: 500 });
      const bindings = info.bindings.map(asRecord);
      for (const tRaw of info.threads) {
        const t = asRecord(tRaw);
        const id = String(t.id ?? '');
        if (!id) continue;
        const parent = t.parentThreadId ?? t.parent_thread_id ?? null;
        if (parent !== null && parent !== undefined && parent !== '') continue;

        const tBindings = bindings.filter((b) => String(b.threadId ?? b.thread_id) === id);
        const cwd = bindingConfigCwd(tBindings[0] ?? {}) ?? (typeof t.cwd === 'string' ? t.cwd : undefined) ?? (typeof params.cwd === 'string' ? params.cwd : '');
        if (cwdFilter !== undefined) {
          if (!cwd || path.resolve(cwd) !== cwdFilter) continue;
        }
        const updatedMs = Number(t.updatedAt ?? t.updated_at ?? t.createdAt ?? Date.now());
        const item: SessionListItem = {
          sessionId: id,
          cwd: cwd || (typeof params.cwd === 'string' ? params.cwd : '/'),
          updatedAt: Number.isFinite(updatedMs) ? new Date(updatedMs).toISOString() : new Date(0).toISOString(),
        };
        if (typeof t.title === 'string' && t.title.length > 0) item.title = t.title;
        collected.push(item);
      }
    }

    collected.sort((a, b) => b.updatedAt.localeCompare(a.updatedAt) || a.sessionId.localeCompare(b.sessionId));
    const page = collected.slice(offset, offset + limit);
    const nextOffset = offset + page.length;
    const response: { sessions: SessionListItem[]; nextCursor?: string } = { sessions: page };
    if (nextOffset < collected.length) {
      response.nextCursor = Buffer.from(JSON.stringify({ offset: nextOffset }), 'utf8').toString('base64url');
    }
    return { response, afterResponseSent: () => Promise.resolve() };
  }

  private async doClose(connId: string, params: Record<string, unknown>): Promise<SessionRequestOutcome> {
    const threadId = this.requireString(params.sessionId, 'sessionId');
    const terminate = params.terminate === true || (isRecord(params._meta) && params._meta.terminate === true) || params.mode === 'terminate';
    const conn = this.conns.get(connId);
    const view = conn?.views.get(threadId);
    if (view) {
      this.detachView(view);
      conn?.views.delete(threadId);
    }

    if (terminate) {
      if (this.core.close) await this.core.close({ threadId });
      else if (this.core.controllerLeases) this.core.controllerLeases.release?.(threadId);
    } else {
      this.core.controllerLeases?.release?.(threadId, conn?.controllerId);
    }

    return { response: {}, afterResponseSent: () => Promise.resolve() };
  }

  private detachView(view: SessionView): void {
    if (view.detached) return;
    view.detached = true;
    view.abort.abort();
    view.replayBuffer.dispose();
    view.pendingLive = [];
    if (view.iterator && typeof view.iterator.return === 'function') {
      void view.iterator.return().catch(() => undefined);
    }
  }

  detachConnection(connId: string): void {
    const conn = this.conns.get(connId);
    if (!conn) return;
    for (const view of conn.views.values()) {
      this.detachView(view);
      this.core.controllerLeases?.release?.(view.threadId, conn.controllerId);
    }
    this.conns.delete(connId);
  }

  releasePendingGates(connId: string): Promise<void> {
    const conn = this.conns.get(connId);
    if (!conn) return Promise.resolve();
    const tasks: Array<Promise<void>> = [];
    for (const view of conn.views.values()) {
      if (!view.gateOpen && !view.detached) tasks.push(this.releaseGateAndFlush(view));
    }
    return Promise.all(tasks).then(() => undefined);
  }

  createHandlers(connId: string): Record<string, (params: unknown) => Promise<unknown>> {
    const wrap = (method: string) => async (params: unknown): Promise<unknown> => {
      const out = await this.handleSessionRpc(connId, method, params);
      setImmediate(() => {
        void out.afterResponseSent();
      });
      return out.response;
    };
    return {
      'session/new': wrap('session/new'),
      'session/load': wrap('session/load'),
      'session/resume': wrap('session/resume'),
      'session/list': wrap('session/list'),
      'session/close': wrap('session/close'),
    };
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    for (const conn of this.conns.values()) {
      for (const v of conn.views.values()) this.detachView(v);
    }
    this.conns.clear();
  }

  static isNotificationFrame(x: unknown): x is SessionNotificationFrame {
    return isRecord(x) && typeof x.sessionId === 'string' && isRecord(x.update);
  }
}

export { FacadeSessionsManager as FacadeSessionManager };
