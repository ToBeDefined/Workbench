import { selectCompleteItems, type HistoricalItem } from './select-history.js';
import type { CapsuleAdr, CapsuleHistoricalItem } from './capsule-types.js';

export interface ComputeCapsuleDeltaInput {
  candidates: readonly CapsuleHistoricalItem[];
  contextBoundarySeq?: number;
  lastDeliveredEventSeq?: number;
  constraintVersion: number;
  deliveredConstraintVersion?: number;
  adrs: readonly CapsuleAdr[];
  deliveredAdrVersions?: Readonly<Record<string, number>>;
  artifactIds?: readonly string[];
  knownArtifactIds?: readonly string[];
  deltaBudgetBytes: number;
  forceFullHistory?: boolean;
}

export interface CapsuleDeltaResult {
  items: HistoricalItem[];
  sinceEventSeq: number;
  omittedCount: number;
  omittedItemIds: string[];
  undeliveredAdrs: CapsuleAdr[];
  alreadyDeliveredAdrs: CapsuleAdr[];
  constraintUpdateRequired: boolean;
  hardContractMustBeDelivered: boolean;
  missingArtifactIds: string[];
  coverageNotes: string[];
}

const NOISE_KINDS = new Set(['heartbeat', 'stream_heartbeat', 'tool_progress', 'status_ping', 'poll', 'keepalive']);

export function isLowValueHistoryItem(item: CapsuleHistoricalItem): boolean {
  if (NOISE_KINDS.has(item.kind)) return true;
  if (item.runStatus === 'rolled_back' || item.runStatus === 'cancelled_before_start') return true;
  if (item.kind === 'failure' || item.kind === 'test_failure' || item.kind === 'tool_error' || item.runStatus === 'failed') return false;
  if (item.text.trim().length === 0) return true;
  return false;
}

/**
 * Condenses very long tool outputs to command/head summary + tail conclusion (never mid-sentence user text cut).
 */
export function condenseLongToolItem(item: CapsuleHistoricalItem, maxTailChars = 1_800): CapsuleHistoricalItem {
  const isTool = item.role === 'tool' || item.kind === 'tool_result' || item.kind === 'tool_output';
  if (!isTool || item.text.length <= 4_000) return item;
  const firstLine = item.text.split('\n')[0]?.slice(0, 300) ?? '';
  const tail = item.text.slice(-maxTailChars);
  const ref = item.artifactId ? `; full log artifact: ${item.artifactId}` : '';
  return {
    ...item,
    text: `${firstLine}\n...\n[tool output condensed for handoff: ${item.text.length} chars total${ref}]\n${tail}`,
  };
}

export function computeCapsuleDelta(input: ComputeCapsuleDeltaInput): CapsuleDeltaResult {
  const contextBoundarySeq = input.contextBoundarySeq ?? 0;
  const lastDeliveredEventSeq = input.lastDeliveredEventSeq ?? 0;
  const forceFull = input.forceFullHistory === true;

  // Hard contract / constraint currency is governed by deliveredConstraintVersion and deliveredAdrVersions,
  // NEVER by lastDeliveredEventSeq.
  const hardContractMustBeDelivered = input.deliveredConstraintVersion === undefined;
  const constraintUpdateRequired = hardContractMustBeDelivered || input.deliveredConstraintVersion! < input.constraintVersion;

  const undeliveredAdrs: CapsuleAdr[] = [];
  const alreadyDeliveredAdrs: CapsuleAdr[] = [];
  for (const adr of input.adrs) {
    const dv = input.deliveredAdrVersions?.[adr.id];
    if (dv === undefined || dv !== adr.version) undeliveredAdrs.push(adr);
    else alreadyDeliveredAdrs.push(adr);
  }

  const knownArtifacts = new Set(input.knownArtifactIds ?? []);
  const missingArtifactIds = (input.artifactIds ?? []).filter((id) => !knownArtifacts.has(id));

  const sinceEventSeq = forceFull ? contextBoundarySeq : Math.max(contextBoundarySeq, lastDeliveredEventSeq);

  const filtered: CapsuleHistoricalItem[] = [];
  for (let i = 0; i < input.candidates.length; i++) {
    const item = input.candidates[i]!;
    const seq = item.seq ?? i + 1;
    if (seq <= sinceEventSeq) continue;
    if (isLowValueHistoryItem(item)) continue;
    filtered.push(condenseLongToolItem(item));
  }

  // Anchor protection: original brief (earliest non-automated user/brief) + latest real user instruction
  const mustHaveIds: string[] = [];
  const realUsers = filtered.filter((c) => c.role === 'user' && !c.automatedPrompt && !c.usageLimitResume && !c.compactionCommand);
  const brief = filtered.find((c) => c.kind === 'brief');
  if (brief) mustHaveIds.push(brief.itemId);
  else if (realUsers[0]) mustHaveIds.push(realUsers[0].itemId);
  const lastUser = realUsers[realUsers.length - 1];
  if (lastUser && !mustHaveIds.includes(lastUser.itemId)) mustHaveIds.push(lastUser.itemId);

  const toHistoricalItem = (item: CapsuleHistoricalItem): HistoricalItem => ({
    itemId: item.itemId,
    role: item.role,
    kind: item.kind,
    text: item.text,
    automatedPrompt: item.automatedPrompt,
    usageLimitResume: item.usageLimitResume,
    compactionCommand: item.compactionCommand,
    ...(item.runStatus !== undefined ? { runStatus: item.runStatus } : {}),
    ...(item.attachments !== undefined ? { attachments: item.attachments.map((a) => ({ mimeType: a.mimeType, ...(a.sizeBytes !== undefined ? { sizeBytes: a.sizeBytes } : {}), ...(a.tokenAllowance !== undefined ? { tokenAllowance: a.tokenAllowance } : {}) })) } : {}),
    ...(item.turnId !== undefined ? { turnId: item.turnId } : {}),
    ...(item.seq !== undefined ? { seq: item.seq } : {}),
  });

  const histCandidates: HistoricalItem[] = filtered.map((item) => ({
    ...toHistoricalItem(item),
    // Preserve source metadata on the runtime object for capsule rendering (schema round-trip validates it)
    ...(item.authorKind !== undefined ? { authorKind: item.authorKind } : {}),
    ...(item.sourceDriver !== undefined ? { sourceDriver: item.sourceDriver } : {}),
    ...(item.model !== undefined ? { model: item.model } : {}),
    ...(item.runId !== undefined ? { runId: item.runId } : {}),
  }));

  const sel = selectCompleteItems({
    candidates: histCandidates,
    budgetBytes: Math.max(0, Math.floor(input.deltaBudgetBytes)),
    ...(mustHaveIds.length > 0 ? { protectedMustHaveIds: mustHaveIds } : {}),
    contextBoundarySeq: sinceEventSeq,
  });

  if (sel.code === 'INVALID_INPUT') {
    throw new Error(`selectCompleteItems rejected protected must-have ids unexpectedly: ${sel.missingIds.join(', ')}`);
  }
  const selected: HistoricalItem[] = sel.selected;
  const omittedIds = sel.coverage.omittedIds.slice(0, 20);

  const coverageNotes: string[] = [];
  if (alreadyDeliveredAdrs.length > 0) {
    const list = alreadyDeliveredAdrs.map((a) => `${a.id} v${a.version}`).join(', ');
    coverageNotes.push(`以下 ADR 已在你的上下文中且版本未变（不重发）：${list}`);
  }
  if (missingArtifactIds.length > 0) {
    coverageNotes.push(`新增可回读 artifact 引用：${missingArtifactIds.slice(0, 10).join(', ')}`);
  }

  return {
    items: selected,
    sinceEventSeq,
    omittedCount: sel.coverage.omittedCount,
    omittedItemIds: omittedIds,
    undeliveredAdrs,
    alreadyDeliveredAdrs,
    constraintUpdateRequired,
    hardContractMustBeDelivered,
    missingArtifactIds,
    coverageNotes,
  };
}
