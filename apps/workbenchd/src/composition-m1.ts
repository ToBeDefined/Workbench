import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import type { AgentDriver, DriverContext, McpServerSpec, OpenSessionSpec, PermissionOrUserResponse } from '@wb/contracts/agent';
import type { DomainEvent } from '@wb/contracts/events';
import { createLocalOwnerCallerScope } from '@wb/contracts/policy';
import type { PolicyEngine } from '@wb/policy/engine';
import { openArtifactStore, type ArtifactStore } from '@wb/artifacts/cas';
import { ToolRegistry } from '@wb/tool-gateway/registry';
import { createOmpHostToolBridge } from '@wb/tool-gateway/omp-host-bridge';
import { UriRouter } from '@wb/tool-gateway/uri-router';
import { TokenVault } from '@wb/tool-gateway/token-vault';
import { ToolBridgeServer, writeShimEntryScript } from '@wb/tool-gateway/shim-protocol';
import { registerContextTools } from '@wb/context/tools/register';
import { ContextStore } from '@wb/context/store';
import { ContextRecordsRepo } from '@wb/context/records-repo';
import { ObservedSessionObserver } from '@wb/context/observed-sessions';
import { OmpRpcDriver } from '@wb/runtime-omp/driver';
import type { HostToolBridge } from '@wb/runtime-omp/host-port';
import { AcpV1Driver } from '@wb/runtime-acp/driver';
import '@wb/runtime-acp/event-map';
import { buildAcpMcpServers, WORKBENCH_ACP_SERVER_NAME } from '@wb/runtime-acp/mcp-inject';
import {
  SessionService,
  DriverFactoryRegistry,
  type DriverFactory,
  type LiveStreamHubPort,
  type SessionDriverContext,
} from '@wb/orchestration/session-service';
import type { DaemonConfig } from './config.js';
import type { RunService } from './services/run-service.js';

export interface M1ContextFabricBundle {
  contextStore: ContextStore;
  recordsRepo: ContextRecordsRepo;
  artifactStore: ArtifactStore;
}

export interface M1Services {
  contextFabric: M1ContextFabricBundle;
  toolGateway: ToolRegistry;
  sessionService: SessionService;
  disposables: Array<() => void | Promise<void>>;
  tokenVault: TokenVault;
  toolBridgeServer: ToolBridgeServer;
}

export interface CreateM1ServicesInput {
  db: DatabaseSync;
  config: DaemonConfig;
  runService?: RunService;
  policyEngine?: PolicyEngine;
  drivers?: Record<string, AgentDriver | DriverFactory>;
  sessionServiceDrivers?: Record<string, AgentDriver | DriverFactory>;
  allowedObservedRoots?: string[];
  autoApprovePermissions?: boolean;
}

function envArrayToRecord(env: unknown): Record<string, string> | undefined {
  if (!env) return undefined;
  if (Array.isArray(env)) {
    const out: Record<string, string> = {};
    for (const item of env) {
      if (item && typeof item === 'object' && typeof (item as { name?: unknown }).name === 'string') {
        out[(item as { name: string }).name] = String((item as { value?: unknown }).value ?? '');
      }
    }
    return out;
  }
  if (typeof env === 'object') return { ...(env as Record<string, string>) };
  return undefined;
}

function isLocalOwnerScope(scope: { kind?: string | undefined; scopes: readonly string[] }): boolean {
  return scope.kind === 'local-owner' || scope.scopes.includes('local:all');
}

function defaultAllowedObservedRoots(cfg: DaemonConfig, extra?: string[]): string[] {
  const roots = new Set<string>();
  roots.add(cfg.ompSessionDir);
  if (process.env.PI_CODING_AGENT_DIR) roots.add(path.join(process.env.PI_CODING_AGENT_DIR, 'sessions'));
  if (process.env.WB_OMP_SESSIONS_ROOT) {
    for (const r of process.env.WB_OMP_SESSIONS_ROOT.split(path.delimiter)) if (r) roots.add(r);
  }
  if (extra) for (const r of extra) roots.add(r);
  return [...roots];
}

export async function createM1Services(inputOrBaseCtx: CreateM1ServicesInput | Record<string, unknown>): Promise<M1Services> {
  const base = inputOrBaseCtx as Partial<CreateM1ServicesInput> & { cfg?: DaemonConfig; db?: DatabaseSync };
  const db = base.db as DatabaseSync;
  const cfg = (base.config ?? base.cfg) as DaemonConfig;
  if (!db || !cfg) throw new Error('createM1Services requires { db, config }');

  const cas = await openArtifactStore({ casRoot: cfg.artifactCasDir, db });
  const contextStore = new ContextStore(db);
  const recordsRepo = new ContextRecordsRepo(db);

  const toolRegistry = new ToolRegistry({
    artifactSink: {
      putText: async (text: string, opts?: { mimeType?: string }) => {
        const r = await cas.putStream(text, { mimeType: opts?.mimeType ?? 'text/plain; charset=utf-8' });
        return { sha256: r.sha256, sizeBytes: r.bytes };
      },
    },
  });
  registerContextTools(toolRegistry, {
    db,
    contextStore,
    recordsRepo,
    artifactStore: cas,
    authorizeThread: (ctx, threadId) => {
      if (isLocalOwnerScope(ctx.callerScope)) return true;
      const tokenThreadId = (ctx.callerScope as { threadId?: string }).threadId;
      if (tokenThreadId && tokenThreadId === threadId) return true;
      // Allow if caller bindingContext explicitly authorizes this thread
      const bc = ctx.bindingContext;
      if (bc?.threadId === threadId || bc?.allowedThreadIds?.includes(threadId)) return true;
      return false;
    },
  });

  const tokenVault = new TokenVault({ db });
  const toolBridgeServer = new ToolBridgeServer({ registry: toolRegistry, tokenVault });
  const shortSockDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-tbr-'));
  const tokenDir = path.join(cfg.stateDir, 'mcp-tokens');
  fs.mkdirSync(tokenDir, { recursive: true, mode: 0o700 });
  const bridgeSocketPath = await toolBridgeServer.listen(path.join(shortSockDir, 'tb.sock'));
  const shimDir = path.join(cfg.stateDir, 'tool-shim');
  const shimScriptPath = writeShimEntryScript(shimDir);

  const uriRouter = new UriRouter();
  const runService = base.runService;

  const disposables: Array<() => void | Promise<void>> = [];

  const buildOmpHostBridge = (info: { threadId: string; bindingId: string; driverKind: string; cwd: string }): HostToolBridge => {
    const threadRow = db.prepare('SELECT task_id FROM threads WHERE id = ?').get(info.threadId) as { task_id: string | null } | undefined;
    const bridge = createOmpHostToolBridge({
      registry: toolRegistry,
      uriRouter,
      bindingContext: {
        bindingId: info.bindingId,
        threadId: info.threadId,
        callerScope: createLocalOwnerCallerScope(`omp-bridge:${info.bindingId}`),
        ...(threadRow?.task_id ? { taskId: threadRow.task_id } : {}),
        workspaceRoot: info.cwd,
      },
    });
    return bridge as unknown as HostToolBridge;
  };

  const buildMcpServers = (info: { threadId: string; bindingId: string; driverKind: string }): McpServerSpec[] => {
    if (info.driverKind.startsWith('omp')) return [];
    const rawToken = tokenVault.issue({
      principal: `mcp-binding:${info.bindingId}`,
      grants: ['context:read', 'context:write'],
      ttlMs: 60 * 60 * 1000,
      threadId: info.threadId,
      bindingId: info.bindingId,
    });
    const tokenFile = path.join(tokenDir, `${info.bindingId}.token`);
    fs.writeFileSync(tokenFile, rawToken, { mode: 0o600 });
    try { fs.chmodSync(tokenFile, 0o600); } catch {}

    const built = buildAcpMcpServers({
      workbenchShim: {
        entryScript: shimScriptPath,
        socketPath: bridgeSocketPath,
        tokenFile,
        serverName: WORKBENCH_ACP_SERVER_NAME,
      },
      agentMcpCapabilities: { stdio: true },
    });
    return built.servers.map((s) => {
      const rec = s as unknown as { name: string; command?: string; args?: string[]; env?: unknown; type?: string };
      const envRec = envArrayToRecord(rec.env);
      const spec: McpServerSpec = {
        name: rec.name,
        type: 'stdio',
        ...(rec.command !== undefined ? { command: rec.command } : {}),
        ...(rec.args !== undefined ? { args: rec.args } : {}),
        ...(envRec !== undefined ? { env: envRec } : {}),
      };
      return spec;
    });
  };

  const driverRegistry = new DriverFactoryRegistry();
  // Default lazy real factories (never construct/spawn until a session of that kind is opened).
  driverRegistry.registerFactory('omp-rpc', () => {
    const perOpenDriver: AgentDriver = {
      kind: 'omp-rpc',
      async probe(instance) {
        const bp = instance.program ?? cfg.ompBinaryPath;
        const d = new OmpRpcDriver(bp !== undefined ? { binaryPath: bp } : {});
        return d.probe(instance);
      },
      async open(spec: OpenSessionSpec, ctx: DriverContext) {
        const sessionCtx = ctx as SessionDriverContext;
        const bridge = sessionCtx.hostToolBridge as HostToolBridge | undefined;
        const d = new OmpRpcDriver({
          ...(cfg.ompBinaryPath !== undefined ? { binaryPath: cfg.ompBinaryPath } : {}),
          stateDir: cfg.ompOverlayDir,
          sessionDir: cfg.ompSessionDir,
          ephemeralSession: cfg.ompEphemeral,
          ...(cfg.ompEnv !== undefined ? { env: cfg.ompEnv } : {}),
          ...(cfg.ompExtraArgs !== undefined ? { extraArgs: cfg.ompExtraArgs } : {}),
          ...(cfg.ompApprovalMode !== undefined ? { approvalMode: cfg.ompApprovalMode } : {}),
          ...(cfg.ompMaxCostUsd !== undefined ? { maxCostUsd: cfg.ompMaxCostUsd } : {}),
          closeGraceMs: cfg.closeGraceMs,
          interruptTimeoutMs: cfg.interruptTimeoutMs,
          skipLeaseCheck: true,
          ...(base.policyEngine !== undefined ? { policyEngine: { evaluate: (req) => base.policyEngine!.evaluate(req) } } : {}),
          ...(bridge !== undefined ? { bridge } : {}),
        });
        return d.open(spec, ctx);
      },
    };
    return perOpenDriver;
  });

  driverRegistry.registerFactory('acp-v1', () => {
    const program = process.env.WB_ACP_PROGRAM ?? 'claude-code-acp';
    return new AcpV1Driver({
      program,
      autoApprovePermissions: Boolean(base.autoApprovePermissions),
    });
  });

  const overrides = base.sessionServiceDrivers ?? base.drivers;

  const liveHub: LiveStreamHubPort | undefined = runService?.liveStreamHub
    ? {
        offer: (b, ev) => runService.liveStreamHub.offer(b, ev),
        flushBinding: (bid) => runService.liveStreamHub.flushBinding(bid),
      }
    : undefined;

  const onDomainEvent = (ev: DomainEvent) => {
    if (!runService) return;
    const broker = runService as unknown as { publishToBroker?: (events: DomainEvent[]) => void };
    try { broker.publishToBroker?.([ev]); } catch {}
  };

  const allowedRoots = defaultAllowedObservedRoots(cfg, base.allowedObservedRoots);
  const observedObserver = new ObservedSessionObserver({ db, ...(cfg.ompBinaryPath !== undefined ? { ompBinaryPath: cfg.ompBinaryPath } : {}), enableCliLeaseProbe: true });

  const sessionService = new SessionService({
    db,
    epoch: cfg.epoch,
    driverRegistry,
    artifactStore: cas,
    toolRegistry,
    observedObserver,
    allowedObservedRoots: allowedRoots,
    buildMcpServers,
    buildOmpHostBridge,
    ...(liveHub !== undefined ? { liveStreamHub: liveHub } : {}),
    ...(runService ? { onDomainEvent } : {}),
    ...(overrides !== undefined ? { drivers: overrides } : {}),
    onDriverRequest: async (_info, req): Promise<PermissionOrUserResponse> => {
      if (req.kind === 'permission' && base.autoApprovePermissions) {
        const opts = req.request.options ?? [];
        const once = opts.find((o) => o.kind === 'allow_once') ?? opts[0];
        if (once) return { outcome: 'selected', optionId: once.optionId };
      }
      return { outcome: 'cancelled' };
    },
  });

  disposables.push(async () => {
    try { await sessionService.closeAll({ park: false }); } catch {}
  });
  disposables.push(async () => {
    // Clear only SessionService's own writer key namespace (never touches M0 LocalSessionHost keys).
    try {
      db.prepare("UPDATE session_bindings SET active_writer_key = NULL, updated_at = ? WHERE active_writer_key LIKE 'wb_thread_writer:%'")
        .run(Date.now());
    } catch {}
  });
  disposables.push(async () => {
    try { await toolBridgeServer.close(); } catch {}
  });
  disposables.push(() => {
    try { tokenVault.close(); } catch {}
  });
  disposables.push(() => {
    try { fs.rmSync(shortSockDir, { recursive: true, force: true }); } catch {}
  });

  return {
    contextFabric: { contextStore, recordsRepo, artifactStore: cas },
    toolGateway: toolRegistry,
    sessionService,
    disposables,
    tokenVault,
    toolBridgeServer,
  };
}
