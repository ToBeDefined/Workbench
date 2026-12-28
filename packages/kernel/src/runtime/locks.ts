interface QueueEntry<T> {
  fn: () => Promise<T> | T;
  resolve: (v: T) => void;
  reject: (e: unknown) => void;
  signal?: AbortSignal;
  started: boolean;
  onAbort?: () => void;
}

interface KeyQueueState {
  pumping: boolean;
  queue: QueueEntry<unknown>[];
}

export interface KeyedMutexOptions {
  maxQueuePerKey?: number;
}

export class KeyedMutex {
  private readonly states = new Map<string, KeyQueueState>();
  private readonly maxQueuePerKey: number;

  constructor(opts: KeyedMutexOptions = {}) {
    this.maxQueuePerKey = opts.maxQueuePerKey ?? 128;
  }

  queueDepth(key: string): number {
    return this.states.get(key)?.queue.length ?? 0;
  }

  runExclusive<T>(key: string, fn: () => Promise<T> | T, opts?: { maxQueue?: number; signal?: AbortSignal }): Promise<T> {
    if (opts?.signal?.aborted) {
      return Promise.reject(new Error(`KeyedMutex run for key '${key}' aborted before start`));
    }
    let state = this.states.get(key);
    if (!state) {
      state = { pumping: false, queue: [] };
      this.states.set(key, state);
    }
    const maxQ = opts?.maxQueue ?? this.maxQueuePerKey;
    if (state.queue.length >= maxQ) {
      return Promise.reject(new Error(`KeyedMutex queue limit (${maxQ}) exceeded for key '${key}'`));
    }

    return new Promise<T>((resolve, reject) => {
      const entry: QueueEntry<T> = {
        fn,
        resolve,
        reject,
        started: false,
        ...(opts?.signal ? { signal: opts.signal } : {}),
      };
      if (opts?.signal) {
        entry.onAbort = () => {
          if (entry.started) return;
          const idx = state!.queue.indexOf(entry as QueueEntry<unknown>);
          if (idx !== -1) state!.queue.splice(idx, 1);
          reject(new Error(`KeyedMutex queued task for key '${key}' aborted`));
        };
        opts.signal.addEventListener('abort', entry.onAbort, { once: true });
      }
      state!.queue.push(entry as QueueEntry<unknown>);
      void this.pump(key, state!);
    });
  }

  private async pump(key: string, state: KeyQueueState): Promise<void> {
    if (state.pumping) return;
    state.pumping = true;
    try {
      while (state.queue.length > 0) {
        const next = state.queue.shift()!;
        if (next.signal?.aborted) {
          if (next.signal && next.onAbort) next.signal.removeEventListener('abort', next.onAbort);
          next.reject(new Error(`KeyedMutex task aborted for key '${key}'`));
          continue;
        }
        next.started = true;
        if (next.signal && next.onAbort) next.signal.removeEventListener('abort', next.onAbort);
        try {
          const r = await next.fn();
          next.resolve(r);
        } catch (err) {
          next.reject(err);
        }
      }
    } finally {
      state.pumping = false;
      if (state.queue.length === 0) this.states.delete(key);
    }
  }
}
