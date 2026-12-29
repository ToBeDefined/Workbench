export interface ResumePacket {
  reasonCode: string;
  status: 'stagnated' | 'budget_exhausted' | 'failed';
  failureArtifacts: string[];
  excludedHypotheses: string[];
  attemptedPatches: string[];
  remainingAcceptanceCriteria: string[];
  recommendedHumanAction: string;
  lastTreeHash?: string | undefined;
  lastVerifiedTreeHash?: string | undefined;
  createdAt: number;
}

export interface LadderContext {
  failureSignatureSetHash?: string | undefined;
  repeatedActionsSummary?: string | undefined;
  excludedHypotheses?: string[] | undefined;
  excludedApproaches?: string[] | undefined;
  attemptedPatches?: string[] | undefined;
  failureArtifacts?: string[] | undefined;
  remainingAcceptanceCriteria?: string[] | undefined;
  lastVerifiedCheckpointId?: string | undefined;
  lastVerifiedTreeHash?: string | undefined;
  currentTreeHash?: string | undefined;
  replanAlreadyUsed?: boolean | undefined;
  budgetExhausted?: boolean | undefined;
  now?: number | undefined;
}

export interface LadderIntervention {
  level: 1 | 2 | 3 | 4;
  kind: 'inject_breaker_prompt' | 'diagnose_or_handoff' | 'rollback_and_bounded_replan' | 'terminate';
  action: string;
  prompt?: string | undefined;
  spawnRole?: string | undefined;
  handoffFocus?: string | undefined;
  rollbackToCheckpointId?: string | undefined;
  rollbackToTreeHash?: string | undefined;
  replanLimit?: number | undefined;
  preserveFailedPatchArtifact?: boolean | undefined;
  status?: 'stagnated' | 'budget_exhausted' | undefined;
  resumePacket?: ResumePacket | undefined;
  notifyHuman?: boolean | undefined;
  ruleId: string;
}

export function buildResumePacket(ctx: LadderContext, status: 'stagnated' | 'budget_exhausted' | 'failed'): ResumePacket {
  const now = ctx.now ?? Date.now();
  return {
    reasonCode: status === 'budget_exhausted' ? 'BUDGET_EXHAUSTED_RESUME' : 'STAGNATION_L4_RESUME',
    status,
    failureArtifacts: [...(ctx.failureArtifacts ?? [])],
    excludedHypotheses: [...(ctx.excludedHypotheses ?? ctx.excludedApproaches ?? [])],
    attemptedPatches: [...(ctx.attemptedPatches ?? [])],
    remainingAcceptanceCriteria: [...(ctx.remainingAcceptanceCriteria ?? [])],
    recommendedHumanAction:
      status === 'budget_exhausted'
        ? 'Increase task budget or adjust scope, then resume from persisted checkpoint via ResumePacket.'
        : 'Review excluded hypotheses and failure artifacts; provide a corrective hint or choose a different approach, then resume.',
    ...(ctx.currentTreeHash !== undefined ? { lastTreeHash: ctx.currentTreeHash } : {}),
    ...(ctx.lastVerifiedTreeHash !== undefined ? { lastVerifiedTreeHash: ctx.lastVerifiedTreeHash } : {}),
    createdAt: now,
  };
}

export function mapRepairLadder(levelInput: number, ctx: LadderContext = {}): LadderIntervention {
  // If L3 bounded replan was already consumed, escalate straight to L4 (limit exactly 1 replan).
  const effectiveLevel = Math.max(1, Math.min(4, Math.floor(levelInput))) as 1 | 2 | 3 | 4;
  if (effectiveLevel === 3 && ctx.replanAlreadyUsed === true) {
    return mapRepairLadder(4, ctx);
  }

  switch (effectiveLevel) {
    case 1: {
      const fHash = ctx.failureSignatureSetHash ?? 'unknown-failure-hash';
      const excluded = (ctx.excludedHypotheses ?? ctx.excludedApproaches ?? []).slice(0, 8);
      const prompt = [
        '[Workbench L1 Circuit Breaker]',
        `Unchanged failure signature: ${fHash}.`,
        ctx.repeatedActionsSummary ? `Repeated actions to avoid: ${ctx.repeatedActionsSummary}.` : '',
        excluded.length > 0 ? `Do NOT retry excluded approaches: ${excluded.join('; ')}.` : '',
        'Before editing code again, write down: (1) root-cause hypothesis, (2) minimal falsifiable experiment, (3) expected observable signal. Then run that single minimal experiment first.',
      ].filter(Boolean).join(' ');
      return {
        level: 1,
        kind: 'inject_breaker_prompt',
        action: 'inject_breaker_prompt',
        prompt,
        ruleId: 'LADDER_L1_BREAKER_PROMPT',
      };
    }
    case 2: {
      return {
        level: 2,
        kind: 'diagnose_or_handoff',
        action: 'diagnose_or_handoff',
        spawnRole: 'diagnostician',
        handoffFocus: '保留已排除假设、精确报错、失败签名 hash 和未解问题 (preserve excluded hypotheses, exact errors, open questions)',
        ruleId: 'LADDER_L2_DIAGNOSE_OR_HANDOFF',
      };
    }
    case 3: {
      return {
        level: 3,
        kind: 'rollback_and_bounded_replan',
        action: 'rollback_and_bounded_replan',
        ...(ctx.lastVerifiedCheckpointId !== undefined ? { rollbackToCheckpointId: ctx.lastVerifiedCheckpointId } : {}),
        ...(ctx.lastVerifiedTreeHash !== undefined ? { rollbackToTreeHash: ctx.lastVerifiedTreeHash } : {}),
        replanLimit: 1,
        preserveFailedPatchArtifact: true,
        prompt: 'Rollback workspace to the last verified checkpoint (preserve failed code as patch artifact) and execute exactly ONE bounded replan with a fresh decomposition.',
        ruleId: 'LADDER_L3_ROLLBACK_SINGLE_REPLAN',
      };
    }
    case 4:
    default: {
      const status: 'stagnated' | 'budget_exhausted' = ctx.budgetExhausted ? 'budget_exhausted' : 'stagnated';
      const resumePacket = buildResumePacket(ctx, status);
      return {
        level: 4,
        kind: 'terminate',
        action: 'terminate',
        status,
        resumePacket,
        notifyHuman: true,
        ruleId: status === 'budget_exhausted' ? 'LADDER_L4_BUDGET_EXHAUSTED' : 'LADDER_L4_STAGNATED_TERMINATE',
      };
    }
  }
}

export function nextLadderLevel(current: number): 1 | 2 | 3 | 4 {
  return Math.min(4, Math.max(1, Math.floor(current) + 1)) as 1 | 2 | 3 | 4;
}
