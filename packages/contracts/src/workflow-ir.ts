import { z } from 'zod';

export const WorkflowNodeKindSchema = z.enum([
  'agent_task',
  'fan_out',
  'join',
  'job',
  'gate',
  'sleep',
  'wait_event',
  'subgraph',
]);
export type WorkflowNodeKind = z.infer<typeof WorkflowNodeKindSchema>;

const NodeBase = {
  id: z.string().min(1),
  dependsOn: z.array(z.string().min(1)).optional(),
  next: z.array(z.string().min(1)).optional(),
  outcomes: z.array(z.string().min(1)).optional(),
  timeoutMs: z.number().int().positive().optional(),
  onTimeout: z.string().min(1).optional(),
  maxLoops: z.number().int().positive().optional(),
  onMaxLoopsExceeded: z.string().min(1).optional(),
  loopGroup: z.string().min(1).optional(),
};

export const WorkflowNodeSchema = z.discriminatedUnion('kind', [
  z
    .object({
      ...NodeBase,
      kind: z.literal('agent_task'),
      role: z.string().min(1).optional(),
      profileId: z.string().min(1).optional(),
      modelRole: z.string().min(1).optional(),
      prompt: z.string().optional(),
      budget: z
        .object({
          maxCostUsd: z.number().positive().optional(),
          maxTokens: z.number().int().positive().optional(),
          maxTurns: z.number().int().positive().optional(),
        })
        .strict()
        .optional(),
      outcomeSchema: z.record(z.string(), z.unknown()).optional(),
    })
    .strict(),
  z
    .object({
      ...NodeBase,
      kind: z.literal('fan_out'),
      itemsFrom: z.string().min(1).optional(),
      items: z.array(z.unknown()).optional(),
      subgraphId: z.string().min(1).optional(),
      targetNodeId: z.string().min(1).optional(),
      maxItems: z.number().int().positive().optional(),
      concurrency: z.number().int().positive().optional(),
      pace: z.string().min(1).optional(),
    })
    .strict(),
  z
    .object({
      ...NodeBase,
      kind: z.literal('join'),
      strategy: z.enum(['all', 'quorum']).optional(),
      quorum: z.number().int().positive().optional(),
      fanOutId: z.string().min(1).optional(),
      upstreamIds: z.array(z.string().min(1)).optional(),
    })
    .strict(),
  z
    .object({
      ...NodeBase,
      kind: z.literal('job'),
      jobKind: z.string().min(1).optional(),
      argv: z.array(z.string()).optional(),
      commandRef: z.string().min(1).optional(),
      cwd: z.string().optional(),
      gateId: z.string().min(1).optional(),
      expectedArtifacts: z.array(z.string()).optional(),
      resourceClass: z.string().min(1).optional(),
    })
    .strict(),
  z
    .object({
      ...NodeBase,
      kind: z.literal('gate'),
      gateId: z.string().min(1).optional(),
      riskClass: z.enum(['low', 'medium', 'high']).optional(),
      choices: z.array(z.string().min(1)).optional(),
      recommended: z.string().optional(),
      expiresAt: z.number().int().nonnegative().optional(),
    })
    .strict(),
  z
    .object({
      ...NodeBase,
      kind: z.literal('sleep'),
      durationMs: z.number().int().nonnegative().optional(),
      wakeAt: z.number().int().nonnegative().optional(),
    })
    .strict(),
  z
    .object({
      ...NodeBase,
      kind: z.literal('wait_event'),
      eventType: z.string().min(1).optional(),
      correlationKey: z.string().min(1).optional(),
      filter: z.record(z.string(), z.unknown()).optional(),
      source: z.string().min(1).optional(),
    })
    .strict(),
  z
    .object({
      ...NodeBase,
      kind: z.literal('subgraph'),
      workflowId: z.string().min(1).optional(),
      subgraphId: z.string().min(1).optional(),
      ref: z.string().min(1).optional(),
      inputs: z.record(z.string(), z.unknown()).optional(),
    })
    .strict(),
]);

export type WorkflowNode = z.infer<typeof WorkflowNodeSchema>;

export const WorkflowEdgeSchema = z
  .object({
    from: z.string().min(1),
    to: z.string().min(1),
    on: z.string().min(1),
    label: z.string().optional(),
  })
  .strict();

export type WorkflowEdge = z.infer<typeof WorkflowEdgeSchema>;

export const WorkflowLimitsSchema = z
  .object({
    maxCostUsd: z.number().positive().optional(),
    maxTokens: z.number().int().positive().optional(),
    maxWallTimeMs: z.number().int().positive().optional(),
    maxIterations: z.number().int().positive().optional(),
    maxConcurrency: z.number().int().positive().optional(),
    maxFanOutItems: z.number().int().positive().optional(),
  })
  .strict();

export type WorkflowLimits = z.infer<typeof WorkflowLimitsSchema>;

export const WorkflowIRSchema = z
  .object({
    schemaVersion: z.number().int().positive().default(1),
    id: z.string().min(1).optional(),
    name: z.string().optional(),
    entryNodeId: z.string().min(1).optional(),
    nodes: z.array(WorkflowNodeSchema).min(1),
    edges: z.array(WorkflowEdgeSchema).default([]),
    outcomes: z.array(z.string().min(1)).optional(),
    limits: WorkflowLimitsSchema.default({}),
    subgraphs: z.record(z.string(), z.unknown()).optional(),
  })
  .strict();

export type WorkflowIR = z.infer<typeof WorkflowIRSchema>;
export type WorkflowGraphIR = WorkflowIR;

export const WorkflowGraphIRFragmentSchema = z
  .object({
    nodes: z.array(WorkflowNodeSchema),
    edges: z.array(WorkflowEdgeSchema).default([]),
    entryNodeId: z.string().min(1).optional(),
    outcomes: z.array(z.string().min(1)).optional(),
  })
  .strict();

export type WorkflowGraphIRFragment = z.infer<typeof WorkflowGraphIRFragmentSchema>;
