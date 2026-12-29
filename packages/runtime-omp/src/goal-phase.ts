import type { AgentSessionHandle } from '@wb/contracts/agent';

export const OMP_NATIVE_GOAL_ENV_FLAG = 'WB_OMP_NATIVE_GOAL';
export const DEFAULT_GOAL_SETTLE_GRACE_MS = 120;
export const DEFAULT_ABORT_SETTLE_TIMEOUT_MS = 3_000;

export type OmpGoalCandidateStatus =
  | 'completed'
  | 'budget_limited'
  | 'paused'
  | 'dropped'
  | 'cancelled'
  | 'timeout'
  | 'failed'
  | 'inconclusive'
  | 'disabled';

export interface OmpGoalPhaseOptions {
  objective: string;
  tokenBudget?: number | undefined;
  maxWallMs?: number | undefined;
  signal?: AbortSignal | undefined;
  settleGraceMs?: number | undefined;
  abortSettleTimeoutMs?: number | undefined;
  requestTimeoutMs?: number | undefined;
  onModeConflict?: 'exit' | 'error' | undefined;
  allowDropExistingGoal?: boolean | undefined;
  enforceFeatureFlag?: boolean | undefined;
  env?: Record<string, string | undefined> | undefined;
}

export interface OmpGoalPhaseResult {
  candidateStatus: OmpGoalCandidateStatus;
  reason: string;
  objective: string;
  goalStatus?: string | undefined;
  tokenBudget?: number | undefined;
  tokensUsed?: number | undefined;
  settled: boolean;
}

export interface NormalizedRpcResponse {
  success: boolean;
  data?: unknown;
  error?: string | undefined;
  raw?: unknown;
}

export interface OmpRpcBridge {
  readonly hasRawRpc: boolean;
  readonly rawRequestFn: ((cmd: Record<string, unknown>, opts?: { signal?: AbortSignal | undefined; timeoutMs?: number | undefined }) => Promise<unknown>) | null;
  request(cmd: Record<string, unknown>, opts?: { signal?: AbortSignal | undefined; timeoutMs?: number | undefined }): Promise<NormalizedRpcResponse>;
  onFrame(listener: (frame: Record<string, unknown>) => void): () => void;
  onRuntimeEvent(listener: (event: Record<string, unknown>) => void): () => void;
  close(): void;
}

type AnyFn = (...args: unknown[]) => unknown;
type HandleRecord = Record<string, unknown>;

function asRecord(v: unknown): HandleRecord | undefined {
  return v !== null && typeof v === 'object' ? (v as HandleRecord) : undefined;
}

function getFn(obj: unknown, key: string): AnyFn | undefined {
  const r = asRecord(obj);
  if (!r) return undefined;
  const v = r[key];
  return typeof v === 'function' ? (v as AnyFn) : undefined;
}

export function isOmpNativeGoalEnabled(env: Record<string, string | undefined> = process.env): boolean {
  const raw = String(env[OMP_NATIVE_GOAL_ENV_FLAG] ?? '').trim().toLowerCase();
  return raw === '1' || raw === 'true' || raw === 'on' || raw === 'yes' || raw === 'enabled';
}

export function shouldUseOmpGoalPhaseForNode(node: unknown, _env: Record<string, string | undefined> = process.env): boolean {
  const r = asRecord(node);
  if (!r) return false;
  if (r.goalPhase === true || r.useOmpGoalPhase === true || r.useGoalPhase === true) return true;
  const ctx = asRecord(r.context);
  if (ctx && (ctx.goalPhase === true || ctx.useOmpGoalPhase === true)) return true;
  return false;
}

function normalizeResponse(raw: unknown): NormalizedRpcResponse {
  if (raw === null || raw === undefined) return { success: true, data: undefined, raw };
  const r = asRecord(raw);
  if (r && 'success' in r) {
    return {
      success: r.success !== false,
      data: r.data,
      error: typeof r.error === 'string' ? r.error : (typeof r.message === 'string' ? r.message : undefined),
      raw,
    };
  }
  if (r && r.type === 'response' && 'success' in r) {
    return { success: r.success === true, data: r.data, error: typeof r.error === 'string' ? r.error : undefined, raw };
  }
  return { success: true, data: raw, raw };
}

export function unwrapRpcData(resp: NormalizedRpcResponse): unknown {
  if (resp.data !== undefined) return resp.data;
  return resp.raw;
}

export function createOmpRpcBridge(handle: AgentSessionHandle | HandleRecord): OmpRpcBridge {
  const hr = handle as HandleRecord;
  let rawFn: ((cmd: Record<string, unknown>, opts?: { signal?: AbortSignal | undefined; timeoutMs?: number | undefined }) => Promise<unknown>) | null = null;

  const directRaw = getFn(hr, 'rawCommand') ?? getFn(hr, 'rawRequest') ?? getFn(hr, 'sendRpc') ?? getFn(hr, 'request');
  if (directRaw) {
    rawFn = async (cmd, opts) => directRaw.call(hr, cmd, opts);
  } else {
    const client = asRecord(hr.client);
    const clientReq = getFn(client, 'request');
    if (clientReq && client) {
      rawFn = async (cmd, opts) => clientReq.call(client, cmd, opts);
    } else {
      const rpcObj = asRecord(hr.rpc) ?? asRecord(hr.transport);
      const rpcReq = getFn(rpcObj, 'request');
      if (rpcReq && rpcObj) rawFn = async (cmd, opts) => rpcReq.call(rpcObj, cmd, opts);
    }
  }

  const cleanups = new Set<() => void>();

  return {
    get hasRawRpc() {
      return rawFn !== null;
    },
    get rawRequestFn() {
      return rawFn;
    },
    async request(cmd, opts) {
      if (!rawFn) throw new Error('Omp handle does not expose raw RPC request/rawCommand/client.request');
      const raw = await rawFn(cmd, opts);
      return normalizeResponse(raw);
    },
    onFrame(listener) {
      const onH = getFn(hr, 'onFrame');
      const client = asRecord(hr.client);
      const onC = getFn(client, 'onFrame');
      const fn = onH ? () => onH.call(hr, listener) : onC && client ? () => onC.call(client, listener) : undefined;
      if (!fn) return () => undefined;
      const unsub = fn() as unknown;
      const off = typeof unsub === 'function' ? (unsub as () => void) : () => undefined;
      cleanups.add(off);
      return () => {
        cleanups.delete(off);
        off();
      };
    },
    onRuntimeEvent(listener) {
      const sub = getFn(hr, 'subscribe');
      if (!sub) return () => undefined;
      let stopped = false;
      const iterable = sub.call(hr) as AsyncIterable<unknown> | undefined;
      if (!iterable || typeof iterable[Symbol.asyncIterator] !== 'function') return () => undefined;
      const iterator = iterable[Symbol.asyncIterator]();
      void (async () => {
        try {
          while (!stopped) {
            const step = await iterator.next();
            if (step.done) break;
            const ev = asRecord(step.value);
            if (ev) listener(ev);
          }
        } catch {
          // Stream closed or interrupted during cleanup.
        }
      })();
      const cleanup = () => {
        stopped = true;
        const ret = iterator.return;
        if (typeof ret === 'function') void Promise.resolve(ret.call(iterator)).catch(() => undefined);
      };
      cleanups.add(cleanup);
      return () => {
        cleanups.delete(cleanup);
        cleanup();
      };
    },
    close() {
      for (const fn of Array.from(cleanups)) {
        try { fn(); } catch { /* ignore */ }
      }
      cleanups.clear();
    },
  };
}

export interface SessionModeSnapshot {
  mode?: string | undefined;
  planModeEnabled: boolean;
  vibeModeEnabled: boolean;
  goalModeEnabled: boolean;
  goalStatus?: string | undefined;
  isStreaming?: boolean | undefined;
  isSettled?: boolean | undefined;
  raw?: unknown;
}

export function extractGoalObject(v: unknown): Record<string, unknown> | undefined {
  const r = asRecord(v);
  if (!r) return undefined;
  if (typeof r.status === 'string' && (r.objective !== undefined || r.tokenBudget !== undefined || r.tokensUsed !== undefined || ['active', 'paused', 'budget-limited', 'budget_limited', 'complete', 'completed', 'dropped'].includes(r.status))) {
    return r;
  }
  if (r.goal) {
    const inner = extractGoalObject(r.goal);
    if (inner) return inner;
  }
  if (r.data) {
    const inner = extractGoalObject(r.data);
    if (inner) return inner;
  }
  return undefined;
}

export function parseSessionModeSnapshot(data: unknown, handle?: unknown): SessionModeSnapshot {
  const r = asRecord(data);
  const hr = handle !== undefined ? (handle as HandleRecord) : undefined;
  const modeFromHandle = hr && typeof hr.mode === 'string' ? (hr.mode as string) : undefined;
  const mode = r
    ? ((typeof r.mode === 'string' ? r.mode : undefined) ?? (asRecord(r.modeData)?.mode as string | undefined) ?? modeFromHandle)
    : modeFromHandle;

  const goalState = r ? asRecord(r.goal) : undefined;
  const goalObj = extractGoalObject(r?.goal);
  const goalModeEnabled = r?.goalModeEnabled === true
    || goalState?.enabled === true
    || mode === 'goal'
    || goalObj?.status === 'active';

  const planModeEnabled = r?.planModeEnabled === true
    || asRecord(r?.plan)?.enabled === true
    || asRecord(r?.planMode)?.enabled === true
    || mode === 'plan'
    || (hr?.planModeEnabled === true);

  const vibeModeEnabled = r?.vibeModeEnabled === true
    || asRecord(r?.vibe)?.status === 'active'
    || mode === 'vibe'
    || (hr?.vibeModeEnabled === true);

  const out: SessionModeSnapshot = { planModeEnabled, vibeModeEnabled, goalModeEnabled };
  if (mode !== undefined) out.mode = mode;
  if (goalObj && typeof goalObj.status === 'string') out.goalStatus = goalObj.status;
  if (r && typeof r.isStreaming === 'boolean') out.isStreaming = r.isStreaming;
  if (r && typeof r.isSettled === 'boolean') out.isSettled = r.isSettled;
  out.raw = data;
  return out;
}

export async function querySessionModeSnapshot(handle: HandleRecord, bridge: OmpRpcBridge): Promise<SessionModeSnapshot> {
  if (bridge.hasRawRpc) {
    try {
      const resp = await bridge.request({ type: 'get_state' }, { timeoutMs: 5_000 });
      if (resp.success) {
        const data = asRecord(unwrapRpcData(resp)) ?? {};
        return parseSessionModeSnapshot(data, handle);
      }
    } catch {
      // Fall back to local handle fields below.
    }
  }
  return parseSessionModeSnapshot(undefined, handle);
}

export function mapGoalStatusToCandidate(goalStatus: string | undefined, tokenBudget?: number, tokensUsed?: number): OmpGoalCandidateStatus {
  const s = (goalStatus ?? '').toLowerCase();
  if (s === 'budget-limited' || s === 'budget_limited') return 'budget_limited';
  if (s === 'complete' || s === 'completed') return 'completed';
  if (s === 'paused') return 'paused';
  if (s === 'dropped') return 'dropped';
  if (s === 'failed' || s === 'error') return 'failed';
  if (tokenBudget !== undefined && tokensUsed !== undefined && tokensUsed >= tokenBudget) return 'budget_limited';
  return 'inconclusive';
}

class EventWaiter {
  private listeners = new Set<() => void>();

  notify(): void {
    for (const l of Array.from(this.listeners)) l();
  }

  wait(timeoutMs: number, signal?: AbortSignal): Promise<'notified' | 'timeout' | 'aborted'> {
    return new Promise((resolve) => {
      let done = false;
      const finish = (v: 'notified' | 'timeout' | 'aborted') => {
        if (done) return;
        done = true;
        this.listeners.delete(onNotify);
        clearTimeout(timer);
        signal?.removeEventListener('abort', onAbort);
        resolve(v);
      };
      const onNotify = () => finish('notified');
      const onAbort = () => finish('aborted');
      const timer = setTimeout(() => finish('timeout'), Math.max(0, timeoutMs));
      if (typeof timer.unref === 'function') timer.unref();
      this.listeners.add(onNotify);
      if (signal) {
        if (signal.aborted) {
          finish('aborted');
          return;
        }
        signal.addEventListener('abort', onAbort, { once: true });
      }
    });
  }
}

export class OmpGoalPhaseError extends Error {
  readonly reasonCode: string;
  readonly code: string;
  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'OmpGoalPhaseError';
    this.reasonCode = reasonCode;
    this.code = reasonCode;
  }
}

export async function sendGoalRpcOp(
  bridge: OmpRpcBridge,
  op: 'create' | 'pause' | 'resume' | 'drop' | 'get',
  extra: { objective?: string | undefined; tokenBudget?: number | undefined } = {},
  opts: { timeoutMs?: number } = {},
): Promise<NormalizedRpcResponse> {
  const cmd: Record<string, unknown> = { type: 'goal', op };
  if (extra.objective !== undefined) cmd.objective = extra.objective;
  if (extra.tokenBudget !== undefined) cmd.token_budget = extra.tokenBudget;
  return bridge.request(cmd, opts);
}

async function runAbortSequence(
  handle: HandleRecord,
  bridge: OmpRpcBridge,
  opts: { abortSettleTimeoutMs: number },
): Promise<{ settled: boolean }> {
  // Required order: goal pause first (disables native continuation overlay), then abort turn, then wait settled.
  try {
    await sendGoalRpcOp(bridge, 'pause', {}, { timeoutMs: Math.min(5_000, opts.abortSettleTimeoutMs) });
  } catch {
    // Process may already be exiting; still attempt abort below.
  }

  const waiter = new EventWaiter();
  let settledObserved = false;
  const off1 = bridge.onFrame((f) => {
    if (f.type === 'session_settled') {
      settledObserved = true;
      waiter.notify();
    }
  });
  const off2 = bridge.onRuntimeEvent((e) => {
    if (e.type === 'session_settled') {
      settledObserved = true;
      waiter.notify();
    }
  });

  try {
    try {
      if (bridge.hasRawRpc) {
        await bridge.request({ type: 'abort' }, { timeoutMs: Math.min(5_000, opts.abortSettleTimeoutMs) });
      }
    } catch {
      // Continue to interrupt fallback / settle wait.
    }
    const interrupt = getFn(handle, 'interrupt');
    if (!bridge.hasRawRpc && interrupt) {
      try { await interrupt.call(handle, 'goal_phase_abort'); } catch { /* ignore */ }
    }

    if (!settledObserved) {
      const res = await waiter.wait(opts.abortSettleTimeoutMs);
      if (res === 'notified') settledObserved = true;
    }
    if (!settledObserved && bridge.hasRawRpc) {
      try {
        const snap = await querySessionModeSnapshot(handle, bridge);
        if (snap.isSettled === true) settledObserved = true;
      } catch { /* ignore */ }
    }
    return { settled: settledObserved };
  } finally {
    off1();
    off2();
  }
}

export async function runOmpGoalPhase(
  handle: AgentSessionHandle | HandleRecord,
  opts: OmpGoalPhaseOptions,
): Promise<OmpGoalPhaseResult> {
  const objective = typeof opts.objective === 'string' ? opts.objective.trim() : '';
  if (!objective) throw new OmpGoalPhaseError('invalid_objective', 'goal phase objective must be a non-empty string');
  if (opts.tokenBudget !== undefined && (!Number.isInteger(opts.tokenBudget) || opts.tokenBudget <= 0)) {
    throw new OmpGoalPhaseError('invalid_token_budget', 'goal phase tokenBudget must be a positive integer when provided');
  }

  const env = opts.env ?? process.env;
  if (opts.enforceFeatureFlag === true && !isOmpNativeGoalEnabled(env)) {
    return { candidateStatus: 'disabled', reason: 'feature_flag_off_by_default', objective, settled: false };
  }

  const hr = handle as HandleRecord;
  const bridge = createOmpRpcBridge(handle);
  const maxWallMs = opts.maxWallMs !== undefined && Number.isFinite(opts.maxWallMs) && opts.maxWallMs > 0 ? opts.maxWallMs : 600_000;
  const settleGraceMs = opts.settleGraceMs ?? DEFAULT_GOAL_SETTLE_GRACE_MS;
  const abortSettleTimeoutMs = opts.abortSettleTimeoutMs ?? DEFAULT_ABORT_SETTLE_TIMEOUT_MS;
  const reqTimeoutMs = opts.requestTimeoutMs ?? 15_000;
  const onModeConflict = opts.onModeConflict ?? 'exit';
  const baseResult = { objective, tokenBudget: opts.tokenBudget };

  try {
    if (opts.signal?.aborted) {
      const ab = await runAbortSequence(hr, bridge, { abortSettleTimeoutMs });
      return { ...baseResult, candidateStatus: 'cancelled', reason: 'signal_already_aborted', settled: ab.settled };
    }

    // Mutual exclusion pre-check: never coexist with plan/vibe mode or silently stack on existing active goal.
    const snap0 = await querySessionModeSnapshot(hr, bridge);
    if (snap0.planModeEnabled || snap0.vibeModeEnabled) {
      if (onModeConflict === 'error') {
        throw new OmpGoalPhaseError('mode_conflict', `Cannot start native goal while session is in ${snap0.planModeEnabled ? 'plan' : 'vibe'} mode`);
      }
      // Normal exit first, never forced coexistence.
      if (snap0.vibeModeEnabled && bridge.hasRawRpc) {
        try { await bridge.request({ type: 'prompt', message: '/vibe off' }, { timeoutMs: reqTimeoutMs }); } catch { /* verified below */ }
      }
      if (snap0.planModeEnabled) {
        try {
          await exitPlanModeBestEffort(handle, bridge, reqTimeoutMs);
        } catch (err) {
          throw new OmpGoalPhaseError('mode_conflict', `Failed to exit conflicting plan mode before goal: ${err instanceof Error ? err.message : String(err)}`);
        }
      }
      const snap1 = await querySessionModeSnapshot(hr, bridge);
      if (snap1.planModeEnabled || snap1.vibeModeEnabled) {
        throw new OmpGoalPhaseError('mode_conflict', 'Session still in conflicting plan/vibe mode after normal exit attempt; refusing to start goal');
      }
    }
    if (snap0.goalStatus === 'active' || (snap0.goalModeEnabled && snap0.goalStatus !== 'paused' && snap0.goalStatus !== 'complete')) {
      if (opts.allowDropExistingGoal !== true) {
        throw new OmpGoalPhaseError('goal_already_active', 'Session already has an active goal; drop it explicitly before creating another');
      }
      try { await sendGoalRpcOp(bridge, 'drop', {}, { timeoutMs: reqTimeoutMs }); } catch { /* continue to create which validates */ }
    }

    const waiter = new EventWaiter();
    let latestGoal: Record<string, unknown> | undefined = snap0.goalStatus ? { status: snap0.goalStatus } : undefined;
    let goalEventSeq = 0;
    let settledEvents = 0;
    let lastActivityAt = 0;
    let closed = false;

    const updateFromPayload = (payload: unknown, isEvent: boolean = false) => {
      const g = extractGoalObject(payload);
      if (g) {
        latestGoal = { ...latestGoal, ...g };
        if (isEvent) goalEventSeq += 1;
      }
    };

    const offFrame = bridge.onFrame((frame) => {
      if (closed) return;
      if (frame.type === 'goal_updated') {
        updateFromPayload(frame.goal ?? frame, true);
        waiter.notify();
      } else if (frame.type === 'session_settled') {
        settledEvents += 1;
        lastActivityAt = Date.now();
        waiter.notify();
      } else if (frame.type === 'agent_start' || frame.type === 'turn_start' || frame.type === 'message_start') {
        // Continuation started a new turn: cancel quiescence countdown.
        lastActivityAt = Date.now();
      } else if (frame.type === 'agent_end' || frame.type === 'turn_end') {
        lastActivityAt = Date.now();
        waiter.notify();
      }
    });
    const offRt = bridge.onRuntimeEvent((ev) => {
      if (closed) return;
      if (ev.type === 'plan_updated' && asRecord(ev._meta)?.source === 'goal_updated') {
        const st = asRecord(ev._meta)?.state;
        updateFromPayload(st);
        waiter.notify();
      } else if (ev.type === 'session_settled') {
        settledEvents += 1;
        lastActivityAt = Date.now();
        waiter.notify();
      } else if (ev.type === 'turn_started' || ev.type === 'turn_start' || ev.type === 'turn_completed') {
        lastActivityAt = Date.now();
        waiter.notify();
      }
    });

    try {
      const seqBeforeCreate = goalEventSeq;
      const createResp = await sendGoalRpcOp(bridge, 'create', { objective, tokenBudget: opts.tokenBudget }, { timeoutMs: reqTimeoutMs });
      if (!createResp.success) {
        return { ...baseResult, candidateStatus: 'failed', reason: `goal_create_rejected:${createResp.error ?? 'unknown'}`, settled: false };
      }
      // Apply create ack snapshot only if no goal_updated event arrived while create was in flight (avoid stale overwrite).
      if (goalEventSeq === seqBeforeCreate) updateFromPayload(unwrapRpcData(createResp), false);

      const startedAt = Date.now();
      const externalAbort = new AbortController();
      const onExternalAbort = () => externalAbort.abort();
      if (opts.signal) {
        if (opts.signal.aborted) externalAbort.abort();
        else opts.signal.addEventListener('abort', onExternalAbort, { once: true });
      }

      try {
        let handledSettledCount = 0;
        while (true) {
          if (opts.signal?.aborted || externalAbort.signal.aborted) {
            const ab = await runAbortSequence(hr, bridge, { abortSettleTimeoutMs });
            return { ...baseResult, goalStatus: typeof latestGoal?.status === 'string' ? latestGoal.status : undefined, candidateStatus: 'cancelled', reason: 'external_signal_aborted_goal_paused_then_aborted', settled: ab.settled };
          }

          const goalStatus = typeof latestGoal?.status === 'string' ? latestGoal.status : undefined;
          if (goalStatus === 'complete' || goalStatus === 'completed') {
            return { ...baseResult, goalStatus, candidateStatus: 'completed', reason: 'goal_marked_complete', settled: settledEvents > 0 };
          }
          if (goalStatus === 'budget-limited' || goalStatus === 'budget_limited') {
            return { ...baseResult, goalStatus, candidateStatus: 'budget_limited', reason: 'token_budget_limited_not_completed', settled: settledEvents > 0 };
          }
          if (goalStatus === 'dropped') {
            return { ...baseResult, goalStatus, candidateStatus: 'dropped', reason: 'goal_dropped', settled: settledEvents > 0 };
          }
          if (goalStatus === 'paused') {
            return { ...baseResult, goalStatus, candidateStatus: 'paused', reason: 'goal_paused', settled: settledEvents > 0 };
          }

          const elapsed = Date.now() - startedAt;
          if (elapsed >= maxWallMs) {
            const ab = await runAbortSequence(hr, bridge, { abortSettleTimeoutMs });
            return { ...baseResult, goalStatus, candidateStatus: 'timeout', reason: 'max_wall_ms_exceeded', settled: ab.settled };
          }

          const timeoutSlice = Math.min(maxWallMs - elapsed, settleGraceMs);
          await waiter.wait(timeoutSlice, externalAbort.signal);

          // Check whether a session_settled arrived and quiesced (no continuation turn started during grace window).
          if (settledEvents > handledSettledCount) {
            handledSettledCount = settledEvents;
            lastActivityAt = Date.now();
          } else if (settledEvents > 0 && lastActivityAt > 0 && Date.now() - lastActivityAt >= settleGraceMs) {
            // Quiescence reached after session_settled: query authoritative goal status via `goal {op:'get'}` once.
            let confirmedStatus: string | undefined;
            const seqBeforeGet = goalEventSeq;
            try {
              const getResp = await sendGoalRpcOp(bridge, 'get', {}, { timeoutMs: 5_000 });
              if (getResp.success) {
                if (goalEventSeq === seqBeforeGet) updateFromPayload(unwrapRpcData(getResp), false);
                confirmedStatus = typeof latestGoal?.status === 'string' ? latestGoal.status : undefined;
              }
            } catch {
              confirmedStatus = goalStatus;
            }
            const mapped = mapGoalStatusToCandidate(confirmedStatus ?? goalStatus, opts.tokenBudget);
            if (confirmedStatus === 'complete' || confirmedStatus === 'completed') {
              return { ...baseResult, goalStatus: confirmedStatus, candidateStatus: 'completed', reason: 'goal_complete_confirmed_via_get_after_settle', settled: true };
            }
            if (confirmedStatus === 'budget-limited' || confirmedStatus === 'budget_limited') {
              return { ...baseResult, goalStatus: confirmedStatus, candidateStatus: 'budget_limited', reason: 'goal_budget_limited_confirmed_via_get_after_settle', settled: true };
            }
            if (confirmedStatus === 'paused') {
              return { ...baseResult, goalStatus: confirmedStatus, candidateStatus: 'paused', reason: 'goal_paused_after_settle', settled: true };
            }
            if (confirmedStatus === 'dropped') {
              return { ...baseResult, goalStatus: confirmedStatus, candidateStatus: 'dropped', reason: 'goal_dropped_after_settle', settled: true };
            }
            // Goal still active after session_settled with no continuation: inconclusive, not self-reported pass.
            void mapped;
            return {
              ...baseResult,
              goalStatus: confirmedStatus ?? goalStatus,
              candidateStatus: 'inconclusive',
              reason: 'session_settled_with_active_goal_after_grace',
              settled: true,
            };
          }
        }
      } finally {
        opts.signal?.removeEventListener('abort', onExternalAbort);
      }
    } finally {
      closed = true;
      offFrame();
      offRt();
    }
  } finally {
    bridge.close();
  }
}


export async function enterPlanModeBestEffort(handle: unknown, bridge: OmpRpcBridge, timeoutMs = 15_000): Promise<void> {
  const hr = handle as HandleRecord;
  const customEnter = getFn(hr, 'enterPlanMode');
  if (customEnter) {
    await customEnter.call(hr);
    return;
  }
  if (bridge.hasRawRpc) {
    const candidates: Array<Record<string, unknown>> = [
      { type: 'set_plan_mode', enabled: true },
      { type: 'plan', action: 'enter', enabled: true },
      { type: 'set_mode', mode: 'plan' },
      { type: 'prompt', message: '/plan on' },
    ];
    for (const cmd of candidates) {
      try {
        const resp = await bridge.request(cmd, { timeoutMs });
        if (resp.success) return;
      } catch {
        // Try next candidate.
      }
    }
  }
  const cfg = getFn(hr, 'configure');
  if (cfg) {
    await cfg.call(hr, { mode: 'plan' });
    return;
  }
  throw new OmpGoalPhaseError('plan_mode_enter_failed', 'Unable to enter plan mode on this omp handle');
}

export async function exitPlanModeBestEffort(handle: unknown, bridge: OmpRpcBridge, timeoutMs = 15_000): Promise<void> {
  const hr = handle as HandleRecord;
  const customExit = getFn(hr, 'exitPlanMode');
  if (customExit) {
    await customExit.call(hr);
    return;
  }
  if (bridge.hasRawRpc) {
    const candidates: Array<Record<string, unknown>> = [
      { type: 'set_plan_mode', enabled: false },
      { type: 'plan', action: 'exit', enabled: false },
      { type: 'set_mode', mode: 'none' },
      { type: 'prompt', message: '/plan off' },
    ];
    for (const cmd of candidates) {
      try {
        const resp = await bridge.request(cmd, { timeoutMs });
        if (resp.success) return;
      } catch {
        // Try next candidate.
      }
    }
  }
  const cfg = getFn(hr, 'configure');
  if (cfg && !bridge.hasRawRpc) {
    await cfg.call(hr, { mode: 'default' });
    return;
  }
  throw new OmpGoalPhaseError('plan_mode_exit_failed', 'Unable to exit plan mode cleanly on this omp handle');
}
