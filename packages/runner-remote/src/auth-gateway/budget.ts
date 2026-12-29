import crypto from 'node:crypto';

export interface ModelPrice {
  inputPerMillionUsd: number;
  outputPerMillionUsd: number;
}

export type PricingTable = Record<string, ModelPrice>;

export const DEFAULT_PRICING_TABLE: PricingTable = {
  default: { inputPerMillionUsd: 3, outputPerMillionUsd: 15 },
};

export interface BindingTokenRecord {
  tokenHash: string;
  bindingId: string;
  modelAllowlist?: string[] | undefined;
  budgetUsd?: number | undefined;
  spentUsd: number;
  expiresAt?: number | undefined;
}

export interface GatewayBudgetOptions {
  pricing?: PricingTable | undefined;
  maxConcurrency?: number | undefined;
  maxQueue?: number | undefined;
  now?: (() => number) | undefined;
}

export function hashGatewayToken(token: string): string {
  return crypto.createHash('sha256').update(token).digest('hex');
}

export function isValidModelName(model: unknown): model is string {
  if (typeof model !== 'string' || model.length === 0 || model.length > 128) return false;
  for (let i = 0; i < model.length; i += 1) {
    const c = model.charCodeAt(i);
    if (c < 32 || c === 127) return false;
  }
  return true;
}

function pickNum(obj: Record<string, unknown> | undefined, keys: string[]): number {
  if (!obj) return 0;
  for (const k of keys) {
    const v = obj[k];
    if (typeof v === 'number' && Number.isFinite(v) && v >= 0) return v;
  }
  return 0;
}

export function extractTokenCounts(usage: unknown): { inputTokens: number; outputTokens: number } {
  if (!usage || typeof usage !== 'object') return { inputTokens: 0, outputTokens: 0 };
  const u = usage as Record<string, unknown>;
  return {
    inputTokens: pickNum(u, ['input_tokens', 'prompt_tokens', 'inputTokens']),
    outputTokens: pickNum(u, ['output_tokens', 'completion_tokens', 'outputTokens']),
  };
}

export function computeUsageCostUsd(model: string, usage: unknown, pricing?: PricingTable): number {
  const table = pricing ?? DEFAULT_PRICING_TABLE;
  const price = table[model] ?? table.default ?? { inputPerMillionUsd: 3, outputPerMillionUsd: 15 };
  const { inputTokens, outputTokens } = extractTokenCounts(usage);
  return (inputTokens * price.inputPerMillionUsd + outputTokens * price.outputPerMillionUsd) / 1_000_000;
}

export function estimateRequestTokens(body: Record<string, unknown>): { inputTokens: number; maxTokens: number } {
  let chars = 0;
  if (typeof body.prompt === 'string') chars += body.prompt.length;
  if (typeof body.input === 'string') chars += body.input.length;
  if (Array.isArray(body.messages)) {
    for (const m of body.messages) chars += JSON.stringify(m).length;
  }
  if (body.system) chars += JSON.stringify(body.system).length;
  const inputTokens = Math.max(1, Math.ceil(chars / 4));
  const rawMax = body.max_tokens ?? body.max_output_tokens ?? body.maxTokens;
  const maxTokens = typeof rawMax === 'number' && Number.isFinite(rawMax) && rawMax > 0 ? Math.floor(rawMax) : 1024;
  return { inputTokens, maxTokens };
}

export class GatewayBudget {
  private readonly tokens = new Map<string, BindingTokenRecord>();
  private readonly bindingIds = new Map<string, BindingTokenRecord>();
  private readonly pricing: PricingTable;
  private readonly nowFn: () => number;
  readonly maxConcurrency: number;
  readonly maxQueue: number;
  private activeCount = 0;
  private readonly waiters: Array<() => void> = [];
  private totalInputTokens = 0;
  private totalOutputTokens = 0;
  private totalCostUsd = 0;
  private totalRequestsCharged = 0;

  constructor(options: GatewayBudgetOptions = {}) {
    this.pricing = options.pricing ?? DEFAULT_PRICING_TABLE;
    this.maxConcurrency = options.maxConcurrency ?? 4;
    this.maxQueue = options.maxQueue ?? 16;
    this.nowFn = options.now ?? Date.now;
  }

  registerBindingToken(input: {
    token: string;
    bindingId: string;
    modelAllowlist?: string[] | undefined;
    budgetUsd?: number | undefined;
    budgetUsdCents?: number | undefined;
    expiresAt?: number | undefined;
    expiresInMs?: number | undefined;
  }): BindingTokenRecord {
    const budgetUsd = input.budgetUsd ?? (input.budgetUsdCents !== undefined ? input.budgetUsdCents / 100 : undefined);
    const expiresAt = input.expiresAt ?? (input.expiresInMs !== undefined ? this.nowFn() + input.expiresInMs : undefined);
    const rec: BindingTokenRecord = {
      tokenHash: hashGatewayToken(input.token),
      bindingId: input.bindingId,
      ...(input.modelAllowlist !== undefined ? { modelAllowlist: [...input.modelAllowlist] } : {}),
      ...(budgetUsd !== undefined ? { budgetUsd } : {}),
      spentUsd: 0,
      ...(expiresAt !== undefined ? { expiresAt } : {}),
    };
    this.tokens.set(rec.tokenHash, rec);
    this.bindingIds.set(rec.bindingId, rec);
    return { ...rec };
  }

  issueBindingToken(input: Omit<Parameters<GatewayBudget['registerBindingToken']>[0], 'token'> & { token?: string }): string {
    const token = input.token ?? `wb-gw-${crypto.randomBytes(24).toString('base64url')}`;
    this.registerBindingToken({ ...input, token });
    return token;
  }

  authenticate(plainToken: string | undefined | null): BindingTokenRecord | null {
    if (!plainToken || typeof plainToken !== 'string') return null;
    const rec = this.tokens.get(hashGatewayToken(plainToken));
    if (!rec) return null;
    if (rec.expiresAt !== undefined && rec.expiresAt <= this.nowFn()) return null;
    return rec;
  }

  getBindingRecord(bindingId: string): BindingTokenRecord | undefined {
    const r = this.bindingIds.get(bindingId);
    return r ? { ...r } : undefined;
  }

  isModelAllowedForRecord(rec: BindingTokenRecord, model: unknown, globalAllowedModels: readonly string[]): boolean {
    if (!isValidModelName(model)) return false;
    if (!globalAllowedModels.includes(model)) return false;
    if (rec.modelAllowlist && rec.modelAllowlist.length > 0 && !rec.modelAllowlist.includes(model)) return false;
    return true;
  }

  precheck(rec: BindingTokenRecord, body: Record<string, unknown>, globalAllowedModels: readonly string[]): { ok: boolean; status: number; code?: string; estimatedCostUsd?: number } {
    const model = body.model;
    if (!isValidModelName(model)) {
      return { ok: false, status: 400, code: 'INVALID_MODEL' };
    }
    if (!this.isModelAllowedForRecord(rec, model, globalAllowedModels)) {
      return { ok: false, status: 403, code: 'MODEL_NOT_ALLOWED' };
    }
    if (rec.budgetUsd !== undefined) {
      const est = estimateRequestTokens(body);
      const estCost = computeUsageCostUsd(model, { input_tokens: est.inputTokens, output_tokens: est.maxTokens }, this.pricing);
      if (rec.spentUsd >= rec.budgetUsd - 1e-12 || rec.spentUsd + estCost > rec.budgetUsd) {
        return { ok: false, status: 402, code: 'BUDGET_EXCEEDED', estimatedCostUsd: estCost };
      }
      return { ok: true, status: 200, estimatedCostUsd: estCost };
    }
    return { ok: true, status: 200 };
  }

  recordUsage(rec: BindingTokenRecord, model: string, usage: unknown): number {
    const { inputTokens, outputTokens } = extractTokenCounts(usage);
    const cost = computeUsageCostUsd(model, usage, this.pricing);
    rec.spentUsd += cost;
    this.totalInputTokens += inputTokens;
    this.totalOutputTokens += outputTokens;
    this.totalCostUsd += cost;
    this.totalRequestsCharged += 1;
    return cost;
  }

  async acquireSlot(): Promise<boolean> {
    if (this.activeCount < this.maxConcurrency) {
      this.activeCount += 1;
      return true;
    }
    if (this.waiters.length >= this.maxQueue) return false;
    return new Promise<boolean>((resolve) => {
      this.waiters.push(() => resolve(true));
    });
  }

  releaseSlot(): void {
    const next = this.waiters.shift();
    if (next) {
      // Slot handed directly to next waiter; activeCount unchanged.
      next();
    } else {
      this.activeCount = Math.max(0, this.activeCount - 1);
    }
  }

  snapshot(): {
    totalInputTokens: number;
    totalOutputTokens: number;
    totalCostUsd: number;
    totalRequestsCharged: number;
    activeRequests: number;
    queuedRequests: number;
    bindings: Array<{ bindingId: string; spentUsd: number; budgetUsd?: number }>;
  } {
    const bindings: Array<{ bindingId: string; spentUsd: number; budgetUsd?: number }> = [];
    for (const b of this.bindingIds.values()) {
      bindings.push({ bindingId: b.bindingId, spentUsd: b.spentUsd, ...(b.budgetUsd !== undefined ? { budgetUsd: b.budgetUsd } : {}) });
    }
    return {
      totalInputTokens: this.totalInputTokens,
      totalOutputTokens: this.totalOutputTokens,
      totalCostUsd: this.totalCostUsd,
      totalRequestsCharged: this.totalRequestsCharged,
      activeRequests: this.activeCount,
      queuedRequests: this.waiters.length,
      bindings,
    };
  }
}
