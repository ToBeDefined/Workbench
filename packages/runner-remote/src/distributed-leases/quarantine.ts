export const QUARANTINE_STATUSES = ['healthy', 'suspect', 'quarantined', 'draining_recover', 'online'] as const;
export type QuarantineStatus = (typeof QUARANTINE_STATUSES)[number];

export type QuarantineEventType =
  | 'heartbeat_delayed'
  | 'heartbeat_ok'
  | 'heartbeat_timeout'
  | 'lease_ttl_expired'
  | 'fencing_conflict'
  | 'generation_mismatch'
  | 'quarantine'
  | 'reconcile_started'
  | 'reconcile_completed';

export interface QuarantineEvent {
  type: QuarantineEventType | string;
  reason?: string | undefined;
  now?: number | undefined;
}

export interface QuarantineMachineState {
  status: QuarantineStatus;
  missedHeartbeats: number;
  reason: string | null;
  updatedAt: number;
}

export interface QuarantineEffect {
  type: 'cancel_queued' | 'mark_attempt_unknown' | 'mark_in_flight_unknown' | 'record_audit' | 'exclude_from_placement' | 'include_in_placement';
  runnerId?: string | undefined;
  reason?: string | undefined;
  targetState?: string | undefined;
  status?: string | undefined;
}

export const ALLOWED_QUARANTINE_EFFECT_TYPES = Object.freeze([
  'cancel_queued',
  'mark_attempt_unknown',
  'mark_in_flight_unknown',
  'record_audit',
  'exclude_from_placement',
  'include_in_placement',
]);

function normalizeMachineState(input: QuarantineMachineState | QuarantineStatus | string): QuarantineMachineState {
  if (typeof input === 'string') {
    const status: QuarantineStatus = (QUARANTINE_STATUSES as readonly string[]).includes(input) ? (input as QuarantineStatus) : 'healthy';
    return { status, missedHeartbeats: 0, reason: null, updatedAt: 0 };
  }
  return {
    status: input?.status ?? 'healthy',
    missedHeartbeats: input?.missedHeartbeats ?? 0,
    reason: input?.reason ?? null,
    updatedAt: input?.updatedAt ?? 0,
  };
}

export function reduceQuarantine(
  inputState: QuarantineMachineState | QuarantineStatus,
  event: QuarantineEvent,
  options: { runnerId?: string; missedThreshold?: number } = {},
): { state: QuarantineMachineState; status: QuarantineStatus; effects: QuarantineEffect[] } {
  const s = normalizeMachineState(inputState);
  const now = event.now ?? Date.now();
  const threshold = options.missedThreshold ?? 2;
  const rid = options.runnerId;
  let next: QuarantineMachineState = { ...s, updatedAt: now };
  const effects: QuarantineEffect[] = [];

  switch (event.type) {
    case 'heartbeat_delayed':
      if (s.status !== 'quarantined' && s.status !== 'draining_recover') {
        const misses = s.missedHeartbeats + 1;
        next.missedHeartbeats = misses;
        next.status = misses >= threshold ? 'suspect' : s.status === 'online' ? 'healthy' : s.status;
        if (next.status === 'suspect' && s.status !== 'suspect') {
          effects.push({ type: 'record_audit', runnerId: rid, reason: `heartbeat_delayed:${misses}` });
        }
      }
      break;

    case 'heartbeat_ok':
      if (s.status !== 'quarantined' && s.status !== 'draining_recover') {
        next.status = 'healthy';
        next.missedHeartbeats = 0;
      }
      break;

    case 'heartbeat_timeout':
    case 'lease_ttl_expired':
    case 'fencing_conflict':
    case 'generation_mismatch':
    case 'quarantine': {
      const reason = event.reason ?? event.type;
      const alreadyQuarantined = s.status === 'quarantined';
      next = { status: 'quarantined', missedHeartbeats: s.missedHeartbeats, reason, updatedAt: now };
      if (!alreadyQuarantined) {
        effects.push(
          { type: 'exclude_from_placement', runnerId: rid, reason },
          { type: 'cancel_queued', runnerId: rid, reason },
          { type: 'mark_attempt_unknown', runnerId: rid, targetState: 'interrupted_unknown', status: 'interrupted_unknown', reason },
          { type: 'record_audit', runnerId: rid, reason },
        );
      }
      break;
    }

    case 'reconcile_started':
      if (s.status === 'quarantined') {
        next.status = 'draining_recover';
        effects.push({ type: 'record_audit', runnerId: rid, reason: event.reason ?? 'reconcile_started' });
      }
      break;

    case 'reconcile_completed':
      if (s.status === 'draining_recover') {
        next.status = 'online';
        next.missedHeartbeats = 0;
        next.reason = null;
        effects.push({ type: 'include_in_placement', runnerId: rid, reason: 'reconcile_completed' });
      }
      break;

    default:
      break;
  }

  return { state: next, status: next.status, effects };
}

export interface QuarantineTransitionLog {
  runnerId: string;
  from: QuarantineStatus;
  to: QuarantineStatus;
  reason: string;
  effects: QuarantineEffect[];
  at: number;
}

export interface QuarantineManagerOptions {
  now?: (() => number) | undefined;
  registry?: { setStatus(runnerId: string, status: 'online' | 'quarantined' | 'reconciling' | 'offline' | 'draining'): boolean } | undefined;
  onEffect?: ((effect: QuarantineEffect, runnerId: string) => void) | undefined;
}

export class QuarantineManager {
  private readonly states = new Map<string, QuarantineMachineState>();
  private readonly opts: QuarantineManagerOptions;
  readonly history: QuarantineTransitionLog[] = [];
  readonly cancelledQueued: Array<{ runnerId: string; reason: string }> = [];
  readonly interruptedUnknown: Array<{ runnerId: string; reason: string; status: 'interrupted_unknown' }> = [];
  readonly auditLog: Array<{ runnerId: string; reason: string; at: number }> = [];

  constructor(options: QuarantineManagerOptions = {}) {
    this.opts = options;
  }

  private apply(runnerId: string, event: QuarantineEvent) {
    const prev = this.states.get(runnerId) ?? { status: 'healthy', missedHeartbeats: 0, reason: null, updatedAt: this.now() };
    const res = reduceQuarantine(prev, event, { runnerId });
    this.states.set(runnerId, res.state);

    for (const eff of res.effects) {
      if (eff.type === 'cancel_queued') this.cancelledQueued.push({ runnerId, reason: eff.reason ?? event.type });
      else if (eff.type === 'mark_attempt_unknown' || eff.type === 'mark_in_flight_unknown') {
        this.interruptedUnknown.push({ runnerId, reason: eff.reason ?? event.type, status: 'interrupted_unknown' });
      } else if (eff.type === 'record_audit') this.auditLog.push({ runnerId, reason: eff.reason ?? event.type, at: this.now() });
      this.opts.onEffect?.(eff, runnerId);
    }

    if (prev.status !== res.status || res.state.reason !== prev.reason) {
      this.history.push({ runnerId, from: prev.status, to: res.status, reason: res.state.reason ?? event.type, effects: res.effects, at: this.now() });
      if (this.opts.registry) {
        if (res.status === 'quarantined') this.opts.registry.setStatus(runnerId, 'quarantined');
        else if (res.status === 'online' || res.status === 'healthy') this.opts.registry.setStatus(runnerId, 'online');
        else if (res.status === 'draining_recover') this.opts.registry.setStatus(runnerId, 'reconciling');
      }
    }
    return { status: res.status, state: res.state, effects: res.effects };
  }

  private now(): number {
    return this.opts.now ? this.opts.now() : Date.now();
  }

  quarantine(runnerId: string, reason: string): ReturnType<QuarantineManager['apply']> {
    return this.apply(runnerId, { type: 'quarantine', reason });
  }

  reportHeartbeatDelayed(runnerId: string): ReturnType<QuarantineManager['apply']> {
    return this.apply(runnerId, { type: 'heartbeat_delayed' });
  }

  reportHeartbeat(runnerId: string): ReturnType<QuarantineManager['apply']> {
    return this.apply(runnerId, { type: 'heartbeat_ok' });
  }

  reportFencingConflict(runnerId: string, detail = 'fencing_token_conflict'): ReturnType<QuarantineManager['apply']> {
    return this.apply(runnerId, { type: 'fencing_conflict', reason: detail });
  }

  reportGenerationMismatch(runnerId: string, detail = 'runner_generation_mismatch'): ReturnType<QuarantineManager['apply']> {
    return this.apply(runnerId, { type: 'generation_mismatch', reason: detail });
  }

  reconcile(runnerId: string): ReturnType<QuarantineManager['apply']> {
    return this.apply(runnerId, { type: 'reconcile_started' });
  }

  completeReconcile(runnerId: string): ReturnType<QuarantineManager['apply']> {
    return this.apply(runnerId, { type: 'reconcile_completed' });
  }

  getState(runnerId: string): QuarantineMachineState {
    const s = this.states.get(runnerId);
    return s ? { ...s } : { status: 'healthy', missedHeartbeats: 0, reason: null, updatedAt: this.now() };
  }

  canAssignNewWork(runnerId: string): boolean {
    const s = this.getState(runnerId).status;
    return s === 'healthy' || s === 'online';
  }
}
