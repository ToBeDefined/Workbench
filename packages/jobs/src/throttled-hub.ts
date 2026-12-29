export type ThrottledStreamKind = 'stdout' | 'stderr' | 'combined';

export interface ThrottledOutputBatch {
  jobId: string;
  stream: ThrottledStreamKind;
  text: string;
  gap: boolean;
  droppedBatches: number;
  droppedBytes: number;
  timestamp: number;
  final: boolean;
}

export type ThrottledOutputListener = (batch: ThrottledOutputBatch) => void | Promise<void>;

export interface ThrottledOutputHubOptions {
  throttleMs?: number;
  windowMs?: number;
  maxCoalesceBytes?: number;
  maxSubscriberPendingBytes?: number;
  now?: () => number;
}

interface HubSubscriber {
  id: string;
  listener: ThrottledOutputListener;
  pending: ThrottledOutputBatch[];
  pendingBytes: number;
  droppedBytes: number;
  droppedBatches: number;
  busy: boolean;
  closed: boolean;
  needsGap: boolean;
}

interface HubJobState {
  jobId: string;
  chunks: string[];
  pendingBytes: number;
  droppedBytes: number;
  lastStream: ThrottledStreamKind;
  timer: NodeJS.Timeout | null;
  completed: boolean;
  subscribers: Map<string, HubSubscriber>;
}

const DEFAULT_MAX_COALESCE_BYTES = 64 * 1024;
const DEFAULT_MAX_SUB_PENDING_BYTES = 64 * 1024;

export class ThrottledOutputHub {
  private readonly jobs = new Map<string, HubJobState>();
  private readonly throttleMs: number;
  private readonly maxCoalesceBytes: number;
  private readonly maxSubscriberPendingBytes: number;
  private readonly now: () => number;
  private subSeq = 0;
  private disposed = false;

  constructor(opts: ThrottledOutputHubOptions = {}) {
    this.throttleMs = Math.max(1, opts.throttleMs ?? opts.windowMs ?? 40);
    this.maxCoalesceBytes = Math.max(1024, opts.maxCoalesceBytes ?? DEFAULT_MAX_COALESCE_BYTES);
    this.maxSubscriberPendingBytes = Math.max(256, opts.maxSubscriberPendingBytes ?? DEFAULT_MAX_SUB_PENDING_BYTES);
    this.now = opts.now ?? Date.now;
  }

  subscriberCount(jobId: string): number {
    return this.jobs.get(jobId)?.subscribers.size ?? 0;
  }

  metrics(jobId: string): { subscribers: number; coalescedBytes: number; droppedBytes: number } {
    const s = this.jobs.get(jobId);
    if (!s) return { subscribers: 0, coalescedBytes: 0, droppedBytes: 0 };
    let subDropped = 0;
    for (const sub of s.subscribers.values()) subDropped += sub.droppedBytes;
    return { subscribers: s.subscribers.size, coalescedBytes: s.pendingBytes, droppedBytes: s.droppedBytes + subDropped };
  }

  private ensureJob(jobId: string): HubJobState {
    let s = this.jobs.get(jobId);
    if (!s) {
      s = {
        jobId,
        chunks: [],
        pendingBytes: 0,
        droppedBytes: 0,
        lastStream: 'stdout',
        timer: null,
        completed: false,
        subscribers: new Map(),
      };
      this.jobs.set(jobId, s);
    }
    return s;
  }

  subscribe(jobId: string, listener: ThrottledOutputListener): () => void {
    if (this.disposed) throw new Error('ThrottledOutputHub is disposed');
    const s = this.ensureJob(jobId);
    const id = `ths_${++this.subSeq}`;
    s.subscribers.set(id, {
      id,
      listener,
      pending: [],
      pendingBytes: 0,
      droppedBytes: 0,
      droppedBatches: 0,
      busy: false,
      closed: false,
      needsGap: false,
    });
    return () => {
      const cur = this.jobs.get(jobId);
      const slot = cur?.subscribers.get(id);
      if (slot) {
        slot.closed = true;
        slot.pending = [];
        slot.pendingBytes = 0;
      }
      cur?.subscribers.delete(id);
      if (cur && cur.subscribers.size === 0 && cur.completed) this.jobs.delete(jobId);
    };
  }

  publish(jobId: string, chunk: string | Uint8Array, stream: ThrottledStreamKind = 'combined'): void {
    if (this.disposed || chunk === null || chunk === undefined) return;
    const text = typeof chunk === 'string' ? chunk : Buffer.from(chunk).toString('utf8');
    if (text.length === 0) return;
    const s = this.ensureJob(jobId);
    s.lastStream = stream === 'combined' ? s.lastStream : stream;
    s.chunks.push(text);
    s.pendingBytes += Buffer.byteLength(text, 'utf8');

    if (s.pendingBytes > this.maxCoalesceBytes) {
      while (s.chunks.length > 1 && s.pendingBytes > this.maxCoalesceBytes) {
        const removed = s.chunks.shift()!;
        const b = Buffer.byteLength(removed, 'utf8');
        s.pendingBytes -= b;
        s.droppedBytes += b;
      }
      if (s.pendingBytes > this.maxCoalesceBytes && s.chunks.length === 1) {
        const only = Buffer.from(s.chunks[0], 'utf8');
        const keep = only.subarray(only.length - this.maxCoalesceBytes);
        const dropped = only.length - keep.length;
        s.chunks[0] = keep.toString('utf8');
        s.pendingBytes = keep.length;
        s.droppedBytes += dropped;
      }
    }

    if (s.timer === null && !s.completed) {
      s.timer = setTimeout(() => {
        s.timer = null;
        this.flushNow(jobId, false);
      }, this.throttleMs);
      s.timer.unref?.();
    }
  }

  private buildBatch(s: HubJobState, final: boolean): ThrottledOutputBatch | null {
    if (s.pendingBytes === 0 && !final) return null;
    const text = s.chunks.join('');
    const droppedBytes = s.droppedBytes;
    s.chunks = [];
    s.pendingBytes = 0;
    s.droppedBytes = 0;
    return {
      jobId: s.jobId,
      stream: s.lastStream,
      text,
      gap: droppedBytes > 0,
      droppedBatches: 0,
      droppedBytes,
      timestamp: this.now(),
      final,
    };
  }

  private deliverToSubscriber(s: HubJobState, slot: HubSubscriber, batch: ThrottledOutputBatch): void {
    if (slot.closed) return;
    const bBytes = Buffer.byteLength(batch.text, 'utf8');
    if (slot.busy) {
      slot.pending.push(batch);
      slot.pendingBytes += bBytes;
      while (slot.pending.length > 1 && slot.pendingBytes > this.maxSubscriberPendingBytes) {
        const droppedBatch = slot.pending.shift()!;
        const db = Buffer.byteLength(droppedBatch.text, 'utf8');
        slot.pendingBytes -= db;
        slot.droppedBytes += db + droppedBatch.droppedBytes;
        slot.droppedBatches += 1;
        slot.needsGap = true;
      }
      if (slot.pendingBytes > this.maxSubscriberPendingBytes && slot.pending.length === 1) {
        const p = slot.pending[0];
        const buf = Buffer.from(p.text, 'utf8');
        const keep = buf.subarray(buf.length - this.maxSubscriberPendingBytes);
        const extraDropped = buf.length - keep.length;
        slot.pendingBytes -= extraDropped;
        slot.droppedBytes += extraDropped;
        slot.needsGap = true;
        slot.pending[0] = { ...p, text: keep.toString('utf8'), droppedBytes: p.droppedBytes + extraDropped, gap: true };
      }
      return;
    }

    const out: ThrottledOutputBatch = {
      ...batch,
      gap: batch.gap || slot.needsGap,
      droppedBytes: batch.droppedBytes + (slot.needsGap ? slot.droppedBytes : 0),
      droppedBatches: slot.needsGap ? slot.droppedBatches : batch.droppedBatches,
    };
    slot.needsGap = false;
    slot.droppedBytes = 0;
    slot.droppedBatches = 0;
    slot.busy = true;
    void Promise.resolve()
      .then(() => slot.listener(out))
      .catch(() => {})
      .finally(() => {
        slot.busy = false;
        const next = slot.pending.shift();
        if (next) {
          slot.pendingBytes -= Buffer.byteLength(next.text, 'utf8');
          this.deliverToSubscriber(s, slot, next);
        }
      });
  }

  flushNow(jobId: string, final = false): void {
    const s = this.jobs.get(jobId);
    if (!s) return;
    if (s.timer !== null) {
      clearTimeout(s.timer);
      s.timer = null;
    }
    const batch = this.buildBatch(s, final);
    if (!batch) return;
    for (const slot of s.subscribers.values()) {
      if (!slot.closed) this.deliverToSubscriber(s, slot, batch);
    }
  }

  async complete(jobId: string): Promise<void> {
    const s = this.jobs.get(jobId);
    if (!s) return;
    s.completed = true;
    this.flushNow(jobId, true);
    this.jobs.delete(jobId);
  }

  dispose(): void {
    this.disposed = true;
    for (const [jobId] of this.jobs) {
      const s = this.jobs.get(jobId);
      if (s?.timer) clearTimeout(s.timer);
      this.jobs.delete(jobId);
    }
  }
}
