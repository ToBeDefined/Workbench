import { z } from 'zod';
import { DriverKindSchema } from '@wb/contracts/capabilities';
import { ArtifactRefSchema } from '@wb/contracts/evidence';

export const ContextStrategySchema = z.enum([
  'native_continue',
  'native_resume_or_load',
  'native_fork',
  'foreign_import_to_omp',
  'structured_capsule_delta',
  'fresh_from_capsule',
  'portable_capsule',
]);
export type ContextStrategy = z.infer<typeof ContextStrategySchema>;

export const HandoffKindSchema = z.enum(['full_summary', 'delta', 'fork_prefix', 'merge_back']);
export type HandoffKind = z.infer<typeof HandoffKindSchema>;

export const CapsuleAuthorKindSchema = z.enum([
  'human_user',
  'workbench_policy',
  'agent_assistant',
  'tool_output',
  'external_mr_comment',
  'agent',
  'system',
]);
export type CapsuleAuthorKind = z.infer<typeof CapsuleAuthorKindSchema>;

export const CapsuleHistoricalItemSchema = z
  .object({
    itemId: z.string().min(1),
    role: z.enum(['user', 'assistant', 'system', 'tool']),
    kind: z.string(),
    text: z.string(),
    automatedPrompt: z.boolean().default(false),
    usageLimitResume: z.boolean().default(false),
    compactionCommand: z.boolean().default(false),
    runStatus: z.string().optional(),
    turnId: z.string().optional(),
    seq: z.number().optional(),
    attachments: z
      .array(
        z.object({
          mimeType: z.string(),
          sizeBytes: z.number().optional(),
          tokenAllowance: z.number().optional(),
        }),
      )
      .optional(),
    authorKind: CapsuleAuthorKindSchema.optional(),
    sourceDriver: z.string().optional(),
    model: z.string().optional(),
    runId: z.string().optional(),
    artifactId: z.string().optional(),
  });

export type CapsuleHistoricalItem = z.infer<typeof CapsuleHistoricalItemSchema>;

export const CapsuleAdrSchema = z.object({
  id: z.string().min(1),
  version: z.number().int().positive(),
  status: z.enum(['accepted', 'proposed']),
  summary: z.string(),
  rationale: z.string().optional(),
});
export type CapsuleAdr = z.infer<typeof CapsuleAdrSchema>;

export const DeliveredContextStateSchema = z.object({
  lastDeliveredEventSeq: z.number().int().nonnegative().optional(),
  deliveredConstraintVersion: z.number().int().nonnegative().optional(),
  deliveredAdrVersions: z.record(z.string(), z.number().int().positive()).optional(),
  knownArtifactIds: z.array(z.string()).optional(),
});
export type DeliveredContextState = z.infer<typeof DeliveredContextStateSchema>;

export const HandoffCapsuleSchema = z.object({
  schemaVersion: z.literal(1),
  capsuleId: z.string().min(1),
  contentHash: z.string().min(1),
  threadId: z.string().min(1),
  strategy: ContextStrategySchema,
  source: z.object({
    eventSeqRange: z.object({ from: z.number().int().nonnegative(), to: z.number().int().nonnegative() }),
    fromBindings: z.array(z.object({ driverKind: z.string(), nativeSessionId: z.string().optional(), model: z.string().optional() })),
    compactedAtEventSeq: z.number().int().nonnegative().optional(),
    handoffKind: HandoffKindSchema,
  }),
  target: z.object({
    bindingId: z.string().min(1),
    driverKind: DriverKindSchema,
    tokenBudget: z.number().int().nonnegative(),
    estimatedTokens: z.number().int().nonnegative(),
  }),
  hardContract: z.object({
    objective: z.string(),
    originalUserRequestRef: ArtifactRefSchema,
    nonGoals: z.array(z.string()),
    acceptanceCriteria: z.array(
      z.object({
        id: z.string().min(1),
        text: z.string(),
        checkKind: z.string(),
        required: z.boolean(),
      }),
    ),
    constraintsAndAdrs: z.array(CapsuleAdrSchema),
    permissionPolicySummary: z.string(),
  }),
  workspace: z.object({
    repoRootOrWorktree: z.string(),
    baseSha: z.string(),
    headSha: z.union([z.string(), z.null()]),
    treeHash: z.string(),
    branch: z.string(),
    dirtySummary: z.string(),
    diffArtifactId: z.string().optional(),
    doNotTouchPaths: z.array(z.string()),
  }),
  planAndProgress: z.object({
    planVersion: z.number().int().nonnegative(),
    currentWorkUnitId: z.string().optional(),
    completedWithEvidence: z.array(z.object({ title: z.string(), evidenceIds: z.array(z.string()) })),
    remainingSteps: z.array(
      z.object({
        id: z.string(),
        title: z.string(),
        ownerProfile: z.string().optional(),
        status: z.string(),
      }),
    ),
  }),
  verificationAndFailures: z.object({
    latestResults: z.array(
      z.object({
        kind: z.string(),
        verdict: z.enum(['pass', 'fail', 'inconclusive']),
        treeHash: z.string(),
        stale: z.boolean(),
        summary: z.string(),
        evidenceId: z.string(),
      }),
    ),
    activeFailureSignatures: z.array(
      z.object({
        signatureHash: z.string(),
        count: z.number().int().nonnegative(),
        errorExcerpt: z.string(),
        logArtifactId: z.string().optional(),
      }),
    ),
    ruledOutHypotheses: z.array(
      z.object({
        hypothesis: z.string(),
        whyRuledOut: z.string(),
        evidenceId: z.string().optional(),
      }),
    ),
  }),
  delta: z.object({
    sinceEventSeq: z.number().int().nonnegative(),
    items: z.array(CapsuleHistoricalItemSchema),
    omittedCount: z.number().int().nonnegative(),
    omittedItemIds: z.array(z.string()).max(20),
  }),
  nextAction: z.object({
    instruction: z.string(),
    expectedOutcomeIds: z.array(z.string()),
  }),
  retrievalGuide: z.object({
    mechanism: z.enum(['mcp_tools', 'omp_host_tools_and_uri']),
    exampleQueries: z.array(z.string()),
  }),
});

export type HandoffCapsule = z.infer<typeof HandoffCapsuleSchema>;
