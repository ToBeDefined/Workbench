import { ToolRegistry } from '@wb/tool-gateway/registry';
import { CapabilityPackHost } from '@wb/capability-host/host';
import { GitLabProvider, type GitLabProviderDeps } from '@wb/forge-gitlab/provider';
import type { ForgeWriteTransport } from '@wb/forge-gitlab/mr-write';
import type { ForgeReadTransport } from '@wb/forge-gitlab/mr-read';
import { ForgeRegistry, registerForgeToolsForRegistry } from '@wb/forge-core/register';
import type { ForgeToolProvider } from '@wb/forge-core/tools';
import { createClientSchemePack } from '@wb/domain-client-scheme/pack';
import { createClientLogPack } from '@wb/domain-client-log/pack';
import type { ForgeProvider, ProjectRef } from '@wb/contracts/forge';
import type { PolicyEngine } from '@wb/policy/engine';
import type { JobStepRunnerPort } from '@wb/workflow/ports';
import type { GitLabDeliveryPort } from '@wb/workflow/gitlab-ports';
import { createCiWatchPort, type CiWatchPort, type CiWatchPortDeps } from './adapters/ci-watch-port.js';
import {
  createGitLabDeliveryPort,
  createGitLabDeliveryJobStepRunner,
  type GitLabDeliveryPortDeps,
} from './adapters/gitlab-delivery-port.js';

export interface M4Overrides {
  forgeProvider?: ForgeProvider | undefined;
  gitlabProviderDeps?: GitLabProviderDeps | undefined;
  transport?: (ForgeReadTransport & Partial<ForgeWriteTransport>) | undefined;
  forgeRegistry?: ForgeRegistry | undefined;
  capabilityHost?: CapabilityPackHost | undefined;
  ciWatchPort?: CiWatchPort | undefined;
  ciWatchDeps?: CiWatchPortDeps | undefined;
  gitlabDeliveryPort?: GitLabDeliveryPort | undefined;
  gitlabDeliveryDeps?: Partial<GitLabDeliveryPortDeps> | undefined;
  jobStepRunnerPort?: JobStepRunnerPort | undefined;
  defaultProject?: ProjectRef | undefined;
  packConfigs?: Record<string, Record<string, unknown>> | undefined;
  enableBuiltinPacks?: boolean | undefined;
  disableBuiltinPacks?: string[] | undefined;
  registerForgeTools?: boolean | undefined;
  approvePolicyAskUser?: GitLabDeliveryPortDeps['approveAskUser'];
  logger?: { info?: (msg: string, meta?: Record<string, unknown>) => void; warn?: (msg: string, meta?: Record<string, unknown>) => void } | undefined;
}

export interface M4CompositionInput {
  config: { workbenchHome: string; stateDir?: string | undefined };
  policyEngine: PolicyEngine;
  toolGateway: ToolRegistry;
  workflowManager?: unknown;
  workflowHandleOutcomeReport?: ((req: { runId?: string | undefined; attemptId?: string | undefined; executionId?: string | undefined; threadId?: string | undefined; nodeId?: string | undefined; outcome: string; output?: unknown }) => Promise<{ accepted: boolean; reason?: string | undefined; runId?: string | undefined; matched?: boolean | undefined }>) | undefined;
  overrides?: M4Overrides | undefined;
}

export interface CiRepairOutcomeRecord {
  runId?: string | undefined;
  attemptId?: string | undefined;
  nodeId?: string | undefined;
  outcome: string;
  accepted: boolean;
  at: number;
}

export interface M4Services {
  forgeProvider: ForgeProvider;
  forgeRegistry: ForgeRegistry;
  capabilityHost: CapabilityPackHost;
  ciWatchPort: CiWatchPort;
  gitlabDeliveryPort: GitLabDeliveryPort;
  wrappedJobStepRunner: JobStepRunnerPort | undefined;
  ciRepairOutcomeLog: CiRepairOutcomeRecord[];
  dispatchOutcomeReport: (input: { runId?: string | undefined; attemptId?: string | undefined; executionId?: string | undefined; threadId?: string | undefined; nodeId?: string | undefined; outcome: string; output?: unknown }) => Promise<{ accepted: boolean; reason?: string | undefined; runId?: string | undefined; matched?: boolean | undefined }>;
  close(): Promise<void>;
}

export async function createM4Services(input: M4CompositionInput): Promise<M4Services> {
  const ov = input.overrides ?? {};
  const cfg = ov.gitlabProviderDeps ?? {};

  const forgeProvider: ForgeProvider = ov.forgeProvider ?? new GitLabProvider({
    ...(ov.transport !== undefined ? { transport: ov.transport } : {}),
    ...cfg,
  });

  const forgeRegistry = ov.forgeRegistry ?? new ForgeRegistry();
  try {
    forgeRegistry.register('gitlab', forgeProvider as ForgeToolProvider);
  } catch {
    // registry may already have gitlab registered if injected
  }

  if (ov.registerForgeTools !== false) {
    try {
      registerForgeToolsForRegistry(input.toolGateway, forgeRegistry, {
        defaultProvider: forgeProvider as ForgeToolProvider,
        provider: forgeProvider as ForgeToolProvider,
      });
    } catch (err) {
      input.overrides?.logger?.warn?.(`forge_* tool registration skipped/failed: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  const capabilityHost = ov.capabilityHost ?? new CapabilityPackHost({
    toolRegistry: input.toolGateway,
    logger: ov.logger
      ? { info: (m, meta) => ov.logger?.info?.(m, meta), warn: (m, meta) => ov.logger?.warn?.(m, meta), error: (m, meta) => ov.logger?.warn?.(m, meta) }
      : { info: () => {}, warn: () => {}, error: () => {} },
  });

  if (ov.enableBuiltinPacks !== false) {
    const packConfigs = ov.packConfigs ?? {};
    const disabled = new Set(ov.disableBuiltinPacks ?? []);

    const schemeEnvConfig: Record<string, unknown> = {};
    if (process.env.WB_CLIENT_SCHEME_DATASET) schemeEnvConfig.datasetPath = process.env.WB_CLIENT_SCHEME_DATASET;
    const schemeCfg = { ...schemeEnvConfig, ...packConfigs['client-scheme'] };
    const schemePackInstance = createClientSchemePack();
    try {
      await capabilityHost.registerLocal(schemePackInstance as never, {
        config: schemeCfg,
        toolNamespaces: schemePackInstance.toolNamespaces,
        replace: true,
      });
      if (disabled.has('client-scheme')) await capabilityHost.disable('client-scheme');
    } catch (err) {
      ov.logger?.warn?.(`client-scheme pack registration failed (non-fatal): ${err instanceof Error ? err.message : String(err)}`);
    }

    const logEnvConfig: Record<string, unknown> = {};
    if (process.env.WB_CLIENT_LOG_WRAPPER) logEnvConfig.wrapperScriptPath = process.env.WB_CLIENT_LOG_WRAPPER;
    if (process.env.WB_CLIENT_LOG_SECRET_REF) logEnvConfig.secretRef = process.env.WB_CLIENT_LOG_SECRET_REF;
    logEnvConfig.domainLogsRoot = (packConfigs['client-log']?.domainLogsRoot as string | undefined) ?? `${input.config.workbenchHome}/domain-logs`;
    const logCfg = { ...logEnvConfig, ...packConfigs['client-log'] };
    const logPackInstance = createClientLogPack();
    try {
      await capabilityHost.registerLocal(logPackInstance as never, {
        config: logCfg,
        toolNamespaces: logPackInstance.toolNamespaces,
        replace: true,
      });
      if (disabled.has('client-log')) await capabilityHost.disable('client-log');
    } catch (err) {
      ov.logger?.warn?.(`client-log pack registration failed (non-fatal): ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  const ciWatchPort: CiWatchPort = ov.ciWatchPort ?? createCiWatchPort({
    ...(ov.transport !== undefined ? { transport: ov.transport as ForgeReadTransport } : {}),
    ...(ov.defaultProject !== undefined ? { project: ov.defaultProject } : {}),
    ...ov.ciWatchDeps,
  });

  const gitlabDeliveryPort: GitLabDeliveryPort = ov.gitlabDeliveryPort ?? createGitLabDeliveryPort({
    provider: forgeProvider,
    policyEngine: input.policyEngine,
    ciWatchPort,
    writeTransport: ov.transport as ForgeWriteTransport | undefined,
    ...(ov.defaultProject !== undefined ? { defaultProject: ov.defaultProject } : {}),
    ...(ov.approvePolicyAskUser !== undefined ? { approveAskUser: ov.approvePolicyAskUser } : {}),
    ...ov.gitlabDeliveryDeps,
  });

  let wrappedJobStepRunner: JobStepRunnerPort | undefined;
  if (ov.jobStepRunnerPort) {
    wrappedJobStepRunner = ov.jobStepRunnerPort;
  }

  const ciRepairOutcomeLog: CiRepairOutcomeRecord[] = [];
  const dispatchOutcomeReport: M4Services['dispatchOutcomeReport'] = async (outcomeInput) => {
    const isCiOutcome =
      outcomeInput.outcome.startsWith('ci_') ||
      (typeof outcomeInput.nodeId === 'string' && (outcomeInput.nodeId.includes('repair') || outcomeInput.nodeId.includes('ci')));
    let result: { accepted: boolean; reason?: string | undefined; runId?: string | undefined; matched?: boolean | undefined } = { accepted: false, reason: 'no_workflow_outcome_handler' };
    if (input.workflowHandleOutcomeReport) {
      result = await input.workflowHandleOutcomeReport(outcomeInput);
    }
    if (isCiOutcome) {
      ciRepairOutcomeLog.push({
        ...(outcomeInput.runId !== undefined ? { runId: outcomeInput.runId } : {}),
        ...(outcomeInput.attemptId !== undefined ? { attemptId: outcomeInput.attemptId } : {}),
        ...(outcomeInput.nodeId !== undefined ? { nodeId: outcomeInput.nodeId } : {}),
        outcome: outcomeInput.outcome,
        accepted: Boolean(result.accepted),
        at: Date.now(),
      });
    }
    return {
      accepted: Boolean(result.accepted),
      ...(result.reason !== undefined ? { reason: result.reason } : {}),
      ...(result.runId !== undefined ? { runId: result.runId } : {}),
      ...(result.matched !== undefined ? { matched: result.matched } : {}),
    };
  };

  const services: M4Services = {
    forgeProvider,
    forgeRegistry,
    capabilityHost,
    ciWatchPort,
    gitlabDeliveryPort,
    wrappedJobStepRunner,
    ciRepairOutcomeLog,
    dispatchOutcomeReport,
    async close() {
      try {
        await capabilityHost.close();
      } catch {
        // best effort
      }
    },
  };
  return services;
}

export function wrapWorkflowManagerJobRunnerForGitLab(
  workflowManager: unknown,
  innerJobRunner: JobStepRunnerPort | undefined,
  deliveryPort: GitLabDeliveryPort,
): JobStepRunnerPort | undefined {
  const wm = workflowManager as { deps?: { jobStepRunner?: JobStepRunnerPort }; executors?: Map<string, { executor?: { ports?: { jobRunner?: JobStepRunnerPort } } }> } | undefined;
  const inner = innerJobRunner ?? wm?.deps?.jobStepRunner;
  if (!inner) return undefined;
  const wrapped = createGitLabDeliveryJobStepRunner({ deliveryPort, innerJobRunner: inner });
  if (wm?.deps) {
    wm.deps.jobStepRunner = wrapped;
  }
  if (wm?.executors && typeof wm.executors.values === 'function') {
    for (const rec of wm.executors.values()) {
      if (rec?.executor?.ports && rec.executor.ports.jobRunner) {
        rec.executor.ports.jobRunner = wrapped;
      }
    }
  }
  return wrapped;
}

export type { ForgeProvider };
