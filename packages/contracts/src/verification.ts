import { z } from 'zod';
import {
  EvidenceKindSchema,
  EvidenceVerdictSchema,
  VerificationEvidenceSchema,
  isEvidenceStale,
  evaluateAcceptanceGate,
} from './evidence.js';
import type { EvidenceKind, EvidenceVerdict, VerificationEvidence, ArtifactRef } from './evidence.js';
import { DevicePlatformSchema, UiActionSchema } from './devices.js';

export {
  EvidenceKindSchema,
  EvidenceVerdictSchema,
  VerificationEvidenceSchema,
  isEvidenceStale,
  evaluateAcceptanceGate,
};
export type { EvidenceKind, EvidenceVerdict, VerificationEvidence, ArtifactRef };

export const GateEvidenceSchema = z
  .object({
    id: z.string().min(1),
    projectId: z.string().optional(),
    taskId: z.string().optional(),
    workUnitId: z.string().optional(),
    gateId: z.string().min(1),
    criterionId: z.string().optional(),
    kind: EvidenceKindSchema.default('ui_test'),
    treeHash: z.string().min(4),
    worktreeId: z.string().optional(),
    buildArtifactSha: z.string().optional(),
    runnerId: z.string().optional(),
    toolchain: z.record(z.string(), z.string()).optional(),
    device: z
      .object({
        platform: z.string(),
        kind: z.string(),
        model: z.string(),
        osVersion: z.string(),
        poolId: z.string(),
      })
      .strict()
      .optional(),
    verdict: EvidenceVerdictSchema,
    startedAt: z.number().int().nonnegative().optional(),
    durationMs: z.number().nonnegative().optional(),
    attempts: z
      .array(
        z
          .object({
            n: z.number().int().positive(),
            verdict: z.string(),
            exitCode: z.number().int().optional(),
            summary: z.string(),
            failureSignature: z.string().optional(),
            artifactIds: z.array(z.string()),
          })
          .strict()
      )
      .optional(),
    originalFailureSeen: z.boolean().default(false),
    summary: z.string().max(8192).optional(),
    createdAt: z.number().int().nonnegative(),
    expiresAt: z.number().int().nonnegative().optional(),
  })
  .strict();

export type GateEvidence = z.infer<typeof GateEvidenceSchema>;

const HookCommandSchema = z.union([
  z.string().min(1),
  z.array(z.string().min(1)).min(1),
  z
    .object({
      argv: z.array(z.string().min(1)).min(1),
      timeoutMs: z.number().int().positive().optional(),
      cwd: z.string().optional(),
    })
    .strict(),
]);

export const ProjectProfileSchema = z
  .object({
    version: z.literal(1).default(1),
    project: z
      .object({
        id: z.string().min(1).optional(),
        defaultTargetBranch: z.string().min(1).optional(),
        pushRemote: z.string().min(1).optional(),
      })
      .strict()
      .optional(),
    ios: z
      .object({
        enabled: z.boolean().optional(),
        workspace: z.string().optional(),
        project: z.string().optional(),
        scheme: z.string().optional(),
        configuration: z.string().optional(),
        bundleId: z.string().optional(),
        simulatorPool: z.string().optional(),
        destination: z.string().optional(),
        derivedDataMode: z.enum(['per_worktree', 'shared', 'custom']).optional(),
        derivedDataPath: z.string().optional(),
        build: z.object({ args: z.array(z.string()).optional() }).strict().optional(),
        test: z.object({ args: z.array(z.string()).optional() }).strict().optional(),
        environment: z
          .object({
            launchEnvRefs: z.record(z.string(), z.string()).optional(),
            launchArgs: z.array(z.string()).optional(),
          })
          .strict()
          .optional(),
      })
      .strict()
      .optional(),
    android: z
      .object({
        enabled: z.boolean().optional(),
        gradleWrapper: z.string().optional(),
        module: z.string().optional(),
        flavor: z.string().optional(),
        buildType: z.string().optional(),
        applicationId: z.string().optional(),
        avdPool: z.string().optional(),
        avdSpec: z
          .object({ device: z.string().optional(), systemImage: z.string().optional() })
          .strict()
          .optional(),
        unitTestTask: z.string().optional(),
      })
      .strict()
      .optional(),
    verification: z
      .object({
        defaultStaticChecks: z.array(z.union([z.string(), z.array(z.string())])).optional(),
        fullRegressionOnDeliver: z.boolean().optional(),
        accounts: z.record(z.string(), z.object({ secretRef: z.string().min(1) }).strict()).optional(),
        deepLinks: z.record(z.string(), z.string()).optional(),
        hooks: z
          .object({
            preBuild: z.array(HookCommandSchema).optional(),
            afterBootDevice: z.array(HookCommandSchema).optional(),
          })
          .strict()
          .optional(),
        limits: z
          .object({
            uiScenarioTimeoutSec: z.number().int().positive().optional(),
            maxUiStepsPerScenario: z.number().int().positive().optional(),
          })
          .strict()
          .optional(),
      })
      .strict()
      .optional(),
    safety: z
      .object({
        allowDeviceErase: z.enum(['wb_owned_only', 'never', 'explicit_confirm']).optional(),
        allowedPushBranchPrefixes: z.array(z.string()).optional(),
        protectedPaths: z.array(z.string()).optional(),
      })
      .strict()
      .optional(),
  })
  .strict();

export type ProjectProfile = z.infer<typeof ProjectProfileSchema>;

export const MobileScenarioSpecSchema = z
  .object({
    id: z.string().min(1),
    name: z.string().optional(),
    successCriteria: z.array(z.string().min(1)).min(1),
    steps: z.array(UiActionSchema).default([]),
    timeoutMs: z.number().int().positive().optional(),
    maxUiSteps: z.number().int().positive().optional(),
  })
  .strict();

export type MobileScenarioSpec = z.infer<typeof MobileScenarioSpecSchema>;

export const MobileVerifySpecSchema = z
  .object({
    projectId: z.string().optional(),
    taskId: z.string().optional(),
    workUnitId: z.string().optional(),
    worktreeId: z.string().optional(),
    treeHash: z.string().min(1),
    platform: DevicePlatformSchema,
    gateId: z.string().min(1).optional(),
    bundleId: z.string().optional(),
    applicationId: z.string().optional(),
    buildArtifactSha: z.string().optional(),
    appArtifactPath: z.string().optional(),
    requirement: z.record(z.string(), z.unknown()).optional(),
    scenarios: z.array(MobileScenarioSpecSchema).min(1),
    maxUiStepsPerScenario: z.number().int().positive().optional(),
    allowFlakyPass: z.boolean().optional(),
  })
  .strict();

export type MobileVerifySpec = z.infer<typeof MobileVerifySpecSchema>;

export const VerifyRunSpecSchema = z
  .object({
    taskId: z.string().min(1).optional(),
    workUnitId: z.string().min(1).optional(),
    projectKey: z.string().min(1).optional(),
    workspaceRoot: z.string().min(1).optional(),
    repoRoot: z.string().min(1).optional(),
    worktreeId: z.string().min(1).optional(),
    treeHash: z.string().min(1).optional(),
    platform: z.enum(['ios', 'android', 'both']).optional(),
    gateIds: z.array(z.string().min(1)).default([]),
    scenarioIds: z.array(z.string().min(1)).default([]),
    mobile: MobileVerifySpecSchema.optional(),
    profile: z.record(z.string(), z.unknown()).optional(),
    idempotencyKey: z.string().min(1).optional(),
    timeoutMs: z.number().int().positive().optional(),
  })
  .strict();

export type VerifyRunSpec = z.infer<typeof VerifyRunSpecSchema>;

export const VerifyRunStatusSchema = z.enum([
  'queued',
  'running',
  'passed',
  'failed',
  'inconclusive',
  'infrastructure_error',
  'cancelled',
]);
export type VerifyRunStatus = z.infer<typeof VerifyRunStatusSchema>;

export const VerifyRunStateSchema = z
  .object({
    runId: z.string().min(1),
    status: VerifyRunStatusSchema,
    verdict: EvidenceVerdictSchema.optional(),
    taskId: z.string().optional(),
    treeHash: z.string().optional(),
    evidenceIds: z.array(z.string()).default([]),
    evidence: z.array(VerificationEvidenceSchema).optional(),
    unmet: z.array(z.object({ gateId: z.string(), reason: z.string() }).strict()).optional(),
    summary: z.string().optional(),
    startedAt: z.number().int().nonnegative().optional(),
    finishedAt: z.number().int().nonnegative().optional(),
  })
  .strict();

export type VerifyRunState = z.infer<typeof VerifyRunStateSchema>;
