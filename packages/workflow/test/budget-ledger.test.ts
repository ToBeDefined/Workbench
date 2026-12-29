import { describe, expect, it } from 'vitest';
import { BudgetLedger, computeRootBudget } from '../src/budget-ledger.js';

describe('BudgetLedger root aggregation & anti-double-count rules', () => {
  it('root cost that includes descendants does NOT add child session costs again', () => {
    const entries = [
      { rootRunId: 'root-1', bindingId: 'root-1', isRoot: true, costUsd: 2.5, costReporting: 'root_includes_descendants' as const, includesDescendants: true, inputTokens: 1000, outputTokens: 500 },
      { rootRunId: 'root-1', bindingId: 'child-a', parentBindingId: 'root-1', costUsd: 1.2, inputTokens: 600, outputTokens: 300 },
      { rootRunId: 'root-1', bindingId: 'child-b', parentBindingId: 'child-a', costUsd: 0.8, inputTokens: 400, outputTokens: 200 },
    ];
    const snap = computeRootBudget('root-1', entries, { limits: { maxCostUsd: 10 } });
    expect(snap.costUsd).toBe(2.5);
    expect(snap.directRootCostUsd).toBe(2.5);
    expect(snap.excludedChildCostUsd).toBe(2.0);
    expect(snap.isEstimated).toBe(false);
    expect(snap.inputTokens).toBe(2000);
    expect(snap.outputTokens).toBe(1000);
  });

  it('own_only root cost sums child own costs and excludes side calls already included in root', () => {
    const ledger = new BudgetLedger({ limits: { maxCostUsd: 10 } });
    ledger.record({ rootRunId: 'r', bindingId: 'root', isRoot: true, costUsd: 1.0, costReporting: 'own_only' });
    ledger.record({ rootRunId: 'r', bindingId: 'child', parentBindingId: 'root', costUsd: 0.5 });
    ledger.record({ rootRunId: 'r', bindingId: 'child', parentBindingId: 'root', costUsd: 0.5, alreadyIncludedInRoot: true });
    const snap = ledger.snapshot('r');
    expect(snap.costUsd).toBe(1.5);
    expect(snap.isEstimated).toBe(false);
  });

  it('unknown cost is estimated and never treated as $0 free pass (tokens priced + turn floor)', () => {
    const entries = [
      { rootRunId: 'r', bindingId: 'root', isRoot: true, costUsd: null, inputTokens: 1_000_000, outputTokens: 100_000 },
      { rootRunId: 'r', bindingId: 'c1', parentBindingId: 'root', costReporting: 'none' as const, inputTokens: 0, outputTokens: 0 },
    ];
    const snap = computeRootBudget('r', entries, { limits: { maxCostUsd: 1 } });
    expect(snap.isEstimated).toBe(true);
    expect(snap.estimatedEntryCount).toBe(2);
    // 1M input ($3) + 0.1M output ($1.5) = $4.5 plus child unknown floor > 0
    expect(snap.costUsd).toBeGreaterThan(4.5);
    expect(snap.estimatedCostUsd).toBeGreaterThan(0);
    expect(snap.unknownCostNeverZero).toBe(true);
  });

  it('warns at 80% and exhausts at 100% of cost or token budget', () => {
    const ledger = new BudgetLedger({ limits: { maxCostUsd: 10, warnRatio: 0.8 } });
    ledger.record({ rootRunId: 'r', bindingId: 'root', isRoot: true, costUsd: 8, costReporting: 'own_only' });
    expect(ledger.snapshot('r').warnReached).toBe(true);
    expect(ledger.snapshot('r').exhausted).toBe(false);

    ledger.record({ rootRunId: 'r', bindingId: 'root', isRoot: true, costUsd: 2, costReporting: 'own_only' });
    expect(ledger.snapshot('r').costUsd).toBe(10);
    expect(ledger.snapshot('r').exhausted).toBe(true);
    expect(ledger.isExhausted('r')).toBe(true);
    expect(ledger.snapshot('r').exhaustionReason).toBe('budget_exhausted');
  });
});
