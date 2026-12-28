import { z } from 'zod';
import type { AcceptanceContract } from './acceptance.js';

export const EvidenceVerdictSchema = z.enum(['pass', 'fail', 'inconclusive', 'infrastructure_error']);
export type EvidenceVerdict = z.infer<typeof EvidenceVerdictSchema>;

export const EvidenceKindSchema = z.enum([
  'unit_test',
  'build',
  'lint',
  'typecheck',
  'ui_test',
  'screenshot',
  'manual',
  'review',
  'ci',
  'command',
]);
export type EvidenceKind = z.infer<typeof EvidenceKindSchema>;

export const ProvenanceAuthorKindSchema = z.enum(['human_user', 'workbench_policy', 'agent', 'system']);
export type ProvenanceAuthorKind = z.infer<typeof ProvenanceAuthorKindSchema>;

export const ProvenanceSchema = z
  .object({
    authorKind: ProvenanceAuthorKindSchema,
    threadId: z.string().min(1),
    bindingId: z.string().min(1).optional(),
    sourceEventSeq: z.number().int().nonnegative().optional(),
    treeHash: z.string().min(1).optional(),
  })
  .strict();

export type Provenance = z.infer<typeof ProvenanceSchema>;

export const ArtifactRefSchema = z
  .object({
    sha256: z.string().regex(/^[0-9a-f]{64}$/),
    sizeBytes: z.number().int().nonnegative(),
    mediaType: z.string().optional(),
    kind: z.string().optional(),
    preview: z.string().max(4096).optional(),
  })
  .strict();

export type ArtifactRef = z.infer<typeof ArtifactRefSchema>;

export const VerificationEvidenceSchema = z
  .object({
    id: z.string().min(1),
    taskId: z.string().min(1).optional(),
    workUnitId: z.string().min(1).optional(),
    criterionId: z.string().min(1).optional(),
    kind: EvidenceKindSchema,
    verdict: EvidenceVerdictSchema,
    treeHash: z.string().min(4),
    buildArtifactSha: z.string().min(1).optional(),
    headCommitSha: z.string().optional(),
    runnerId: z.string().optional(),
    deviceId: z.string().optional(),
    summary: z.string().max(8192).optional(),
    artifacts: z.array(ArtifactRefSchema).default([]),
    provenance: ProvenanceSchema.optional(),
    createdAt: z.number().int().nonnegative(),
    expiresAt: z.number().int().nonnegative().optional(),
  })
  .strict();

export type VerificationEvidence = z.infer<typeof VerificationEvidenceSchema>;

export function isEvidenceStale(ev: Pick<VerificationEvidence, 'treeHash' | 'expiresAt'>, currentTreeHash: string, now = Number.MAX_SAFE_INTEGER): boolean {
  if (ev.treeHash !== currentTreeHash) return true;
  if (ev.expiresAt !== undefined && now >= ev.expiresAt) return true;
  return false;
}

export function canWriteHumanProvenance(callerChannel: 'local-control' | 'authenticated-user-ui' | 'model-tool' | 'internal'): boolean {
  return callerChannel === 'local-control' || callerChannel === 'authenticated-user-ui';
}

export interface GateEvaluationResult {
  verdict: 'pass' | 'fail' | 'inconclusive';
  unmet: Array<{ criterionId: string; reason: string }>;
  evaluatedTreeHash: string;
}

export function evaluateAcceptanceGate(input: {
  contract: AcceptanceContract;
  currentTreeHash: string;
  evidence: readonly VerificationEvidence[];
  now?: number;
}): GateEvaluationResult {
  const now = input.now ?? Number.MAX_SAFE_INTEGER;
  const unmet: GateEvaluationResult['unmet'] = [];
  let hasFailure = false;

  for (const c of input.contract.criteria) {
    if (!c.required) continue;
    const related = input.evidence.filter((e) => e.criterionId === c.id);
    const fresh = related.filter((e) => !isEvidenceStale(e, input.currentTreeHash, now));
    if (fresh.some((e) => e.verdict === 'pass')) continue;
    if (fresh.some((e) => e.verdict === 'fail')) {
      hasFailure = true;
      unmet.push({ criterionId: c.id, reason: 'latest bound evidence verdict is fail' });
    } else if (fresh.some((e) => e.verdict === 'infrastructure_error')) {
      unmet.push({ criterionId: c.id, reason: 'infrastructure error in verification' });
    } else if (related.length > 0) {
      unmet.push({ criterionId: c.id, reason: 'only stale evidence (treeHash mismatch) exists' });
    } else {
      unmet.push({ criterionId: c.id, reason: 'missing required evidence' });
    }
  }

  const verdict: GateEvaluationResult['verdict'] =
    unmet.length === 0 ? 'pass' : hasFailure ? 'fail' : 'inconclusive';
  return { verdict, unmet, evaluatedTreeHash: input.currentTreeHash };
}
