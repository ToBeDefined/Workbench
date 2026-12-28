import { buildCoverageMetadata, renderCoverageNotice, type CoverageMetadata } from './coverage.js';
import { escapeAttributeValue, escapeHistoricalText } from './escape.js';

export interface HistoricalAttachment {
  mimeType: string;
  sizeBytes?: number;
  tokenAllowance?: number;
}

export interface HistoricalItem {
  itemId: string;
  role: 'user' | 'assistant' | 'system' | 'tool';
  kind: string;
  text: string;
  automatedPrompt: boolean;
  usageLimitResume: boolean;
  compactionCommand: boolean;
  runStatus?: string;
  attachments?: HistoricalAttachment[];
  turnId?: string;
  seq?: number;
}

export interface SelectCompleteItemsInput {
  candidates: readonly HistoricalItem[];
  budgetBytes: number;
  protectedMustHaveIds?: readonly string[];
  contextBoundarySeq?: number;
}

export interface SelectionFailureBase {
  budgetBytes: number;
  selected: HistoricalItem[];
  mustHaveItems: HistoricalItem[];
  omittedIds: string[];
  coverage: CoverageMetadata;
  renderedText: string;
}

export type SelectCompleteItemsResult =
  | ({
      ok: true;
      code: 'OK';
      selected: HistoricalItem[];
      mustHaveItems: HistoricalItem[];
      omittedIds: string[];
      coverage: CoverageMetadata;
      renderedText: string;
      outputBytes: number;
    })
  | ({
      ok: false;
      code: 'BUDGET_INSUFFICIENT';
      reasonCode: 'must_have_exceeds_budget' | 'budget_below_minimum_envelope';
      requiredBytes: number;
      missingIds?: string[];
    } & SelectionFailureBase)
  | {
      ok: false;
      code: 'INVALID_INPUT';
      reasonCode: 'protected_must_have_missing';
      missingIds: string[];
    };

const encoder = new TextEncoder();
const utf8Len = (s: string): number => encoder.encode(s).byteLength;

function isRealUserInstruction(item: HistoricalItem): boolean {
  return item.role === 'user' && !item.automatedPrompt && !item.usageLimitResume && !item.compactionCommand;
}

function isFailureItem(item: HistoricalItem): boolean {
  return item.kind === 'failure' || item.kind === 'test_failure' || item.kind === 'tool_error' || item.runStatus === 'failed';
}

function isToolBodyItem(item: HistoricalItem): boolean {
  return item.kind === 'tool_result' || item.kind === 'tool_output' || item.kind === 'tool_call_output' || (item.role === 'tool' && item.text.length > 600);
}

function renderOneItem(item: HistoricalItem): string {
  const idAttr = escapeAttributeValue(item.itemId);
  const roleAttr = escapeAttributeValue(item.role);
  const kindAttr = escapeAttributeValue(item.kind);
  return `<history-item id="${idAttr}" role="${roleAttr}" kind="${kindAttr}">\n${escapeHistoricalText(item.text)}\n</history-item>`;
}

export function renderHistoryDocument(selected: readonly HistoricalItem[], coverage: CoverageMetadata): string {
  const notice = renderCoverageNotice(coverage);
  const body = selected.map(renderOneItem).join('\n');
  return `${notice}\n<chat-history>\n${body ? `${body}\n` : ''}</chat-history>`;
}

function toolBodyStrippedItem(item: HistoricalItem): HistoricalItem {
  const originalBytes = utf8Len(item.text);
  return {
    ...item,
    text: `[tool body omitted under handoff budget; original ${originalBytes} bytes; full output remains in CAS / tool result ledger for item ${item.itemId}]`,
  };
}

export function selectCompleteItems(input: SelectCompleteItemsInput): SelectCompleteItemsResult {
  const { candidates } = input;
  const budgetBytes = Number.isFinite(input.budgetBytes) ? Math.max(0, Math.floor(input.budgetBytes)) : 0;
  const mustHaveIds = input.protectedMustHaveIds ? [...input.protectedMustHaveIds] : [];
  const contextBoundarySeq = input.contextBoundarySeq ?? candidates.reduce((m, c, idx) => Math.max(m, c.seq ?? idx + 1), 0);

  const indexById = new Map<string, number>();
  candidates.forEach((c, idx) => { if (!indexById.has(c.itemId)) indexById.set(c.itemId, idx); });

  const missingIds = mustHaveIds.filter((id) => !indexById.has(id));
  if (missingIds.length > 0) {
    return { ok: false, code: 'INVALID_INPUT', reasonCode: 'protected_must_have_missing', missingIds: [...new Set(missingIds)] };
  }

  const buildParts = (chosenMap: Map<number, HistoricalItem>) => {
    const chosen = [...chosenMap.entries()].sort((a, b) => a[0] - b[0]).map((e) => e[1]);
    const chosenOrigIndices = new Set(chosenMap.keys());
    const omittedChron = candidates.filter((_, i) => !chosenOrigIndices.has(i)).map((c) => c.itemId);
    const coverage = buildCoverageMetadata({
      selectedIds: chosen.map((c) => c.itemId),
      omittedIdsChronological: omittedChron,
      contextBoundarySeq,
    });
    const renderedText = renderHistoryDocument(chosen, coverage);
    const outputBytes = utf8Len(JSON.stringify(chosen)) + utf8Len(renderedText);
    const mustHaveItems = mustHaveIds.map((id) => candidates[indexById.get(id)!]!);
    return { chosen, coverage, renderedText, outputBytes, mustHaveItems };
  };

  const makeOkEnvelope = (chosenMap: Map<number, HistoricalItem>): Extract<SelectCompleteItemsResult, { code: 'OK' }> => {
    const p = buildParts(chosenMap);
    return { ok: true, code: 'OK', selected: p.chosen, mustHaveItems: p.mustHaveItems, omittedIds: p.coverage.omittedIds, coverage: p.coverage, renderedText: p.renderedText, outputBytes: p.outputBytes };
  };

  const makeBudgetFail = (chosenMap: Map<number, HistoricalItem>, reasonCode: 'must_have_exceeds_budget' | 'budget_below_minimum_envelope'): Extract<SelectCompleteItemsResult, { code: 'BUDGET_INSUFFICIENT' }> => {
    const p = buildParts(chosenMap);
    return {
      ok: false,
      code: 'BUDGET_INSUFFICIENT',
      reasonCode,
      budgetBytes,
      requiredBytes: p.outputBytes,
      selected: p.chosen,
      mustHaveItems: p.mustHaveItems,
      omittedIds: p.coverage.omittedIds,
      coverage: p.coverage,
      renderedText: p.renderedText,
    };
  };

  // Hard contract: must-have items are never dropped. If budget is already too small for even must-have + envelope, return structured failure preserving them.
  const mustHaveMap = new Map<number, HistoricalItem>();
  for (const id of mustHaveIds) {
    const idx = indexById.get(id)!;
    mustHaveMap.set(idx, candidates[idx]!);
  }
  const mustOnlyEnvelope = makeBudgetFail(mustHaveMap, 'must_have_exceeds_budget');
  if (mustOnlyEnvelope.requiredBytes > budgetBytes) {
    return mustOnlyEnvelope;
  }

  // Reserve budget/8 (capped 8 KiB) for omittedIds / coverage metadata growth, plus fixed envelope overhead reserve.
  const omittedReserveBytes = Math.min(Math.floor(budgetBytes / 8), 8_192);
  const fixedOverheadReserve = 2_048;
  const contentBudget = Math.max(0, budgetBytes - omittedReserveBytes - fixedOverheadReserve);

  const chosen = new Map<number, HistoricalItem>(mustHaveMap);
  // Track additive cost approximation (exact JSON bytes + exact rendered item bytes + separators)
  const measureItem = (item: HistoricalItem): number => utf8Len(JSON.stringify(item)) + utf8Len(renderOneItem(item)) + 4;
  let usedCost = 0;
  for (const item of mustHaveMap.values()) usedCost += measureItem(item);

  const addIfFits = (idx: number, item: HistoricalItem): boolean => {
    if (chosen.has(idx)) return false;
    const cost = measureItem(item);
    if (usedCost + cost > contentBudget) return false;
    chosen.set(idx, item);
    usedCost += cost;
    return true;
  };

  // Priority pass 1: high-value anchors (original brief, latest real user, latest reply, latest failure, latest file_change)
  const realUsers = candidates.map((c, i) => ({ c, i })).filter(({ c }) => isRealUserInstruction(c));
  const briefItem = candidates.find((c) => c.kind === 'brief') ?? realUsers[0]?.c;
  const lastRealUser = realUsers.length > 0 ? realUsers[realUsers.length - 1]!.c : undefined;
  let lastAssistant: HistoricalItem | undefined;
  let lastFailure: HistoricalItem | undefined;
  let lastFileChange: HistoricalItem | undefined;
  for (let i = candidates.length - 1; i >= 0; i--) {
    const c = candidates[i]!;
    if (!lastAssistant && c.role === 'assistant' && !c.compactionCommand) lastAssistant = c;
    if (!lastFailure && isFailureItem(c)) lastFailure = c;
    if (!lastFileChange && c.kind === 'file_change') lastFileChange = c;
  }

  const anchors: Array<HistoricalItem | undefined> = [briefItem, lastRealUser, lastFailure, lastFileChange, lastAssistant];
  const anchorSet = new Set<HistoricalItem>();
  for (const a of anchors) {
    if (!a || anchorSet.has(a)) continue;
    anchorSet.add(a);
    const idx = candidates.indexOf(a);
    if (idx >= 0) addIfFits(idx, a);
  }

  // Priority pass 2: newest -> oldest complete items. Tool items that don't fit full get body-stripped summary (never mid-sentence cut).
  for (let i = candidates.length - 1; i >= 0; i--) {
    if (chosen.has(i)) continue;
    const item = candidates[i]!;
    if (addIfFits(i, item)) continue;
    if (isToolBodyItem(item)) {
      addIfFits(i, toolBodyStrippedItem(item));
    }
  }

  // Exact final byte verification & deterministic trimming of non-must-have items until total <= budgetBytes.
  let envelope = makeOkEnvelope(chosen);
  if (envelope.outputBytes > budgetBytes) {
    const trimCandidates = [...chosen.keys()].filter((k) => !mustHaveMap.has(k)).sort((a, b) => b - a);
    let ti = 0;
    while (envelope.outputBytes > budgetBytes && ti < trimCandidates.length) {
      chosen.delete(trimCandidates[ti]!);
      ti += 1;
      envelope = makeOkEnvelope(chosen);
    }
    if (envelope.outputBytes > budgetBytes) {
      return makeBudgetFail(mustHaveMap, 'budget_below_minimum_envelope');
    }
  }

  return envelope;
}
