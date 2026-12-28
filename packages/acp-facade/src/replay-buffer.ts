export interface ReplayBufferOptions {
  maxItems?: number;
  maxBytes?: number;
  sizeEstimator?: (item: unknown) => number;
}

export type ReplayBufferMode = 'idle' | 'buffering' | 'live';

const DEFAULT_MAX_ITEMS = 5000;
const DEFAULT_MAX_BYTES = 16 * 1024 * 1024;

export function estimateJsonBytes(item: unknown): number {
  try {
    return Buffer.byteLength(JSON.stringify(item) ?? '', 'utf8');
  } catch {
    return 1024;
  }
}

export class ReplayBuffer<T = unknown> {
  readonly maxItems: number;
  readonly maxBytes: number;
  private readonly estimate: (item: unknown) => number;
  private items: T[] = [];
  private byteCount = 0;
  private modeValue: ReplayBufferMode = 'idle';
  private overflowedFlag = false;
  private droppedCount = 0;
  private liveSink: ((item: T) => void) | null = null;

  constructor(options: ReplayBufferOptions = {}) {
    this.maxItems = Math.max(1, options.maxItems ?? DEFAULT_MAX_ITEMS);
    this.maxBytes = Math.max(1024, options.maxBytes ?? DEFAULT_MAX_BYTES);
    this.estimate = options.sizeEstimator ?? estimateJsonBytes;
  }

  get mode(): ReplayBufferMode {
    return this.modeValue;
  }

  get size(): number {
    return this.items.length;
  }

  get bytes(): number {
    return this.byteCount;
  }

  get overflowed(): boolean {
    return this.overflowedFlag;
  }

  get dropped(): number {
    return this.droppedCount;
  }

  startBuffering(): void {
    this.items = [];
    this.byteCount = 0;
    this.overflowedFlag = false;
    this.droppedCount = 0;
    this.liveSink = null;
    this.modeValue = 'buffering';
  }

  push(item: T, sizeBytes?: number): boolean {
    if (this.modeValue !== 'buffering') return false;
    const size = sizeBytes ?? this.estimate(item);
    if (this.items.length + 1 > this.maxItems || this.byteCount + size > this.maxBytes) {
      this.overflowedFlag = true;
      this.droppedCount += 1;
      return false;
    }
    this.items.push(item);
    this.byteCount += size;
    return true;
  }

  pushOrDeliver(item: T, sizeBytes?: number): { deliveredLive: boolean; accepted: boolean } {
    if (this.modeValue === 'live') {
      if (this.liveSink) this.liveSink(item);
      return { deliveredLive: true, accepted: true };
    }
    if (this.modeValue === 'buffering') {
      return { deliveredLive: false, accepted: this.push(item, sizeBytes) };
    }
    return { deliveredLive: false, accepted: false };
  }

  switchToLive(onLive?: (item: T) => void): T[] {
    this.modeValue = 'live';
    this.liveSink = onLive ?? null;
    const out = this.items.splice(0);
    this.byteCount = 0;
    return out;
  }

  snapshotBuffered(): readonly T[] {
    return this.items;
  }

  clear(): void {
    this.items = [];
    this.byteCount = 0;
    this.overflowedFlag = false;
    this.droppedCount = 0;
  }

  stats(): { mode: ReplayBufferMode; size: number; bytes: number; overflowed: boolean; dropped: number } {
    return { mode: this.modeValue, size: this.items.length, bytes: this.byteCount, overflowed: this.overflowedFlag, dropped: this.droppedCount };
  }

  dispose(): void {
    this.liveSink = null;
    this.clear();
    this.modeValue = 'idle';
  }
}
