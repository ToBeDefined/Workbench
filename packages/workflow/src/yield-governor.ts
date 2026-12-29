import type { BudgetLimits, BudgetUsageEntry } from './budget-ledger.js';
import { computeRootBudget } from './budget-ledger.js';
import type { StagnationReport, StagnationRound } from './stagnation.js';
import { detectStagnation } from './stagnation.js';
import type { LadderContext, ResumePacket } from './repair-ladder.js';
import { mapRepairLadder } from './repair-ladder.js';

export type YieldDecisionKind =
  | 'accept_candidate'
  | 'continue_same_session'
  | 'run_verification_gate'
  | 'handoff_new_session'
  | 'escalate_gate'
  | 'terminate';

export type YieldDecision = {
  kind: YieldDecisionKind;
  ruleId: string;
  evidenceSummary: string;
  prompt?: string;
  reason?: string;
  gateIds?: string[];
  gate?: Record<string, unknown>;
  status?: 'done' | 'failed' | 'stagnated' | 'budget_exhausted';
  report?: string;
  ladderLevel?: number;
  resumePacket?: ResumePacket;
  rollbackToTreeHash?: string;
  replanLimit?: number;
};

export interface YieldCandidate {
  kind?: string | undefined;
  outcome?: string | undefined;
  claimedOutcome?: string | undefined;
  reportedDone?: boolean | undefined;
  claimsComplete?: boolean | undefined;
  summary?: string | undefined;
  stopReason?: string | undefined;
  treeHash?: string | undefined;
  currentTreeHash?: string | undefined;
  milestoneId?: string | undefined;
}

export interface YieldContext {
  currentTreeHash?: string | undefined;
  treeHash?: string | undefined;
  requiredGateIds?: string[] | undefined;
  requiredGates?: string[] | undefined;
  evidences?: Array<Record<string, unknown>> | undefined;
  gateEvidences?: Array<Record<string, unknown>> | undefined;
  gatesAlreadyVerified?: boolean | undefined;
  blockingFindingsCount?: number | undefined;
  blockingReviewFindings?: number | undefined;
  verifyFixRounds?: number | undefined;
  maxVerifyFixRounds?: number | undefined;
  turnsWithoutProgress?: number | undefined;
  budgetExhausted?: boolean | undefined;
  budget?: { exhausted?: boolean; budgetExhausted?: boolean; costUsd?: number; limits?: BudgetLimits } | undefined;
  budgetEntries?: BudgetUsageEntry[] | undefined;
  budgetLimits?: BudgetLimits | undefined;
  usedCostUsd?: number | undefined;
  maxCostUsd?: number | undefined;
  rootRunId?: string | undefined;
  stagnation?: StagnationReport | undefined;
  rounds?: StagnationRound[] | undefined;
  stagnationLevel?: number | undefined;
  lastVerifiedTreeHash?: string | undefined;
  lastVerifiedCheckpointId?: string | undefined;
  replanAlreadyUsed?: boolean | undefined;
  excludedHypotheses?: string[] | undefined;
  failureArtifacts?: string[] | undefined;
  remainingAcceptanceCriteria?: string[] | undefined;
  now?: number | undefined;
}

function isCompletionClaim(candidate: YieldCandidate): boolean {
  if (candidate.claimsComplete !== undefined) return candidate.claimsComplete;
  if (candidate.reportedDone !== undefined) return candidate.reportedDone;
  const o = String(candidate.outcome ?? candidate.claimedOutcome ?? candidate.kind ?? '').toLowerCase();
  if (['milestone_done', 'done', 'complete', 'completed', 'candidate_ready', 'ready_for_verification'].includes(o)) return true;
  if (['continue', 'needs_repair', 'failed', 'error', 'in_progress'].includes(o)) return false;
  return true;
}

function budgetExhaustion(ctx: YieldContext): { exhausted: boolean; detail: string } {
  if (ctx.budgetExhausted === true || ctx.budget?.exhausted === true || ctx.budget?.budgetExhausted === true) {
    return { exhausted: true, detail: 'context reported budgetExhausted=true' };
  }
  if (ctx.budgetEntries) {
    const snap = computeRootBudget(ctx.rootRunId ?? 'root', ctx.budgetEntries, ctx.budgetLimits ? { limits: ctx.budgetLimits } : {});
    if (snap.exhausted) {
      return { exhausted: true, detail: `budget usage exceeded limit (cost=$${snap.costUsd.toFixed(4)}, tokens=${snap.totalTokens})` };
    }
  }
  if (ctx.maxCostUsd !== undefined && ctx.maxCostUsd > 0 && (ctx.usedCostUsd ?? 0) >= ctx.maxCostUsd) {
    return { exhausted: true, detail: `usedCostUsd ${ctx.usedCostUsd} >= maxCostUsd ${ctx.maxCostUsd}` };
  }
  if (ctx.budget?.limits?.maxCostUsd && ctx.budget.limits.maxCostUsd > 0 && (ctx.budget.costUsd ?? 0) >= ctx.budget.limits.maxCostUsd) {
    return { exhausted: true, detail: `budget.costUsd ${ctx.budget.costUsd} >= maxCostUsd ${ctx.budget.limits.maxCostUsd}` };
  }
  return { exhausted: false, detail: '' };
}

function hasFailEvidenceForCurrentTree(evidences: Array<Record<string, unknown>>, gateIds: string[], treeHash: string): string | null {
  for (const g of gateIds) {
    const matches = evidences.filter((e) => (e.gateId === g || (e.gateId === undefined && e.criterionId === g)) && e.treeHash === treeHash);
    if (matches.some((e) => e.verdict !== 'pass')) return g;
  }
  return null;
}

export function governYield(candidateInput: YieldCandidate | Record<string, unknown>, ctx: YieldContext = {}): YieldDecision {
  const candidate: YieldCandidate = candidateInput as YieldCandidate;
  const currentTreeHash = ctx.currentTreeHash ?? ctx.treeHash ?? candidate.currentTreeHash ?? candidate.treeHash ?? '';
  const requiredGateIds = ctx.requiredGateIds && ctx.requiredGateIds.length > 0
    ? [...ctx.requiredGateIds]
    : ctx.requiredGates && ctx.requiredGates.length > 0
      ? [...ctx.requiredGates]
      : ['default-verification'];
  const evidences = ctx.evidences ?? ctx.gateEvidences ?? [];
  const stopReason = String(candidate.stopReason ?? '').toLowerCase();
  const summary = String(candidate.summary ?? '').slice(0, 300);

  // 1. Hard budget cap: never bypassed by model claims.
  const b = budgetExhaustion(ctx);
  if (b.exhausted) {
    const ladderCtx: LadderContext = {
      budgetExhausted: true,
      currentTreeHash,
      ...(ctx.lastVerifiedTreeHash !== undefined ? { lastVerifiedTreeHash: ctx.lastVerifiedTreeHash } : {}),
      ...(ctx.excludedHypotheses ? { excludedHypotheses: ctx.excludedHypotheses } : {}),
      ...(ctx.failureArtifacts ? { failureArtifacts: ctx.failureArtifacts } : {}),
      ...(ctx.remainingAcceptanceCriteria ? { remainingAcceptanceCriteria: ctx.remainingAcceptanceCriteria } : {}),
      ...(ctx.now !== undefined ? { now: ctx.now } : {}),
    };
    const inter = mapRepairLadder(4, ladderCtx);
    return {
      kind: 'terminate',
      status: 'budget_exhausted',
      report: `Budget exhausted (100% reached). ${b.detail}`,
      ruleId: 'YG_BUDGET_EXHAUSTED',
      evidenceSummary: b.detail,
      ...(inter.resumePacket ? { resumePacket: inter.resumePacket } : {}),
      ladderLevel: 4,
    };
  }

  // 2. Refusal / cancelled / explicit human decision request -> escalate_gate (safe human arbitration, never auto-approve destructive).
  if (stopReason === 'refusal' || candidate.kind === 'need_decision' || candidate.outcome === 'need_decision' || candidate.outcome === 'blocked_human') {
    return {
      kind: 'escalate_gate',
      gate: {
        kind: 'human_decision',
        title: 'Agent requires human decision or refused continuation',
        reason: summary || `stopReason=${stopReason || candidate.kind}`,
        choices: ['provide_guidance', 'continue', 'abort'],
        recommended: 'provide_guidance',
        timeoutMs: 3_600_000,
      },
      ruleId: 'YG_HUMAN_DECISION_OR_REFUSAL',
      evidenceSummary: summary || `stopReason=${stopReason}`,
    };
  }

  // 3. Truncated turn budget signals (max_tokens / max_turn_requests) -> never accept as milestone completion.
  if (stopReason === 'max_tokens' || stopReason === 'max_turn_requests') {
    return {
      kind: 'continue_same_session',
      prompt: 'Your previous turn hit a token/request limit before milestone completion. Continue from the next concrete step and report milestone outcome only when done.',
      ruleId: 'YG_TURN_TRUNCATED_CONTINUE',
      evidenceSummary: `stopReason=${stopReason}; not a completion candidate`,
    };
  }

  // 4. Stagnation intervention ladder (L1-L4).
  const st: StagnationReport = ctx.stagnation ?? (ctx.rounds ? detectStagnation(ctx.rounds) : { stagnant: false, signals: [], signalTypes: [], windowSize: 0, suggestedLadderLevel: 0 });
  if (st.stagnant || (ctx.stagnationLevel !== undefined && ctx.stagnationLevel > 0)) {
    const level = Math.max(1, Math.min(4, Math.floor(ctx.stagnationLevel ?? st.suggestedLadderLevel ?? 1)));
    const ladderCtx: LadderContext = {
      failureSignatureSetHash: (st.signals[0]?.window && typeof (st.signals[0].window as Record<string, unknown>).failureSignatureSetHash === 'string'
        ? String((st.signals[0].window as Record<string, unknown>).failureSignatureSetHash)
        : undefined) ?? currentTreeHash,
      excludedHypotheses: ctx.excludedHypotheses,
      lastVerifiedCheckpointId: ctx.lastVerifiedCheckpointId,
      lastVerifiedTreeHash: ctx.lastVerifiedTreeHash,
      replanAlreadyUsed: ctx.replanAlreadyUsed,
      budgetExhausted: false,
      failureArtifacts: ctx.failureArtifacts,
      remainingAcceptanceCriteria: ctx.remainingAcceptanceCriteria,
      currentTreeHash,
      now: ctx.now,
    };
    const ladder = mapRepairLadder(level, ladderCtx);

    if (ladder.level === 1) {
      return {
        kind: 'continue_same_session',
        prompt: ladder.prompt ?? 'Stagnation detected: change hypothesis and run a minimal experiment.',
        ladderLevel: 1,
        ruleId: `YG_STAGNATION_L1 (${st.signalTypes.join(',') || 'ladder_override'})`,
        evidenceSummary: st.signals.map((s) => s.evidence).join(' | ') || 'L1 stagnation',
      };
    }
    if (ladder.level === 2) {
      return {
        kind: 'handoff_new_session',
        reason: 'L2 stagnation: open read-only diagnostician/advisor or hand off to clean session to escape polluted trace.',
        ladderLevel: 2,
        ruleId: `YG_STAGNATION_L2 (${st.signalTypes.join(',') || 'ladder_override'})`,
        evidenceSummary: st.signals.map((s) => s.evidence).join(' | ') || 'L2 stagnation',
      };
    }
    if (ladder.level === 3) {
      const extra: { rollbackToTreeHash?: string; replanLimit?: number } = {};
      if (ladder.rollbackToTreeHash !== undefined) extra.rollbackToTreeHash = ladder.rollbackToTreeHash;
      extra.replanLimit = 1;
      return {
        kind: 'handoff_new_session',
        reason: ladder.prompt ?? 'L3 rollback to last verified checkpoint and perform one bounded replan.',
        ladderLevel: 3,
        ruleId: `YG_STAGNATION_L3 (${st.signalTypes.join(',') || 'ladder_override'})`,
        evidenceSummary: st.signals.map((s) => s.evidence).join(' | ') || 'L3 stagnation',
        ...extra,
      };
    }
    const termStatus = 'stagnated' as const;
    return {
      kind: 'terminate',
      status: termStatus,
      report: 'Automatic loop stagnated through L3 (bounded replan exhausted or unrecoverable); producing ResumePacket and notifying human.',
      ladderLevel: 4,
      ruleId: `YG_STAGNATION_L4 (${st.signalTypes.join(',') || 'ladder_override'})`,
      evidenceSummary: st.signals.map((s) => s.evidence).join(' | ') || 'L4 stagnation',
      ...(ladder.resumePacket ? { resumePacket: ladder.resumePacket } : {}),
    };
  }

  // 5. Non-completion outcomes / needs repair -> continue same session within loop budget.
  const verifyRounds = ctx.verifyFixRounds ?? 0;
  const maxVerifyRounds = ctx.maxVerifyFixRounds ?? 3;
  if (!isCompletionClaim(candidate) || candidate.outcome === 'needs_repair' || candidate.outcome === 'failed') {
    if (verifyRounds >= maxVerifyRounds) {
      return {
        kind: 'handoff_new_session',
        reason: `Verify-fix loop budget (${maxVerifyRounds}) exhausted without verified completion; hand off fresh context.`,
        ruleId: 'YG_VERIFY_FIX_LOOP_LIMIT',
        evidenceSummary: `verifyFixRounds=${verifyRounds} >= max=${maxVerifyRounds}`,
      };
    }
    return {
      kind: 'continue_same_session',
      prompt: 'Continue the current milestone objective and run the required checks before reporting completion.',
      ruleId: 'YG_CANDIDATE_NOT_COMPLETE',
      evidenceSummary: `candidate outcome=${candidate.outcome ?? candidate.kind ?? 'continue'}`,
    };
  }

  // 6. Model self-reports completion -> check blocking review findings and deterministic gate evidence bound to current treeHash.
  const blockingCount = ctx.blockingFindingsCount ?? ctx.blockingReviewFindings ?? 0;
  if (blockingCount > 0) {
    return {
      kind: 'continue_same_session',
      prompt: `Address the ${blockingCount} open blocking review finding(s) and re-verify before reporting done.`,
      ruleId: 'YG_BLOCKING_REVIEW_FINDINGS_OPEN',
      evidenceSummary: `blockingFindingsCount=${blockingCount}`,
    };
  }

  if (ctx.gatesAlreadyVerified === true && currentTreeHash.length > 0) {
    return {
      kind: 'accept_candidate',
      ruleId: 'YG_ACCEPT_PREVERIFIED_CURRENT_TREE',
      evidenceSummary: `gatesAlreadyVerified=true for treeHash ${currentTreeHash.slice(0, 12)}`,
    };
  }

  if (!currentTreeHash) {
    return {
      kind: 'run_verification_gate',
      gateIds: requiredGateIds,
      ruleId: 'YG_CURRENT_TREEHASH_MISSING',
      evidenceSummary: 'Model self-reported completion but current workspace treeHash is missing; run verification gates before acceptance.',
    };
  }

  const missingOrStale = requiredGateIds.filter((g) => {
    const passMatches = evidences.filter((e) => (e.gateId === g || (e.gateId === undefined && e.criterionId === g)) && e.treeHash === currentTreeHash && e.verdict === 'pass');
    return passMatches.length === 0;
  });

  if (missingOrStale.length > 0) {
    const failGate = hasFailEvidenceForCurrentTree(evidences, requiredGateIds, currentTreeHash);
    if (failGate) {
      if (verifyRounds >= maxVerifyRounds) {
        return {
          kind: 'handoff_new_session',
          reason: `Gate '${failGate}' still failing after ${maxVerifyRounds} verify-fix rounds on current treeHash; fresh session required.`,
          ruleId: 'YG_GATE_FAIL_LOOP_BUDGET_EXHAUSTED',
          evidenceSummary: `failing gate ${failGate} on current treeHash after ${verifyRounds} rounds`,
        };
      }
      return {
        kind: 'continue_same_session',
        prompt: `Verification gate '${failGate}' failed for current treeHash ${currentTreeHash.slice(0, 12)}. Fix the failure cause and re-run verification.`,
        ruleId: 'YG_GATE_FAILED_NEEDS_REPAIR',
        evidenceSummary: `failing gate=${failGate} evidence present for current treeHash`,
      };
    }

    // Model self-reported completion but current treeHash gate pass evidence missing -> run verification gate, NEVER accept blindly.
    return {
      kind: 'run_verification_gate',
      gateIds: missingOrStale,
      ruleId: 'YG_GATE_EVIDENCE_MISSING_FOR_CURRENT_TREE',
      evidenceSummary: `No pass evidence bound to current treeHash (${currentTreeHash.slice(0, 12)}) for gate(s): ${missingOrStale.join(', ')}`,
    };
  }

  return {
    kind: 'accept_candidate',
    ruleId: 'YG_ACCEPT_VERIFIED_CURRENT_TREE',
    evidenceSummary: `All ${requiredGateIds.length} required gate(s) have pass evidence bound to current treeHash ${currentTreeHash.slice(0, 12)}`,
  };
}
