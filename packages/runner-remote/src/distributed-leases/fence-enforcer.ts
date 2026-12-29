import type { DistributedLease } from './broker.js';

export type LeaseLike = Partial<DistributedLease> & {
  fencing_token?: number;
  expires_at?: number;
  holder_principal?: string;
  holder_generation?: string;
  resource_key?: string;
  [key: string]: unknown;
};

export interface FenceCheckInput {
  lease: LeaseLike | null | undefined;
  presentedToken?: number | undefined;
  fencingToken?: number | undefined;
  holderPrincipal?: string | undefined;
  holderGeneration?: number | string | undefined;
  now?: number | undefined;
  checkExpiry?: boolean | undefined;
}

export interface FenceCheckResult {
  ok: boolean;
  code?: 'STALE_GENERATION' | 'SESSION_LEASED';
  reason?: string;
  message?: string;
}

export function assertWriteAllowed(input: FenceCheckInput): FenceCheckResult {
  const { lease } = input;
  if (!lease) {
    return { ok: false, code: 'SESSION_LEASED', reason: 'SESSION_LEASED', message: 'no active lease for write' };
  }
  const token = input.presentedToken ?? input.fencingToken;
  const leaseToken = Number(lease.fencingToken ?? lease.fencing_token);
  const now = input.now ?? Date.now();
  const expiresAt = Number(lease.expiresAt ?? lease.expires_at ?? 0);

  // Stale fencing token or holder generation always takes precedence -> STALE_GENERATION (even if lease expired).
  if (token === undefined || !Number.isFinite(Number(token)) || Number(token) !== leaseToken) {
    return {
      ok: false,
      code: 'STALE_GENERATION',
      reason: 'STALE_GENERATION',
      message: `presented fencing token ${String(token)} != lease token ${leaseToken}`,
    };
  }

  const leaseHolder = lease.holderPrincipal ?? lease.holder_principal;
  const leaseGen = lease.holderGeneration ?? lease.holder_generation;
  if (input.holderGeneration !== undefined && String(input.holderGeneration) !== String(leaseGen)) {
    return { ok: false, code: 'STALE_GENERATION', reason: 'STALE_GENERATION', message: 'holderGeneration mismatch with lease holder generation' };
  }
  if (input.holderPrincipal !== undefined && leaseHolder !== undefined && input.holderPrincipal !== leaseHolder) {
    return { ok: false, code: 'SESSION_LEASED', reason: 'SESSION_LEASED', message: 'lease is held by another principal' };
  }

  const state = lease.state;
  if (input.checkExpiry !== false && (state === 'released' || expiresAt <= now)) {
    return { ok: false, code: 'SESSION_LEASED', reason: 'SESSION_LEASED', message: 'lease has expired or been released' };
  }

  return { ok: true };
}

export class FenceEnforcer {
  assertWriteAllowed(input: FenceCheckInput): FenceCheckResult {
    return assertWriteAllowed(input);
  }
}

/**
 * Runner-side local fence guard: blocks new prompts/steers on revoked or superseded lease bindings
 * when Control broadcasts a higher fencing token or lease_revoked notification.
 */
export class RunnerFenceGuard {
  private readonly minTokenByBinding = new Map<string, number>();
  private readonly revokedBindings = new Set<string>();
  private readonly onBlocked?: ((bindingId: string, reason: string) => void) | undefined;

  constructor(options: { onBlocked?: ((bindingId: string, reason: string) => void) | undefined } = {}) {
    this.onBlocked = options.onBlocked;
  }

  observeHigherFencingToken(bindingId: string, fencingToken: number): void {
    const prev = this.minTokenByBinding.get(bindingId) ?? 0;
    if (fencingToken > prev) {
      const raised = fencingToken > prev + 1 || prev === 0 && fencingToken > 1;
      this.minTokenByBinding.set(bindingId, Math.max(fencingToken, prev));
      if (prev > 0 || raised) {
        this.revokedBindings.add(bindingId);
        this.onBlocked?.(bindingId, 'superseded_by_higher_fencing_token');
      }
    }
  }

  handleLeaseRevoked(bindingId: string, newFencingToken?: number): void {
    this.revokedBindings.add(bindingId);
    if (newFencingToken !== undefined) {
      this.minTokenByBinding.set(bindingId, Math.max(this.minTokenByBinding.get(bindingId) ?? 0, newFencingToken));
    }
    this.onBlocked?.(bindingId, 'lease_revoked');
  }

  restoreBindingLease(bindingId: string, fencingToken: number): void {
    this.minTokenByBinding.set(bindingId, Math.max(this.minTokenByBinding.get(bindingId) ?? 0, fencingToken));
    this.revokedBindings.delete(bindingId);
  }

  assertLocalWriteAllowed(bindingId: string, presentedToken: number): FenceCheckResult {
    const minToken = this.minTokenByBinding.get(bindingId) ?? 0;
    if (this.revokedBindings.has(bindingId) || presentedToken < minToken) {
      return { ok: false, code: 'STALE_GENERATION', reason: 'STALE_GENERATION', message: `Runner local fence blocked write on ${bindingId} (token ${presentedToken}, min ${minToken})` };
    }
    return { ok: true };
  }
}
