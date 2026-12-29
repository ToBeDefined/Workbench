import type { DeviceLease, DeviceTarget } from '@wb/contracts/devices';
import type { DeviceBrokerPort, TimerPort } from './ports.js';

export interface CleanupPolicyDecision {
  level: 'none' | 'L1' | 'L2';
  reason: string;
  mustNotErase: boolean;
}

export function planCleanupPolicy(policy: string | undefined, targetState?: DeviceTarget['state'], ownedByWorkbench = true): CleanupPolicyDecision {
  if (!ownedByWorkbench) {
    return { level: 'none', reason: 'device_not_owned_by_workbench_no_reset_allowed', mustNotErase: true };
  }
  const p = (policy ?? 'L1').trim().toUpperCase();
  if (p === 'L0' || p === 'NONE' || p === 'OFF') {
    if (targetState === 'dirty') return { level: 'L1', reason: 'dirty_target_upgrades_none_to_l1', mustNotErase: true };
    return { level: 'none', reason: 'explicit_no_cleanup_policy', mustNotErase: true };
  }
  if (p === 'L2' || p === 'ERASE' || targetState === 'dirty') {
    return { level: 'L2', reason: targetState === 'dirty' ? 'dirty_target_requires_l2' : 'explicit_l2_cleanup_policy', mustNotErase: false };
  }
  return { level: 'L1', reason: 'default_l1_cleanup_policy', mustNotErase: false };
}

const realTimer: TimerPort = {
  setInterval: (fn, ms) => {
    const h = setInterval(fn, ms);
    if (typeof h.unref === 'function') h.unref();
    return h;
  },
  clearInterval: (handle) => {
    clearInterval(handle as ReturnType<typeof setInterval>);
  },
};

export interface LeaseLifecycleOptions {
  broker: DeviceBrokerPort;
  lease: DeviceLease;
  ttlMs?: number | undefined;
  heartbeatIntervalMs?: number | undefined;
  timer?: TimerPort | undefined;
  onHeartbeatError?: ((err: unknown) => void) | undefined;
}

export interface LeaseReleaseOutcome {
  attempted: boolean;
  released: boolean;
  finalState: string;
  error?: string | undefined;
}

export class LeaseLifecycle {
  readonly broker: DeviceBrokerPort;
  readonly lease: DeviceLease;
  readonly ttlMs: number;
  readonly heartbeatIntervalMs: number;
  readonly timer: TimerPort;

  private handle: unknown = null;
  private started = false;
  private heartbeatStopped = false;
  private released = false;
  private inFlightBeat = false;
  private beatCount = 0;
  private lastBeatError: string | undefined;
  private readonly onHeartbeatError?: ((err: unknown) => void) | undefined;

  constructor(opts: LeaseLifecycleOptions) {
    this.broker = opts.broker;
    this.lease = opts.lease;
    this.ttlMs = opts.ttlMs ?? 60_000;
    this.heartbeatIntervalMs = Math.max(5, opts.heartbeatIntervalMs ?? Math.min(15_000, Math.floor(this.ttlMs / 3)));
    this.timer = opts.timer ?? realTimer;
    this.onHeartbeatError = opts.onHeartbeatError;
  }

  get heartbeatTicks(): number {
    return this.beatCount;
  }

  get isReleased(): boolean {
    return this.released;
  }

  get lastError(): string | undefined {
    return this.lastBeatError;
  }

  start(): void {
    if (this.started || this.released) return;
    this.started = true;
    this.heartbeatStopped = false;
    if (this.broker.heartbeat) {
      this.handle = this.timer.setInterval(() => {
        void this.heartbeatNow();
      }, this.heartbeatIntervalMs);
    }
  }

  stopHeartbeat(): void {
    this.heartbeatStopped = true;
    if (this.handle !== null) {
      try { this.timer.clearInterval(this.handle); } catch { /* ignore */ }
      this.handle = null;
    }
  }

  async heartbeatNow(): Promise<boolean> {
    if (this.released || this.heartbeatStopped || !this.broker.heartbeat || this.inFlightBeat) return false;
    this.inFlightBeat = true;
    try {
      await this.broker.heartbeat(this.lease.leaseId, this.lease.fencingToken, this.ttlMs);
      this.beatCount += 1;
      return true;
    } catch (err) {
      this.lastBeatError = err instanceof Error ? err.message : String(err);
      this.onHeartbeatError?.(err);
      return false;
    } finally {
      this.inFlightBeat = false;
    }
  }

  async release(finalState: 'clean' | 'dirty', reason?: string): Promise<LeaseReleaseOutcome> {
    if (this.released) {
      return { attempted: false, released: true, finalState };
    }
    this.released = true;
    this.stopHeartbeat();

    const opts = {
      finalState,
      fencingToken: this.lease.fencingToken,
      ...(reason !== undefined ? { reason } : {}),
    };

    try {
      await this.broker.release(this.lease.leaseId, opts);
      return { attempted: true, released: true, finalState };
    } catch (err1) {
      // Retry once so transient DB/driver release errors never leak device lock.
      try {
        await this.broker.release(this.lease.leaseId, opts);
        return { attempted: true, released: true, finalState };
      } catch (err2) {
        return {
          attempted: true,
          released: false,
          finalState,
          error: `${(err1 as Error)?.message ?? String(err1)}; retry: ${(err2 as Error)?.message ?? String(err2)}`,
        };
      }
    }
  }
}
