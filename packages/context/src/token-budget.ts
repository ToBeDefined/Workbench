export const IMAGE_TOKEN_ALLOWANCE_DEFAULT = 8_000;

export interface HandoffBudgetInput {
  configuredCapTokens: number;
  modelWindow: number;
  usedTokens?: number;
  autoCompactThreshold?: number;
  currentPromptText: string;
  imageCount: number;
  imageTokenAllowance?: number;
  workReserveTokens?: number;
}

export interface HandoffBudget {
  budgetBytes: number;
  usableTokens: number;
  capTokens: number;
  effectiveWindowLimit: number;
  remainingWindowTokens: number;
  estimatedPromptTokens: number;
  imageAllowanceTokens: number;
  workReserveTokens: number;
}

const encoder = new TextEncoder();

/** Conservative UTF-8 byte / 4 token estimation. */
export function estimateTextTokens(text: string): number {
  if (!text) return 0;
  return Math.ceil(encoder.encode(text).byteLength / 4);
}

function nonNeg(n: number): number {
  return Number.isFinite(n) && n > 0 ? Math.floor(n) : 0;
}

export function computeHandoffBudget(input: HandoffBudgetInput): HandoffBudget {
  const modelWindow = nonNeg(input.modelWindow);
  const configuredCapTokens = nonNeg(input.configuredCapTokens);

  let effectiveWindowLimit = modelWindow;
  if (input.autoCompactThreshold !== undefined && Number.isFinite(input.autoCompactThreshold) && input.autoCompactThreshold > 0) {
    const t = input.autoCompactThreshold;
    const compactLimit = t <= 1 ? Math.floor(modelWindow * t) : Math.floor(t);
    effectiveWindowLimit = Math.min(modelWindow, compactLimit);
  }

  const usedTokens = nonNeg(input.usedTokens ?? 0);
  const remainingWindowTokens = Math.max(0, effectiveWindowLimit - usedTokens);
  const capTokens = Math.max(0, Math.min(configuredCapTokens, remainingWindowTokens));

  const estimatedPromptTokens = estimateTextTokens(input.currentPromptText);
  const imageCount = nonNeg(input.imageCount);
  const allowancePerImage = input.imageTokenAllowance !== undefined ? nonNeg(input.imageTokenAllowance) : IMAGE_TOKEN_ALLOWANCE_DEFAULT;
  const imageAllowanceTokens = imageCount * allowancePerImage;

  const defaultReserve = Math.min(16_000, Math.max(2_000, Math.floor(effectiveWindowLimit * 0.1)));
  const workReserveTokens = input.workReserveTokens !== undefined ? nonNeg(input.workReserveTokens) : Math.min(capTokens, defaultReserve);

  const afterReserveAndPrompt = remainingWindowTokens - estimatedPromptTokens - imageAllowanceTokens - workReserveTokens;
  const afterCapReserve = capTokens - workReserveTokens - estimatedPromptTokens - imageAllowanceTokens;
  const usableTokens = Math.max(0, Math.min(afterReserveAndPrompt, afterCapReserve));

  return {
    budgetBytes: usableTokens * 4,
    usableTokens,
    capTokens,
    effectiveWindowLimit,
    remainingWindowTokens,
    estimatedPromptTokens,
    imageAllowanceTokens,
    workReserveTokens,
  };
}

export function computeHandoffBudgetBytes(input: HandoffBudgetInput): number {
  return computeHandoffBudget(input).budgetBytes;
}
