export interface CoverageMetadata {
  selectedCount: number;
  omittedCount: number;
  omittedIds: string[];
  contextBoundarySeq: number;
  includedItemIds: string[];
}

export const MAX_COVERAGE_OMITTED_IDS = 20;

export function buildCoverageMetadata(input: {
  selectedIds: readonly string[];
  omittedIdsChronological: readonly string[];
  contextBoundarySeq: number;
}): CoverageMetadata {
  const omittedIds = input.omittedIdsChronological.slice(0, MAX_COVERAGE_OMITTED_IDS);
  return {
    selectedCount: input.selectedIds.length,
    omittedCount: input.omittedIdsChronological.length,
    omittedIds,
    contextBoundarySeq: input.contextBoundarySeq,
    includedItemIds: [...input.selectedIds],
  };
}

export function renderCoverageNotice(c: CoverageMetadata): string {
  const idList = c.omittedIds.length > 0 ? c.omittedIds.join(', ') : 'none';
  return [
    '<context-coverage>',
    `Complete-item history selection: selected ${c.selectedCount} complete items; omitted ${c.omittedCount} items.`,
    `Included item ids (chronological): ${c.includedItemIds.join(', ') || 'none'}.`,
    `Omitted item ids (up to ${MAX_COVERAGE_OMITTED_IDS}): ${idList}${c.omittedCount > c.omittedIds.length ? ' …[more omitted by budget]' : ''}.`,
    `Context boundary seq: ${c.contextBoundarySeq}. Omitted full items can be read on demand from the event ledger.`,
    '</context-coverage>',
  ].join('\n');
}
