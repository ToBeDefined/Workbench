import { ViewError, connect } from '@stencil-hq/tern';
import type { ConnectOptions, OpenOptions, SessionInput } from '@stencil-hq/tern';
import { buildRenderErrorEvent, mapPaneEvent } from './view-model.js';
import type { PaneEvent } from './view-model.js';

export type PaneEventHandler = (ev: PaneEvent) => void | Promise<void>;

export interface SurfaceLike {
  readonly id?: string;
  readonly closed?: boolean;
  render(view: unknown): void;
  close(options?: unknown): Promise<void> | void;
}

export interface SessionLike {
  readonly closed?: boolean;
  open(options: OpenOptions): SurfaceLike;
  next?(): Promise<SessionInput | null>;
  [Symbol.asyncIterator]?(): AsyncIterator<SessionInput>;
  close(): Promise<void>;
}

export interface StartTspPaneOptions {
  app: string;
  mode: 'inline' | 'screen' | 'flow';
  title: string;
  font?: 'sans' | 'mono';
  closable?: boolean;
  onEvent: (ev: PaneEvent) => void;
  onExit?: (code: number) => void;
  connectImpl?: (opts: ConnectOptions) => Promise<SessionLike | null>;
  deps?: {
    connect?: (opts: ConnectOptions) => Promise<SessionLike | null>;
  };
  connectOptions?: Partial<ConnectOptions>;
  onRenderError?: (err: unknown) => void;
}

export interface TspPaneHandle {
  readonly surface: SurfaceLike;
  readonly session: SessionLike;
  render(node: unknown): void;
  pushInputHandler(fn: (ev: PaneEvent) => void | Promise<void>): () => void;
  close(): Promise<void>;
  readonly closed: Promise<void>;
  readonly isClosed: boolean;
}

export function isViewErrorLike(err: unknown): boolean {
  if (err instanceof ViewError) return true;
  return !!err && typeof err === 'object' && (err as { name?: unknown }).name === 'ViewError';
}

function safelyCallEventCallback(cb: (ev: PaneEvent) => void, ev: PaneEvent): void {
  try {
    cb(ev);
  } catch {
    // Consumer callback errors must never crash the pane host process.
  }
}

export async function startTspPane(options: StartTspPaneOptions): Promise<TspPaneHandle | null> {
  if (!options || typeof options.app !== 'string' || options.app.length === 0) {
    throw new TypeError('startTspPane requires a non-empty app name');
  }
  if (!['inline', 'screen', 'flow'].includes(options.mode)) {
    throw new TypeError(`Invalid TSP surface mode: ${String(options.mode)}`);
  }
  if (typeof options.onEvent !== 'function') {
    throw new TypeError('startTspPane requires an onEvent callback');
  }

  const connectFn = options.connectImpl ?? options.deps?.connect ?? ((opts: ConnectOptions) => connect(opts));

  let session: SessionLike | null;
  try {
    session = await connectFn({
      ...options.connectOptions,
      app: options.app,
    });
  } catch {
    return null;
  }
  if (!session) return null;

  const openOpts: OpenOptions = {
    mode: options.mode,
    title: options.title,
    ...(options.font !== undefined ? { font: options.font } : {}),
    ...(options.closable !== undefined ? { closable: options.closable } : {}),
  };

  let surface: SurfaceLike;
  try {
    surface = session.open(openOpts);
  } catch (err) {
    try {
      await session.close();
    } catch {
      // best-effort cleanup
    }
    safelyCallEventCallback(options.onEvent, buildRenderErrorEvent(err, isViewErrorLike(err)));
    options.onExit?.(1);
    return null;
  }

  const handlers = new Set<(ev: PaneEvent) => void | Promise<void>>();
  let closedFlag = false;
  let loopDone = false;
  let exitFired = false;
  let closePromise: Promise<void> | null = null;
  let resolveClosed!: () => void;
  const closed = new Promise<void>((resolve) => {
    resolveClosed = resolve;
  });

  let closedResolved = false;
  const markClosed = () => {
    if (closedResolved) return;
    closedResolved = true;
    closedFlag = true;
    resolveClosed();
  };

  const fireExit = (code: number) => {
    if (exitFired) return;
    exitFired = true;
    try {
      options.onExit?.(code);
    } catch {
      // Consumer onExit must not escape into unhandled rejection.
    }
  };

  const emit = (ev: PaneEvent) => {
    safelyCallEventCallback(options.onEvent, ev);
    for (const fn of handlers) {
      try {
        const r = fn(ev);
        if (r && typeof (r as Promise<void>).catch === 'function') {
          void (r as Promise<void>).catch(() => undefined);
        }
      } catch {
        // Isolate per-handler failures from other handlers and process.
      }
    }
  };

  const handleInput = (input: SessionInput) => {
    emit(mapPaneEvent(input));
  };

  const runLoop = async (): Promise<void> => {
    try {
      if (typeof session[Symbol.asyncIterator] === 'function') {
        const it = session[Symbol.asyncIterator]!();
        while (!closedFlag) {
          const res = await it.next();
          if (res.done) break;
          handleInput(res.value);
        }
        if (closedFlag && typeof it.return === 'function') {
          try {
            await it.return(undefined);
          } catch {
            // iterator already finished
          }
        }
      } else if (typeof session.next === 'function') {
        while (!closedFlag) {
          const item = await session.next();
          if (item === null || item === undefined) break;
          handleInput(item);
        }
      }
      loopDone = true;
      if (!closedFlag) markClosed();
      fireExit(0);
    } catch (err) {
      loopDone = true;
      if (!closedFlag) {
        emit(buildRenderErrorEvent(err, false));
        markClosed();
        fireExit(1);
      }
    }
  };

  void runLoop();

  const closeImpl = async (): Promise<void> => {
    closedFlag = true;
    try {
      await surface.close();
    } catch {
      // surface may already be closed by Tern
    }
    try {
      await session.close();
    } catch {
      // session may already be closed
    }
    markClosed();
    if (!loopDone) fireExit(0);
  };

  return {
    surface,
    session,
    render(node: unknown): void {
      if (closedFlag) {
        emit(buildRenderErrorEvent(new Error('TSP pane is already closed'), false));
        return;
      }
      try {
        surface.render(node);
      } catch (err) {
        const viewErr = isViewErrorLike(err);
        emit(buildRenderErrorEvent(err, viewErr));
        if (options.onRenderError) {
          try {
            options.onRenderError(err);
          } catch {
            // ignore callback failure
          }
        }
      }
    },
    pushInputHandler(fn: (ev: PaneEvent) => void | Promise<void>): () => void {
      handlers.add(fn);
      return () => {
        handlers.delete(fn);
      };
    },
    close(): Promise<void> {
      if (!closePromise) closePromise = closeImpl();
      return closePromise;
    },
    closed,
    get isClosed() {
      return closedFlag;
    },
  };
}

export { mapPaneEvent } from './view-model.js';
