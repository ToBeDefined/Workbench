import { ERROR_CODES, makeDomainError, type DomainError } from '@wb/contracts/errors';
import type { BudgetAccount } from './state.js';

export interface BudgetCheck {
  exhausted: boolean;
  remainingCostUsd?: number | undefined;
  remainingTurns?: number | undefined;
  reason?: string | undefined;
}

export function evaluateBudget(account: BudgetAccount): BudgetCheck {
  let remainingCostUsd: number | undefined;
  let remainingTurns: number | undefined;
  let exhausted = account.exhausted;
  let reason: string | undefined;

  if (account.maxCostUsd !== undefined) {
    remainingCostUsd = account.maxCostUsd - (account.spentCostUsd + account.reservedCostUsd);
    if (remainingCostUsd <= 1e-9) {
      exhausted = true;
      reason = reason ?? 'cost_budget_reached';
    }
  }
  if (account.maxTurns !== undefined) {
    remainingTurns = account.maxTurns - account.usedTurns;
    if (remainingTurns <= 0) {
      exhausted = true;
      reason = reason ?? 'turn_budget_reached';
    }
  }
  if (account.maxTokens !== undefined && account.maxTokens - account.spentTokens <= 0) {
    exhausted = true;
    reason = reason ?? 'token_budget_reached';
  }

  return { exhausted, remainingCostUsd, remainingTurns, reason };
}

export function canReservePromptBudget(
  account: BudgetAccount,
  estimateCostUsd = 0
): { ok: true; nextAccount: BudgetAccount } | { ok: false; error: DomainError; exhausted: boolean } {
  const check = evaluateBudget(account);
  if (check.exhausted) {
    return {
      ok: false,
      exhausted: true,
      error: makeDomainError(ERROR_CODES.BUDGET_EXCEEDED, `budget already exhausted (${check.reason ?? 'limit reached'})`, {
        reasonCode: check.reason ?? 'budget_exhausted',
        retryable: false,
      }),
    };
  }
  if (account.maxCostUsd !== undefined && account.spentCostUsd + account.reservedCostUsd + estimateCostUsd > account.maxCostUsd + 1e-9) {
    return {
      ok: false,
      exhausted: true,
      error: makeDomainError(ERROR_CODES.BUDGET_EXCEEDED, 'estimated prompt cost would exceed maxCostUsd ceiling', {
        reasonCode: 'cost_ceiling_exceeded',
        retryable: false,
      }),
    };
  }
  if (account.maxTurns !== undefined && account.usedTurns + 1 > account.maxTurns) {
    return {
      ok: false,
      exhausted: true,
      error: makeDomainError(ERROR_CODES.BUDGET_EXCEEDED, 'turn budget ceiling would be exceeded by next prompt', {
        reasonCode: 'turn_ceiling_exceeded',
        retryable: false,
      }),
    };
  }

  return {
    ok: true,
    nextAccount: {
      ...account,
      reservedCostUsd: account.reservedCostUsd + estimateCostUsd,
    },
  };
}

export function applyBudgetDelta(
  account: BudgetAccount,
  delta: { reservedDeltaUsd?: number; spentCostUsd?: number; spentTokens?: number; usedTurns?: number }
): BudgetAccount {
  const next: BudgetAccount = {
    ...account,
    reservedCostUsd: Math.max(0, account.reservedCostUsd + (delta.reservedDeltaUsd ?? 0)),
    spentCostUsd: Math.max(0, account.spentCostUsd + (delta.spentCostUsd ?? 0)),
    spentTokens: Math.max(0, account.spentTokens + (delta.spentTokens ?? 0)),
    usedTurns: Math.max(0, account.usedTurns + (delta.usedTurns ?? 0)),
  };
  if (evaluateBudget(next).exhausted) next.exhausted = true;
  return next;
}

export { detectStagnation, scoreRound, selectBestRoundIndex } from './stagnation.js';
export type { RoundHistoryItem, StagnationAction, StagnationResult } from './stagnation.js';
