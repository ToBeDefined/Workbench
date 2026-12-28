export type OutputStreamKind = 'stdout' | 'stderr' | 'combined';

export interface JobOutputBatch {
  jobId: string;
  stream: OutputStreamKind;
  text: string;
  gap: boolean;
  droppedBatches: number;
  droppedBytes: number;
  timestamp: number;
  final: boolean;
}

export type OutputListener = (batch: JobOutputBatch) => void | Promise<void>;

interface SubscriberSlot {
  id: string;
  listener: OutputListener;
  queue: JobOutputBatch[];
  busy: boolean;
  closed: boolean;
  droppedBatches: number;
  droppedBytes: number;
  needsGapReport: boolean;
}

interface JobHubState {
  jobId: string;
  subscribers: Map<string, SubscriberSlot>;
  pendingText: string;
  pendingStream: OutputStreamKind;
  pendingBytes: number;
  flushTimer: ReturnType<typeof setTimeout> | null;
  completed: boolean;
}

export interface OutputHubOptions {
  flushIntervalMs?: number;
  maxQueuedBatchesPerSubscriber?: number;
  now?: () => number;
}

export class CommandOutputHub {
  private readonly jobs = new Map<string, JobHubState>();
  private readonly flushIntervalMs: number;
  private readonly maxQueue: number;
  private readonly now: () => number;
  private subSeq = 0;

  constructor(opts: OutputHubOptions = {}) {
    this.flushIntervalMs = opts.flushIntervalMs ?? 40;
    this.maxQueue = Math.max(1, opts.maxQueuedBatchesPerSubscriber ?? 4);
    this.now = opts.now ?? Date.now;
  }

  subscriberCount(jobId: string): number {
    return this.jobs.get(jobId)?.subscribers.size ?? 0;
  }

  metrics(jobId: string): { subscribers: number; coalescedBytes: number } {
    const s = this.jobs.get(jobId);
    return { subscribers: s ? s.subscribers.size : 0, coalescedBytes: s ? s.pendingBytes : 0 };
  }

  private ensureJob(jobId: string): JobHubState {
    let s = this.jobs.get(jobId);
    if (!s) {
      s = { jobId, subscribers: new Map(), pendingText: '', pendingStream: 'combined', pendingBytes: 0, flushTimer: null, completed: false };
      this.jobs.set(jobId, s);
    }
    return s;
  }

  subscribe(jobId: string, listener: OutputListener): () => void {
    const s = this.ensureJob(jobId);
    const id = `sub_${++this.subSeq}`;
    const slot: SubscriberSlot = {
      id,
      listener,
      queue: [],
      busy: false,
      closed: false,
      droppedBatches: 0,
      droppedBytes: 0,
      needsGapReport: false,
    };
    s.subscribers.set(id, slot);

    return () => {
      slot.closed = true;
      slot.queue.length = 0;
      s.subscribers.delete(id);
      if (s.subscribers.size === 0 && s.flushTimer) {
        clearTimeout(s.flushTimer);
        s.flushTimer = null;
        s.pendingText = '';
        s.pendingBytes = 0;
      }
    };
  }

  publish(jobId: string, chunk: string | Buffer, stream: OutputStreamKind = 'stdout'): void {
    const s = this.jobs.get(jobId);
    if (!s || s.subscribers.size === 0 || s.completed) return;

    const text = typeof chunk === 'string' ? chunk : chunk.toString('utf8');
    if (!text) return;

    if (s.pendingBytes > 0 && s.pendingStream !== stream && stream !== s.pendingStream) {
      this.flushNow(jobId, false);
    }
    if (s.pendingText.length === 0) s.pendingStream = stream;
    s.pendingText += text;
    s.pendingBytes += text.length;

    if (!s.flushTimer) {
      s.flushTimer = setTimeout(() => {
        this.flushNow(jobId, false);
      }, this.flushIntervalMs);
    }
  }

  flushNow(jobId: string, final: boolean): void {
    const s = this.jobs.get(jobId);
    if (!s) return;
    if (s.flushTimer) {
      clearTimeout(s.flushTimer);
      s.flushTimer = null;
    }

    const text = s.pendingText;
    const streamKind = s.pendingStream;
    s.pendingText = '';
    s.pendingBytes = 0;

    if (final) s.completed = true;

    if (s.subscribers.size === 0) {
      this.jobs.delete(jobId);
      return;
    }

    for (const slot of [...s.subscribers.values()]) {
      if (slot.closed) continue;
      if (text.length > 0) {
        this.enqueueBatchForSlot(slot, {
          jobId,
          stream: streamKind,
          text,
          gap: false,
          droppedBatches: 0,
          droppedBytes: 0,
          timestamp: this.now(),
          final: false,
        });
      }
      if (final) {
        this.enqueueBatchForSlot(slot, {
          jobId,
          stream: 'combined',
          text: '',
          gap: false,
          droppedBatches: 0,
          droppedBytes: 0,
          timestamp: this.now(),
          final: true,
        });
      }
    }
  }

  async complete(jobId: string): Promise<void> {
    this.flushNow(jobId, true);
    const deadline = Date.now() + 5000;
    while (Date.now() < deadline) {
      const s = this.jobs.get(jobId);
      if (!s) return;
      const anyPending = [...s.subscribers.values()].some((slot) => !slot.closed && (slot.busy || slot.queue.length > 0));
      if (!anyPending) break;
      await new Promise((r) => setTimeout(r, 5));
    }
    const s = this.jobs.get(jobId);
    if (s) {
      for (const slot of s.subscribers.values()) {
        slot.closed = true;
        slot.queue.length = 0;
      }
      this.jobs.delete(jobId);
    }
  }

  private enqueueBatchForSlot(slot: SubscriberSlot, batch: JobOutputBatch): void {
    if (slot.closed) return;
    if (slot.busy) {
      if (slot.queue.length >= this.maxQueue) {
        const dropped = slot.queue.shift()!;
        if (!dropped.final) {
          slot.droppedBatches++;
          slot.droppedBytes += dropped.text.length;
          slot.needsGapReport = true;
        }
      }
      slot.queue.push(batch);
      return;
    }
    this.startDelivery(slot, batch);
  }

  private startDelivery(slot: SubscriberSlot, batch: JobOutputBatch): void {
    if (slot.closed) return;
    const merged: JobOutputBatch = slot.needsGapReport
      ? {
          ...batch,
          gap: true,
          droppedBatches: slot.droppedBatches,
          droppedBytes: slot.droppedBytes,
        }
      : batch;
    slot.needsGapReport = false;
    slot.droppedBatches = 0;
    slot.droppedBytes = 0;

    slot.busy = true;
    let res: void | Promise<void>;
    try {
      res = slot.listener(merged);
    } catch {
      slot.busy = false;
      this.drainSlotQueue(slot);
      return;
    }

    if (res && typeof (res as Promise<void>).then === 'function') {
      Promise.resolve(res)
        .catch(() => {})
        .finally(() => {
          slot.busy = false;
          this.drainSlotQueue(slot);
        });
    } else {
      slot.busy = false;
      this.drainSlotQueue(slot);
    }
  }

  private drainSlotQueue(slot: SubscriberSlot): void {
    if (slot.closed) return;
    const next = slot.queue.shift();
    if (next) this.startDelivery(slot, next);
  }
}
