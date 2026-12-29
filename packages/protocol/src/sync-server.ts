import { randomUUID } from 'node:crypto';
import type { SyncCursor, SyncEvent } from './sync-client.js';

export { reduceSyncState, createInitialSyncState, initSyncState } from './sync-client.js';
export type { SyncCursor, SyncEvent } from './sync-client.js';

export interface SyncReadResult {
  events: SyncEvent[];
  nextCursor?: SyncCursor | unknown;
  cursor?: SyncCursor | unknown;
  hasMore: boolean;
}

export interface EventLogReader {
  getHeadEpoch(): number;
  getHeadSeq?(): number;
  readAfter(cursor: SyncCursor, limit: number): Promise<SyncReadResult> | SyncReadResult;
  getOldestAvailableSeq(epoch: number): number | Promise<number>;
  getSnapshot(params?: unknown): Promise<unknown> | unknown;
}

export interface ServerSyncTransport {
  send(connectionId: string, msg: Record<string, unknown>): void | boolean;
  close?(connectionId: string, code?: number, reason?: string): void;
  closeSubscription?(subscriptionId: string, connectionId: string, code?: number, reason?: string): void;
}

export interface SyncServerOptions {
  reader: EventLogReader;
  transport?: ServerSyncTransport | ((connectionId: string, msg: Record<string, unknown>) => void);
  send?: ((connectionId: string, msg: Record<string, unknown>) => void) | undefined;
  maxBufferedEvents?: number | undefined;
  maxBufferedBytes?: number | undefined;
  batchSize?: number | undefined;
  maxBatchBytes?: number | undefined;
  onSlowConsumerClosed?: ((info: { subscriptionId: string; connectionId: string; reason: string; pendingCount: number }) => void) | undefined;
  onSubscriptionClosed?: ((info: { subscriptionId: string; connectionId: string; reason: string }) => void) | undefined;
  sendSubscribedAck?: boolean | undefined;
}

interface ServerSubState {
  key: string;
  connectionId: string;
  subscriptionId: string;
  channel: string;
  epoch: number;
  lastSentSeq: number;
  highWatermarkSeq: number;
  liveReady: boolean;
  closed: boolean;
  paused: boolean;
  queue: Array<Record<string, unknown>>;
  queuedBytes: number;
}

export interface SubscriptionStats {
  subscriptionId: string;
  connectionId: string;
  lastSentSeq: number;
  epoch: number;
  liveReady: boolean;
  closed: boolean;
  paused: boolean;
  pendingCount: number;
  pendingEvents: number;
  bufferedBytes: number;
}

export interface SubscribeRequest {
  kind?: string | undefined;
  type?: string | undefined;
  channel?: string | undefined;
  subscriptionId?: string | undefined;
  cursor?: SyncCursor | undefined;
  [key: string]: unknown;
}

export class SyncServer {
  readonly maxBufferedEvents: number;
  readonly maxBufferedBytes: number;
  readonly batchSize: number;
  readonly maxBatchBytes: number;
  private readonly reader: EventLogReader;
  private readonly transport: ServerSyncTransport | undefined;
  private readonly sendFn: ((connectionId: string, msg: Record<string, unknown>) => void) | undefined;
  private readonly opts: SyncServerOptions;
  private readonly subs = new Map<string, ServerSubState>();
  private criticalTail: Promise<unknown> = Promise.resolve();

  constructor(options: SyncServerOptions) {
    if (!options || !options.reader) throw new Error('SyncServer requires reader (EventLogReader port)');
    this.reader = options.reader;
    this.opts = options;
    this.transport = typeof options.transport === 'object' ? options.transport : undefined;
    if (options.transport && typeof options.transport === 'function') this.sendFn = options.transport;
    else if (options.send) this.sendFn = options.send;
    this.maxBufferedEvents = options.maxBufferedEvents ?? 2_000;
    this.maxBufferedBytes = options.maxBufferedBytes ?? 4 * 1024 * 1024;
    this.batchSize = Math.min(200, Math.max(1, options.batchSize ?? 200));
    this.maxBatchBytes = Math.min(1024 * 1024, Math.max(1024, options.maxBatchBytes ?? 1024 * 1024));
  }

  get subscriptionCount(): number {
    let active = 0;
    for (const s of this.subs.values()) if (!s.closed) active += 1;
    return active;
  }

  private runCritical<T>(fn: () => Promise<T> | T): Promise<T> {
    const run = this.criticalTail.then(() => fn(), () => fn());
    this.criticalTail = run.then(() => undefined, () => undefined);
    return run;
  }

  private estimateBytes(msg: Record<string, unknown>): number {
    try { return Buffer.byteLength(JSON.stringify(msg), 'utf8'); } catch { return 512; }
  }

  private sendDirect(sub: ServerSubState, msg: Record<string, unknown>): boolean {
    if (this.sendFn) {
      this.sendFn(sub.connectionId, msg);
      return true;
    }
    if (this.transport) {
      const r = this.transport.send(sub.connectionId, msg);
      return r !== false;
    }
    return false;
  }

  private handleSlowConsumerOverflow(sub: ServerSubState): void {
    if (sub.closed) return;
    const pendingCount = sub.queue.length;
    const currentEpoch = this.safeHeadEpoch();
    const reason = 'slow_consumer_buffer_overflow';

    // Best-effort final snapshot_required control frame direct to socket, then tear down subscription & buffer.
    try {
      this.sendDirect(sub, {
        type: 'snapshot_required',
        subscriptionId: sub.subscriptionId,
        channel: sub.channel,
        currentEpoch,
        epoch: currentEpoch,
        reason,
      });
    } catch { /* socket may already be unresponsive */ }

    sub.queue = [];
    sub.queuedBytes = 0;
    sub.closed = true;
    sub.liveReady = false;
    this.subs.delete(sub.key);

    try { this.transport?.closeSubscription?.(sub.subscriptionId, sub.connectionId, 4009, reason); } catch { /* ignore */ }
    try { this.transport?.close?.(sub.connectionId, 4009, reason); } catch { /* ignore */ }
    this.opts.onSlowConsumerClosed?.({ subscriptionId: sub.subscriptionId, connectionId: sub.connectionId, reason, pendingCount });
    this.opts.onSubscriptionClosed?.({ subscriptionId: sub.subscriptionId, connectionId: sub.connectionId, reason });
  }

  private flushSubQueue(sub: ServerSubState): void {
    if (sub.closed || sub.paused || sub.queue.length === 0) return;
    while (sub.queue.length > 0 && !sub.closed && !sub.paused) {
      const msg = sub.queue[0];
      const ok = this.sendDirect(sub, msg);
      sub.queue.shift();
      sub.queuedBytes = Math.max(0, sub.queuedBytes - this.estimateBytes(msg));
      if (typeof msg.seq === 'number') sub.lastSentSeq = Math.max(sub.lastSentSeq, msg.seq);
      if (!ok) {
        sub.paused = true;
        break;
      }
    }
  }

  private sendToSub(sub: ServerSubState, msg: Record<string, unknown>): void {
    if (sub.closed) return;
    if (sub.paused || sub.queue.length > 0) {
      sub.queue.push(msg);
      sub.queuedBytes += this.estimateBytes(msg);
      if (sub.queue.length > this.maxBufferedEvents || sub.queuedBytes > this.maxBufferedBytes) {
        this.handleSlowConsumerOverflow(sub);
        return;
      }
      this.flushSubQueue(sub);
      return;
    }
    const ok = this.sendDirect(sub, msg);
    if (typeof msg.seq === 'number') sub.lastSentSeq = Math.max(sub.lastSentSeq, msg.seq);
    if (!ok) sub.paused = true;
  }

  private safeHeadEpoch(): number {
    try { return Number(this.reader.getHeadEpoch()); } catch { return 0; }
  }

  private async resolveHeadSeq(epoch: number, fallbackSeq: number): Promise<number> {
    if (typeof this.reader.getHeadSeq === 'function') {
      return Number(this.reader.getHeadSeq());
    }
    try {
      const snap = await this.reader.getSnapshot({ epoch });
      const fromSnap = extractSnapshotSeq(snap);
      if (fromSnap !== null) return fromSnap;
    } catch {
      // fall through to readAfter probe
    }
    try {
      const r = await this.reader.readAfter({ epoch, seq: 0 }, 100_000);
      const evs = r?.events ?? [];
      if (evs.length > 0) return Number(evs[evs.length - 1].seq);
    } catch {
      // ignore
    }
    return fallbackSeq;
  }

  private buildEventMsg(sub: ServerSubState, ev: SyncEvent, seqOverride?: number): Record<string, unknown> {
    const seq = seqOverride ?? Number(ev.seq);
    const payload = ev && typeof ev === 'object' ? { ...ev, seq } : { seq, value: ev };
    return {
      type: 'event',
      subscriptionId: sub.subscriptionId,
      channel: sub.channel,
      epoch: sub.epoch,
      seq,
      event: payload,
    };
  }

  private async sendRange(sub: ServerSubState, fromSeqExclusive: number, toSeqInclusive: number | undefined): Promise<number> {
    let cursorSeq = fromSeqExclusive;
    let highest = fromSeqExclusive;
    for (let guard = 0; guard < 10_000; guard += 1) {
      const startCursor = cursorSeq;
      const limit = this.batchSize;
      const r = await this.reader.readAfter({ epoch: sub.epoch, seq: cursorSeq }, limit);
      const events = (r?.events ?? []).slice().sort((a, b) => Number(a.seq) - Number(b.seq));
      if (events.length === 0) break;

      // Flush in bounded batches: <=batchSize events and <=maxBatchBytes encoded bytes per batch.
      let batch: Array<{ seq: number; msg: Record<string, unknown> }> = [];
      let batchBytes = 0;
      const flushBatch = () => {
        for (const item of batch) this.sendToSub(sub, item.msg);
        batch = [];
        batchBytes = 0;
      };

      let reachedUpperBound = false;
      for (const ev of events) {
        const seq = Number(ev.seq);
        if (!Number.isFinite(seq) || seq <= cursorSeq) continue;
        if (toSeqInclusive !== undefined && seq > toSeqInclusive) {
          reachedUpperBound = true;
          break;
        }
        const msg = this.buildEventMsg(sub, ev, seq);
        const size = this.estimateBytes(msg);
        if (batch.length > 0 && (batch.length >= this.batchSize || batchBytes + size > this.maxBatchBytes)) {
          flushBatch();
        }
        batch.push({ seq, msg });
        batchBytes += size;
        highest = Math.max(highest, seq);
        cursorSeq = Math.max(cursorSeq, seq);
      }
      flushBatch();

      if (reachedUpperBound || (toSeqInclusive !== undefined && cursorSeq >= toSeqInclusive)) break;
      if (!r.hasMore) break;
      if (cursorSeq <= startCursor) break;
    }
    return highest;
  }

  async handleClientMessage(connectionId: string, rawMsg: unknown): Promise<unknown> {
    const msg = (typeof rawMsg === 'string' || rawMsg instanceof Buffer ? parseJsonSafe(String(rawMsg)) : rawMsg) as Record<string, unknown> | null;
    if (!msg || typeof msg !== 'object') return { handled: false };
    const kind = String(msg.kind ?? msg.type ?? '');

    if (kind === 'subscribe') {
      return this.handleSubscribe(connectionId, msg as SubscribeRequest);
    }
    if (kind === 'request_gap_fill' || kind === 'gap_fill' || kind === 'resync') {
      return this.handleGapFill(connectionId, msg);
    }
    if (kind === 'snapshot_request' || kind === 'request_snapshot') {
      return this.handleSnapshotRequest(connectionId, msg);
    }
    if (kind === 'unsubscribe') {
      this.unsubscribe(connectionId, msg.subscriptionId !== undefined ? String(msg.subscriptionId) : undefined);
      return { unsubscribed: true };
    }
    return { handled: false };
  }

  handleMessage(connectionId: string, msg: unknown): Promise<unknown> {
    return this.handleClientMessage(connectionId, msg);
  }

  private findSub(connectionId: string, msg: Record<string, unknown>): ServerSubState | undefined {
    if (msg.subscriptionId !== undefined) {
      const exact = this.subs.get(`${connectionId}:${String(msg.subscriptionId)}`);
      if (exact) return exact;
    }
    for (const s of this.subs.values()) {
      if (s.connectionId === connectionId && !s.closed) {
        if (msg.channel === undefined || s.channel === msg.channel) return s;
      }
    }
    return undefined;
  }

  private async handleSubscribe(connectionId: string, req: SubscribeRequest): Promise<{ subscriptionId: string; lastSentSeq: number; epoch: number }> {
    return this.runCritical(async () => {
      const subscriptionId = String(req.subscriptionId ?? randomUUID());
      const channel = String(req.channel ?? '*');
      const key = `${connectionId}:${subscriptionId}`;
      const prev = this.subs.get(key);
      if (prev) prev.closed = true;

      const epoch = Number(this.reader.getHeadEpoch());
      const rawCursor = req.cursor;
      const cursor: SyncCursor | undefined =
        rawCursor && typeof rawCursor === 'object' && Number.isFinite(Number(rawCursor.seq)) && Number.isFinite(Number(rawCursor.epoch))
          ? { epoch: Number(rawCursor.epoch), seq: Number(rawCursor.seq) }
          : undefined;

      const oldest = Number(await this.reader.getOldestAvailableSeq(epoch));
      const needsSnapshot = !cursor || cursor.epoch !== epoch || cursor.seq < oldest - 1;

      const sub: ServerSubState = {
        key,
        connectionId,
        subscriptionId,
        channel,
        epoch,
        lastSentSeq: cursor ? cursor.seq : 0,
        highWatermarkSeq: 0,
        liveReady: false,
        closed: false,
        paused: false,
        queue: [],
        queuedBytes: 0,
      };
      this.subs.set(key, sub);

      if (needsSnapshot) {
        const reason = cursor
          ? (cursor.epoch !== epoch ? 'epoch_changed' : 'cursor_before_retention_watermark')
          : 'no_cursor_initial_snapshot';
        const headSeq = await this.resolveHeadSeq(epoch, cursor?.seq ?? 0);
        const snapshot = await this.reader.getSnapshot({ channel, epoch, subscriptionId });
        const snapshotSeq = extractSnapshotSeq(snapshot) ?? headSeq;
        const highWatermarkSeq = Math.max(headSeq, snapshotSeq);

        sub.lastSentSeq = snapshotSeq;
        sub.highWatermarkSeq = highWatermarkSeq;

        if (cursor) {
          this.sendDirect(sub, {
            type: 'snapshot_required',
            subscriptionId,
            channel,
            currentEpoch: epoch,
            epoch,
            reason,
            snapshot,
            snapshotSeq,
            seq: snapshotSeq,
          });
        } else {
          this.sendDirect(sub, {
            type: 'snapshot',
            subscriptionId,
            channel,
            epoch,
            snapshot,
            snapshotSeq,
            seq: snapshotSeq,
            highWatermarkSeq,
          });
        }

        // Replay buffered events in (snapshotSeq, highWatermarkSeq] if snapshot watermark < head watermark
        if (highWatermarkSeq > snapshotSeq) {
          await this.sendRange(sub, snapshotSeq, highWatermarkSeq);
        }
        sub.lastSentSeq = Math.max(sub.lastSentSeq, snapshotSeq);
      } else if (cursor) {
        const headSeq = await this.resolveHeadSeq(epoch, cursor.seq);
        await this.sendRange(sub, cursor.seq, undefined);
        sub.lastSentSeq = Math.max(sub.lastSentSeq, cursor.seq);
        sub.highWatermarkSeq = Math.max(headSeq, sub.lastSentSeq);
      }

      sub.liveReady = true;
      if (this.opts.sendSubscribedAck) {
        this.sendToSub(sub, {
          type: 'subscribed',
          subscriptionId,
          channel,
          epoch: sub.epoch,
          cursor: { epoch: sub.epoch, seq: sub.lastSentSeq },
        });
      }
      return { subscriptionId, lastSentSeq: sub.lastSentSeq, epoch: sub.epoch };
    });
  }

  private async handleGapFill(connectionId: string, msg: Record<string, unknown>): Promise<{ filled: number; lastSentSeq?: number }> {
    return this.runCritical(async () => {
      const sub = this.findSub(connectionId, msg);
      if (!sub || sub.closed) return { filled: 0 };
      const reqCursor = (msg.cursor as SyncCursor | undefined) ?? undefined;
      const afterSeq = typeof msg.afterSeq === 'number' ? msg.afterSeq : undefined;
      const fromSeq = afterSeq ?? (reqCursor ? Number(reqCursor.seq) : sub.lastSentSeq);
      if (reqCursor && Number.isFinite(reqCursor.epoch) && reqCursor.epoch !== sub.epoch) {
        // Epoch mismatch on gap fill -> respond with snapshot_required instead of wrong-epoch events.
        await this.emitSnapshotRequired(sub, 'epoch_changed_on_gap_fill');
        return { filled: 0, lastSentSeq: sub.lastSentSeq };
      }
      const beforeLast = sub.lastSentSeq;
      const highest = await this.sendRange(sub, fromSeq, undefined);
      sub.lastSentSeq = Math.max(sub.lastSentSeq, highest);
      sub.liveReady = true;
      return { filled: Math.max(0, highest - fromSeq), lastSentSeq: Math.max(beforeLast, sub.lastSentSeq) };
    });
  }

  private async handleSnapshotRequest(connectionId: string, msg: Record<string, unknown>): Promise<{ ok: boolean }> {
    return this.runCritical(async () => {
      const sub = this.findSub(connectionId, msg);
      if (!sub || sub.closed) return { ok: false };
      await this.emitSnapshotRequired(sub, String(msg.reason ?? 'client_snapshot_request'));
      return { ok: true };
    });
  }

  private async emitSnapshotRequired(sub: ServerSubState, reason: string): Promise<void> {
    const epoch = Number(this.reader.getHeadEpoch());
    const headSeq = await this.resolveHeadSeq(epoch, sub.lastSentSeq);
    const snapshot = await this.reader.getSnapshot({ channel: sub.channel, epoch, subscriptionId: sub.subscriptionId });
    const snapshotSeq = extractSnapshotSeq(snapshot) ?? headSeq;
    sub.epoch = epoch;
    sub.highWatermarkSeq = Math.max(headSeq, snapshotSeq);
    this.sendToSub(sub, {
      type: 'snapshot_required',
      subscriptionId: sub.subscriptionId,
      channel: sub.channel,
      currentEpoch: epoch,
      epoch,
      reason,
      snapshot,
      snapshotSeq,
      seq: snapshotSeq,
    });
    if (sub.highWatermarkSeq > snapshotSeq) {
      await this.sendRange(sub, snapshotSeq, sub.highWatermarkSeq);
    }
    sub.lastSentSeq = Math.max(sub.lastSentSeq, snapshotSeq);
    sub.liveReady = true;
  }

  publishEvent(a: string | SyncEvent, b?: SyncEvent | string): Promise<void> {
    const event: SyncEvent = typeof a === 'string' ? ((typeof b === 'object' && b !== null ? b : { seq: 0 }) as SyncEvent) : a;
    const ch = typeof a === 'string' ? a : (typeof b === 'string' ? b : (typeof event?.channel === 'string' ? event.channel : undefined));
    return this.runCritical(() => {
      for (const sub of this.subs.values()) {
        if (sub.closed) continue;
        if (ch !== undefined && sub.channel !== '*' && sub.channel !== ch) continue;
        if (!sub.liveReady) {
          // Should not happen inside critical section (all publish/subscribe serialized); guard safely.
          sub.queue.push(this.buildEventMsg(sub, event, Number(event.seq)));
          continue;
        }
        const seq = Number(event.seq);
        // Dedupe at server per subscription: never push seq already sent & delivered in live mode.
        if (Number.isFinite(seq) && seq <= sub.lastSentSeq) continue;
        this.sendToSub(sub, this.buildEventMsg(sub, event, seq));
      }
    });
  }

  publish(a: string | SyncEvent, b?: SyncEvent | string): Promise<void> {
    return this.publishEvent(a, b);
  }

  publishMany(events: SyncEvent[], channel?: string): Promise<void> {
    return this.runCritical(async () => {
      // Cannot recursively call publishEvent inside runCritical (would queue behind self -> deadlock);
      // perform direct enqueue loop instead.
      for (const event of events) {
        const ch = channel ?? (typeof event?.channel === 'string' ? event.channel : undefined);
        for (const sub of this.subs.values()) {
          if (sub.closed || !sub.liveReady) continue;
          if (ch !== undefined && sub.channel !== '*' && sub.channel !== ch) continue;
          const seq = Number(event.seq);
          if (Number.isFinite(seq) && seq <= sub.lastSentSeq) continue;
          this.sendToSub(sub, this.buildEventMsg(sub, event, seq));
        }
      }
    });
  }

  setSubscriptionPaused(connectionIdOrSubId: string, paused: boolean, subscriptionId?: string): boolean {
    const sub = this.findSub(connectionIdOrSubId, subscriptionId !== undefined ? { subscriptionId } : { connectionId: connectionIdOrSubId });
    const target = sub ?? Array.from(this.subs.values()).find((s) => (s.subscriptionId === connectionIdOrSubId || s.connectionId === connectionIdOrSubId) && !s.closed);
    if (!target) return false;
    target.paused = paused;
    if (!paused) this.flushSubQueue(target);
    return true;
  }

  pauseSubscription(connectionIdOrSubId: string): boolean {
    return this.setSubscriptionPaused(connectionIdOrSubId, true);
  }

  resumeSubscription(connectionIdOrSubId: string): boolean {
    return this.setSubscriptionPaused(connectionIdOrSubId, false);
  }

  getSubscriptionStats(connectionIdOrSubId: string, subscriptionId?: string): SubscriptionStats | undefined {
    const found = this.subs.get(`${connectionIdOrSubId}:${subscriptionId ?? ''}`)
      ?? Array.from(this.subs.values()).find((s) => (subscriptionId !== undefined ? s.subscriptionId === subscriptionId && (s.connectionId === connectionIdOrSubId || s.key === `${connectionIdOrSubId}:${subscriptionId}`) : (s.connectionId === connectionIdOrSubId || s.subscriptionId === connectionIdOrSubId)));
    if (!found) return undefined;
    return {
      subscriptionId: found.subscriptionId,
      connectionId: found.connectionId,
      lastSentSeq: found.lastSentSeq,
      epoch: found.epoch,
      liveReady: found.liveReady,
      closed: found.closed,
      paused: found.paused,
      pendingCount: found.queue.length,
      pendingEvents: found.queue.length,
      bufferedBytes: found.queuedBytes,
    };
  }

  unsubscribe(connectionId: string, subscriptionId?: string): boolean {
    let removed = false;
    for (const [k, s] of Array.from(this.subs.entries())) {
      if (s.connectionId !== connectionId) continue;
      if (subscriptionId !== undefined && s.subscriptionId !== subscriptionId) continue;
      s.closed = true;
      s.queue = [];
      s.queuedBytes = 0;
      this.subs.delete(k);
      removed = true;
      this.opts.onSubscriptionClosed?.({ subscriptionId: s.subscriptionId, connectionId: s.connectionId, reason: 'unsubscribe' });
    }
    return removed;
  }

  handleDisconnect(connectionId: string): void {
    this.unsubscribe(connectionId);
  }
}

function parseJsonSafe(s: string): unknown {
  try { return JSON.parse(s); } catch { return null; }
}

function extractSnapshotSeq(snapshot: unknown): number | null {
  if (!snapshot || typeof snapshot !== 'object') return null;
  const s = snapshot as Record<string, unknown>;
  const cand = s.seq ?? s.snapshotSeq ?? s.highWatermarkSeq ?? s.headSeq ?? s.lastSeq;
  return typeof cand === 'number' && Number.isFinite(cand) ? cand : null;
}

export function createSyncServer(options: SyncServerOptions): SyncServer {
  return new SyncServer(options);
}
