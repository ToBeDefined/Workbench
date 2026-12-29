import type { CapabilityManifest } from '@wb/contracts/capability';
import { z } from 'zod';
import {
  SchemeBuildArgsSchema,
  SchemeSearchArgsSchema,
  openSchemeOnSimulatorToolSpec,
  schemeBuildToolSpec,
  schemeSearchToolSpec,
  runOpenSchemeOnSimulator,
  runSchemeBuild,
  runSchemeSearch,
  type ClientSchemePackConfig,
  type SchemeToolDeps,
} from './tools.js';

export const CLIENT_SCHEME_TOOL_NAMESPACES = ['scheme_', 'open_scheme_'] as const;

export const ClientSchemeConfigSchema = z.object({
  datasetPath: z.string().optional(),
  maxDatasetAgeMs: z.number().positive().optional(),
  maxAgeMs: z.number().positive().optional(),
  allowedSchemePrefixes: z.array(z.string()).optional(),
  allowedSchemes: z.array(z.string()).optional(),
  schemeWhitelist: z.array(z.string()).optional(),
  blockedSchemes: z.array(z.string()).optional(),
  blockedSchemeKeywords: z.array(z.string()).optional(),
  schemeBlacklist: z.array(z.string()).optional(),
  blacklist: z.array(z.string()).optional(),
  baguetteBin: z.string().optional(),
  deviceSet: z.string().optional(),
  expectedTaskId: z.string().optional(),
}).passthrough();

type RegisterToolLike = {
  name: string;
  description?: string | undefined;
  inputSchema?: unknown;
  riskClass?: 'low' | 'medium' | 'high' | undefined;
  handler?: (args: unknown, ctx: unknown) => unknown | Promise<unknown>;
};

interface PackContextLike {
  config(): Record<string, unknown>;
  registerTools(tools: RegisterToolLike[]): unknown;
  logger?: { info?: (m: string, meta?: Record<string, unknown>) => void; warn?: (m: string, meta?: Record<string, unknown>) => void } | undefined;
}

export interface ClientSchemePackObject {
  readonly manifest: CapabilityManifest;
  readonly toolNamespaces: readonly string[];
  readonly config?: Record<string, unknown> | undefined;
  activate(ctx: PackContextLike): void;
  deactivate(): void;
}

export function createClientSchemePack(deps: SchemeToolDeps = {}): ClientSchemePackObject {
  const manifest: CapabilityManifest = {
    id: 'client-scheme',
    version: '0.1.0',
    apiVersion: 1,
    displayName: 'Client Scheme (deep-link lookup & controlled openurl)',
    requiredScopes: [],
    configSchema: {
      type: 'object',
      properties: {
        datasetPath: { type: 'string', description: 'Local client-scheme dataset directory (containing schemes-index.json, schemes-details.json, META.json) or index/META file path' },
        maxDatasetAgeMs: { type: 'number' },
        allowedSchemePrefixes: { type: 'array', items: { type: 'string' } },
        blockedSchemes: { type: 'array', items: { type: 'string' } },
        baguetteBin: { type: 'string' },
      },
      additionalProperties: true,
    },
    mcpTools: [
      {
        name: schemeSearchToolSpec.name,
        description: schemeSearchToolSpec.description,
        inputSchema: schemeSearchToolSpec.inputSchema,
        riskClass: schemeSearchToolSpec.riskClass,
      },
      {
        name: schemeBuildToolSpec.name,
        description: schemeBuildToolSpec.description,
        inputSchema: schemeBuildToolSpec.inputSchema,
        riskClass: schemeBuildToolSpec.riskClass,
      },
      {
        name: openSchemeOnSimulatorToolSpec.name,
        description: openSchemeOnSimulatorToolSpec.description,
        inputSchema: openSchemeOnSimulatorToolSpec.inputSchema,
        riskClass: openSchemeOnSimulatorToolSpec.riskClass,
      },
    ],
    triggers: [
      {
        id: 'client-scheme-staleness-advisory',
        eventType: 'task.started',
        description: 'Advisory freshness hint: scheme tools read local META fetched_at and attach a warning when the dataset exceeds maxDatasetAgeMs (read-only, never auto-refreshes network)',
      },
    ],
  };

  const toolList: RegisterToolLike[] = [
    {
      name: 'scheme_search',
      description: schemeSearchToolSpec.description,
      inputSchema: SchemeSearchArgsSchema,
      riskClass: 'low',
      handler: (args) => runSchemeSearch(currentConfig(), args, deps),
    },
    {
      name: 'scheme_build',
      description: schemeBuildToolSpec.description,
      inputSchema: SchemeBuildArgsSchema,
      riskClass: 'low',
      handler: (args) => runSchemeBuild(currentConfig(), args, deps),
    },
    {
      name: 'open_scheme_on_simulator',
      description: openSchemeOnSimulatorToolSpec.description,
      inputSchema: z.object({ url: z.string().min(1), leaseBinding: z.unknown().optional() }).strict(),
      riskClass: 'medium',
      handler: (args, rawToolCtx) => {
        const ctxInfo = (rawToolCtx ?? {}) as { taskId?: string | undefined; callerTaskId?: string | undefined };
        const mergedDeps: SchemeToolDeps = {
          ...deps,
          logger: deps.logger ?? (currentPackCtx?.logger
            ? { info: (m, meta) => currentPackCtx?.logger?.info?.(m, meta), warn: (m, meta) => currentPackCtx?.logger?.warn?.(m, meta) }
            : undefined),
        };
        return runOpenSchemeOnSimulator(currentConfig(), args, mergedDeps, ctxInfo);
      },
    },
  ];

  let currentPackCtx: PackContextLike | undefined;
  const currentConfig = (): ClientSchemePackConfig => {
    const raw = currentPackCtx ? currentPackCtx.config() : {};
    return raw as ClientSchemePackConfig;
  };

  const pack: ClientSchemePackObject = {
    manifest,
    toolNamespaces: CLIENT_SCHEME_TOOL_NAMESPACES,
    activate(ctx: PackContextLike) {
      currentPackCtx = ctx;
      ctx.registerTools(toolList);
    },
    deactivate() {
      currentPackCtx = undefined;
    },
  };

  return pack;
}

export const clientSchemePack = createClientSchemePack();
export default clientSchemePack;
