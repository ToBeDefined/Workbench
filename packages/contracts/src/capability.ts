import { z } from 'zod';
import { RiskClassSchema } from './policy.js';
import type { JobHandler } from './jobs.js';

export const CapabilityToolSpecSchema = z
  .object({
    name: z.string().min(1),
    description: z.string().optional(),
    inputSchema: z.record(z.string(), z.unknown()).optional(),
    riskClass: RiskClassSchema.optional(),
    requiredScope: z.string().optional(),
  })
  .strict();

export type CapabilityToolSpec = z.infer<typeof CapabilityToolSpecSchema>;

export const TriggerSpecSchema = z
  .object({
    id: z.string().min(1).optional(),
    eventType: z.string().min(1),
    filter: z.record(z.string(), z.unknown()).optional(),
    workflowTemplate: z.string().optional(),
    description: z.string().optional(),
  })
  .strict();

export type TriggerSpec = z.infer<typeof TriggerSpecSchema>;

export const ViewProviderSpecSchema = z
  .object({
    id: z.string().min(1),
    title: z.string().optional(),
    queryMethod: z.string().optional(),
    description: z.string().optional(),
  })
  .strict();

export type ViewProviderSpec = z.infer<typeof ViewProviderSpecSchema>;

export const CapabilityManifestSchema = z
  .object({
    id: z.string().regex(/^[a-z0-9][a-z0-9._-]*$/),
    version: z.string().min(1),
    apiVersion: z.literal(1),
    displayName: z.string().min(1),
    requiredScopes: z.array(z.string().min(1)).default([]),
    configSchema: z.record(z.string(), z.unknown()).optional(),
    mcpTools: z.array(CapabilityToolSpecSchema).optional(),
    jobKinds: z.union([z.array(z.string().min(1)), z.record(z.string(), z.unknown())]).optional(),
    triggers: z.array(TriggerSpecSchema).optional(),
    views: z.array(ViewProviderSpecSchema).optional(),
    skillDirs: z.array(z.string().min(1)).optional(),
  })
  .strict();

export type CapabilityManifest = z.infer<typeof CapabilityManifestSchema>;

export const CapabilitySummarySchema = z
  .object({
    id: z.string().min(1),
    version: z.string().min(1),
    displayName: z.string(),
    enabled: z.boolean(),
    requiredScopes: z.array(z.string()).default([]),
    source: z.string().optional(),
    tools: z.array(z.string()).optional(),
  })
  .strict();

export type CapabilitySummary = z.infer<typeof CapabilitySummarySchema>;

export interface CapabilityContext {
  logger: {
    info(message: string, meta?: Record<string, unknown>): void;
    warn(message: string, meta?: Record<string, unknown>): void;
    error(message: string, meta?: Record<string, unknown>): void;
    debug?(message: string, meta?: Record<string, unknown>): void;
  };
  scopedStorage: {
    get(key: string): unknown;
    set(key: string, value: unknown): void;
    delete(key: string): void;
  };
  registerTools(tools: CapabilityToolSpec[]): void;
  jobs: { enqueue?(kind: string, spec: unknown): Promise<unknown> };
  events: { subscribe?(eventType: string, handler: (event: unknown) => void | Promise<void>): () => void };
  config(): Record<string, unknown>;
  [key: string]: unknown;
}

export interface CapabilityPack {
  readonly manifest: CapabilityManifest;
  activate(ctx: CapabilityContext): Promise<void> | void;
  deactivate(): Promise<void> | void;
}

export interface RuntimeCapabilityContribution {
  jobHandlers?: Readonly<Record<string, JobHandler>>;
  liveConfigSchema?: z.ZodType;
}
