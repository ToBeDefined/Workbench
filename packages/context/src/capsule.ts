import { createHash } from 'node:crypto';
import type { DriverKind } from '@wb/contracts/capabilities';
import type { ArtifactRef } from '@wb/contracts/evidence';
import type { ArtifactStore } from '@wb/artifacts/cas';
import type { ContextStore } from './store.js';
import type { ContextRecordsRepo } from './records-repo.js';
import { computeHandoffBudget, estimateTextTokens } from './token-budget.js';
import type { HistoricalItem } from './select-history.js';
import {
  HandoffCapsuleSchema,
  type CapsuleAdr,
  type CapsuleHistoricalItem,
  type ContextStrategy,
  type DeliveredContextState,
  type HandoffCapsule,
  type HandoffKind,
} from './capsule-types.js';
import { computeCapsuleDelta } from './delta-tracker.js';
import { renderHandoffCapsule } from './render-capsule.js';

export interface CapsuleAdrInput {
  id: string;
  version: number;
  status: 'accepted' | 'proposed';
  summary: string;
  rationale?: string;
}

export interface CompileCapsuleInput {
  threadId: string;
  strategy?: ContextStrategy;
  handoffKind?: HandoffKind;
  source?: Partial<HandoffCapsule['source']>;
  target: {
    bindingId: string;
    driverKind: DriverKind;
    tokenBudget?: number;
    modelWindow?: number;
    configuredCapTokens?: number;
    usedTokens?: number;
    autoCompactThreshold?: number;
    imageCount?: number;
  };
  hardContract: {
    objective?: string;
    originalUserRequestRef?: ArtifactRef;
    originalUserRequestText?: string;
    nonGoals?: string[];
    acceptanceCriteria?: HandoffCapsule['hardContract']['acceptanceCriteria'];
    constraints?: Array<{ id: string; version: number; summary: string }>;
    adrs?: CapsuleAdrInput[];
    constraintVersion?: number;
    permissionPolicySummary?: string;
  };
  workspace: {
    repoRootOrWorktree: string;
    treeHash: string;
    baseSha?: string;
    headSha?: string | null;
    branch?: string;
    dirtySummary?: string;
    diffArtifactId?: string;
    doNotTouchPaths?: string[];
  };
  diffText?: string;
  artifactTexts?: Record<string, string>;
  planAndProgress?: Partial<HandoffCapsule['planAndProgress']>;
  verificationAndFailures?: Partial<Omit<HandoffCapsule['verificationAndFailures'], 'ruledOutHypotheses'>> & {
    ruledOutHypotheses?: HandoffCapsule['verificationAndFailures']['ruledOutHypotheses'];
  };
  ruledOutHypotheses?: HandoffCapsule['verificationAndFailures']['ruledOutHypotheses'];
  candidates?: readonly CapsuleHistoricalItem[];
  contextBoundarySeq?: number;
  targetDelivery?: DeliveredContextState;
  nextAction?: Partial<HandoffCapsule['nextAction']>;
  retrievalGuide?: Partial<HandoffCapsule['retrievalGuide']>;
  artifactStore?: ArtifactStore;
  contextStore?: ContextStore;
  recordsRepo?: ContextRecordsRepo;
}

export interface CompileCapsuleResult {
  capsule: HandoffCapsule;
  renderedMarkdown: string;
  estimatedTokens: number;
  hash: string;
}

export class CapsuleCompileError extends Error {
  readonly code: 'BUDGET_INSUFFICIENT' | 'ARTIFACT_MISSING_IN_CAS' | 'INVALID_INPUT';
  readonly reasonCode: string;
  readonly details: Record<string, unknown>;
  constructor(code: CapsuleCompileError['code'], reasonCode: string, message: string, details: Record<string, unknown> = {}) {
    super(message);
    this.name = 'CapsuleCompileError';
    this.code = code;
    this.reasonCode = reasonCode;
    this.details = details;
  }
}

const utf8Len = (s: string): number => Buffer.byteLength(s, 'utf8');

function sha256Hex(s: string): string {
  return createHash('sha256').update(Buffer.from(s, 'utf8')).digest('hex');
}

function canonicalJson(value: unknown): string {
  const sortVal = (v: unknown): unknown => {
    if (Array.isArray(v)) return v.map(sortVal);
    if (v && typeof v === 'object') {
      const out: Record<string, unknown> = {};
      for (const k of Object.keys(v as Record<string, unknown>).sort()) {
        const val = (v as Record<string, unknown>)[k];
        if (val !== undefined) out[k] = sortVal(val);
      }
      return out;
    }
    return v;
  };
  return JSON.stringify(sortVal(value));
}

function blockText(blocks: Array<{ kind: string; content: unknown }>, kinds: readonly string[]): string | undefined {
  for (const kind of kinds) {
    const b = blocks.find((x) => x.kind === kind);
    if (!b) continue;
    if (typeof b.content === 'string' && b.content.trim()) return b.content;
    if (b.content && typeof b.content === 'object') {
      const o = b.content as Record<string, unknown>;
      for (const key of ['text', 'objective', 'goal', 'summary']) {
        if (typeof o[key] === 'string' && (o[key] as string).trim()) return o[key] as string;
      }
    }
  }
  return undefined;
}

async function assertArtifactReadable(store: ArtifactStore, sha256: string): Promise<boolean> {
  try {
    store.readSlice({ sha256, byteLength: 1 });
    return true;
  } catch {
    return false;
  }
}

export async function compileCapsule(input: CompileCapsuleInput): Promise<CompileCapsuleResult> {
  if (!input.threadId || !input.target?.bindingId) {
    throw new CapsuleCompileError('INVALID_INPUT', 'missing_ids', 'threadId and target.bindingId are required');
  }

  const activeBlocks = input.contextStore ? input.contextStore.listActiveBlocks(input.threadId) : [];
  const objective = (input.hardContract.objective && input.hardContract.objective.trim())
    ? input.hardContract.objective
    : (blockText(activeBlocks, ['objective', 'goal', 'brief']) ?? '');
  if (!objective.trim()) {
    throw new CapsuleCompileError('INVALID_INPUT', 'objective_required', 'hardContract.objective must be non-empty (or provided via ContextStore objective block)');
  }

  // Budget resolution: tokenBudget explicit or derived from modelWindow via conservative budget calculator
  const capTokens = input.target.configuredCapTokens ?? input.target.tokenBudget ?? 12_000;
  let budgetTokens = input.target.tokenBudget ?? capTokens;
  if (input.target.modelWindow !== undefined) {
    const b = computeHandoffBudget({
      configuredCapTokens: capTokens,
      modelWindow: input.target.modelWindow,
      ...(input.target.usedTokens !== undefined ? { usedTokens: input.target.usedTokens } : {}),
      ...(input.target.autoCompactThreshold !== undefined ? { autoCompactThreshold: input.target.autoCompactThreshold } : {}),
      currentPromptText: objective,
      imageCount: input.target.imageCount ?? 0,
    });
    budgetTokens = input.target.tokenBudget !== undefined ? Math.min(input.target.tokenBudget, b.usableTokens) : b.usableTokens;
  }
  const budgetBytes = Math.max(0, Math.floor(budgetTokens * 4));

  // Artifact CAS guarantees
  let originalUserRequestRef: ArtifactRef;
  if (input.hardContract.originalUserRequestRef) {
    originalUserRequestRef = input.hardContract.originalUserRequestRef;
    if (input.artifactStore) {
      const ok = await assertArtifactReadable(input.artifactStore, originalUserRequestRef.sha256);
      if (!ok) {
        const fallbackText = input.hardContract.originalUserRequestText;
        if (fallbackText !== undefined) {
          const put = await input.artifactStore.putStream(fallbackText, { mimeType: 'text/plain' });
          originalUserRequestRef = { sha256: put.sha256, sizeBytes: put.bytes, mediaType: originalUserRequestRef.mediaType ?? 'text/plain' };
        } else {
          throw new CapsuleCompileError('ARTIFACT_MISSING_IN_CAS', 'original_request_missing_in_cas', `originalUserRequestRef ${originalUserRequestRef.sha256} not readable in CAS`, {
            sha256: originalUserRequestRef.sha256,
          });
        }
      }
    }
  } else {
    const text = input.hardContract.originalUserRequestText ?? objective;
    if (input.artifactStore) {
      const put = await input.artifactStore.putStream(text, { mimeType: 'text/plain' });
      originalUserRequestRef = { sha256: put.sha256, sizeBytes: put.bytes, mediaType: 'text/plain' };
    } else {
      originalUserRequestRef = { sha256: sha256Hex(text), sizeBytes: utf8Len(text), mediaType: 'text/plain' };
    }
  }

  let diffArtifactId = input.workspace.diffArtifactId;
  if (input.diffText !== undefined) {
    if (input.artifactStore) {
      const put = await input.artifactStore.putStream(input.diffText, { mimeType: 'text/plain' });
      diffArtifactId = put.sha256;
    } else if (!diffArtifactId) {
      diffArtifactId = sha256Hex(input.diffText);
    }
  } else if (diffArtifactId && input.artifactStore) {
    const ok = await assertArtifactReadable(input.artifactStore, diffArtifactId);
    if (!ok) {
      const txt = input.artifactTexts?.[diffArtifactId];
      if (txt !== undefined) {
        const put = await input.artifactStore.putStream(txt, { mimeType: 'text/plain' });
        diffArtifactId = put.sha256;
      } else {
        throw new CapsuleCompileError('ARTIFACT_MISSING_IN_CAS', 'diff_artifact_missing_in_cas', `workspace.diffArtifactId ${diffArtifactId} not readable in CAS`, { diffArtifactId });
      }
    }
  }

  const inputVf = input.verificationAndFailures ?? {};
  const baseFailureSigs = inputVf.activeFailureSignatures ?? [];
  const resolvedFailureSigs: HandoffCapsule['verificationAndFailures']['activeFailureSignatures'] = [];
  for (const f of baseFailureSigs) {
    if (f.logArtifactId && input.artifactStore) {
      const ok = await assertArtifactReadable(input.artifactStore, f.logArtifactId);
      if (ok) {
        resolvedFailureSigs.push(f);
      } else {
        const txt = input.artifactTexts?.[f.logArtifactId];
        if (txt === undefined) {
          throw new CapsuleCompileError('ARTIFACT_MISSING_IN_CAS', 'failure_log_artifact_missing_in_cas', `logArtifactId ${f.logArtifactId} not readable in CAS`, {
            logArtifactId: f.logArtifactId,
          });
        }
        const put = await input.artifactStore.putStream(txt, { mimeType: 'text/plain' });
        resolvedFailureSigs.push({ ...f, logArtifactId: put.sha256 });
      }
    } else {
      resolvedFailureSigs.push(f);
    }
  }

  // ADRs and hard constraints from explicit input, Context Store records repo, or defaults
  let adrs: CapsuleAdrInput[];
  if (input.hardContract.adrs) {
    adrs = input.hardContract.adrs.map((a) => ({ ...a }));
  } else if (input.recordsRepo) {
    adrs = input.recordsRepo
      .listAdrs(input.threadId)
      .filter((r) => r.status !== 'superseded')
      .map((r) => ({
        id: r.id,
        version: Math.max(1, input.recordsRepo!.getAdrChain(r.id).length),
        status: r.status === 'proposed' ? 'proposed' : 'accepted',
        summary: `${r.title}: ${r.decision}`,
        ...(r.rationale ? { rationale: r.rationale } : {}),
      }));
  } else {
    adrs = [];
  }

  const constraints = (input.hardContract.constraints ?? []).map((c) => ({ id: c.id, version: c.version, summary: c.summary }));
  const constraintVersion = input.hardContract.constraintVersion ?? (constraints.length > 0 ? Math.max(...constraints.map((c) => c.version)) : 1);

  const delivered = input.targetDelivery ?? {};
  const hardContractMustBeDelivered = delivered.deliveredConstraintVersion === undefined;
  const constraintUpdateRequired = hardContractMustBeDelivered || delivered.deliveredConstraintVersion! < constraintVersion;

  const undeliveredAdrs: CapsuleAdr[] = [];
  const alreadyDeliveredAdrs: CapsuleAdr[] = [];
  for (const a of adrs) {
    const dv = delivered.deliveredAdrVersions?.[a.id];
    if (dv === undefined || dv !== a.version) undeliveredAdrs.push(a);
    else alreadyDeliveredAdrs.push(a);
  }

  const handoffKind: HandoffKind = input.handoffKind ?? (delivered.lastDeliveredEventSeq && delivered.lastDeliveredEventSeq > 0 ? 'delta' : 'full_summary');
  const explicitFullKind = input.handoffKind === 'full_summary' || input.handoffKind === 'fork_prefix';
  const includeAllHardContract = hardContractMustBeDelivered || constraintUpdateRequired || explicitFullKind;

  const constraintsAndAdrs: CapsuleAdr[] = [
    ...(includeAllHardContract ? constraints.map((c) => ({ id: c.id, version: c.version, status: 'accepted' as const, summary: c.summary })) : []),
    ...(delivered.deliveredAdrVersions === undefined && handoffKind !== 'delta' ? adrs : undeliveredAdrs).map((a) => ({
      id: a.id,
      version: a.version,
      status: a.status,
      summary: a.summary,
      ...(a.rationale !== undefined ? { rationale: a.rationale } : {}),
    })),
  ];

  const strategy: ContextStrategy = input.strategy ?? 'structured_capsule_delta';
  const ruledOutHypotheses =
    input.ruledOutHypotheses ??
    inputVf.ruledOutHypotheses ??
    (input.recordsRepo
      ? input.recordsRepo.listHypotheses(input.threadId, 'ruled_out').map((h) => ({
          hypothesis: h.statement,
          whyRuledOut: h.note ?? '已被验证证据排除',
          ...(h.evidenceArtifactIds[0] !== undefined ? { evidenceId: h.evidenceArtifactIds[0] } : {}),
        }))
      : []);

  const latestResults = (inputVf.latestResults ?? []).map((r) => ({
    ...r,
    stale: r.stale || r.treeHash !== input.workspace.treeHash,
  }));

  const contextBoundarySeq = input.contextBoundarySeq ?? input.source?.compactedAtEventSeq ?? 0;
  const candidates = input.candidates ?? [];

  const retrievalMechanism = input.retrievalGuide?.mechanism ?? (input.target.driverKind === 'omp-rpc' ? 'omp_host_tools_and_uri' : 'mcp_tools');
  const defaultQueries =
    retrievalMechanism === 'omp_host_tools_and_uri'
      ? ['wb://capsule/current', 'wb://artifact/<sha256>', 'wb_context_get section=all_brief', 'wb_event_query fromEventSeq=<sinceEventSeq>']
      : ['wb_context_get section=all_brief', 'wb_event_query fromEventSeq=<sinceEventSeq>', 'wb_artifact_read sha256=<sha256>'];

  const buildCapsule = (deltaItems: HistoricalItem[], deltaMeta: { sinceEventSeq: number; omittedCount: number; omittedItemIds: string[] }): HandoffCapsule => {
    const to = input.source?.eventSeqRange?.to ?? candidates.reduce((m, c, i) => Math.max(m, c.seq ?? i + 1), contextBoundarySeq);
    return HandoffCapsuleSchema.parse({
      schemaVersion: 1,
      capsuleId: 'cap_pending',
      contentHash: 'pending',
      threadId: input.threadId,
      strategy,
      source: {
        eventSeqRange: input.source?.eventSeqRange ?? { from: contextBoundarySeq, to },
        fromBindings: input.source?.fromBindings ?? [],
        ...(input.source?.compactedAtEventSeq !== undefined ? { compactedAtEventSeq: input.source.compactedAtEventSeq } : {}),
        handoffKind,
      },
      target: {
        bindingId: input.target.bindingId,
        driverKind: input.target.driverKind,
        tokenBudget: budgetTokens,
        estimatedTokens: 0,
      },
      hardContract: {
        objective,
        originalUserRequestRef,
        nonGoals: input.hardContract.nonGoals ?? [],
        acceptanceCriteria: input.hardContract.acceptanceCriteria ?? [],
        constraintsAndAdrs,
        permissionPolicySummary:
          input.hardContract.permissionPolicySummary ??
          '本环境文件与命令权限由 Workbench PolicyEngine 执行；不继承其他 harness 的 allow_always 或历史授权。',
      },
      workspace: {
        repoRootOrWorktree: input.workspace.repoRootOrWorktree,
        baseSha: input.workspace.baseSha ?? '',
        headSha: input.workspace.headSha ?? null,
        treeHash: input.workspace.treeHash,
        branch: input.workspace.branch ?? 'unknown',
        dirtySummary: input.workspace.dirtySummary ?? '',
        ...(diffArtifactId !== undefined ? { diffArtifactId } : {}),
        doNotTouchPaths: input.workspace.doNotTouchPaths ?? [],
      },
      planAndProgress: {
        planVersion: input.planAndProgress?.planVersion ?? 1,
        ...(input.planAndProgress?.currentWorkUnitId !== undefined ? { currentWorkUnitId: input.planAndProgress.currentWorkUnitId } : {}),
        completedWithEvidence: input.planAndProgress?.completedWithEvidence ?? [],
        remainingSteps: input.planAndProgress?.remainingSteps ?? [],
      },
      verificationAndFailures: {
        latestResults,
        activeFailureSignatures: resolvedFailureSigs,
        ruledOutHypotheses,
      },
      delta: {
        sinceEventSeq: deltaMeta.sinceEventSeq,
        items: deltaItems,
        omittedCount: deltaMeta.omittedCount,
        omittedItemIds: deltaMeta.omittedItemIds.slice(0, 20),
      },
      nextAction: {
        instruction: input.nextAction?.instruction ?? 'Continue from the current workspace state and satisfy the required acceptance criteria.',
        expectedOutcomeIds: input.nextAction?.expectedOutcomeIds ?? [],
      },
      retrievalGuide: {
        mechanism: retrievalMechanism,
        exampleQueries: input.retrievalGuide?.exampleQueries ?? defaultQueries,
      },
    });
  };

  // Measure static section cost with empty delta first so hard contract & state are always complete
  const staticProbe = buildCapsule([], { sinceEventSeq: contextBoundarySeq, omittedCount: 0, omittedItemIds: [] });
  const staticRenderedBytes = utf8Len(renderHandoffCapsule(staticProbe, { extraCoverageNotes: [] }));
  if (budgetBytes <= 0 || staticRenderedBytes + 256 > budgetBytes) {
    throw new CapsuleCompileError('BUDGET_INSUFFICIENT', 'hard_contract_exceeds_budget', `capsule hard contract needs ~${staticRenderedBytes} bytes but budgetBytes=${budgetBytes} (budgetTokens=${budgetTokens})`, {
      budgetBytes,
      requiredBytes: staticRenderedBytes,
      budgetTokens,
    });
  }

  const deltaBudgetBytes = budgetBytes - staticRenderedBytes - 256;
  const allArtifactIdsForDelta = [
    originalUserRequestRef.sha256,
    ...(diffArtifactId ? [diffArtifactId] : []),
    ...resolvedFailureSigs.map((f) => f.logArtifactId).filter((s): s is string => typeof s === 'string'),
  ];

  const deltaResult = computeCapsuleDelta({
    candidates,
    contextBoundarySeq,
    ...(delivered.lastDeliveredEventSeq !== undefined ? { lastDeliveredEventSeq: delivered.lastDeliveredEventSeq } : {}),
    constraintVersion,
    ...(delivered.deliveredConstraintVersion !== undefined ? { deliveredConstraintVersion: delivered.deliveredConstraintVersion } : {}),
    adrs,
    ...(delivered.deliveredAdrVersions !== undefined ? { deliveredAdrVersions: delivered.deliveredAdrVersions } : {}),
    artifactIds: allArtifactIdsForDelta,
    ...(delivered.knownArtifactIds !== undefined ? { knownArtifactIds: delivered.knownArtifactIds } : {}),
    deltaBudgetBytes,
    forceFullHistory: handoffKind !== 'delta',
  });

  const selectedItems = [...deltaResult.items] as HistoricalItem[];
  let omittedCount = deltaResult.omittedCount;
  const omittedIds = [...deltaResult.omittedItemIds];

  let capsule = buildCapsule(selectedItems, { sinceEventSeq: deltaResult.sinceEventSeq, omittedCount, omittedItemIds: omittedIds });
  let coverageNotes = [...deltaResult.coverageNotes];
  let renderedMarkdown = renderHandoffCapsule(capsule, { extraCoverageNotes: coverageNotes });

  // Exact byte-budget safety net: drop least-priority tail delta items whole (never cut text mid-sentence)
  while (utf8Len(renderedMarkdown) > budgetBytes && selectedItems.length > 0) {
    const removed = selectedItems.pop()!;
    omittedCount += 1;
    if (!omittedIds.includes(removed.itemId)) omittedIds.push(removed.itemId);
    if (omittedIds.length > 20) omittedIds.splice(0, omittedIds.length - 20);
    capsule = buildCapsule(selectedItems, { sinceEventSeq: deltaResult.sinceEventSeq, omittedCount, omittedItemIds: omittedIds });
    renderedMarkdown = renderHandoffCapsule(capsule, { extraCoverageNotes: coverageNotes });
  }

  const finalBytes = utf8Len(renderedMarkdown);
  if (finalBytes > budgetBytes) {
    throw new CapsuleCompileError('BUDGET_INSUFFICIENT', 'rendered_capsule_exceeds_budget', `rendered capsule ${finalBytes} bytes exceeds budget ${budgetBytes}`, {
      budgetBytes,
      requiredBytes: finalBytes,
    });
  }

  // Deterministic content addressing (exclude self-referential display fields from hash input)
  const hashInput = JSON.parse(canonicalJson(capsule)) as HandoffCapsule;
  const h = createHash('sha256').update(canonicalJson(hashInput)).digest('hex');
  const estimatedTokens = estimateTextTokens(renderedMarkdown);
  capsule = HandoffCapsuleSchema.parse({
    ...capsule,
    capsuleId: `cap_${h.slice(0, 24)}`,
    contentHash: h,
    target: { ...capsule.target, estimatedTokens },
  });

  return { capsule, renderedMarkdown, estimatedTokens, hash: h };
}

