import type { CapabilityManifest } from '@wb/contracts/capability';
import {
  ClientLogFetchArgsSchema,
  ClientLogSearchArgsSchema,
  ClientLogSliceArgsSchema,
  clientLogFetchToolSpec,
  clientLogSearchToolSpec,
  clientLogSliceToolSpec,
  runClientLogFetch,
  runClientLogSearch,
  runClientLogSlice,
  closeClientLogDigester,
  type ClientLogPackConfig,
  type ClientLogToolDeps,
  type StorageLike,
} from './tools.js';

export const CLIENT_LOG_TOOL_NAMESPACES = ['client_log_'] as const;

type RegisterToolLike = {
  name: string;
  description?: string | undefined;
  inputSchema?: unknown;
  riskClass?: 'low' | 'medium' | 'high' | undefined;
  handler?: (args: unknown, ctx?: unknown) => unknown | Promise<unknown>;
};

interface PackContextLike {
  config(): Record<string, unknown>;
  registerTools(tools: RegisterToolLike[]): unknown;
  scopedStorage?: StorageLike | undefined;
}

export interface ClientLogPackObject {
  readonly manifest: CapabilityManifest;
  readonly toolNamespaces: readonly string[];
  activate(ctx: PackContextLike): void;
  deactivate(): void | Promise<void>;
}

export function createClientLogPack(deps: ClientLogToolDeps = {}): ClientLogPackObject {
  const manifest: CapabilityManifest = {
    id: 'client-log',
    version: '0.1.0',
    apiVersion: 1,
    displayName: 'Client Log (controlled pull/decrypt job & redacted local slices)',
    requiredScopes: [],
    configSchema: {
      type: 'object',
      properties: {
        wrapperScriptPath: { type: 'string', description: 'Path to whitelisted clientlog wrapper script (default clientlog_cli.py or path in allowedWrapperPaths)' },
        allowedWrapperPaths: { type: 'array', items: { type: 'string' } },
        secretRef: { type: 'string', description: 'Environment variable name or env:NAME reference for log platform credential (never raw token)' },
        credentialSecretRef: { type: 'string' },
        domainLogsRoot: { type: 'string', description: 'Controlled root directory for per-run log artifacts (default ~/.workbench/domain-logs)' },
      },
      additionalProperties: true,
    },
    mcpTools: [
      {
        name: clientLogFetchToolSpec.name,
        description: clientLogFetchToolSpec.description,
        inputSchema: clientLogFetchToolSpec.inputSchema,
        riskClass: clientLogFetchToolSpec.riskClass,
      },
      {
        name: clientLogSearchToolSpec.name,
        description: clientLogSearchToolSpec.description,
        inputSchema: clientLogSearchToolSpec.inputSchema,
        riskClass: clientLogSearchToolSpec.riskClass,
      },
      {
        name: clientLogSliceToolSpec.name,
        description: clientLogSliceToolSpec.description,
        inputSchema: clientLogSliceToolSpec.inputSchema,
        riskClass: clientLogSliceToolSpec.riskClass,
      },
    ],
    jobKinds: ['client_log_fetch'],
  };

  let currentCtx: PackContextLike | undefined;
  const currentConfig = (): ClientLogPackConfig => (currentCtx ? (currentCtx.config() as ClientLogPackConfig) : {});
  const currentStore = (): StorageLike | undefined => currentCtx?.scopedStorage;

  return {
    manifest,
    toolNamespaces: CLIENT_LOG_TOOL_NAMESPACES,
    activate(ctx: PackContextLike) {
      currentCtx = ctx;
      ctx.registerTools([
        {
          name: 'client_log_fetch',
          description: clientLogFetchToolSpec.description,
          inputSchema: ClientLogFetchArgsSchema,
          riskClass: 'medium',
          handler: (args) => runClientLogFetch(currentConfig(), args, deps, currentStore()),
        },
        {
          name: 'client_log_search',
          description: clientLogSearchToolSpec.description,
          inputSchema: ClientLogSearchArgsSchema,
          riskClass: 'low',
          handler: (args) => runClientLogSearch(currentConfig(), args, deps, currentStore()),
        },
        {
          name: 'client_log_slice',
          description: clientLogSliceToolSpec.description,
          inputSchema: ClientLogSliceArgsSchema,
          riskClass: 'low',
          handler: (args) => runClientLogSlice(currentConfig(), args, deps, currentStore()),
        },
      ]);
    },
    async deactivate() {
      currentCtx = undefined;
      if (deps.digester === undefined) {
        await closeClientLogDigester();
      }
    },
  };
}

export const clientLogPack = createClientLogPack();
export default clientLogPack;
