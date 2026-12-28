import type { RequestPermissionRequest, RequestPermissionResponse } from '@agentclientprotocol/sdk';

export interface NormalizedPermissionOption {
  optionId: string;
  kind: string;
  name?: string;
}

export interface NormalizedPermissionRequest {
  requestId: string;
  sessionId: string;
  nativeSessionId: string;
  toolCallId?: string;
  toolCall?: unknown;
  title?: string;
  options: NormalizedPermissionOption[];
  isUserInput?: boolean;
  questions?: unknown[];
  raw?: unknown;
}

export type PermissionResponseChoice =
  | { outcome: 'selected'; optionId: string }
  | { outcome: 'cancelled' }
  | { outcome: 'answered'; value?: unknown }
  | { outcome: { outcome: 'selected'; optionId: string } }
  | { outcome: { outcome: 'cancelled' } };

export interface PermissionHandlerContext {
  signal: AbortSignal;
  bindingId: string;
  now: () => number;
}

export type PermissionHandler = (req: NormalizedPermissionRequest, ctx: PermissionHandlerContext) => Promise<PermissionResponseChoice>;

export interface PermissionRouterOptions {
  defaultTimeoutMs?: number;
  now?: () => number;
}

interface RouterEntry {
  key: string;
  requestId: string;
  sessionId: string;
  bindingId: string;
  request: NormalizedPermissionRequest;
  status: 'pending' | 'settled';
  settleCount: number;
  ignoredLateCalls: number;
  outcomeKind: 'pending' | 'selected' | 'cancelled';
  createdAt: number;
  settledAt?: number;
  promise: Promise<RequestPermissionResponse>;
  resolveOuter: (r: RequestPermissionResponse) => void;
  internalAbort: AbortController;
  cleanupFns: Set<() => void>;
}

export function normalizeAcpPermissionRequest(params: RequestPermissionRequest, requestId: string, fallbackSessionId?: string): NormalizedPermissionRequest {
  const tc = params.toolCall as unknown as { toolCallId?: string; title?: string } | undefined;
  const options = (Array.isArray(params.options) ? params.options : []).map((o) => ({
    optionId: o.optionId, // NEVER fabricate or rewrite optionId
    kind: o.kind,
    ...(o.name !== undefined ? { name: o.name } : {}),
  }));
  return {
    requestId,
    sessionId: typeof params.sessionId === 'string' && params.sessionId ? params.sessionId : (fallbackSessionId ?? ''),
    nativeSessionId: fallbackSessionId ?? params.sessionId,
    ...(tc?.toolCallId !== undefined ? { toolCallId: tc.toolCallId } : {}),
    ...(params.toolCall !== undefined ? { toolCall: params.toolCall } : {}),
    ...(tc?.title !== undefined ? { title: tc.title } : {}),
    options,
    raw: params,
  };
}

export function isAcpPermissionResponseShape(choice: PermissionResponseChoice): choice is { outcome: { outcome: 'selected'; optionId: string } } | { outcome: { outcome: 'cancelled' } } {
  return typeof choice.outcome === 'object' && choice.outcome !== null && typeof (choice.outcome as { outcome?: unknown }).outcome === 'string';
}

/**
 * Normalizes a permission decision into ACP RequestPermissionResponse.
 * Strictly validates selected optionId against the original advertised options:
 * an optionId not in options (or blank options) is NEVER sent to the agent — falls back to cancelled.
 */
export function toAcpPermissionOutcome(req: NormalizedPermissionRequest, choice: PermissionResponseChoice): RequestPermissionResponse {
  if (isAcpPermissionResponseShape(choice)) {
    if (choice.outcome.outcome === 'selected') {
      const id = choice.outcome.optionId;
      if (typeof id === 'string' && id && req.options.some((o) => o.optionId === id)) {
        return { outcome: { outcome: 'selected', optionId: id } };
      }
    }
    return { outcome: { outcome: 'cancelled' } };
  }

  if (choice.outcome === 'selected' && typeof choice.optionId === 'string') {
    if (req.options.some((o) => o.optionId === choice.optionId)) {
      return { outcome: { outcome: 'selected', optionId: choice.optionId } };
    }
  }
  return { outcome: { outcome: 'cancelled' } };
}

/** Selects the option whose kind === 'allow_once' and echoes its exact optionId verbatim. */
export function autoSelectAllowOnceChoice(options: readonly NormalizedPermissionOption[]): PermissionResponseChoice {
  const chosen = options.find((o) => o.kind === 'allow_once');
  return chosen ? { outcome: 'selected', optionId: chosen.optionId } : { outcome: 'cancelled' };
}

export class PermissionRouter {
  private readonly pending = new Map<string, RouterEntry>();
  private readonly statsHistory = new Map<string, { requestId: string; settleCount: number; ignoredLateCalls: number; outcomeKind: string }>();
  private readonly options: PermissionRouterOptions;
  private readonly nowFn: () => number;

  constructor(options: PermissionRouterOptions = {}) {
    this.options = options;
    this.nowFn = options.now ?? (() => Date.now());
  }

  get pendingCount(): number {
    return this.pending.size;
  }

  getStats(keyOrRequestId: string): { settleCount: number; ignoredLateCalls: number; outcomeKind: string } | undefined {
    if (this.statsHistory.has(keyOrRequestId)) { const s = this.statsHistory.get(keyOrRequestId)!; return { settleCount: s.settleCount, ignoredLateCalls: s.ignoredLateCalls, outcomeKind: s.outcomeKind }; }
    for (const s of this.statsHistory.values()) {
      if (s.requestId === keyOrRequestId) return { settleCount: s.settleCount, ignoredLateCalls: s.ignoredLateCalls, outcomeKind: s.outcomeKind };
    }
    for (const entry of this.pending.values()) {
      if (entry.key === keyOrRequestId || entry.requestId === keyOrRequestId) {
        return { settleCount: entry.settleCount, ignoredLateCalls: entry.ignoredLateCalls, outcomeKind: entry.outcomeKind };
      }
    }
    return undefined;
  }

  private entryKey(req: NormalizedPermissionRequest, bindingId: string): string {
    return `${bindingId}:${req.sessionId}:${req.requestId}`;
  }

  private recordStats(entry: RouterEntry): void {
    this.statsHistory.set(entry.key, {
      requestId: entry.requestId,
      settleCount: entry.settleCount,
      ignoredLateCalls: entry.ignoredLateCalls,
      outcomeKind: entry.outcomeKind,
    });
    while (this.statsHistory.size > 2048) {
      const oldest = this.statsHistory.keys().next().value;
      if (oldest === undefined) break;
      this.statsHistory.delete(oldest);
    }
  }

  /**
   * First settle wins and resolves the single outer promise exactly once.
   * Late second settles increment ignoredLateCalls and never re-resolve or throw.
   */
  private settleEntry(entry: RouterEntry, response: RequestPermissionResponse): boolean {
    if (entry.status === 'settled') {
      entry.ignoredLateCalls += 1;
      this.recordStats(entry);
      return false;
    }
    entry.status = 'settled';
    entry.settleCount += 1;
    entry.settledAt = this.nowFn();
    entry.outcomeKind = response.outcome.outcome === 'selected' ? 'selected' : 'cancelled';
    this.pending.delete(entry.key);
    for (const fn of entry.cleanupFns) {
      try { fn(); } catch {}
    }
    entry.cleanupFns.clear();
    try { entry.internalAbort.abort(); } catch {}
    entry.resolveOuter(response);
    this.recordStats(entry);
    return true;
  }

  private settleKey(key: string, response: RequestPermissionResponse): boolean {
    const entry = this.pending.get(key);
    if (!entry) return false;
    return this.settleEntry(entry, response);
  }

  route(
    req: NormalizedPermissionRequest,
    handler: PermissionHandler,
    ctx: { bindingId: string; signal?: AbortSignal; timeoutMs?: number },
  ): Promise<RequestPermissionResponse> {
    const key = this.entryKey(req, ctx.bindingId);
    const existing = this.pending.get(key);
    if (existing) return existing.promise;

    let resolveOuter!: (r: RequestPermissionResponse) => void;
    const promise = new Promise<RequestPermissionResponse>((resolve) => { resolveOuter = resolve; });
    const internalAbort = new AbortController();

    const entry: RouterEntry = {
      key,
      requestId: req.requestId,
      sessionId: req.sessionId,
      bindingId: ctx.bindingId,
      request: req,
      status: 'pending',
      settleCount: 0,
      ignoredLateCalls: 0,
      outcomeKind: 'pending',
      createdAt: this.nowFn(),
      promise,
      resolveOuter,
      internalAbort,
      cleanupFns: new Set(),
    };
    this.pending.set(key, entry);

    const timeoutMs = ctx.timeoutMs ?? this.options.defaultTimeoutMs ?? 60_000;
    if (timeoutMs > 0 && Number.isFinite(timeoutMs)) {
      const timer = setTimeout(() => {
        this.settleKey(key, { outcome: { outcome: 'cancelled' } });
      }, timeoutMs);
      timer.unref?.();
      entry.cleanupFns.add(() => clearTimeout(timer));
    }

    if (ctx.signal) {
      const sig = ctx.signal;
      const onAbort = () => {
        // Immediate cancelled outcome to agent on $/cancel_request, without waiting for slow handler.
        this.settleKey(key, { outcome: { outcome: 'cancelled' } });
      };
      if (sig.aborted) {
        onAbort();
      } else {
        sig.addEventListener('abort', onAbort, { once: true });
        entry.cleanupFns.add(() => sig.removeEventListener('abort', onAbort));
      }
    }

    // External handler execution (its eventual resolution is ALSO funneled through exact-once settleEntry)
    const isStillPending = () => entry.status === 'pending';
    const runHandler = async (): Promise<void> => {
      if (!isStillPending()) return;
      try {
        const choice = await handler(req, {
          signal: internalAbort.signal,
          bindingId: ctx.bindingId,
          now: this.nowFn,
        });
        if (!isStillPending()) {
          entry.ignoredLateCalls += 1;
          this.recordStats(entry);
          return;
        }
        this.settleEntry(entry, toAcpPermissionOutcome(req, choice));
      } catch {
        if (!isStillPending()) {
          entry.ignoredLateCalls += 1;
          this.recordStats(entry);
          return;
        }
        this.settleEntry(entry, { outcome: { outcome: 'cancelled' } });
      }
    };
    void runHandler();

    return promise;
  }

  /** External UI/manual response submission. Returns false if already settled (late duplicate ignored). */
  submitResponse(keyOrRequestId: string, choice: PermissionResponseChoice): boolean {
    for (const entry of this.pending.values()) {
      if (entry.key === keyOrRequestId || entry.requestId === keyOrRequestId) {
        return this.settleEntry(entry, toAcpPermissionOutcome(entry.request, choice));
      }
    }
    return false;
  }

  cancel(requestIdOrKey: string, reason = 'router_cancelled'): boolean {
    void reason;
    for (const entry of this.pending.values()) {
      if (entry.key === requestIdOrKey || entry.requestId === requestIdOrKey) {
        return this.settleEntry(entry, { outcome: { outcome: 'cancelled' } });
      }
    }
    return false;
  }

  cancelAllForSession(sessionId?: string): number {
    let count = 0;
    for (const entry of this.pending.values()) {
      if (sessionId !== undefined && entry.sessionId !== sessionId) continue;
      if (this.settleEntry(entry, { outcome: { outcome: 'cancelled' } })) count += 1;
    }
    return count;
  }
}
