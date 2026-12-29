// Scope lifecycle container for a capability pack: LIFO disposer stack, AbortController signal and tracked timers.
export type Disposer = () => void | Promise<void>;

export interface ScopeDisposeReport {
  alreadyDisposed: boolean;
  errors: string[];
  disposersRun: number;
}

export class ScopeContainer {
  private readonly stack: Disposer[] = [];
  private readonly ac = new AbortController();
  private disposed = false;
  private disposingPromise: Promise<ScopeDisposeReport> | null = null;

  get signal(): AbortSignal {
    return this.ac.signal;
  }

  get isDisposed(): boolean {
    return this.disposed;
  }

  get pendingDisposers(): number {
    return this.stack.length;
  }

  assertActive(): void {
    if (this.disposed || this.ac.signal.aborted) throw new Error('pack scope already disposed');
  }

  add(disposer: Disposer): () => void {
    if (this.disposed) {
      // Scope already gone: run disposer immediately so nothing leaks.
      void Promise.resolve().then(() => disposer()).catch(() => undefined);
      return () => {};
    }
    this.stack.push(disposer);
    let active = true;
    return () => {
      if (!active) return;
      active = false;
      const idx = this.stack.indexOf(disposer);
      if (idx >= 0) this.stack.splice(idx, 1);
    };
  }

  onDispose(disposer: Disposer): () => void {
    return this.add(disposer);
  }

  trackTimer<T extends ReturnType<typeof setTimeout>>(handle: T): T {
    this.add(() => clearTimeout(handle));
    return handle;
  }

  trackInterval<T extends ReturnType<typeof setInterval>>(handle: T): T {
    this.add(() => clearInterval(handle));
    return handle;
  }

  setTimeout(fn: (...args: never[]) => void, ms: number, ...args: never[]): ReturnType<typeof setTimeout> {
    if (this.disposed) throw new Error('cannot setTimeout on disposed scope');
    const timer = setTimeout(() => {
      if (!this.disposed && !this.ac.signal.aborted) (fn as (...a: unknown[]) => void)(...(args as unknown[]));
    }, ms);
    this.trackTimer(timer);
    return timer;
  }

  setInterval(fn: (...args: never[]) => void, ms: number, ...args: never[]): ReturnType<typeof setInterval> {
    if (this.disposed) throw new Error('cannot setInterval on disposed scope');
    const timer = setInterval(() => {
      if (!this.disposed && !this.ac.signal.aborted) (fn as (...a: unknown[]) => void)(...(args as unknown[]));
    }, ms);
    this.trackInterval(timer);
    return timer;
  }

  abortSignalNow(): void {
    if (!this.ac.signal.aborted) this.ac.abort(new Error('pack scope aborted'));
  }

  dispose(): Promise<ScopeDisposeReport> {
    if (this.disposingPromise) return this.disposingPromise;
    this.disposed = true;
    this.abortSignalNow();
    this.disposingPromise = (async () => {
      const errors: string[] = [];
      const toRun = this.stack.splice(0).reverse(); // LIFO reverse order
      for (const fn of toRun) {
        try {
          await fn();
        } catch (err) {
          errors.push(String(err instanceof Error ? err.message : err));
        }
      }
      return { alreadyDisposed: false, errors, disposersRun: toRun.length };
    })();
    return this.disposingPromise;
  }
}
