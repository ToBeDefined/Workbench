import { z } from 'zod';
import { LOCAL_CONTROL_SCOPE, LOCAL_READ_SCOPE, RiskClassSchema } from '../policy.js';
import type { ControlMethodSpec } from './core.js';

export const GateStatusSchema = z.enum(['open', 'resolved', 'expired', 'cancelled']);
export type GateStatus = z.infer<typeof GateStatusSchema>;

export const GateChoiceSchema = z.union([
  z.string().min(1),
  z
    .object({
      id: z.string().min(1),
      label: z.string().optional(),
      kind: z.string().optional(),
    })
    .passthrough(),
]);
export type GateChoice = z.infer<typeof GateChoiceSchema>;

export const GateTimeoutPolicySchema = z
  .object({
    timeoutMs: z.number().int().positive().optional(),
    timeoutAction: z.enum(['pause_safe', 'deny', 'use_recommended']).default('pause_safe'),
    riskClass: RiskClassSchema.optional(),
    lowRiskPreferenceConfirmed: z.boolean().optional(),
    meta: z.record(z.string(), z.unknown()).optional(),
  })
  .passthrough();
export type GateTimeoutPolicy = z.infer<typeof GateTimeoutPolicySchema>;

export const GateResolutionSchema = z
  .object({
    choice: z.string().nullable().default(null),
    optionId: z.string().nullable().optional(),
    outcome: z.string().optional(),
    note: z.string().optional(),
    actorPrincipalId: z.string().optional(),
    resolvedBy: z.string().optional(),
    source: z.string().optional(),
    sourceEndpoint: z.string().optional(),
    channelKind: z.string().optional(),
    reason: z.string().optional(),
    timeoutAction: z.string().optional(),
    resolvedAt: z.number().int().nonnegative().optional(),
  })
  .passthrough();
export type GateResolution = z.infer<typeof GateResolutionSchema>;

export const GateRecordSchema = z
  .object({
    id: z.string().min(1),
    taskId: z.string().nullable(),
    runId: z.string().nullable(),
    workUnitKey: z.string(),
    gateKey: z.string(),
    kind: z.string(),
    status: GateStatusSchema,
    title: z.string(),
    summary: z.string().nullable(),
    choices: z.array(GateChoiceSchema),
    recommended: z.string().nullable(),
    riskClass: RiskClassSchema,
    timeoutPolicy: GateTimeoutPolicySchema,
    expiresAt: z.number().int().nonnegative().nullable(),
    resolution: GateResolutionSchema.nullable(),
    openedAt: z.number().int().nonnegative(),
    resolvedAt: z.number().int().nonnegative().nullable(),
    revision: z.number().int().nonnegative(),
  })
  .strict();
export type GateRecord = z.infer<typeof GateRecordSchema>;
export const GateSchema = GateRecordSchema;
export type Gate = GateRecord;

export function choiceIdOf(choice: GateChoice): string {
  return typeof choice === 'string' ? choice : choice.id;
}

export const gateOpenRequestSchema = z
  .object({
    id: z.string().min(1).optional(),
    taskId: z.string().min(1).nullable().optional(),
    runId: z.string().min(1).nullable().optional(),
    workUnitKey: z.string().optional(),
    workUnitId: z.string().optional(),
    gateKey: z.string().min(1).optional(),
    kind: z.string().min(1).optional(),
    title: z.string().min(1),
    summary: z.string().optional(),
    choices: z.array(GateChoiceSchema).min(1).optional(),
    recommended: z.string().min(1).optional(),
    riskClass: RiskClassSchema.optional(),
    timeoutMs: z.number().int().positive().optional(),
    expiresAt: z.number().int().nonnegative().optional(),
    timeoutPolicy: GateTimeoutPolicySchema.optional(),
    source: z.string().optional(),
    sourceEndpoint: z.string().optional(),
    meta: z.record(z.string(), z.unknown()).optional(),
    commandId: z.string().min(1).optional(),
  })
  .strict();

export const gateResolveRequestSchema = z
  .object({
    gateId: z.string().min(1),
    choice: z.string().min(1),
    note: z.string().max(4096).optional(),
    actorPrincipalId: z.string().min(1).optional(),
    expectedRevision: z.number().int().nonnegative().optional(),
    source: z.string().optional(),
    sourceEndpoint: z.string().optional(),
    channelKind: z.string().optional(),
    idempotencyKey: z.string().min(1).optional(),
  })
  .strict();

export const gateListRequestSchema = z
  .object({
    status: GateStatusSchema.optional(),
    taskId: z.string().min(1).optional(),
    runId: z.string().min(1).optional(),
    limit: z.number().int().positive().max(1000).default(100),
  })
  .strict();

export const gateGetRequestSchema = z.object({ gateId: z.string().min(1) }).strict();

export const gateSubscribeRequestSchema = z
  .object({
    taskId: z.string().min(1).optional(),
    runId: z.string().min(1).optional(),
  })
  .strict();

export const gateResolveResponseSchema = z
  .object({
    gateId: z.string().min(1),
    status: GateStatusSchema,
    resolution: GateResolutionSchema.optional(),
    gate: GateRecordSchema.optional(),
    choice: z.string().optional(),
    actorPrincipalId: z.string().optional(),
    alreadyResolved: z.boolean().default(false),
    replayed: z.boolean().default(false),
  })
  .passthrough();

export const gateUpdatedEventSchema = z
  .object({
    type: z.literal('gate.updated'),
    gateId: z.string().min(1),
    changeKind: z.enum(['opened', 'resolved', 'expired', 'cancelled', 'updated']),
    status: GateStatusSchema,
    gate: GateRecordSchema,
    at: z.number().int().nonnegative(),
  })
  .strict();

export const GateUpdatedEventSchema = gateUpdatedEventSchema;
export type GateUpdatedEvent = z.infer<typeof gateUpdatedEventSchema>;

export type GateOpenRequest = z.infer<typeof gateOpenRequestSchema>;
export type GateResolveRequest = z.infer<typeof gateResolveRequestSchema>;
export type GateListRequest = z.infer<typeof gateListRequestSchema>;
export type GateGetRequest = z.infer<typeof gateGetRequestSchema>;

export const gateOpenSpec: ControlMethodSpec = {
  name: 'gate.open',
  request: gateOpenRequestSchema,
  response: z.object({ gate: GateRecordSchema }).strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const gateResolveSpec: ControlMethodSpec = {
  name: 'gate.resolve',
  request: gateResolveRequestSchema,
  response: gateResolveResponseSchema,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const gateListSpec: ControlMethodSpec = {
  name: 'gate.list',
  request: gateListRequestSchema,
  response: z.object({ gates: z.array(GateRecordSchema) }).strict(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const gateGetSpec: ControlMethodSpec = {
  name: 'gate.get',
  request: gateGetRequestSchema,
  response: z.object({ gate: GateRecordSchema.nullable() }).strict(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const gateSubscribeSpec: ControlMethodSpec = {
  name: 'gate.subscribe',
  request: gateSubscribeRequestSchema,
  response: gateUpdatedEventSchema,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'subscription',
};

export const gateRpcSchemas = Object.freeze({
  open: gateOpenRequestSchema,
  resolve: gateResolveRequestSchema,
  list: gateListRequestSchema,
  get: gateGetRequestSchema,
});

/**
 * Safe to merge into composeControlSpecs alongside coreControlSpecs:
 * `gate.resolve` already lives in coreControlSpecs and is bound by routes/core.ts,
 * so the compose group intentionally omits it to avoid duplicate-name errors.
 */
export const gateControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [gateOpenSpec.name]: gateOpenSpec,
  [gateListSpec.name]: gateListSpec,
  [gateGetSpec.name]: gateGetSpec,
  [gateSubscribeSpec.name]: gateSubscribeSpec,
});

export const gateNewControlSpecs = gateControlSpecs;

export const gateAllControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  ...gateControlSpecs,
  [gateResolveSpec.name]: gateResolveSpec,
});
