import { describe, expect, it } from 'vitest';
import * as fc from 'fast-check';
import { computeHandoffBudget, computeHandoffBudgetBytes, estimateTextTokens, IMAGE_TOKEN_ALLOWANCE_DEFAULT } from '../src/token-budget.js';

describe('computeHandoffBudget conservative UTF-8 / 4 + reserve budget calculation', () => {
  it('estimates UTF-8 bytes/4 tokens and deducts work reserve, prompt estimate and image allowance', () => {
    // modelWindow 100_000, usedTokens 20_000 -> remaining 80_000; configuredCap 50_000 -> capTokens 50_000
    // prompt 'a'.repeat(4000) -> 1000 tokens; 1 image -> 8000 tokens; default workReserve = min(16000, max(2000, 10000)) = 10000
    // afterCapReserve = 50_000 - 10_000 - 1_000 - 8_000 = 31_000 -> budgetBytes 124_000
    const b = computeHandoffBudget({
      configuredCapTokens: 50_000,
      modelWindow: 100_000,
      usedTokens: 20_000,
      currentPromptText: 'a'.repeat(4_000),
      imageCount: 1,
    });
    expect(b.remainingWindowTokens).toBe(80_000);
    expect(b.estimatedPromptTokens).toBe(1_000);
    expect(b.imageAllowanceTokens).toBe(IMAGE_TOKEN_ALLOWANCE_DEFAULT);
    expect(b.workReserveTokens).toBe(10_000);
    expect(b.usableTokens).toBe(31_000);
    expect(b.budgetBytes).toBe(124_000);
    expect(computeHandoffBudgetBytes({
      configuredCapTokens: 50_000, modelWindow: 100_000, usedTokens: 20_000, currentPromptText: 'a'.repeat(4_000), imageCount: 1,
    })).toBe(124_000);
  });

  it('respects autoCompactThreshold as ratio or absolute tokens and clamps exhausted windows to zero budget', () => {
    const ratio = computeHandoffBudget({
      configuredCapTokens: 100_000, modelWindow: 200_000, usedTokens: 130_000, autoCompactThreshold: 0.7,
      currentPromptText: '', imageCount: 0, workReserveTokens: 1_000,
    });
    expect(ratio.effectiveWindowLimit).toBe(140_000);
    expect(ratio.remainingWindowTokens).toBe(10_000);
    expect(ratio.budgetBytes).toBeGreaterThan(0);

    const abs = computeHandoffBudget({
      configuredCapTokens: 100_000, modelWindow: 200_000, usedTokens: 140_000, autoCompactThreshold: 160_000,
      currentPromptText: 'hi', imageCount: 0, workReserveTokens: 0,
    });
    expect(abs.effectiveWindowLimit).toBe(160_000);
    expect(abs.remainingWindowTokens).toBe(20_000);

    const exhausted = computeHandoffBudget({
      configuredCapTokens: 50_000, modelWindow: 100_000, usedTokens: 99_000, currentPromptText: 'x'.repeat(100_000), imageCount: 3,
    });
    expect(exhausted.budgetBytes).toBe(0);
    expect(exhausted.usableTokens).toBe(0);
  });

  it('multi-byte UTF-8 characters estimated conservatively by UTF-8 byte length / 4', () => {
    // 4 Chinese chars = 12 UTF-8 bytes -> ceil(12/4) = 3 tokens; emoji 4 bytes -> 1 token per emoji
    expect(estimateTextTokens('中文测试')).toBe(3);
    expect(estimateTextTokens('😀😀')).toBe(2);
    expect(estimateTextTokens('')).toBe(0);
  });

  it('property: budget is always non-negative integer bytes divisible by 4 and bounded by cap & window', async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.record({
          configuredCapTokens: fc.integer({ min: 0, max: 1_000_000 }),
          modelWindow: fc.integer({ min: 1_000, max: 1_000_000 }),
          usedTokens: fc.integer({ min: 0, max: 1_000_000 }),
          currentPromptText: fc.string({ maxLength: 20_000 }),
          imageCount: fc.integer({ min: 0, max: 20 }),
          autoCompactThreshold: fc.option(fc.double({ min: 0.3, max: 1.0, noNaN: true }), { nil: undefined }),
        }),
        async (input) => {
          const clean = { ...input, ...(input.autoCompactThreshold !== undefined ? { autoCompactThreshold: input.autoCompactThreshold } : {}) };
          const b = computeHandoffBudget(clean);
          expect(Number.isInteger(b.budgetBytes)).toBe(true);
          expect(b.budgetBytes % 4).toBe(0);
          expect(b.budgetBytes).toBeGreaterThanOrEqual(0);
          expect(b.budgetBytes).toBeLessThanOrEqual(b.capTokens * 4);
          expect(b.budgetBytes).toBeLessThanOrEqual(b.remainingWindowTokens * 4);
        },
      ),
      { numRuns: 200 },
    );
  });
});
