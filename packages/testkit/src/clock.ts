import type { Clock } from '@wb/contracts/clock';

export interface TimerPort {
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

interface TimerEntry {
  id: number;
  seq: number;
  dueAt: number;
  fn: () => void;
}

const DEFAULT_BASE_MS = 1_700_000_000_000;
const MAX_FIRES_PER_DRAIN = 100_000;

/**
 * Deterministic manually-advanced FakeClock implementing Clock + TimerPort.
 * Timers due at the same ms fire in FIFO insertion order (seq tie-break). Callbacks run with
 * clock.now() equal to their scheduled dueAt; timers scheduled during callbacks at 0ms fire in the same drain.
 */
export class FakeClock implements Clock, TimerPort {
  private currentMs: number;
  private readonly timers = new Map<number, TimerEntry>();
  private nextId = 1;
  private seqCounter = 0;

  constructor(startMs: number = DEFAULT_BASE_MS) {
    if (!Number.isFinite(startMs)) throw new Error('FakeClock startMs must be finite');
    this.currentMs = Math.trunc(startMs);
  }

  now(): number {
    return this.currentMs;
  }

  setTimeout(fn: () => void, ms: number): number {
    if (typeof fn !== 'function') throw new Error('FakeClock.setTimeout requires a function');
    if (!Number.isFinite(ms)) throw new Error('FakeClock.setTimeout ms must be finite');
    const id = this.nextId++;
    const entry: TimerEntry = {
      id,
      seq: this.seqCounter++,
      dueAt: this.currentMs + Math.max(0, ms),
      fn,
    };
    this.timers.set(id, entry);
    return id;
  }

  clearTimeout(handle: unknown): void {
    if (typeof handle === 'number') this.timers.delete(handle);
    else if (handle && typeof handle === 'object' && 'id' in handle && typeof (handle as { id?: unknown }).id === 'number') {
      this.timers.delete((handle as { id: number }).id);
    }
  }

  private fireNextBeforeOrAt(targetMs: number): boolean {
    let best: TimerEntry | undefined;
    for (const t of this.timers.values()) {
      if (t.dueAt > targetMs) continue;
      if (!best || t.dueAt < best.dueAt || (t.dueAt === best.dueAt && t.seq < best.seq)) best = t;
    }
    if (!best) return false;
    this.timers.delete(best.id);
    if (best.dueAt > this.currentMs) this.currentMs = best.dueAt;
    best.fn();
    return true;
  }

  /** Advances clock by ms, firing all due timers in deterministic chronological + insertion order. */
  advance(ms: number): void {
    if (!Number.isFinite(ms) || ms < 0) throw new Error(`FakeClock.advance requires non-negative finite ms, got ${ms}`);
    this.advanceTo(this.currentMs + ms);
  }

  /** Advances to absolute target timestamp firing all timers due <= target. */
  advanceTo(targetMs: number): void {
    if (!Number.isFinite(targetMs) || targetMs < this.currentMs) {
      throw new Error(`FakeClock.advanceTo target ${targetMs} must be >= current ${this.currentMs}`);
    }
    let fired = 0;
    while (this.fireNextBeforeOrAt(targetMs)) {
      fired += 1;
      if (fired > MAX_FIRES_PER_DRAIN) {
        throw new Error(`FakeClock exceeded ${MAX_FIRES_PER_DRAIN} timer firings in one advance (runaway 0ms timer loop?)`);
      }
    }
    this.currentMs = targetMs;
  }

  set(absoluteMs: number): void {
    if (absoluteMs < this.currentMs) throw new Error('FakeClock.set cannot move clock backwards (use advanceTo forward)');
    this.advanceTo(absoluteMs);
  }

  /** Fires every pending timer regardless of due time until queue is empty (or maxSteps guard trips). */
  flushUntilIdle(maxSteps = MAX_FIRES_PER_DRAIN): void {
    let fired = 0;
    for (;;) {
      let earliest: TimerEntry | undefined;
      for (const t of this.timers.values()) {
        if (!earliest || t.dueAt < earliest.dueAt || (t.dueAt === earliest.dueAt && t.seq < earliest.seq)) earliest = t;
      }
      if (!earliest) return;
      fired += 1;
      if (fired > maxSteps) throw new Error(`FakeClock.flushUntilIdle exceeded ${maxSteps} timers (possible infinite reschedule loop)`);
      this.timers.delete(earliest.id);
      if (earliest.dueAt > this.currentMs) this.currentMs = earliest.dueAt;
      earliest.fn();
    }
  }

  get pendingTimerCount(): number {
    return this.timers.size;
  }
}

export function createFakeClock(startMs?: number): FakeClock {
  return new FakeClock(startMs);
}
