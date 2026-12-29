import { WssClient, type WssClientConnectOptions } from './wss-client.js';
import { createReconnectMachine, type ReconnectMachine, type ReconnectState, type ReconnectMachineOptions, type ReconnectEffect } from './reconnect-machine.js';

export interface SyncCursor {
  epoch: number;
  seq: number;
}

export interface SyncEvent {
  seq: number;
  [key: string]: unknown;
}

export interface SyncBufferedEntry {
  seq: number;
  payload: unknown;
  bytes: number;
}

export interface SyncEffect {
  type: 'request_gap_fill' | 'request_snapshot' | 'apply_snapshot' | string;
  cursor?: SyncCursor | undefined;
  afterSeq?: number | undefined;
  missingFrom?: number | undefined;
  missingTo?: number | undefined;
  reason?: string | undefined;
  snapshot?: unknown;
  currentEpoch?: number | undefined;
}

export interface SyncClientState {
  epoch: number | null;
  lastAppliedSeq: number;
  buffered: SyncBufferedEntry[];
  bufferedBytes: number;
  needsGapFill: boolean;
  snapshotRequired: boolean;
  needsSnapshot: boolean;
  delivered: unknown[];
  applied: unknown[];
  effects: SyncEffect[];
  action: string;
  maxBufferedEvents: number;
  maxBufferedBytes: number;
  lastGapRequestSeq: number | null;
  currentSnapshot?: unknown;
}

export interface InitialSyncStateOptions {
  epoch?: number | null | undefined;
  lastAppliedSeq?: number | undefined;
  maxBufferedEvents?: number | undefined;
  maxBufferedBytes?: number | undefined;
}

export function createInitialSyncState(opts: InitialSyncStateOptions = {}): SyncClientState {
  return {
    epoch: opts.epoch ?? null,
    lastAppliedSeq: opts.lastAppliedSeq ?? 0,
    buffered: [],
    bufferedBytes: 0,
    needsGapFill: false,
    snapshotRequired: false,
    needsSnapshot: false,
    delivered: [],
    applied: [],
    effects: [],
    action: 'idle',
    maxBufferedEvents: opts.maxBufferedEvents ?? 500,
    maxBufferedBytes: opts.maxBufferedBytes ?? 4 * 1024 * 1024,
    lastGapRequestSeq: null,
  };
}

export const initSyncState = createInitialSyncState;

function approxBytes(v: unknown): number {
  try {
    return Buffer.byteLength(JSON.stringify(v), 'utf8');
  } catch {
    return 256;
  }
}

function normalizeState(input: Partial<SyncClientState> | SyncClientState): SyncClientState {
  const base = createInitialSyncState({
    ...(input.epoch !== undefined ? { epoch: input.epoch } : {}),
    ...(input.lastAppliedSeq !== undefined ? { lastAppliedSeq: input.lastAppliedSeq } : {}),
    maxBufferedEvents: input.maxBufferedEvents ?? 500,
    maxBufferedBytes: input.maxBufferedBytes ?? 4 * 1024 * 1024,
  });
  const buffered = Array.isArray(input.buffered) ? input.buffered : [];
  return {
    ...base,
    ...input,
    epoch: input.epoch ?? null,
    lastAppliedSeq: Number.isFinite(input.lastAppliedSeq) ? Number(input.lastAppliedSeq) : 0,
    buffered,
    bufferedBytes: input.bufferedBytes ?? buffered.reduce((acc, b) => acc + (b.bytes ?? approxBytes(b.payload)), 0),
    maxBufferedEvents: input.maxBufferedEvents ?? 500,
    maxBufferedBytes: input.maxBufferedBytes ?? 4 * 1024 * 1024,
    lastGapRequestSeq: input.lastGapRequestSeq ?? null,
    delivered: [],
    applied: [],
    effects: [],
  };
}

function toSeqPayload(msg: Record<string, unknown>, seq: number): unknown {
  const raw = msg.event ?? msg.data ?? msg.payload ?? msg;
  if (raw && typeof raw === 'object' && !Array.isArray(raw)) {
    return { ...(raw as Record<string, unknown>), seq };
  }
  return { seq, value: raw };
}

function drainContiguous(epoch: number | null, startSeq: number, entries: SyncBufferedEntry[]): { lastSeq: number; delivered: unknown[]; remaining: SyncBufferedEntry[] } {
  const sorted = [...entries].sort((a, b) => a.seq - b.seq);
  const delivered: unknown[] = [];
  let cur = startSeq;
  const used = new Set<number>();
  const remaining: SyncBufferedEntry[] = [];

  for (const entry of sorted) {
    if (entry.seq <= cur || used.has(entry.seq)) continue;
    if (entry.seq === cur + 1) {
      delivered.push(entry.payload);
      cur = entry.seq;
      used.add(entry.seq);
    }
  }
  for (const entry of sorted) {
    if (!used.has(entry.seq) && entry.seq > cur) remaining.push(entry);
  }
  void epoch;
  return { lastSeq: cur, delivered, remaining };
}

export function reduceSyncState(input: Partial<SyncClientState> | SyncClientState, rawMsg: unknown): SyncClientState {
  const s = normalizeState(input);
  const msg = (typeof rawMsg === 'string' ? safeParse(rawMsg) : rawMsg) as Record<string, unknown> | null;
  if (!msg || typeof msg !== 'object') {
    return { ...s, delivered: [], applied: [], effects: [], action: 'ignore' };
  }

  const type = String(msg.type ?? msg.kind ?? '');

  const applySnapshotResult = (snapshot: unknown, epoch: number, snapSeq: number, reason: string, actionName: string): SyncClientState => {
    // Keep only buffered entries strictly above snapshot watermark and drain contiguous run.
    const above = s.buffered.filter((b) => b.seq > snapSeq);
    const drained = drainContiguous(epoch, snapSeq, above);
    const remainingBytes = drained.remaining.reduce((acc, b) => acc + b.bytes, 0);
    const overflow = drained.remaining.length > s.maxBufferedEvents || remainingBytes > s.maxBufferedBytes;
    const effects: SyncEffect[] = [
      { type: 'apply_snapshot', snapshot, cursor: { epoch, seq: snapSeq }, reason },
    ];
    let lastSeq = drained.lastSeq;
    let remaining = drained.remaining;
    let delivered = drained.delivered;
    if (overflow) {
      lastSeq = snapSeq;
      remaining = [];
      delivered = [];
      effects.push({ type: 'request_snapshot', reason: 'post_snapshot_buffer_overflow' });
    } else if (remaining.length > 0) {
      effects.push({
        type: 'request_gap_fill',
        cursor: { epoch, seq: lastSeq },
        afterSeq: lastSeq,
        missingFrom: lastSeq + 1,
        missingTo: remaining[0].seq - 1,
      });
    }

    return {
      ...s,
      epoch,
      lastAppliedSeq: lastSeq,
      buffered: remaining,
      bufferedBytes: overflow ? 0 : remainingBytes,
      needsGapFill: remaining.length > 0,
      snapshotRequired: false,
      needsSnapshot: overflow,
      currentSnapshot: snapshot,
      lastGapRequestSeq: remaining.length > 0 ? lastSeq : null,
      delivered,
      applied: delivered,
      effects,
      action: actionName,
    };
  };

  if (type === 'snapshot_required') {
    const epoch = Number(msg.currentEpoch ?? msg.epoch ?? s.epoch ?? 0);
    const cursorSeq = (msg.cursor as { seq?: number } | undefined)?.seq;
    const snapSeq = Number(msg.seq ?? msg.snapshotSeq ?? cursorSeq ?? msg.highWatermarkSeq ?? 0);
    if (msg.snapshot !== undefined) {
      return applySnapshotResult(msg.snapshot, epoch, Number.isFinite(snapSeq) ? snapSeq : 0, String(msg.reason ?? 'snapshot_required'), 'snapshot_required');
    }
    return {
      ...s,
      epoch: Number.isFinite(epoch) ? epoch : s.epoch,
      buffered: [],
      bufferedBytes: 0,
      needsGapFill: false,
      needsSnapshot: true,
      snapshotRequired: true,
      delivered: [],
      applied: [],
      effects: [{ type: 'request_snapshot', reason: String(msg.reason ?? 'snapshot_required') }],
      action: 'snapshot_required',
    };
  }

  if (type === 'snapshot') {
    const epoch = Number(msg.epoch ?? msg.currentEpoch ?? s.epoch ?? 0);
    const snapSeq = Number(msg.seq ?? msg.snapshotSeq ?? msg.highWatermarkSeq ?? 0);
    return applySnapshotResult(msg.snapshot ?? msg.data, epoch, Number.isFinite(snapSeq) ? snapSeq : 0, 'snapshot', 'snapshot_applied');
  }

  const seqCandidate = msg.seq ?? (msg.event as { seq?: number } | undefined)?.seq ?? (msg.data as { seq?: number } | undefined)?.seq;
  const seq = Number(seqCandidate);
  const msgEpochRaw = msg.epoch ?? (msg.event as { epoch?: number } | undefined)?.epoch;
  const msgEpoch = msgEpochRaw !== undefined && msgEpochRaw !== null ? Number(msgEpochRaw) : undefined;

  if (!Number.isFinite(seq)) {
    return { ...s, delivered: [], applied: [], effects: [], action: 'ignore' };
  }

  if (s.epoch !== null && msgEpoch !== undefined && Number.isFinite(msgEpoch) && msgEpoch !== s.epoch) {
    return {
      ...s,
      needsSnapshot: true,
      snapshotRequired: true,
      needsGapFill: false,
      delivered: [],
      applied: [],
      effects: [{ type: 'request_snapshot', reason: 'epoch_mismatch', currentEpoch: msgEpoch }],
      action: 'snapshot_required',
    };
  }

  const epoch = s.epoch ?? (msgEpoch !== undefined && Number.isFinite(msgEpoch) ? msgEpoch : null);

  if (seq <= s.lastAppliedSeq) {
    return {
      ...s,
      epoch,
      delivered: [],
      applied: [],
      effects: [],
      needsGapFill: s.buffered.length > 0,
      action: 'ignore_duplicate',
    };
  }

  const payload = toSeqPayload(msg, seq);
  const merged = new Map<number, SyncBufferedEntry>();
  for (const b of s.buffered) {
    if (b.seq > s.lastAppliedSeq) merged.set(b.seq, b);
  }
  if (!merged.has(seq)) {
    merged.set(seq, { seq, payload, bytes: approxBytes(payload) });
  }

  const allSorted = Array.from(merged.values()).sort((a, b) => a.seq - b.seq);
  const drained = drainContiguous(epoch, s.lastAppliedSeq, allSorted);
  const remainingBytes = drained.remaining.reduce((acc, b) => acc + b.bytes, 0);

  if (drained.remaining.length > s.maxBufferedEvents || remainingBytes > s.maxBufferedBytes) {
    return {
      ...s,
      epoch,
      lastAppliedSeq: s.lastAppliedSeq,
      buffered: [],
      bufferedBytes: 0,
      needsGapFill: false,
      needsSnapshot: true,
      snapshotRequired: true,
      delivered: [],
      applied: [],
      effects: [{ type: 'request_snapshot', reason: 'gap_buffer_overflow' }],
      action: 'snapshot_required',
    };
  }

  const effects: SyncEffect[] = [];
  let lastGapRequestSeq = s.lastGapRequestSeq;
  if (drained.remaining.length > 0) {
    if (lastGapRequestSeq !== drained.lastSeq) {
      effects.push({
        type: 'request_gap_fill',
        cursor: { epoch: epoch ?? 0, seq: drained.lastSeq },
        afterSeq: drained.lastSeq,
        missingFrom: drained.lastSeq + 1,
        missingTo: drained.remaining[0].seq - 1,
      });
      lastGapRequestSeq = drained.lastSeq;
    }
  } else {
    lastGapRequestSeq = null;
  }

  return {
    ...s,
    epoch,
    lastAppliedSeq: drained.lastSeq,
    buffered: drained.remaining,
    bufferedBytes: remainingBytes,
    needsGapFill: drained.remaining.length > 0,
    needsSnapshot: false,
    lastGapRequestSeq,
    delivered: drained.delivered,
    applied: drained.delivered,
    effects,
    action: drained.delivered.length > 0 ? 'apply' : 'buffered_gap',
  };
}

function safeParse(s: string): unknown {
  try { return JSON.parse(s); } catch { return null; }
}

export interface SyncJsonChannel {
  send(msg: Record<string, unknown>): void | boolean;
  onMessage(cb: (msg: unknown) => void): () => void;
  onClose?(cb: (info?: unknown) => void): () => void;
  close?(): void;
}

export function wrapWssClientForSync(wss: WssClient): SyncJsonChannel {
  return {
    send(msg) {
      return wss.sendJson(msg);
    },
    onMessage(cb) {
      return wss.onMessage((data) => {
        const parsed = typeof data === 'string' ? safeParse(data) : safeParse(data.toString('utf8'));
        if (parsed !== null) cb(parsed);
      });
    },
    onClose(cb) {
      return wss.onClose((code, reason) => cb({ code, reason }));
    },
    close() {
      wss.close();
    },
  };
}

export interface SyncClientOptions {
  transport?: SyncJsonChannel;
  wssClient?: WssClient;
  wssOptions?: WssClientConnectOptions | undefined;
  url?: string | undefined;
  channel: string;
  subscriptionId?: string | undefined;
  cursor?: SyncCursor | undefined;
  state?: Partial<SyncClientState> | undefined;
  maxBufferedEvents?: number | undefined;
  maxBufferedBytes?: number | undefined;
  onEvent?: ((event: unknown, info: { seq: number; cursor: SyncCursor }) => void) | undefined;
  onSnapshot?: ((snapshot: unknown, cursor: SyncCursor) => void) | undefined;
  onSnapshotRequired?: ((msg: Record<string, unknown>) => void) | undefined;
  onGapFillRequest?: ((cursor: SyncCursor) => void) | undefined;
  onSubscribeSend?: ((msg: Record<string, unknown>) => void) | undefined;
  reconnect?: (ReconnectMachineOptions & { enabled?: boolean | undefined; autoResubscribe?: boolean | undefined }) | undefined;
  connectTransport?: (() => Promise<SyncJsonChannel> | SyncJsonChannel) | undefined;
  scheduleFn?: ((fn: () => void, afterMs: number) => unknown) | undefined;
  clearScheduleFn?: ((handle: unknown) => void) | undefined;
}

export class SyncClient {
  private stateValue: SyncClientState;
  private transport: SyncJsonChannel | undefined;
  private wssClient: WssClient | undefined;
  private unsubMsg: (() => void) | undefined;
  private unsubClose: (() => void) | undefined;
  private closedByUser = false;
  private reconnectTimer: unknown;
  private readonly reconnectMachine: ReconnectMachine | undefined;
  private reconnectStateValue: ReconnectState | undefined;
  private readonly opts: SyncClientOptions;
  private readonly eventSubs = new Set<(event: unknown, info: { seq: number; cursor: SyncCursor }) => void>();
  private readonly snapshotSubs = new Set<(snapshot: unknown, cursor: SyncCursor) => void>();
  readonly appliedEvents: unknown[] = [];

  constructor(options: SyncClientOptions) {
    this.opts = options;
    this.stateValue = normalizeState({
      ...options.state,
      maxBufferedEvents: options.maxBufferedEvents ?? options.state?.maxBufferedEvents ?? 500,
      maxBufferedBytes: options.maxBufferedBytes ?? options.state?.maxBufferedBytes ?? 4 * 1024 * 1024,
      ...(options.cursor !== undefined ? { epoch: options.cursor.epoch, lastAppliedSeq: options.cursor.seq } : {}),
    });

    if (options.reconnect && options.reconnect.enabled !== false) {
      this.reconnectMachine = createReconnectMachine(options.reconnect);
      this.reconnectStateValue = this.reconnectMachine.initialState();
    }

    const rawTransport = options.transport ?? options.wssClient;
    if (rawTransport) this.bindTransport(rawTransport);
  }

  get state(): SyncClientState {
    return this.stateValue;
  }

  get cursor(): SyncCursor {
    return { epoch: this.stateValue.epoch ?? 0, seq: this.stateValue.lastAppliedSeq };
  }

  get lastAppliedSeq(): number {
    return this.stateValue.lastAppliedSeq;
  }

  get reconnectState(): ReconnectState | undefined {
    return this.reconnectStateValue;
  }

  onEvent(fn: (event: unknown, info: { seq: number; cursor: SyncCursor }) => void): () => void {
    this.eventSubs.add(fn);
    return () => this.eventSubs.delete(fn);
  }

  onSnapshot(fn: (snapshot: unknown, cursor: SyncCursor) => void): () => void {
    this.snapshotSubs.add(fn);
    return () => this.snapshotSubs.delete(fn);
  }

  private bindTransport(raw: SyncJsonChannel | WssClient): void {
    this.unsubMsg?.();
    this.unsubClose?.();

    if (raw instanceof WssClient || (typeof (raw as WssClient).sendJson === 'function' && typeof (raw as WssClient).onClose === 'function' && typeof (raw as WssClient).ws !== 'undefined')) {
      const ch = wrapWssClientForSync(raw as WssClient);
      this.transport = ch;
      this.unsubMsg = ch.onMessage((m) => this.receive(m));
      this.unsubClose = ch.onClose?.(() => this.handleTransportClosed(false)) ?? undefined;
      return;
    }

    const ch = raw as SyncJsonChannel;
    this.transport = ch;
    this.unsubMsg = ch.onMessage((m) => this.receive(m));
    if (ch.onClose) this.unsubClose = ch.onClose((info) => this.handleTransportClosed(false, info)) ?? undefined;
  }

  async start(): Promise<void> {
    if (!this.transport) {
      if (this.opts.connectTransport) {
        const ch = await this.opts.connectTransport();
        this.bindTransport(ch);
      } else if (this.opts.wssOptions || this.opts.url) {
        const wc = await WssClient.connect(this.opts.wssOptions ?? { url: this.opts.url! });
        this.wssClient = wc;
        this.bindTransport(wc);
      }
    }
    this.sendSubscribe();
  }

  subscribe(cursorOverride?: SyncCursor): void {
    this.sendSubscribe(cursorOverride);
  }

  private sendSubscribe(cursorOverride?: SyncCursor): void {
    const cursor = cursorOverride ?? (this.stateValue.epoch !== null || this.stateValue.lastAppliedSeq > 0 ? this.cursor : this.opts.cursor);
    const msg: Record<string, unknown> = {
      kind: 'subscribe',
      type: 'subscribe',
      channel: this.opts.channel,
      subscriptionId: this.opts.subscriptionId ?? `sub-${this.opts.channel}`,
      ...(cursor !== undefined ? { cursor: { epoch: cursor.epoch, seq: cursor.seq } } : {}),
    };
    this.opts.onSubscribeSend?.(msg);
    this.transport?.send(msg);
    if (this.reconnectMachine && this.reconnectStateValue) {
      const t = this.reconnectMachine.reduce(this.reconnectStateValue, { type: 'connected' });
      this.reconnectStateValue = t.state;
    }
  }

  resubscribeWithCursor(): void {
    this.sendSubscribe(this.cursor);
  }

  receive(rawMsg: unknown): void {
    const msg = (typeof rawMsg === 'string' || rawMsg instanceof Buffer ? safeParse(String(rawMsg)) : rawMsg) as Record<string, unknown> | null;
    if (!msg || typeof msg !== 'object') return;
    if ((msg.type ?? msg.kind) === 'subscribed' && typeof msg.epoch === 'number') {
      if (this.stateValue.epoch === null) {
        this.stateValue = { ...this.stateValue, epoch: msg.epoch };
      }
      return;
    }

    if ((msg.type ?? msg.kind) === 'snapshot_required') {
      this.opts.onSnapshotRequired?.(msg);
    }

    const next = reduceSyncState(this.stateValue, msg);
    this.stateValue = next;

    for (const eff of next.effects) {
      if (eff.type === 'apply_snapshot') {
        const cur = eff.cursor ?? this.cursor;
        this.opts.onSnapshot?.(eff.snapshot, cur);
        for (const fn of this.snapshotSubs) {
          try { fn(eff.snapshot, cur); } catch { /* ignore */ }
        }
      } else if (eff.type === 'request_gap_fill') {
        const gapCursor = eff.cursor ?? this.cursor;
        this.opts.onGapFillRequest?.(gapCursor);
        this.transport?.send({
          kind: 'request_gap_fill',
          type: 'request_gap_fill',
          channel: this.opts.channel,
          subscriptionId: this.opts.subscriptionId ?? `sub-${this.opts.channel}`,
          cursor: gapCursor,
          afterSeq: gapCursor.seq,
        });
      } else if (eff.type === 'request_snapshot') {
        this.transport?.send({
          kind: 'snapshot_request',
          type: 'snapshot_request',
          channel: this.opts.channel,
          subscriptionId: this.opts.subscriptionId ?? `sub-${this.opts.channel}`,
          cursor: this.cursor,
          reason: eff.reason ?? 'client_requested_snapshot',
        });
      }
    }

    for (const ev of next.delivered) {
      this.appliedEvents.push(ev);
      const seqNum = (ev as { seq?: number } | null)?.seq ?? this.stateValue.lastAppliedSeq;
      const info = { seq: seqNum, cursor: this.cursor };
      this.opts.onEvent?.(ev, info);
      for (const fn of this.eventSubs) {
        try { fn(ev, info); } catch { /* isolate listener error */ }
      }
    }
  }

  handleServerMessage(msg: unknown): void {
    this.receive(msg);
  }

  handleTransportClosed(_expected: boolean, _info?: unknown): void {
    if (this.closedByUser) return;
    if (this.reconnectMachine && this.reconnectStateValue) {
      const tr = this.reconnectMachine.reduce(this.reconnectStateValue, { type: 'disconnected', reason: 'transport_closed' });
      this.reconnectStateValue = tr.state;
      this.applyReconnectEffects(tr.effects);
    }
  }

  notifyDisconnected(): void {
    this.handleTransportClosed(false);
  }

  handleReconnectConnected(): void {
    if (this.reconnectTimer !== undefined) {
      this.clearScheduled(this.reconnectTimer);
      this.reconnectTimer = undefined;
    }
    this.resubscribeWithCursor();
  }

  private applyReconnectEffects(effects: ReconnectEffect[]): void {
    for (const eff of effects) {
      if (eff.type === 'schedule_connect' && eff.afterMs !== undefined) {
        const schedule = this.opts.scheduleFn ?? ((fn: () => void, ms: number) => {
          const t = setTimeout(fn, ms);
          t.unref?.();
          return t;
        });
        this.reconnectTimer = schedule(() => {
          this.reconnectTimer = undefined;
          this.driveConnectAttempt();
        }, eff.afterMs);
      } else if (eff.type === 'cancel_scheduled_connect') {
        if (this.reconnectTimer !== undefined) this.clearScheduled(this.reconnectTimer);
        this.reconnectTimer = undefined;
      }
    }
  }

  private clearScheduled(handle: unknown): void {
    if (this.opts.clearScheduleFn) this.opts.clearScheduleFn(handle);
    else clearTimeout(handle as ReturnType<typeof setTimeout>);
  }

  private async driveConnectAttempt(): Promise<void> {
    if (!this.reconnectMachine || !this.reconnectStateValue || this.closedByUser) return;
    if (this.opts.connectTransport) {
      try {
        const ch = await this.opts.connectTransport();
        this.bindTransport(ch);
        this.handleReconnectConnected();
      } catch {
        const tr = this.reconnectMachine.reduce(this.reconnectStateValue, { type: 'attempt_failed' });
        this.reconnectStateValue = tr.state;
        this.applyReconnectEffects(tr.effects);
      }
    } else {
      this.handleReconnectConnected();
    }
  }

  close(): void {
    this.closedByUser = true;
    if (this.reconnectTimer !== undefined) {
      this.clearScheduled(this.reconnectTimer);
      this.reconnectTimer = undefined;
    }
    this.unsubMsg?.();
    this.unsubClose?.();
    this.unsubMsg = undefined;
    this.unsubClose = undefined;
    this.transport?.close?.();
    this.wssClient?.close();
  }
}

export function createSyncClient(options: SyncClientOptions): SyncClient {
  return new SyncClient(options);
}
