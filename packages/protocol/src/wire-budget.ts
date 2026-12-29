import { REMOTE_RATE_LIMITS } from './rate-limit.js';

export interface SubscriptionBudgetOptions {
  windowMs?: number | undefined;
  maxBytesPerWindow?: number | undefined;
  maxFramesPerWindow?: number | undefined;
  maxSubscriptionsPerPrincipal?: number | undefined;
  maxConsecutiveViolations?: number | undefined;
  idleTtlMs?: number | undefined;
  nowFn?: (() => number) | undefined;
}

interface FrameStamp {
  ts: number;
  bytes: number;
}

interface ConnWindow {
  connId: string;
  principalId?: string | undefined;
  frames: FrameStamp[];
  violations: number;
  lastSeenAtMs: number;
  createdAtMs: number;
}

interface SubEntry {
  subId: string;
  connId?: string | undefined;
  principalId: string;
  lastSeenAtMs: number;
}

export type BudgetAction = 'allow' | 'throttle' | 'disconnect';

export interface FrameBudgetDecision {
  action: BudgetAction;
  reason: string;
  allowed: boolean;
  bytesInWindow: number;
  framesInWindow: number;
  retryAfterMs: number;
}

export interface SubscriptionRegisterResult {
  ok: boolean;
  allowed: boolean;
  action: BudgetAction;
  reason: string;
  activeCount: number;
}

export class SubscriptionBudget {
  readonly windowMs: number;
  readonly maxBytesPerWindow: number;
  readonly maxFramesPerWindow: number;
  readonly maxSubscriptionsPerPrincipal: number;
  private readonly maxViolationsBeforeDisconnect: number;
  private readonly idleTtlMs: number;
  private readonly nowFn: () => number;

  private readonly conns = new Map<string, ConnWindow>();
  private readonly subs = new Map<string, SubEntry>();
  private readonly principalCounts = new Map<string, Set<string>>();

  constructor(options: SubscriptionBudgetOptions = {}) {
    this.windowMs = options.windowMs ?? REMOTE_RATE_LIMITS.subscriptionBudget.windowMs;
    this.maxBytesPerWindow = options.maxBytesPerWindow ?? REMOTE_RATE_LIMITS.subscriptionBudget.maxBytesPerWindow;
    this.maxFramesPerWindow = options.maxFramesPerWindow ?? REMOTE_RATE_LIMITS.subscriptionBudget.maxFramesPerWindow;
    this.maxSubscriptionsPerPrincipal = options.maxSubscriptionsPerPrincipal ?? REMOTE_RATE_LIMITS.subscriptionBudget.maxSubscriptionsPerPrincipal;
    this.maxViolationsBeforeDisconnect = options.maxConsecutiveViolations ?? 5;
    this.idleTtlMs = options.idleTtlMs ?? Math.max(this.windowMs * 2, 120_000);
    this.nowFn = options.nowFn ?? Date.now;
  }

  get size(): number {
    return this.conns.size;
  }

  get connectionCount(): number {
    return this.conns.size;
  }

  get subscriptionCount(): number {
    return this.subs.size;
  }

  private getOrCreateConn(connId: string, now: number, principalId?: string): ConnWindow {
    let c = this.conns.get(connId);
    if (!c) {
      c = { connId, frames: [], violations: 0, lastSeenAtMs: now, createdAtMs: now, ...(principalId !== undefined ? { principalId } : {}) };
      this.conns.set(connId, c);
    } else {
      c.lastSeenAtMs = now;
      if (principalId !== undefined && c.principalId === undefined) c.principalId = principalId;
    }
    return c;
  }

  private pruneWindow(c: ConnWindow, now: number): void {
    const cutoff = now - this.windowMs;
    while (c.frames.length > 0 && c.frames[0].ts <= cutoff) {
      c.frames.shift();
    }
  }

  trackFrame(connId: string, bytes: number, nowOrPrincipal?: number | string, nowArg?: number): FrameBudgetDecision {
    let now: number;
    let principalId: string | undefined;
    if (typeof nowOrPrincipal === 'string') {
      principalId = nowOrPrincipal;
      now = nowArg ?? this.nowFn();
    } else {
      now = nowOrPrincipal ?? this.nowFn();
    }
    const n = Number.isFinite(bytes) && bytes > 0 ? bytes : 0;
    const c = this.getOrCreateConn(connId, now, principalId);
    this.pruneWindow(c, now);
    const curBytes = c.frames.reduce((acc, f) => acc + f.bytes, 0);
    const nextBytes = curBytes + n;
    const nextFrames = c.frames.length + 1;

    const exceedsBytes = nextBytes > this.maxBytesPerWindow;
    const exceedsFrames = nextFrames > this.maxFramesPerWindow;

    if (exceedsBytes || exceedsFrames) {
      c.violations += 1;
      const action: BudgetAction = c.violations >= this.maxViolationsBeforeDisconnect ? 'disconnect' : 'throttle';
      const oldest = c.frames[0];
      const retryAfterMs = oldest ? Math.max(1, oldest.ts + this.windowMs - now) : this.windowMs;
      return {
        action,
        reason: action === 'disconnect' ? 'repeated_budget_violation_disconnect' : (exceedsBytes ? 'outbound_bytes_window_exceeded' : 'outbound_frames_window_exceeded'),
        allowed: false,
        bytesInWindow: curBytes,
        framesInWindow: c.frames.length,
        retryAfterMs,
      };
    }

    c.frames.push({ ts: now, bytes: n });
    c.violations = 0;
    return {
      action: 'allow',
      reason: 'within_budget',
      allowed: true,
      bytesInWindow: nextBytes,
      framesInWindow: nextFrames,
      retryAfterMs: 0,
    };
  }

  registerSubscription(input: { principalId: string; subId: string; connId?: string | undefined; now?: number | undefined }): SubscriptionRegisterResult;
  registerSubscription(principalId: string, subId: string, connId?: string, now?: number): SubscriptionRegisterResult;
  registerSubscription(
    a: string | { principalId: string; subId: string; connId?: string | undefined; now?: number | undefined },
    b?: string,
    c?: string,
    d?: number,
  ): SubscriptionRegisterResult {
    let principalId: string;
    let subId: string;
    let connId: string | undefined;
    let now: number;
    if (typeof a === 'string') {
      principalId = a;
      subId = b ?? subIdFallback(a);
      connId = c;
      now = d ?? this.nowFn();
    } else {
      principalId = a.principalId;
      subId = a.subId;
      connId = a.connId;
      now = a.now ?? this.nowFn();
    }

    let set = this.principalCounts.get(principalId);
    if (!set) {
      set = new Set<string>();
      this.principalCounts.set(principalId, set);
    }

    if (!this.subs.has(subId) && set.size >= this.maxSubscriptionsPerPrincipal) {
      return {
        ok: false,
        allowed: false,
        action: 'throttle',
        reason: 'max_concurrent_subscriptions_per_principal_exceeded',
        activeCount: set.size,
      };
    }

    const existing = this.subs.get(subId);
    this.subs.set(subId, { subId, principalId, ...(connId !== undefined ? { connId } : (existing?.connId !== undefined ? { connId: existing.connId } : {})), lastSeenAtMs: now });
    set.add(subId);
    if (connId !== undefined) this.getOrCreateConn(connId, now, principalId);
    return {
      ok: true,
      allowed: true,
      action: 'allow',
      reason: 'subscription_registered',
      activeCount: set.size,
    };
  }

  addSubscription(principalId: string, subId: string, connId?: string): SubscriptionRegisterResult {
    return this.registerSubscription(principalId, subId, connId);
  }

  unsubscribe(subId: string): boolean {
    const sub = this.subs.get(subId);
    if (!sub) return false;
    this.subs.delete(subId);
    const set = this.principalCounts.get(sub.principalId);
    if (set) {
      set.delete(subId);
      if (set.size === 0) this.principalCounts.delete(sub.principalId);
    }
    return true;
  }

  releaseSubscription(subId: string): boolean {
    return this.unsubscribe(subId);
  }

  releaseConnection(connId: string): number {
    let removed = this.conns.delete(connId) ? 1 : 0;
    for (const [subId, sub] of this.subs.entries()) {
      if (sub.connId === connId || subId === connId) {
        if (this.unsubscribe(subId)) removed += 1;
      }
    }
    return removed;
  }

  unregisterConnection(connId: string): number {
    return this.releaseConnection(connId);
  }

  removeConnection(connId: string): void {
    this.releaseConnection(connId);
  }

  releasePrincipal(principalId: string): void {
    const existing = this.principalCounts.get(principalId);
    if (existing) {
      for (const subId of existing) this.unsubscribe(subId);
    }
    this.principalCounts.delete(principalId);
  }

  getPrincipalSubscriptionCount(principalId: string): number {
    return this.principalCounts.get(principalId)?.size ?? 0;
  }

  activeSubscriptionCount(principalId: string): number {
    return this.getPrincipalSubscriptionCount(principalId);
  }

  getWindowUsage(connId: string, now = this.nowFn()): { bytesInWindow: number; framesInWindow: number } {
    const c = this.conns.get(connId);
    if (!c) return { bytesInWindow: 0, framesInWindow: 0 };
    this.pruneWindow(c, now);
    return { bytesInWindow: c.frames.reduce((acc, f) => acc + f.bytes, 0), framesInWindow: c.frames.length };
  }

  sweepIdle(now = this.nowFn()): number {
    let removed = 0;
    for (const [connId, c] of this.conns.entries()) {
      if (now - c.lastSeenAtMs > this.idleTtlMs) {
        this.releaseConnection(connId);
        removed += 1;
      }
    }
    for (const [subId, s] of this.subs.entries()) {
      if (now - s.lastSeenAtMs > this.idleTtlMs) {
        this.unsubscribe(subId);
        removed += 1;
      }
    }
    return removed;
  }

  sweep(now = this.nowFn()): number {
    return this.sweepIdle(now);
  }
}

function subIdFallback(seed: string): string {
  return `sub-${seed}`;
}
