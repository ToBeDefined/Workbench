export interface BudgetLimits {
  maxCostUsd?: number | undefined;
  maxTokens?: number | undefined;
  maxWallTimeMs?: number | undefined;
  warnRatio?: number | undefined;
}

export interface TokenPricing {
  inputPer1M: number;
  outputPer1M: number;
  cacheWritePer1M?: number | undefined;
}

export interface BudgetUsageEntry {
  rootRunId: string;
  bindingId?: string | undefined;
  sessionId?: string | undefined;
  isRoot?: boolean | undefined;
  parentBindingId?: string | null | undefined;
  scope?: 'root' | 'child' | undefined;
  costUsd?: number | null | undefined;
  isEstimated?: boolean | undefined;
  includesDescendants?: boolean | undefined;
  costReporting?: 'root_includes_descendants' | 'own_only' | 'none' | undefined;
  cumulative?: boolean | undefined;
  inputTokens?: number | undefined;
  outputTokens?: number | undefined;
  cacheWriteTokens?: number | undefined;
  cacheReadTokens?: number | undefined;
  model?: string | undefined;
  kind?: string | undefined;
  isSideCall?: boolean | undefined;
  alreadyIncludedInRoot?: boolean | undefined;
  occurredAt?: number | undefined;
}

export interface BudgetSnapshot {
  rootRunId: string;
  costUsd: number;
  reportedCostUsd: number;
  estimatedCostUsd: number;
  directRootCostUsd: number;
  childOwnCostUsd: number;
  excludedChildCostUsd: number;
  inputTokens: number;
  outputTokens: number;
  cacheWriteTokens: number;
  cacheReadTokens: number;
  totalTokens: number;
  isEstimated: boolean;
  estimatedEntryCount: number;
  unknownCostNeverZero: boolean;
  warnReached: boolean;
  exhausted: boolean;
  budgetExhausted: boolean;
  exhaustionReason?: 'budget_exhausted' | undefined;
  ratios: { cost: number; tokens: number; wallTime: number; max: number };
  limits: BudgetLimits;
  startedAt: number | null;
}

export interface BudgetLedgerOptions {
  limits?: BudgetLimits | undefined;
  rootLimits?: Record<string, BudgetLimits>;
  pricing?: Record<string, TokenPricing>;
  defaultPricing?: TokenPricing;
  unknownTurnFloorUsd?: number;
}

const DEFAULT_PRICING: TokenPricing = { inputPer1M: 3.0, outputPer1M: 15.0, cacheWritePer1M: 3.75 };
const DEFAULT_WARN_RATIO = 0.8;

function isChildEntry(e: BudgetUsageEntry, rootRunId: string): boolean {
  if (e.isRoot === true || e.scope === 'root') return false;
  if (e.scope === 'child') return true;
  const binding = e.bindingId ?? e.sessionId;
  if (binding !== undefined && binding !== rootRunId) return true;
  if (e.parentBindingId !== undefined && e.parentBindingId !== null && e.parentBindingId !== '') return true;
  return false;
}

function rootIncludesDescendants(rootEntries: readonly BudgetUsageEntry[], allEntries: readonly BudgetUsageEntry[]): boolean {
  for (const e of rootEntries) {
    if (e.includesDescendants === true || e.costReporting === 'root_includes_descendants') return true;
  }
  if (rootEntries.length === 0) {
    for (const e of allEntries) if (e.costReporting === 'root_includes_descendants' && e.includesDescendants !== false) return true;
  }
  return false;
}

function evalEntryCost(e: BudgetUsageEntry, opts: BudgetLedgerOptions): { cost: number; estimated: boolean } {
  const hasReported = typeof e.costUsd === 'number' && Number.isFinite(e.costUsd) && e.costUsd >= 0;
  if (hasReported) {
    return { cost: e.costUsd as number, estimated: e.isEstimated === true };
  }
  // Unknown cost: estimate from tokens x pricing (or conservative floor when tokens absent); never $0.
  const price = (e.model && opts.pricing?.[e.model]) || opts.defaultPricing || DEFAULT_PRICING;
  const inputEst = ((e.inputTokens ?? 0) / 1_000_000) * price.inputPer1M;
  const outputEst = ((e.outputTokens ?? 0) / 1_000_000) * price.outputPer1M;
  const cacheEst = ((e.cacheWriteTokens ?? 0) / 1_000_000) * (price.cacheWritePer1M ?? price.inputPer1M);
  const computed = inputEst + outputEst + cacheEst;
  const floor = opts.unknownTurnFloorUsd ?? 0.02;
  const hasTokens = (e.inputTokens ?? 0) + (e.outputTokens ?? 0) + (e.cacheWriteTokens ?? 0) > 0;
  return { cost: Math.max(computed, hasTokens ? floor * 0.05 : floor), estimated: true };
}

function evalGroup(list: BudgetUsageEntry[], opts: BudgetLedgerOptions): { total: number; rep: number; est: number; estCount: number } {
  const cumulativeByBinding = new Map<string, BudgetUsageEntry>();
  const deltas: BudgetUsageEntry[] = [];
  for (const e of list) {
    if (e.cumulative) {
      const key = e.bindingId ?? e.sessionId ?? '__root__';
      cumulativeByBinding.set(key, e);
    } else deltas.push(e);
  }
  let total = 0, rep = 0, est = 0, estCount = 0;
  for (const e of [...deltas, ...cumulativeByBinding.values()]) {
    const r = evalEntryCost(e, opts);
    total += r.cost;
    if (r.estimated) { est += r.cost; estCount += 1; } else rep += r.cost;
  }
  return { total, rep, est, estCount };
}

export function computeRootBudget(rootRunId: string, entries: readonly BudgetUsageEntry[], opts: BudgetLedgerOptions = {}, nowMs?: number): BudgetSnapshot {
  const scoped = entries.filter((e) => e.rootRunId === rootRunId);
  const nonSide = scoped.filter((e) => !(e.isSideCall || e.alreadyIncludedInRoot));
  const rootsOnly = nonSide.filter((e) => !isChildEntry(e, rootRunId));
  const childrenOnly = nonSide.filter((e) => isChildEntry(e, rootRunId));
  const includesDesc = rootIncludesDescendants(rootsOnly, nonSide);

  const rRoot = evalGroup(rootsOnly, opts);
  const rCh = evalGroup(childrenOnly, opts);

  const excludedChildCostUsd = includesDesc ? rCh.total : 0;
  const childOwnCostUsd = includesDesc ? 0 : rCh.total;
  const costUsd = rRoot.total + childOwnCostUsd;

  const reportedCost = rRoot.rep + (includesDesc ? 0 : rCh.rep);
  const estimatedCost = rRoot.est + (includesDesc ? 0 : rCh.est);
  const estimatedEntryCount = rRoot.estCount + (includesDesc ? 0 : rCh.estCount);
  const isEstimated = estimatedEntryCount > 0;

  let inputTokens = 0, outputTokens = 0, cacheWriteTokens = 0, cacheReadTokens = 0;
  for (const e of nonSide) {
    inputTokens += e.inputTokens ?? 0;
    outputTokens += e.outputTokens ?? 0;
    cacheWriteTokens += e.cacheWriteTokens ?? 0;
    cacheReadTokens += e.cacheReadTokens ?? 0;
  }
  const totalTokens = inputTokens + outputTokens;

  const limits = opts.rootLimits?.[rootRunId] ?? opts.limits ?? {};
  const startedAt = scoped.reduce<number | null>((min, e) => (e.occurredAt !== undefined ? (min === null ? e.occurredAt : Math.min(min, e.occurredAt)) : min), null);
  const ratios = {
    cost: limits.maxCostUsd && limits.maxCostUsd > 0 ? costUsd / limits.maxCostUsd : 0,
    tokens: limits.maxTokens && limits.maxTokens > 0 ? totalTokens / limits.maxTokens : 0,
    wallTime: 0,
  };
  if (limits.maxWallTimeMs && limits.maxWallTimeMs > 0 && startedAt !== null) {
    const now = nowMs ?? Math.max(startedAt, scoped.reduce<number>((mx, e) => Math.max(mx, e.occurredAt ?? mx), startedAt));
    ratios.wallTime = Math.max(0, (now - startedAt) / limits.maxWallTimeMs);
  }
  const maxRatio = Math.max(ratios.cost, ratios.tokens, ratios.wallTime);
  const exhausted = maxRatio >= 1;

  return {
    rootRunId,
    costUsd: Number(costUsd.toFixed(8)),
    reportedCostUsd: Number(reportedCost.toFixed(8)),
    estimatedCostUsd: Number(estimatedCost.toFixed(8)),
    directRootCostUsd: Number(rRoot.total.toFixed(8)),
    childOwnCostUsd: Number(childOwnCostUsd.toFixed(8)),
    excludedChildCostUsd: Number(excludedChildCostUsd.toFixed(8)),
    inputTokens,
    outputTokens,
    cacheWriteTokens,
    cacheReadTokens,
    totalTokens,
    isEstimated,
    estimatedEntryCount,
    unknownCostNeverZero: estimatedEntryCount > 0 ? costUsd > 0 : true,
    warnReached: maxRatio >= (limits.warnRatio ?? DEFAULT_WARN_RATIO),
    exhausted,
    budgetExhausted: exhausted,
    ...(exhausted ? { exhaustionReason: 'budget_exhausted' as const } : {}),
    ratios: { cost: ratios.cost, tokens: ratios.tokens, wallTime: ratios.wallTime, max: maxRatio },
    limits: { ...limits },
    startedAt,
  };
}

export function computeBudgetSnapshot(rootRunId: string, entries: readonly BudgetUsageEntry[], opts: BudgetLedgerOptions = {}, nowMs?: number): BudgetSnapshot {
  return computeRootBudget(rootRunId, entries, opts, nowMs);
}

export class BudgetLedger {
  private readonly entries: BudgetUsageEntry[] = [];
  private readonly opts: BudgetLedgerOptions;

  constructor(opts: BudgetLedgerOptions = {}) {
    this.opts = opts;
  }

  record(entry: BudgetUsageEntry): void {
    this.entries.push({ ...entry });
  }

  addUsage(entry: BudgetUsageEntry): void {
    this.record(entry);
  }

  entriesFor(rootRunId: string): BudgetUsageEntry[] {
    return this.entries.filter((e) => e.rootRunId === rootRunId).map((e) => ({ ...e }));
  }

  snapshot(rootRunId: string, nowMs?: number): BudgetSnapshot {
    return computeRootBudget(rootRunId, this.entriesFor(rootRunId), this.opts, nowMs);
  }

  compute(rootRunId: string, nowMs?: number): BudgetSnapshot {
    return this.snapshot(rootRunId, nowMs);
  }

  isExhausted(rootRunId: string, nowMs?: number): boolean {
    return this.snapshot(rootRunId, nowMs).exhausted;
  }

  static compute(rootRunId: string, entries: readonly BudgetUsageEntry[], limits?: BudgetLimits): BudgetSnapshot {
    return computeRootBudget(rootRunId, entries, { limits }, undefined);
  }
}
