import { randomUUID } from 'node:crypto';
import { RequestError } from '@agentclientprotocol/sdk';
import { EchoSuppressionRegistry } from './steering.js';
import type { DomainEventLike } from './session-map.js';
import { textFromContentLike } from './session-map.js';

export interface FacadePromptInput {
  threadId: string;
  text: string;
  localPromptId?: string;
  logicalTurnKey?: string;
  bindingId?: string;
  controllerId?: string;
  suppressUserEcho?: boolean;
}

export interface PromptCorePort {
  prompt(input: FacadePromptInput): Promise<Record<string, unknown>>;
  interrupt(input: { threadId: string; bindingId?: string; reason?: string }): Promise<unknown>;
  getThreadEvents(input: { threadId: string; afterSeq?: number; beforeSeq?: number; limit?: number }): {
    events: DomainEventLike[];
    nextAfterSeq: number;
    hasMore: boolean;
  };
  subscribeThreadEvents(input: { threadId: string; afterSeq?: number; signal?: AbortSignal }): AsyncIterable<DomainEventLike>;
  getThreadHeadSeq?(threadId: string): number;
}

export interface PermissionCancelPort {
  cancelForThread?(threadId: string, reason?: string): Promise<number> | number;
  cancelPendingForThread?(threadId: string, reason?: string): Promise<unknown>;
  cancelThreadPending?(threadId: string, reason?: string): Promise<unknown>;
}

export interface PromptEngineOptions {
  core: PromptCorePort;
  suppression?: EchoSuppressionRegistry;
  permissions?: PermissionCancelPort;
  approvalBroker?: { cancelPendingForThread?(threadId: string, reason?: string): Promise<unknown> };
  onCancelThreadPermissions?: (threadId: string, reason: string) => Promise<void> | void;
  resolveController?: (connId: string, threadId: string) => { allowed: boolean; controllerId?: string | undefined; bindingId?: string | undefined; role?: string | undefined };
  promptTimeoutMs?: number;
  onNotice?: (info: { type: string; threadId: string; localPromptId?: string; message?: string }) => void;
}

export interface PromptStopResponse {
  stopReason: 'end_turn' | 'cancelled';
}

interface PendingPromptTurn {
  key: string;
  connId: string;
  threadId: string;
  localPromptId: string;
  logicalTurnKey: string;
  startSeq: number;
  bindingId?: string;
  cancelled: boolean;
  settled: boolean;
  abort: AbortController;
  promise: Promise<PromptStopResponse>;
  resolve: (r: PromptStopResponse) => void;
  reject: (err: unknown) => void;
  timer: ReturnType<typeof setTimeout> | null;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function isSessionSettledEvent(ev: DomainEventLike): boolean {
  if (ev.type === 'session_settled') return true;
  const rt = ev.payload && ev.payload.runtimeType;
  return rt === 'session_settled';
}

export function extractPromptText(params: unknown): string {
  const p = isRecord(params) ? params : {};
  if (typeof p.prompt === 'string') return p.prompt;
  if (Array.isArray(p.prompt)) return textFromContentLike(p.prompt);
  if (typeof p.text === 'string') return p.text;
  return '';
}

export class PromptTurnEngine {
  readonly suppression: EchoSuppressionRegistry;
  private readonly opts: PromptEngineOptions;
  private readonly pendingById = new Map<string, PendingPromptTurn>();
  private readonly pendingByThread = new Map<string, Set<string>>();

  constructor(options: PromptEngineOptions) {
    this.opts = options;
    this.suppression = options.suppression ?? new EchoSuppressionRegistry();
  }

  get pendingCount(): number {
    return this.pendingById.size;
  }

  listPending(): Array<{ localPromptId: string; threadId: string; connId: string; logicalTurnKey: string }> {
    return [...this.pendingById.values()].map((p) => ({
      localPromptId: p.localPromptId,
      threadId: p.threadId,
      connId: p.connId,
      logicalTurnKey: p.logicalTurnKey,
    }));
  }

  shouldSuppressEvent = (ev: DomainEventLike): boolean => {
    return this.suppression.shouldSuppress(ev);
  };

  private async resolveHeadSeq(threadId: string): Promise<number> {
    if (this.opts.core.getThreadHeadSeq) {
      const v = this.opts.core.getThreadHeadSeq(threadId);
      if (Number.isFinite(v) && v >= 0) return v;
    }
    const dbLike = (this.opts.core as unknown as { db?: { prepare(sql: string): { get(...params: unknown[]): unknown } } }).db;
    if (dbLike && typeof dbLike.prepare === 'function') {
      const row = dbLike.prepare('SELECT COALESCE(MAX(seq), 0) AS m FROM events WHERE thread_id = ?').get(threadId) as { m: number } | undefined;
      if (row && typeof row.m === 'number') return row.m;
    }
    let afterSeq = 0;
    let maxSeq = 0;
    for (let i = 0; i < 1000; i++) {
      const r = this.opts.core.getThreadEvents({ threadId, afterSeq, limit: 500 });
      for (const e of r.events) {
        if (typeof e.seq === 'number' && e.seq > maxSeq) maxSeq = e.seq;
      }
      if (!r.hasMore || r.nextAfterSeq <= afterSeq) break;
      afterSeq = r.nextAfterSeq;
    }
    return maxSeq;
  }

  private settleRecord(rec: PendingPromptTurn, outcome: PromptStopResponse | { error: unknown }): boolean {
    if (rec.settled) return false;
    rec.settled = true;
    if (rec.timer !== null) clearTimeout(rec.timer);
    if (!rec.abort.signal.aborted) rec.abort.abort();
    this.pendingById.delete(rec.key);
    const set = this.pendingByThread.get(rec.threadId);
    if (set) {
      set.delete(rec.key);
      if (set.size === 0) this.pendingByThread.delete(rec.threadId);
    }
    if ('error' in outcome) rec.reject(outcome.error);
    else rec.resolve(outcome);
    return true;
  }

  private startWatcher(rec: PendingPromptTurn): void {
    const sub = this.opts.core.subscribeThreadEvents({
      threadId: rec.threadId,
      afterSeq: rec.startSeq,
      signal: rec.abort.signal,
    });
    void (async () => {
      try {
        for await (const ev of sub) {
          if (rec.settled) break;
          if (isSessionSettledEvent(ev)) {
            const seq = typeof ev.seq === 'number' ? ev.seq : undefined;
            if (seq === undefined || seq > rec.startSeq) {
              this.settleRecord(rec, { stopReason: rec.cancelled ? 'cancelled' : 'end_turn' });
              break;
            }
          }
        }
      } catch {
        // subscription aborted/closed: settlement handled by cancel or prompt error path
      }
    })();
  }

  async handlePrompt(connId: string, params: unknown): Promise<PromptStopResponse> {
    const p = isRecord(params) ? params : {};
    if (typeof p.sessionId !== 'string' || p.sessionId.length === 0) {
      throw new RequestError(-32602, 'Invalid params: sessionId required for session/prompt');
    }
    const threadId = p.sessionId;
    const text = extractPromptText(params);
    if (!text.trim()) {
      throw new RequestError(-32602, 'Invalid params: prompt text must be non-empty');
    }

    const ctrlInfo = this.opts.resolveController?.(connId, threadId);
    if (ctrlInfo && !ctrlInfo.allowed) {
      throw new RequestError(-32000, 'SESSION_LEASED: interactive lease held by another controller', { reasonCode: 'interactive_lease_held' });
    }
    const controllerId = ctrlInfo?.controllerId ?? `facade-conn-${connId}`;
    const bindingId = ctrlInfo?.bindingId;

    const localPromptId = `flp_${randomUUID().slice(0, 12)}`;
    const logicalTurnKey = `wb-facade-lt:${localPromptId}`;
    const startSeq = await this.resolveHeadSeq(threadId);

    let resolveFn!: (r: PromptStopResponse) => void;
    let rejectFn!: (e: unknown) => void;
    const promise = new Promise<PromptStopResponse>((resolve, reject) => {
      resolveFn = resolve;
      rejectFn = reject;
    });
    // Prevent unhandled rejection if caller attaches later; handlePrompt always awaits below
    promise.catch(() => undefined);

    const rec: PendingPromptTurn = {
      key: localPromptId,
      connId,
      threadId,
      localPromptId,
      logicalTurnKey,
      startSeq,
      ...(bindingId !== undefined ? { bindingId } : {}),
      cancelled: false,
      settled: false,
      abort: new AbortController(),
      promise,
      resolve: resolveFn,
      reject: rejectFn,
      timer: null,
    };

    if (this.opts.promptTimeoutMs !== undefined && this.opts.promptTimeoutMs > 0) {
      rec.timer = setTimeout(() => {
        this.settleRecord(rec, { stopReason: 'end_turn' });
      }, this.opts.promptTimeoutMs);
      rec.timer.unref();
    }

    this.pendingById.set(localPromptId, rec);
    let set = this.pendingByThread.get(threadId);
    if (!set) {
      set = new Set();
      this.pendingByThread.set(threadId, set);
    }
    set.add(localPromptId);

    this.suppression.registerPrompt({ threadId, logicalTurnKey, localPromptId, text });
    this.startWatcher(rec);

    try {
      const promptRes = await this.opts.core.prompt({
        threadId,
        text,
        localPromptId,
        logicalTurnKey,
        controllerId,
        suppressUserEcho: true,
        ...(bindingId !== undefined ? { bindingId } : {}),
      });
      const status = typeof promptRes.status === 'string' ? promptRes.status : '';
      if (status === 'uncertain' || status === 'failed' || (typeof promptRes.error === 'string' && promptRes.error.length > 0)) {
        this.settleRecord(rec, { error: new RequestError(-32603, `session/prompt delivery ${status || 'failed'}`) });
      }
    } catch (err) {
      if (!rec.cancelled) {
        this.settleRecord(rec, { error: err });
      }
    }

    return promise;
  }

  async handleSessionCancel(params: unknown): Promise<{ cancelled: number }> {
    const p = isRecord(params) ? params : {};
    if (typeof p.sessionId !== 'string' || p.sessionId.length === 0) {
      throw new RequestError(-32602, 'Invalid params: sessionId required for session/cancel');
    }
    const threadId = p.sessionId;
    const ids = [...(this.pendingByThread.get(threadId) ?? [])];

    let count = 0;
    for (const id of ids) {
      const rec = this.pendingById.get(id);
      if (!rec) continue;
      rec.cancelled = true;
      if (this.settleRecord(rec, { stopReason: 'cancelled' })) count += 1;
    }

    const broker = this.opts.permissions;
    const cancelTasks: Array<Promise<unknown>> = [];
    cancelTasks.push(
      Promise.resolve(this.opts.core.interrupt({ threadId, reason: 'session/cancel' })).catch(() => undefined)
    );
    if (broker?.cancelForThread) {
      cancelTasks.push(Promise.resolve(broker.cancelForThread(threadId, 'session_cancelled')).catch(() => 0));
    } else {
      if (broker?.cancelPendingForThread) {
        cancelTasks.push(Promise.resolve(broker.cancelPendingForThread(threadId, 'session_cancelled')).catch(() => undefined));
      }
      if (this.opts.approvalBroker?.cancelPendingForThread && this.opts.approvalBroker !== broker) {
        cancelTasks.push(Promise.resolve(this.opts.approvalBroker.cancelPendingForThread(threadId, 'session_cancelled')).catch(() => undefined));
      }
    }
    if (this.opts.onCancelThreadPermissions) {
      try {
        cancelTasks.push(Promise.resolve(this.opts.onCancelThreadPermissions(threadId, 'session_cancelled')).catch(() => undefined));
      } catch {
        // ignore sync callback error
      }
    }

    await Promise.allSettled(cancelTasks);
    this.opts.onNotice?.({ type: 'session_cancelled', threadId, message: `Cancelled ${count} pending prompt turn(s)` });
    return { cancelled: count };
  }

  cancelSession(connId: string, params: unknown): Promise<{ cancelled: number }> {
    return this.handleSessionCancel(params);
  }

  createHandlers(connId: string): Record<string, (params: unknown) => Promise<unknown>> {
    return {
      'session/prompt': (params: unknown) => this.handlePrompt(connId, params),
      'session/cancel': async (params: unknown) => {
        await this.handleSessionCancel(params);
      },
    };
  }

  dispose(): void {
    for (const rec of this.pendingById.values()) {
      rec.cancelled = true;
      this.settleRecord(rec, { stopReason: 'cancelled' });
    }
  }
}

export { PromptTurnEngine as PromptEngine };
