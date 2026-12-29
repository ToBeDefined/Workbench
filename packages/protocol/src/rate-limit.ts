function deepFreeze<T>(obj: T): T {
  if (obj && typeof obj === 'object' && !Object.isFrozen(obj)) {
    Object.freeze(obj);
    for (const val of Object.values(obj as Record<string, unknown>)) deepFreeze(val);
  }
  return obj;
}

export const REMOTE_RATE_LIMITS = deepFreeze({
  handshake: {
    perIpPerMinute: 20,
    burst: 5,
    ratePerSecond: 20 / 60,
    maxUnauthPerIp: 16,
    handshakeTimeoutMs: 5_000,
  },
  sessionExchange: {
    perIpPerMinute: 10,
    burst: 5,
    ratePerSecond: 10 / 60,
    maxFailuresPerIp: 5,
    failureBanMs: 15 * 60_000,
    tokenMaxAttempts: 5,
  },
  passwordLogin: {
    bcryptCost: 12,
    maxPasswordBytes: 72,
    maxConcurrentVerify: 2,
    maxQueueLength: 16,
    queueFullStatus: 429,
  },
  businessMutation: {
    'gate:resolve': { perMinute: 60, burst: 20, ratePerSecond: 1 },
    'task:submit': { perMinute: 10, burst: 3, ratePerSecond: 10 / 60 },
    'task:steer': { perMinute: 30, burst: 10, ratePerSecond: 0.5 },
    'task:interrupt': { perMinute: 30, burst: 10, ratePerSecond: 0.5 },
  },
  wssInbound: {
    sustainedPerSecond: 100,
    ratePerSecond: 100,
    burst: 500,
    maxFrameBytes: 1_048_576,
    closeCodeMessageTooBig: 1009,
  },
  runnerInbound: {
    sustainedPerSecond: 200,
    ratePerSecond: 200,
    burst: 1_000,
  },
  artifactUpload: {
    maxBytesPerTask: 5 * 1024 * 1024 * 1024,
    maxBytes: 5 * 1024 * 1024 * 1024,
  },
  authFailure: {
    maxFailures: 5,
    banDurationMs: 15 * 60_000,
    windowMs: 15 * 60_000,
  },
  subscriptionBudget: {
    windowMs: 60_000,
    maxBytesPerWindow: 20 * 1024 * 1024,
    maxFramesPerWindow: 2_000,
    maxSubscriptionsPerPrincipal: 8,
  },
  udsOwnerInternal: {
    ratePerSecond: 500,
    burst: 2_000,
  },
  // Flat convenience aliases referenced by guards
  unauthMaxPerIp: 16,
  handshakeTimeoutMs: 5_000,
  wssRatePerSecond: 100,
  wssBurst: 500,
  maxFrameBytes: 1_048_576,
  runnerRatePerSecond: 200,
  runnerBurst: 1_000,
  maxTaskUploadBytes: 5 * 1024 * 1024 * 1024,
  maxSubscriptionsPerPrincipal: 8,
  maxOutboundBytesPerWindow: 20 * 1024 * 1024,
  maxOutboundFramesPerWindow: 2_000,
  subscriptionWindowMs: 60_000,
  authBanMs: 15 * 60_000,
  authMaxFailures: 5,
});

export function isLoopbackIp(ip: string | undefined | null): boolean {
  if (!ip || typeof ip !== 'string') return false;
  const clean = ip.replace(/^\[|\]$/g, '').toLowerCase();
  if (clean === '::1') return true;
  if (clean.startsWith('::ffff:127.')) return true;
  if (/^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(clean)) return true;
  return false;
}

export type RequestChannelKind = 'uds-owner' | 'tcp' | string;

export function classifyRequestChannel(input: { channelKind?: string | undefined; remoteIp?: string | undefined }): 'uds-owner' | 'tcp' {
  // NEVER infer owner exemption from loopback IP (OpenClaw GHSA-jmmg-jqc7-5qf4 lesson).
  return input.channelKind === 'uds-owner' ? 'uds-owner' : 'tcp';
}

export function isOwnerChannel(channelKind: string | undefined): boolean {
  return channelKind === 'uds-owner';
}

export function dimensionKeys(dim: { ip?: string | undefined; principalId?: string | undefined; sessionId?: string | undefined }): string[] {
  const out: string[] = [];
  if (dim.ip) out.push(`ip:${dim.ip}`);
  if (dim.principalId) out.push(`principal:${dim.principalId}`);
  if (dim.sessionId) out.push(`session:${dim.sessionId}`);
  return out;
}

export interface RateCheckResult {
  allowed: boolean;
  remaining: number;
  retryAfterMs: number;
}

interface BucketState {
  tokens: number;
  lastRefillMs: number;
  lastSeenMs: number;
}

export interface TokenBucketPolicy {
  ratePerSecond: number;
  burst: number;
}

export interface TokenBucketLimiterOptions {
  ratePerSecond?: number | undefined;
  burst?: number | undefined;
  capacity?: number | undefined;
  nowFn?: (() => number) | undefined;
  idleTtlMs?: number | undefined;
  maxBuckets?: number | undefined;
  policies?: Record<string, TokenBucketPolicy> | undefined;
  udsOwnerRatePerSecond?: number | undefined;
  udsOwnerBurst?: number | undefined;
}

export class TokenBucketLimiter {
  readonly ratePerSecond: number;
  readonly burst: number;
  private readonly nowFn: () => number;
  private readonly idleTtlMs: number;
  private readonly maxBuckets: number;
  private readonly policies: Record<string, TokenBucketPolicy>;
  private readonly udsRate: number;
  private readonly udsBurst: number;
  private readonly buckets = new Map<string, BucketState>();

  constructor(options: TokenBucketLimiterOptions = {}) {
    this.ratePerSecond = options.ratePerSecond ?? REMOTE_RATE_LIMITS.wssInbound.ratePerSecond;
    this.burst = options.burst ?? options.capacity ?? REMOTE_RATE_LIMITS.wssInbound.burst;
    this.nowFn = options.nowFn ?? Date.now;
    this.idleTtlMs = options.idleTtlMs ?? 10 * 60_000;
    this.maxBuckets = options.maxBuckets ?? 50_000;
    this.policies = options.policies ?? {};
    this.udsRate = options.udsOwnerRatePerSecond ?? REMOTE_RATE_LIMITS.udsOwnerInternal.ratePerSecond;
    this.udsBurst = options.udsOwnerBurst ?? REMOTE_RATE_LIMITS.udsOwnerInternal.burst;
  }

  get size(): number {
    return this.buckets.size;
  }

  private bucketFor(mapKey: string, rate: number, burst: number, now: number): BucketState {
    let b = this.buckets.get(mapKey);
    if (!b) {
      b = { tokens: burst, lastRefillMs: now, lastSeenMs: now };
      this.buckets.set(mapKey, b);
      if (this.buckets.size > this.maxBuckets) this.evictOldest();
      return b;
    }
    const elapsedSec = Math.max(0, (now - b.lastRefillMs) / 1000);
    b.tokens = Math.min(burst, b.tokens + elapsedSec * rate);
    b.lastRefillMs = now;
    b.lastSeenMs = now;
    return b;
  }

  private consumeOn(b: BucketState, cost: number, rate: number): RateCheckResult {
    if (cost <= 0) return { allowed: true, remaining: Math.floor(Math.max(0, b.tokens)), retryAfterMs: 0 };
    if (b.tokens >= cost) {
      b.tokens -= cost;
      return { allowed: true, remaining: Math.max(0, Math.floor(b.tokens)), retryAfterMs: 0 };
    }
    const deficit = cost - b.tokens;
    const retryAfterMs = rate > 0 ? Math.max(1, Math.ceil((deficit / rate) * 1000)) : 1000;
    return { allowed: false, remaining: Math.max(0, Math.floor(b.tokens)), retryAfterMs };
  }

  check(key: string, cost = 1, now?: number): RateCheckResult {
    const t = now ?? this.nowFn();
    return this.checkNamedPolicy('__default__', key, cost, t);
  }

  checkPolicy(policyName: string, key: string, cost = 1, now?: number): RateCheckResult {
    return this.checkNamedPolicy(policyName, key, cost, now ?? this.nowFn());
  }

  private checkNamedPolicy(policyName: string, key: string, cost: number, now: number): RateCheckResult {
    const pol = policyName === '__default__' ? { ratePerSecond: this.ratePerSecond, burst: this.burst } : (this.policies[policyName] ?? { ratePerSecond: this.ratePerSecond, burst: this.burst });
    const mapKey = `${policyName}|${key}`;
    const b = this.bucketFor(mapKey, pol.ratePerSecond, pol.burst, now);
    return this.consumeOn(b, cost, pol.ratePerSecond);
  }

  /** All-or-nothing multi-dimension check (e.g. ip:<addr>, principal:<id>, session:<id>). */
  checkMulti(keys: readonly string[], cost = 1, now?: number): RateCheckResult {
    const t = now ?? this.nowFn();
    const prepared: Array<{ b: BucketState; cost: number }> = [];
    let minRemaining = Number.POSITIVE_INFINITY;
    for (const k of keys) {
      const b = this.bucketFor(`__default__|${k}`, this.ratePerSecond, this.burst, t);
      prepared.push({ b, cost });
      minRemaining = Math.min(minRemaining, b.tokens);
      if (b.tokens < cost) {
        const retryAfterMs = this.ratePerSecond > 0 ? Math.max(1, Math.ceil(((cost - b.tokens) / this.ratePerSecond) * 1000)) : 1000;
        return { allowed: false, remaining: Math.max(0, Math.floor(minRemaining)), retryAfterMs };
      }
    }
    for (const p of prepared) p.b.tokens -= p.cost;
    const afterMin = prepared.length > 0 ? Math.min(...prepared.map((p) => p.b.tokens)) : 0;
    return { allowed: true, remaining: Math.max(0, Math.floor(afterMin)), retryAfterMs: 0 };
  }

  checkWithChannel(input: { key: string; channelKind?: string | undefined; cost?: number | undefined; now?: number | undefined }): RateCheckResult {
    const t = input.now ?? this.nowFn();
    const cost = input.cost ?? 1;
    if (classifyRequestChannel({ channelKind: input.channelKind }) === 'uds-owner') {
      // Separate internal owner quota bucket (NOT an IP-based bypass and not shared with TCP buckets).
      const b = this.bucketFor(`uds-owner-internal|${input.key}`, this.udsRate, this.udsBurst, t);
      return this.consumeOn(b, cost, this.udsRate);
    }
    return this.check(input.key, cost, t);
  }

  private evictOldest(): void {
    let oldestKey: string | undefined;
    let oldestTs = Number.POSITIVE_INFINITY;
    for (const [k, b] of this.buckets) {
      if (b.lastSeenMs < oldestTs) {
        oldestTs = b.lastSeenMs;
        oldestKey = k;
      }
    }
    if (oldestKey !== undefined) this.buckets.delete(oldestKey);
  }

  sweepIdle(now = this.nowFn()): number {
    let removed = 0;
    for (const [k, b] of this.buckets) {
      if (now - b.lastSeenMs > this.idleTtlMs) {
        this.buckets.delete(k);
        removed += 1;
      }
    }
    return removed;
  }

  sweep(now = this.nowFn()): number {
    return this.sweepIdle(now);
  }

  reset(key?: string): void {
    if (key === undefined) this.buckets.clear();
    else {
      for (const k of this.buckets.keys()) if (k.endsWith(`|${key}`)) this.buckets.delete(k);
    }
  }

  peek(key: string, now?: number): { tokens: number } {
    const t = now ?? this.nowFn();
    const b = this.buckets.get(`__default__|${key}`);
    if (!b) return { tokens: this.burst };
    return { tokens: Math.min(this.burst, b.tokens + Math.max(0, (t - b.lastRefillMs) / 1000) * this.ratePerSecond) };
  }
}

interface FailureEntry {
  failures: number;
  lastFailureAtMs: number;
  blockedUntilMs?: number | undefined;
}

export interface AuthFailureTrackerOptions {
  maxFailures?: number | undefined;
  banMs?: number | undefined;
  windowMs?: number | undefined;
  nowFn?: (() => number) | undefined;
}

export interface FailureCheckResult {
  allowed: boolean;
  blocked: boolean;
  failures: number;
  retryAfterMs: number;
  blockedUntilMs?: number | undefined;
}

export class AuthFailureTracker {
  readonly maxFailures: number;
  readonly banMs: number;
  readonly windowMs: number;
  private readonly nowFn: () => number;
  private readonly entries = new Map<string, FailureEntry>();

  constructor(options: AuthFailureTrackerOptions = {}) {
    this.maxFailures = options.maxFailures ?? REMOTE_RATE_LIMITS.authFailure.maxFailures;
    this.banMs = options.banMs ?? REMOTE_RATE_LIMITS.authFailure.banDurationMs;
    this.windowMs = options.windowMs ?? REMOTE_RATE_LIMITS.authFailure.windowMs;
    this.nowFn = options.nowFn ?? Date.now;
  }

  private isActiveBlock(entry: FailureEntry | undefined, now: number): boolean {
    if (!entry) return false;
    if (entry.blockedUntilMs !== undefined && now < entry.blockedUntilMs) return true;
    if (entry.blockedUntilMs !== undefined && now >= entry.blockedUntilMs) {
      // Ban expired: clear block and reset failure count so client gets a clean window.
      entry.blockedUntilMs = undefined;
      entry.failures = 0;
    }
    return false;
  }

  recordFailure(key: string, now?: number): FailureCheckResult {
    const t = now ?? this.nowFn();
    let entry = this.entries.get(key);
    if (!entry) {
      entry = { failures: 0, lastFailureAtMs: t };
      this.entries.set(key, entry);
    } else if (t - entry.lastFailureAtMs > this.windowMs && !this.isActiveBlock(entry, t)) {
      entry.failures = 0;
    }

    const alreadyBlocked = this.isActiveBlock(entry, t);
    entry.lastFailureAtMs = t;
    entry.failures += 1;
    if (!alreadyBlocked && entry.failures >= this.maxFailures) {
      entry.blockedUntilMs = t + this.banMs;
    }

    const blocked = this.isActiveBlock(entry, t);
    return this.toResult(entry, blocked, t);
  }

  recordSuccess(key: string): void {
    this.entries.delete(key);
  }

  reset(key?: string): void {
    if (key === undefined) this.entries.clear();
    else this.entries.delete(key);
  }

  clearOnSuccess(key: string): void {
    this.recordSuccess(key);
  }

  isBlocked(key: string, now?: number): boolean {
    const t = now ?? this.nowFn();
    const entry = this.entries.get(key);
    return this.isActiveBlock(entry, t);
  }

  getRetryAfterMs(key: string, now?: number): number {
    const t = now ?? this.nowFn();
    const entry = this.entries.get(key);
    if (!this.isActiveBlock(entry, t) || !entry?.blockedUntilMs) return 0;
    return Math.max(0, entry.blockedUntilMs - t);
  }

  check(key: string, now?: number): FailureCheckResult {
    const t = now ?? this.nowFn();
    const entry = this.entries.get(key);
    if (!entry) return { allowed: true, blocked: false, failures: 0, retryAfterMs: 0 };
    const blocked = this.isActiveBlock(entry, t);
    return this.toResult(entry, blocked, t);
  }

  checkWithChannel(input: { key: string; channelKind?: string | undefined; now?: number | undefined }): FailureCheckResult {
    const t = input.now ?? this.nowFn();
    if (classifyRequestChannel({ channelKind: input.channelKind }) === 'uds-owner') {
      // UDS owner local peer is never subject to remote IP auth-failure bans (it already proved local OS peer ownership).
      return { allowed: true, blocked: false, failures: 0, retryAfterMs: 0 };
    }
    return this.check(input.key, t);
  }

  private toResult(entry: FailureEntry, blocked: boolean, now: number): FailureCheckResult {
    const retryAfterMs = blocked && entry.blockedUntilMs !== undefined ? Math.max(0, entry.blockedUntilMs - now) : 0;
    return {
      allowed: !blocked,
      blocked,
      failures: entry.failures,
      retryAfterMs,
      ...(entry.blockedUntilMs !== undefined ? { blockedUntilMs: entry.blockedUntilMs } : {}),
    };
  }

  sweep(now = this.nowFn()): number {
    let removed = 0;
    for (const [k, entry] of this.entries) {
      const blocked = this.isActiveBlock(entry, now);
      if (!blocked && now - entry.lastFailureAtMs > this.windowMs) {
        this.entries.delete(k);
        removed += 1;
      }
    }
    return removed;
  }

  sweepIdle(now = this.nowFn()): number {
    return this.sweep(now);
  }

  get size(): number {
    return this.entries.size;
  }
}
