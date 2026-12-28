export type GitPriority = 'high' | 'normal' | 'background';

export interface GitLimiterOptions {
  maxConcurrent?: number;
  maxStartsPerSecond?: number;
  now?: () => number;
}

interface QueueEntry {
  run: () => unknown;
  resolve: (v: unknown) => void;
  reject: (e: unknown) => void;
  priority: GitPriority;
}

const PRIORITY_ORDER: readonly GitPriority[] = ['high', 'normal', 'background'];

/**
 * Process-wide git concurrency & start-rate limiter with 3 priority queues.
 * Strict priority dequeue: high before normal before background — background scans never
 * preempt an already-queued normal diff. Token bucket refills continuously at maxStartsPerSecond.
 */
export class GitLimiter {
  readonly maxConcurrent: number;
  readonly maxStartsPerSecond: number;
  private readonly nowFn: () => number;
  private readonly queues: Record<GitPriority, QueueEntry[]> = { high: [], normal: [], background: [] };
  private running = 0;
  private tokens: number;
  private lastRefillAt: number;
  private wakeTimer: ReturnType<typeof setTimeout> | null = null;
  private drainWaiters = new Set<() => void>();

  constructor(options: GitLimiterOptions = {}) {
    this.maxConcurrent = options.maxConcurrent ?? 8;
    this.maxStartsPerSecond = options.maxStartsPerSecond ?? 64;
    if (this.maxConcurrent <= 0 || this.maxStartsPerSecond <= 0) {
      throw new Error('GitLimiter maxConcurrent and maxStartsPerSecond must be positive');
    }
    this.nowFn = options.now ?? (() => Date.now());
    this.tokens = this.maxStartsPerSecond; // 1s burst capacity, bounded by maxConcurrent anyway
    this.lastRefillAt = this.nowFn();
  }

  get runningCount(): number {
    return this.running;
  }

  queuedCount(priority?: GitPriority): number {
    if (priority) return this.queues[priority].length;
    return PRIORITY_ORDER.reduce((acc, p) => acc + this.queues[p].length, 0);
  }

  run<T>(fn: () => Promise<T> | T, priority: GitPriority = 'normal'): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      const entry: QueueEntry = {
        run: fn as () => unknown,
        resolve: resolve as (v: unknown) => void,
        reject,
        priority,
      };
      this.queues[priority].push(entry);
      this.pump();
    });
  }

  schedule<T>(fn: () => Promise<T> | T, priority: GitPriority = 'normal'): Promise<T> {
    return this.run(fn, priority);
  }

  private refillTokens(): void {
    const now = this.nowFn();
    const elapsedMs = Math.max(0, now - this.lastRefillAt);
    if (elapsedMs > 0) {
      this.tokens = Math.min(this.maxStartsPerSecond, this.tokens + (elapsedMs * this.maxStartsPerSecond) / 1000);
      this.lastRefillAt = now;
    }
  }

  private pump(): void {
    if (this.wakeTimer) {
      clearTimeout(this.wakeTimer);
      this.wakeTimer = null;
    }

    while (this.running < this.maxConcurrent) {
      this.refillTokens();
      const nextPriority = PRIORITY_ORDER.find((p) => this.queues[p].length > 0);
      if (!nextPriority) {
        if (this.running === 0) this.notifyDrain();
        return;
      }
      if (this.tokens < 1) {
        const deficit = 1 - this.tokens;
        const waitMs = Math.max(1, Math.ceil((deficit * 1000) / this.maxStartsPerSecond));
        this.wakeTimer = setTimeout(() => {
          this.wakeTimer = null;
              this.pump();
        }, waitMs);
        this.wakeTimer.unref?.();
        return;
      }

      const entry = this.queues[nextPriority].shift()!;
      this.tokens -= 1;
      this.running += 1;
      Promise.resolve()
        .then(() => entry.run())
        .then(
          (val) => entry.resolve(val),
          (err) => entry.reject(err),
        )
        .finally(() => {
          this.running -= 1;
          this.pump();
        });
    }
  }

  private notifyDrain(): void {
    if (this.running > 0 || this.queuedCount() > 0) return;
    const ws = [...this.drainWaiters];
    this.drainWaiters.clear();
    for (const w of ws) w();
  }

  drain(): Promise<void> {
    if (this.running === 0 && this.queuedCount() === 0) return Promise.resolve();
    return new Promise<void>((resolve) => this.drainWaiters.add(resolve));
  }
}

let sharedDefault: GitLimiter | null = null;

export function getDefaultGitLimiter(): GitLimiter {
  if (!sharedDefault) sharedDefault = new GitLimiter({ maxConcurrent: 8, maxStartsPerSecond: 64 });
  return sharedDefault;
}
