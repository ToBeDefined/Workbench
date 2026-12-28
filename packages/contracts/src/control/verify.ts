import { z } from 'zod';
import { LOCAL_CONTROL_SCOPE, LOCAL_READ_SCOPE } from '../policy.js';
import { VerificationEvidenceSchema } from '../evidence.js';
import { DeviceLeaseSchema, DeviceRequirementSchema, DeviceTargetSchema } from '../devices.js';
import { VerifyRunSpecSchema, VerifyRunStateSchema } from '../verification.js';
import type { ControlMethodSpec } from './core.js';

export const projectDetectSpec: ControlMethodSpec = {
  name: 'project.detect',
  request: z
    .object({
      repoRoot: z.string().min(1),
      refresh: z.boolean().optional(),
    })
    .strict(),
  response: z
    .object({
      profile: z.record(z.string(), z.unknown()),
      warnings: z.array(z.string()).default([]),
      cached: z.boolean().optional(),
    })
    .strict(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const verifyStartSpec: ControlMethodSpec = {
  name: 'verify.start',
  request: z
    .object({
      spec: VerifyRunSpecSchema,
      commandId: z.string().min(1).optional(),
    })
    .strict(),
  response: z
    .object({
      runId: z.string().min(1),
      status: z.string().min(1),
    })
    .strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const verifyStatusSpec: ControlMethodSpec = {
  name: 'verify.status',
  request: z.object({ runId: z.string().min(1) }).strict(),
  response: VerifyRunStateSchema,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const deviceListSpec: ControlMethodSpec = {
  name: 'device.list',
  request: z
    .object({
      platform: z.enum(['ios', 'android']).optional(),
      poolId: z.string().min(1).optional(),
      includeExternal: z.boolean().optional(),
    })
    .strict(),
  response: z
    .object({
      devices: z.array(DeviceTargetSchema),
      warnings: z.array(z.string()).optional(),
    })
    .strict(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const deviceLeaseSpec: ControlMethodSpec = {
  name: 'device.lease',
  request: z
    .object({
      requirement: DeviceRequirementSchema,
      taskId: z.string().min(1).optional(),
      runId: z.string().min(1).optional(),
      ttlMs: z.number().int().positive().optional(),
    })
    .strict(),
  response: z.object({ lease: DeviceLeaseSchema }).strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const deviceReleaseSpec: ControlMethodSpec = {
  name: 'device.release',
  request: z
    .object({
      leaseId: z.string().min(1),
      fencingToken: z.number().int().nonnegative().optional(),
      finalState: z.enum(['clean', 'dirty', 'quarantined']).optional(),
      reason: z.string().max(1024).optional(),
    })
    .strict(),
  response: z
    .object({
      leaseId: z.string().min(1),
      released: z.boolean(),
      status: z.string().min(1),
    })
    .strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const evidenceListSpec: ControlMethodSpec = {
  name: 'evidence.list',
  request: z
    .object({
      taskId: z.string().min(1).optional(),
      workUnitId: z.string().min(1).optional(),
      gateId: z.string().min(1).optional(),
      treeHash: z.string().min(1).optional(),
      limit: z.number().int().positive().max(1000).default(100),
    })
    .strict(),
  response: z.object({ evidence: z.array(VerificationEvidenceSchema) }).strict(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const verifyControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [projectDetectSpec.name]: projectDetectSpec,
  [verifyStartSpec.name]: verifyStartSpec,
  [verifyStatusSpec.name]: verifyStatusSpec,
  [deviceListSpec.name]: deviceListSpec,
  [deviceLeaseSpec.name]: deviceLeaseSpec,
  [deviceReleaseSpec.name]: deviceReleaseSpec,
  [evidenceListSpec.name]: evidenceListSpec,
});
