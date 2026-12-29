export interface PersistedWorkflowTimer {
  timerId: string;
  runId: string;
  nodeId?: string | undefined;
  kind: string;
  fireAt: number;
  status: 'pending' | 'fired' | 'cancelled';
  payload?: unknown;
  createdAt: number;
}

export type TimerOp =
  | {
      op: 'schedule';
      timerId: string;
      runId: string;
      nodeId?: string | undefined;
      kind: string;
      fireAt: number;
      delayMs: number;
      payload?: unknown;
    }
  | { op: 'cancel'; timerId: string; runId: string };

export interface ScheduleTimerInput {
  timerId: string;
  runId: string;
  nodeId?: string | undefined;
  kind: string;
  fireAt: number;
  payload?: unknown;
}

export function scheduleTimerInMap(
  timers: Record<string, PersistedWorkflowTimer>,
  input: ScheduleTimerInput,
  now: number,
): { timers: Record<string, PersistedWorkflowTimer>; timerOp: TimerOp } {
  const next: Record<string, PersistedWorkflowTimer> = { ...timers };
  const entry: PersistedWorkflowTimer = {
    timerId: input.timerId,
    runId: input.runId,
    kind: input.kind,
    fireAt: input.fireAt,
    status: 'pending',
    createdAt: next[input.timerId]?.createdAt ?? now,
  };
  if (input.nodeId !== undefined) entry.nodeId = input.nodeId;
  if (input.payload !== undefined) entry.payload = input.payload;
  next[input.timerId] = entry;

  const timerOp: TimerOp = {
    op: 'schedule',
    timerId: input.timerId,
    runId: input.runId,
    kind: input.kind,
    fireAt: input.fireAt,
    delayMs: Math.max(0, input.fireAt - now),
  };
  if (input.nodeId !== undefined) timerOp.nodeId = input.nodeId;
  if (input.payload !== undefined) timerOp.payload = input.payload;
  return { timers: next, timerOp };
}

export function cancelTimersForNode(
  timers: Record<string, PersistedWorkflowTimer>,
  runId: string,
  nodeId: string,
): { timers: Record<string, PersistedWorkflowTimer>; ops: TimerOp[] } {
  const next: Record<string, PersistedWorkflowTimer> = { ...timers };
  const ops: TimerOp[] = [];
  for (const [id, t] of Object.entries(next)) {
    if (t.runId === runId && t.nodeId === nodeId && t.status === 'pending') {
      next[id] = { ...t, status: 'cancelled' };
      ops.push({ op: 'cancel', timerId: id, runId });
    }
  }
  return { timers: next, ops };
}

export function cancelTimerById(
  timers: Record<string, PersistedWorkflowTimer>,
  timerId: string,
): { timers: Record<string, PersistedWorkflowTimer>; ops: TimerOp[] } {
  const t = timers[timerId];
  if (!t || t.status !== 'pending') return { timers, ops: [] };
  return {
    timers: { ...timers, [timerId]: { ...t, status: 'cancelled' } },
    ops: [{ op: 'cancel', timerId, runId: t.runId }],
  };
}

export function markTimerFired(timers: Record<string, PersistedWorkflowTimer>, timerId: string): Record<string, PersistedWorkflowTimer> {
  const t = timers[timerId];
  if (!t || t.status !== 'pending') return timers;
  return { ...timers, [timerId]: { ...t, status: 'fired' } };
}

export function parsePaceMs(pace: string | undefined): number | undefined {
  if (!pace) return undefined;
  const m = /^(\d+(?:\.\d+)?)\s*(ms|s|m)?$/i.exec(pace.trim());
  if (!m) return undefined;
  const val = Number(m[1]);
  const unit = (m[2] ?? 'ms').toLowerCase();
  if (!Number.isFinite(val)) return undefined;
  if (unit === 'm') return val * 60_000;
  if (unit === 's') return val * 1_000;
  return val;
}
