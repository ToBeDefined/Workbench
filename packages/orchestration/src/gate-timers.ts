import type { Clock } from '@wb/contracts/clock';
import { systemClock } from '@wb/contracts/clock';

export interface GateTimerSchedulerOptions {
  clock?: Clock;
  expireDue: (now: number) => Promise<number> | number;
  getNextExpiryAt?: () => number | null;
  maxSleepMs?: number;
  onError?: (err: unknown) => void;
  setTimer?: (cb: () => void, ms: number) => unknown;
  clearTimer?: (handle: unknown) => void;
}

const MAX_TIMEOUT_CHUNK_MS = 2_147_000_000;

export class GateTimerScheduler {
  private readonly clock: Clock;
  private readonly expireDue: (now: number) => Promise<number> | number;
  private readonly getNextExpiryAt?: (() => number | null) | undefined;
  private readonly maxSleepMs: number;
  private readonly onError: ((err: unknown) => void) | undefined;
  private readonly setTimer: (cb: () => void, ms: number) => unknown;
  private readonly clearTimer: (handle: unknown) => void;

  private handle: unknown = null;
  private started = false;
  private disposed = false;
  private running = false;
  private dirty = false;
  private loopPromise: Promise<void> | null = null;

  constructor(options: GateTimerSchedulerOptions) {
    this.clock = options.clock ?? systemClock;
    this.expireDue = options.expireDue;
    this.getNextExpiryAt = options.getNextExpiryAt;
    this.maxSleepMs = options.maxSleepMs ?? 30_000;
    this.onError = options.onError;
    this.setTimer =
      options.setTimer ??
      ((cb, ms) => {
        const h = setTimeout(cb, ms);
        h.unref();
        return h;
      });
    this.clearTimer =
      options.clearTimer ??
      ((h) => {
        clearTimeout(h as NodeJS.Timeout);
      });
  }

  now(): number {
    return this.clock.now();
  }

  nextExpiryAt(): number | null {
    return this.getNextExpiryAt ? this.getNextExpiryAt() : null;
  }

  nextRemainingMs(): number | null {
    const next = this.nextExpiryAt();
    if (next === null || next === undefined) return null;
    return next - this.clock.now();
  }

  start(): void {
    if (this.disposed || this.started) return;
    this.started = true;
    this.scheduleNext(0);
  }

  kick(): void {
    if (this.disposed || !this.started) return;
    if (this.running) {
      this.dirty = true;
      return;
    }
    this.scheduleNext(this.computeDelayMs());
  }

  refresh(): void {
    this.kick();
  }

  private computeDelayMs(): number {
    const next = this.nextExpiryAt();
    if (next === null || next === undefined) {
      return Math.min(this.maxSleepMs, MAX_TIMEOUT_CHUNK_MS);
    }
    const remaining = next - this.clock.now();
    return Math.max(0, Math.min(remaining, this.maxSleepMs, MAX_TIMEOUT_CHUNK_MS));
  }

  private scheduleNext(delayMs: number): void {
    if (this.disposed) return;
    if (this.handle !== null) {
      this.clearTimer(this.handle);
      this.handle = null;
    }
    const ms = Math.max(0, Math.min(delayMs, MAX_TIMEOUT_CHUNK_MS));
    this.handle = this.setTimer(() => {
      this.handle = null;
      void this.runTick();
    }, ms);
  }

  async runOnce(now?: number): Promise<number> {
    const t = now ?? this.clock.now();
    const n = await this.expireDue(t);
    if (!this.disposed && this.started) this.kick();
    return n;
  }

  private runTick(): Promise<void> {
    if (this.loopPromise) {
      this.dirty = true;
      return this.loopPromise;
    }
    this.loopPromise = this.runTickInner().finally(() => {
      this.loopPromise = null;
    });
    return this.loopPromise;
  }

  private async runTickInner(): Promise<void> {
    this.running = true;
    try {
      do {
        this.dirty = false;
        try {
          await this.expireDue(this.clock.now());
        } catch (err) {
          this.onError?.(err);
        }
      } while (this.dirty && !this.disposed);
    } finally {
      this.running = false;
      if (!this.disposed && this.started) {
        this.scheduleNext(this.computeDelayMs());
      }
    }
  }

  dispose(): void {
    this.disposed = true;
    this.started = false;
    this.dirty = false;
    if (this.handle !== null) {
      this.clearTimer(this.handle);
      this.handle = null;
    }
  }

  close(): void {
    this.dispose();
  }
}
