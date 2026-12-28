import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import type { LiveStreamFrame } from '@wb/contracts/control/core';

export interface LiveStreamFilter {
  bindingId?: string | undefined;
  taskId?: string | undefined;
  runId?: string | undefined;
  threadId?: string | undefined;
}

export interface LiveStreamHubOptions {
  windowMs?: number;
  maxBufferedFrames?: number;
  maxBufferedBytes?: number;
  now?: () => number;
}

interface PendingDelta {
  mergeKey: string;
  bindingId: string;
  taskId: string;
  threadId: string;
  runId?: string;
  frameKind: 'message_delta' | 'tool_progress';
  messageId?: string;
  contentIndex?: number;
  channel?: 'text' | 'thinking';
  toolCallId?: string;
  toolName?: string;
  delta: string;
  coalescedCount: number;
  occurredAt: number;
}

interface QueuedItem {
  frame: LiveStreamFrame;
  mergeKey: string;
  threadId: string;
}

interface PendingGap {
  droppedFrames: number;
  runId?: string;
}

function byteLen(text: string): number {
  return Buffer.byteLength(text, 'utf8');
}

function estimateFrameBytes(frame: LiveStreamFrame): number {
  if (frame.kind === 'message_delta' || frame.kind === 'tool_progress') return byteLen(frame.delta) + 160;
  return 160;
}

/**
 * In-memory live-only delta broadcaster (never writes to SQLite `events` table).
 * - Coalesces deltas arriving within a short window (default 35ms) per stream key.
 * - Merges with the tail item still waiting in each subscriber's queue (lagging readers get contiguous text).
 * - Per-subscriber bounded queues; overflow drops oldest frames and emits a `gap` control frame so clients
 *   can re-pull a snapshot via events.subscribe / readMessages instead of silently rendering broken text.
 */
export class LiveStreamHub {
  private readonly windowMs: number;
  private readonly maxBufferedFrames: number;
  private readonly maxBufferedBytes: number;
  private readonly now: () => number;

  private readonly pendingDeltas = new Map<string, PendingDelta>();
  private readonly subscribers = new Map<number, LiveSubscription>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private nextSubId = 1;
  private closedFlag = false;

  constructor(opts: LiveStreamHubOptions = {}) {
    this.windowMs = opts.windowMs ?? 35;
    this.maxBufferedFrames = opts.maxBufferedFrames ?? 256;
    this.maxBufferedBytes = opts.maxBufferedBytes ?? 256 * 1024;
    this.now = opts.now ?? Date.now;
  }

  get activeCount(): number {
    return this.subscribers.size;
  }

  get pendingDeltaKeys(): number {
    return this.pendingDeltas.size;
  }

  subscribe(filter: LiveStreamFilter = {}): LiveSubscription {
    if (this.closedFlag) {
      const dead = new LiveSubscription(
        filter,
        this.maxBufferedFrames,
        this.maxBufferedBytes,
        () => {},
        this.now,
      );
      dead.close();
      return dead;
    }
    const id = this.nextSubId++;
    const sub = new LiveSubscription(
      filter,
      this.maxBufferedFrames,
      this.maxBufferedBytes,
      () => {
        this.subscribers.delete(id);
      },
      this.now,
    );
    this.subscribers.set(id, sub);
    return sub;
  }

  offer(binding: { bindingId: string; taskId: string; runId: string; threadId: string }, ev: RuntimeEvent): void {
    if (this.closedFlag) return;
    if (ev.type !== 'message_delta' && ev.type !== 'tool_progress') return;

    let mergeKey: string;
    const entry: PendingDelta = {
      mergeKey: '',
      bindingId: binding.bindingId,
      taskId: binding.taskId,
      threadId: binding.threadId,
      frameKind: 'message_delta',
      delta: '',
      coalescedCount: 0,
      occurredAt: this.now(),
    };

    if (ev.type === 'message_delta') {
      const d = ev as unknown as { messageId: string; contentIndex: number; channel: 'text' | 'thinking'; delta: string };
      if (!d.delta) return;
      mergeKey = `m|${binding.bindingId}|${d.messageId}|${d.contentIndex}|${d.channel}`;
      entry.frameKind = 'message_delta';
      entry.messageId = d.messageId;
      entry.contentIndex = d.contentIndex;
      entry.channel = d.channel;
      entry.delta = d.delta;
    } else {
      const t = ev as unknown as { toolCallId: string; toolName?: string; outputDelta?: string; progress?: unknown };
      const text = typeof t.outputDelta === 'string' && t.outputDelta.length > 0
        ? t.outputDelta
        : t.progress !== undefined
          ? JSON.stringify(t.progress)
          : '';
      if (!text) return;
      mergeKey = `t|${binding.bindingId}|${t.toolCallId}`;
      entry.frameKind = 'tool_progress';
      entry.toolCallId = t.toolCallId;
      if (t.toolName !== undefined) entry.toolName = t.toolName;
      entry.delta = text;
    }
    entry.mergeKey = mergeKey;

    const prev = this.pendingDeltas.get(mergeKey);
    if (prev) {
      prev.delta += entry.delta;
      prev.coalescedCount += 1;
      prev.occurredAt = entry.occurredAt;
      // Bound per-window accumulator so a single burst cannot grow memory unbounded between ticks.
      if (prev.delta.length > 256 * 1024) this.flushKey(mergeKey);
    } else {
      entry.coalescedCount = 1;
      this.pendingDeltas.set(mergeKey, entry);
      this.ensureTimer();
    }
  }

  private ensureTimer(): void {
    if (this.timer || this.closedFlag || this.pendingDeltas.size === 0) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      this.flush();
    }, this.windowMs);
    this.timer.unref?.();
  }

  private flushKey(mergeKey: string): void {
    const entry = this.pendingDeltas.get(mergeKey);
    if (!entry) return;
    this.pendingDeltas.delete(mergeKey);
    this.dispatchEntry(entry);
  }

  flushBinding(bindingId: string): void {
    for (const [key, entry] of this.pendingDeltas) {
      if (entry.bindingId === bindingId) this.flushKey(key);
    }
    if (this.pendingDeltas.size === 0 && this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
  }

  flush(): void {
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    if (this.pendingDeltas.size === 0) return;
    const entries = [...this.pendingDeltas.values()];
    this.pendingDeltas.clear();
    for (const entry of entries) this.dispatchEntry(entry);
  }

  private dispatchEntry(entry: PendingDelta): void {
    let frame: LiveStreamFrame;
    if (entry.frameKind === 'message_delta') {
      frame = {
        kind: 'message_delta',
        bindingId: entry.bindingId,
        occurredAt: entry.occurredAt,
        ...(entry.runId !== undefined ? { runId: entry.runId } : {}),
        messageId: entry.messageId!,
        contentIndex: entry.contentIndex!,
        channel: entry.channel!,
        delta: entry.delta,
        coalescedCount: entry.coalescedCount,
      };
    } else {
      frame = {
        kind: 'tool_progress',
        bindingId: entry.bindingId,
        occurredAt: entry.occurredAt,
        ...(entry.runId !== undefined ? { runId: entry.runId } : {}),
        toolCallId: entry.toolCallId!,
        ...(entry.toolName !== undefined ? { toolName: entry.toolName } : {}),
        delta: entry.delta,
        coalescedCount: entry.coalescedCount,
      };
    }

    for (const sub of this.subscribers.values()) {
      if (sub.matches(frame.bindingId, entry.taskId, frame.runId, entry.threadId)) {
        sub.push(frame, entry.mergeKey, entry.threadId);
      }
    }
  }

  closeAll(): void {
    this.closedFlag = true;
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    this.pendingDeltas.clear();
    for (const sub of this.subscribers.values()) sub.close();
    this.subscribers.clear();
  }
}

class LiveSubscription implements AsyncIterable<LiveStreamFrame> {
  private readonly filter: LiveStreamFilter;
  private readonly maxBufferedFrames: number;
  private readonly maxBufferedBytes: number;
  private readonly onDispose: () => void;
  private readonly now: () => number;

  private items: QueuedItem[] = [];
  private byteCount = 0;
  private readonly gaps = new Map<string, PendingGap>();
  private wakeResolve: (() => void) | null = null;
  private closedFlag = false;
  private disposedFlag = false;

  constructor(
    filter: LiveStreamFilter,
    maxBufferedFrames: number,
    maxBufferedBytes: number,
    onDispose: () => void,
    now: () => number,
  ) {
    this.filter = filter;
    this.maxBufferedFrames = maxBufferedFrames;
    this.maxBufferedBytes = maxBufferedBytes;
    this.onDispose = onDispose;
    this.now = now;
  }

  get bufferedCount(): number {
    return this.items.length;
  }

  get bufferedBytes(): number {
    return this.byteCount;
  }

  get disposed(): boolean {
    return this.disposedFlag;
  }

  matches(bindingId: string, taskId: string, runId: string | undefined, threadId: string): boolean {
    if (this.disposedFlag || this.closedFlag) return false;
    if (this.filter.bindingId && this.filter.bindingId !== bindingId) return false;
    if (this.filter.taskId && this.filter.taskId !== taskId) return false;
    if (this.filter.runId && this.filter.runId !== runId) return false;
    if (this.filter.threadId && this.filter.threadId !== threadId) return false;
    return true;
  }

  push(frame: LiveStreamFrame, mergeKey: string, threadId: string): void {
    if (this.disposedFlag || this.closedFlag) return;
    if (mergeKey && this.items.length > 0) {
      const tail = this.items[this.items.length - 1]!;
      if (tail.mergeKey === mergeKey && tail.frame.kind === frame.kind) {
        const merged: LiveStreamFrame = frame.kind === 'message_delta' && tail.frame.kind === 'message_delta'
          ? { ...tail.frame, delta: tail.frame.delta + frame.delta, coalescedCount: tail.frame.coalescedCount + frame.coalescedCount, occurredAt: frame.occurredAt }
          : frame.kind === 'tool_progress' && tail.frame.kind === 'tool_progress'
            ? { ...tail.frame, delta: tail.frame.delta + frame.delta, coalescedCount: tail.frame.coalescedCount + frame.coalescedCount, occurredAt: frame.occurredAt, ...(frame.toolName !== undefined ? { toolName: frame.toolName } : {}) }
            : frame;
        this.byteCount = this.byteCount - estimateFrameBytes(tail.frame) + estimateFrameBytes(merged);
        this.items[this.items.length - 1] = { frame: merged, mergeKey, threadId };
        this.enforceBounds();
        this.wake();
        return;
      }
    }

    this.items.push({ frame, mergeKey, threadId });
    this.byteCount += estimateFrameBytes(frame);
    this.enforceBounds();
    this.wake();
  }

  private enforceBounds(): void {
    while (
      this.items.length > 0 &&
      (this.items.length > this.maxBufferedFrames || this.byteCount > this.maxBufferedBytes)
    ) {
      const dropped = this.items.shift()!;
      this.byteCount = Math.max(0, this.byteCount - estimateFrameBytes(dropped.frame));
      const bid = dropped.frame.bindingId;
      const prev = this.gaps.get(bid);
      if (prev) {
        prev.droppedFrames += 1;
      } else {
        const rid = dropped.frame.runId;
        this.gaps.set(bid, { droppedFrames: 1, ...(rid !== undefined ? { runId: rid } : {}) });
      }
    }
  }

  close(): void {
    if (this.disposedFlag) return;
    this.closedFlag = true;
    this.wake();
    if (this.items.length === 0 && this.gaps.size === 0) this.dispose();
  }

  dispose(): void {
    if (this.disposedFlag) return;
    this.disposedFlag = true;
    this.items = [];
    this.byteCount = 0;
    this.gaps.clear();
    this.wake();
    this.onDispose();
  }

  private wake(): void {
    const r = this.wakeResolve;
    this.wakeResolve = null;
    if (r) r();
  }

  async next(): Promise<IteratorResult<LiveStreamFrame>> {
    for (;;) {
      if (this.gaps.size > 0) {
        const firstKey = this.gaps.keys().next().value!;
        const g = this.gaps.get(firstKey)!;
        this.gaps.delete(firstKey);
        const gap: LiveStreamFrame = {
          kind: 'gap',
          bindingId: firstKey,
          occurredAt: this.now(),
          ...(g.runId !== undefined ? { runId: g.runId } : {}),
          reason: 'subscriber_backpressure_dropped_deltas',
          droppedFrames: g.droppedFrames,
        };
        return { done: false, value: gap };
      }
      if (this.items.length > 0) {
        const head = this.items.shift()!;
        this.byteCount = Math.max(0, this.byteCount - estimateFrameBytes(head.frame));
        return { done: false, value: head.frame };
      }
      if (this.disposedFlag || this.closedFlag) {
        if (!this.disposedFlag) this.dispose();
        return { done: true, value: undefined };
      }
      await new Promise<void>((resolve) => {
        this.wakeResolve = resolve;
      });
    }
  }

  async return(): Promise<IteratorResult<LiveStreamFrame>> {
    this.dispose();
    return { done: true, value: undefined };
  }

  [Symbol.asyncIterator](): AsyncIterator<LiveStreamFrame> {
    return {
      next: () => this.next(),
      return: async () => {
        this.dispose();
        return { done: true, value: undefined };
      },
    };
  }
}
