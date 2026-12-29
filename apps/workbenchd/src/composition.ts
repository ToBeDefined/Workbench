import fs from 'node:fs';
import path from 'node:path';
import { coreControlSpecs } from '@wb/contracts/control/core';
import { sessionControlSpecs } from '@wb/contracts/control/session';
import { registry } from '@wb/contracts/control/registry';
import type { AgentDriver } from '@wb/contracts/agent';
import type { DriverFactory, SessionPromptInput, SessionService } from '@wb/orchestration/session-service';
import { UdsServer } from '@wb/protocol/uds-server';
import type { RpcRouter } from '@wb/protocol/router';
import { openDatabase, closeDatabase, type WorkbenchDb } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { createPolicyEngine, type PolicyEngine } from '@wb/policy/engine';
import { createTsCommandAnalyzer } from '@wb/native-bridge/command-analyzer-ts';
import type { HostToolBridge } from '@wb/runtime-omp/host-port';
import { resolveDaemonConfig, ensureDaemonDirectories, type DaemonConfig, type ResolveDaemonConfigInput } from './config.js';
import {
  assertRouterRegistryParity,
  DefaultControlRouter,
  loadRouteModules,
} from './router-loader.js';
import { RunService, type RunServiceHooks } from './services/run-service.js';
import { createM1Services, type M1Services } from './composition-m1.js';
import { createM2Services, type M2Services } from './composition-m2.js';
import { createM3Services, snapshotBeforePendingMigrations, type M3Overrides, type M3Services } from './composition-m3.js';
import { createM4Services, wrapWorkflowManagerJobRunnerForGitLab, type M4Overrides, type M4Services } from './composition-m4.js';
import { createRemoteSubsystem, type RemoteSubsystem, type RemoteSubsystemConfig } from './remote-composition.js';
import { createUnifiedGateResolver } from './routes/gates.js';
import { DaemonMetricsMonitor, runDoctorChecks, type DoctorReport } from './services/doctor-service.js';

export interface StartDaemonOptions extends ResolveDaemonConfigInput {
  driver?: AgentDriver;
  bridge?: HostToolBridge;
  policyEngine?: PolicyEngine;
  routesDirs?: string[];
  hooks?: RunServiceHooks;
  outboundHighWaterBytes?: number;
  sessionServiceDrivers?: Record<string, AgentDriver | DriverFactory>;
  allowedObservedRoots?: string[];
  autoApprovePermissions?: boolean;
  m2?: {
    policyHookSocketPath?: string | undefined;
    disablePolicyHook?: boolean | undefined;
  } | undefined;
  m3?: M3Overrides | undefined;
  m4?: M4Overrides | undefined;
  remote?: RemoteSubsystemConfig | undefined;
}

export interface DaemonRuntime {
  config: DaemonConfig;
  db: WorkbenchDb;
  router: DefaultControlRouter;
  udsServer: UdsServer;
  runService: RunService;
  monitor: DaemonMetricsMonitor;
  sessionService: SessionService;
  m1Services: M1Services;
  m2Services: M2Services;
  m3Services?: M3Services | undefined;
  m4Services?: M4Services | undefined;
  remoteSubsystem?: RemoteSubsystem | undefined;
  socketPath: string;
  epoch: string;
  startedAt: number;
  runDoctor(): Promise<DoctorReport>;
  stop(opts?: { graceMs?: number }): Promise<void>;
}

export async function startDaemon(input: StartDaemonOptions = {}): Promise<DaemonRuntime> {
  const cfg = resolveDaemonConfig(input);
  ensureDaemonDirectories(cfg);

  const router = new DefaultControlRouter();
  const udsServer = new UdsServer({
    socketPath: cfg.socketPath,
    router: router as unknown as RpcRouter,
    epoch: cfg.epoch,
    outboundHighWaterBytes: input.outboundHighWaterBytes ?? cfg.maxBufferedBytes,
    requestTimeoutMs: 30_000,
  });

  await udsServer.start();
  try {
    fs.chmodSync(cfg.socketPath, 0o600);
  } catch {}

  let db: WorkbenchDb | undefined;
  let monitor: DaemonMetricsMonitor | undefined;
  let runService: RunService | undefined;
  let m1Services: M1Services | undefined;
  let m2Services: M2Services | undefined;
  let m3Services: M3Services | undefined;
  let m4Services: M4Services | undefined;
  let remoteSubsystem: RemoteSubsystem | undefined;

  try {
    db = openDatabase(cfg.dbPath);
    await snapshotBeforePendingMigrations(db, { stateDir: cfg.stateDir, artifactsDir: cfg.artifactCasDir });
    runMigrations(db);

    const tsAnalyzer = createTsCommandAnalyzer();
    const policyEngine = input.policyEngine ?? createPolicyEngine({
      commandAnalyzer: {
        analyze: (cmd) => {
          const r = tsAnalyzer.analyze(cmd);
          return {
            parseOk: r.parseOk,
            invocations: r.invocations.map((inv) => ({
              program: inv.program,
              argv: inv.argv,
              ...(inv.subcommand !== undefined ? { subcommand: inv.subcommand } : {}),
            })),
            redirectTargets: r.redirectTargets,
            networkUrls: r.networkUrls,
            flags: r.flags,
            riskSignals: r.riskSignals,
            ...(r.reason !== undefined ? { reason: r.reason } : {}),
          };
        },
      },
    });
    monitor = new DaemonMetricsMonitor({
      config: cfg,
      getPendingRpcRequests: () => router.inFlightCallCount,
      getCounters: () => ({
        activeBindings: runService?.localSessionHost.activeCount ?? 0,
        subscriptionsActive: router.activeSubscriptions,
        outboxPending: runService?.pendingOutboxCount ?? 0,
        runningJobs: runService?.runningJobCount ?? 0,
      }),
    });
    monitor.start();

    runService = new RunService({
      db,
      cfg,
      policyEngine,
      metricsMonitor: monitor,
      ...(input.driver !== undefined ? { driver: input.driver } : {}),
      ...(input.bridge !== undefined ? { bridge: input.bridge } : {}),
      ...(input.hooks !== undefined ? { hooks: input.hooks } : {}),
    });

    m1Services = await createM1Services({
      db,
      config: cfg,
      runService,
      policyEngine,
      ...(input.sessionServiceDrivers !== undefined ? { sessionServiceDrivers: input.sessionServiceDrivers } : {}),
      ...(input.allowedObservedRoots !== undefined ? { allowedObservedRoots: input.allowedObservedRoots } : {}),
      ...(input.autoApprovePermissions !== undefined ? { autoApprovePermissions: input.autoApprovePermissions } : {}),
    });

    m2Services = await createM2Services({
      db,
      config: cfg,
      policyEngine,
      sessionService: m1Services.sessionService,
      ...(input.autoApprovePermissions !== undefined ? { autoApprovePermissions: input.autoApprovePermissions } : {}),
      ...(input.m2?.policyHookSocketPath !== undefined ? { policyHookSocketPath: input.m2.policyHookSocketPath } : {}),
      ...(input.m2?.disablePolicyHook !== undefined ? { disablePolicyHook: input.m2.disablePolicyHook } : {}),
    });

    m3Services = await createM3Services({
      db,
      config: cfg,
      policyEngine,
      sessionService: m1Services.sessionService,
      toolGateway: m1Services.toolGateway,
      gatesService: m2Services.gatesService,
      artifactStore: m1Services.contextFabric.artifactStore,
      ...(input.m3 !== undefined ? { overrides: input.m3 } : {}),
    });

    const rs = runService;
    const monitorRef = monitor;
    const dbRef = db;
    const m1Ref = m1Services;
    const m2Ref = m2Services;
    const m3Ref = m3Services;

    const m4Ref = await createM4Services({
      config: cfg,
      policyEngine,
      toolGateway: m1Ref.toolGateway,
      workflowManager: m3Ref.workflowManager,
      workflowHandleOutcomeReport: async (req) => {
        const r = await m3Ref.handleOutcomeReport(req as Parameters<typeof m3Ref.handleOutcomeReport>[0]);
        return { accepted: r.accepted, reason: r.reason, runId: r.runId, matched: r.accepted };
      },
      ...(input.m4 !== undefined ? { overrides: input.m4 } : {}),
    });
    m4Services = m4Ref;
    const wrappedJobRunner = wrapWorkflowManagerJobRunnerForGitLab(m3Ref.workflowManager, m4Ref.wrappedJobStepRunner, m4Ref.gitlabDeliveryPort);
    if (wrappedJobRunner) m4Ref.wrappedJobStepRunner = wrappedJobRunner;

    const origResolveGate = rs.resolveGate.bind(rs);
    const unifiedGateResolve = createUnifiedGateResolver(m2Ref.gatesService, origResolveGate, (id) => m2Ref.isM2ManagedGate(id));
    const wrappedResolveGate: typeof rs.resolveGate = (req) =>
      unifiedGateResolve(req) as unknown as ReturnType<RunService['resolveGate']>;
    rs.resolveGate = wrappedResolveGate;

    const ssForBarrier = m1Ref.sessionService;
    const origSessionPrompt = ssForBarrier.prompt.bind(ssForBarrier);
    const wrappedSessionPrompt: SessionService['prompt'] = async (
      inputOrThreadId: string | SessionPromptInput,
      textArg?: string,
      opts?: Partial<SessionPromptInput>,
    ) => {
      const threadId = typeof inputOrThreadId === 'string' ? inputOrThreadId : inputOrThreadId.threadId;
      const keys: string[] = [];
      if (threadId) {
        keys.push(`thread:${threadId}`);
        try {
          const row = dbRef.prepare('SELECT task_id FROM threads WHERE id = ?').get(threadId) as { task_id: string | null } | undefined;
          if (row?.task_id) keys.push(`task:${row.task_id}`);
        } catch { /* thread lookup best effort */ }
      }
      if (keys.length > 0) m3Ref.writerBarrier.assertAllowed(keys);
      return origSessionPrompt(inputOrThreadId, textArg, opts);
    };
    ssForBarrier.prompt = wrappedSessionPrompt;

    const remoteEnvOverrides: RemoteSubsystemConfig = {
      ...(process.env.WB_REMOTE_WEB_ENABLED === '1' ? { enabled: true } : {}),
      ...(process.env.WB_REMOTE_WSS_ENABLED === '1' ? { wssEnabled: true } : {}),
      ...(process.env.WB_REMOTE_TAILSCALE_MODE ? { tailscaleMode: process.env.WB_REMOTE_TAILSCALE_MODE as RemoteSubsystemConfig['tailscaleMode'] } : {}),
      ...(process.env.WB_REMOTE_AUTH_MODE ? { authMode: process.env.WB_REMOTE_AUTH_MODE } : {}),
      ...(process.env.WB_REMOTE_PORT ? { port: Number(process.env.WB_REMOTE_PORT) } : {}),
      ...(process.env.WB_REMOTE_PUBLIC_ORIGIN ? { publicOrigin: process.env.WB_REMOTE_PUBLIC_ORIGIN } : {}),
    };
    remoteSubsystem = await createRemoteSubsystem({
      config: { ...cfg, remote: { ...remoteEnvOverrides, ...input.remote } },
      db: dbRef,
      gatesService: m2Ref.gatesService,
      router,
    });

    const routeContext: Record<string, unknown> = {
      remoteSubsystem,
      runService: rs,
      db: dbRef,
      coreControlSpecs,
      sessionControlSpecs,
      sessionService: m1Ref.sessionService,
      contextFabric: m1Ref.contextFabric,
      toolGateway: m1Ref.toolGateway,
      m1Services: m1Ref,
      m2Services: m2Ref,
      gatesService: m2Ref.gatesService,
      m2OwnedGateIds: m2Ref.m2OwnedGateIds,
      approvalBroker: m2Ref.approvalBroker,
      permissionRouter: m2Ref.permissionRouter,
      policyHookServer: m2Ref.policyHookServer,
      policyEngine,
      m3Services: m3Ref,
      verifyService: m3Ref.verifyService,
      workflowService: m3Ref.workflowManager,
      pool: m3Ref.poolRuntime,
      lifecycle: m3Ref.lifecycle,
      m4Services: m4Ref,
      forgeProvider: m4Ref.forgeProvider,
      forgeRegistry: m4Ref.forgeRegistry,
      capabilityHost: m4Ref.capabilityHost,
      gitlabDeliveryPort: m4Ref.gitlabDeliveryPort,
      ciWatchPort: m4Ref.ciWatchPort,
      runDoctor: () => runDoctorChecks({ config: cfg, db: dbRef, monitor: monitorRef }),
    };

    await loadRouteModules(path.join(import.meta.dirname, 'routes'), {
      router,
      context: routeContext,
    });

    const extraDirs = input.routesDirs ?? cfg.extraRouteDirs ?? [];
    for (const dir of extraDirs) {
      await loadRouteModules(path.resolve(dir), { router, context: routeContext });
    }

    assertRouterRegistryParity(router, registry);

    await rs.start();
    const startedAt = Date.now();

    let stopPromise: Promise<void> | null = null;
    const runtime: DaemonRuntime = {
      config: cfg,
      db: dbRef,
      router,
      udsServer,
      runService: rs,
      monitor: monitorRef,
      sessionService: m1Ref.sessionService,
      m1Services: m1Ref,
      m2Services: m2Ref,
      m3Services: m3Ref,
      m4Services: m4Ref,
      remoteSubsystem,
      socketPath: cfg.socketPath,
      epoch: cfg.epoch,
      startedAt,
      runDoctor: () => runDoctorChecks({ config: cfg, db: dbRef, monitor: monitorRef }),
      stop(opts: { graceMs?: number } = {}) {
        if (stopPromise) return stopPromise;
        stopPromise = (async () => {
          try { monitorRef.stop(); } catch {}
          try { rs.resolveGate = origResolveGate; } catch {}
          try { ssForBarrier.prompt = origSessionPrompt as SessionService['prompt']; } catch {}
          try { await m4Ref.close(); } catch {}
          try { await m3Ref.close(); } catch {}
          try { await m2Ref.close(); } catch {}
          // M1 graceful shutdown order: stop new SessionService prompts & close bindings, then M0 RunService, then UDS, then DB.
          try {
            await m1Ref.sessionService.closeAll({ park: cfg.closeBindingsOnShutdown === 'park' });
          } catch {}
          for (const fn of m1Ref.disposables) {
            try { await fn(); } catch {}
          }
          try { await remoteSubsystem?.close(); } catch {}
          try { await rs.stop(opts); } catch {}
          try { await udsServer.close(); } catch {}
          try { closeDatabase(dbRef); } catch {}
        })();
        return stopPromise;
      },
    };
    return runtime;
  } catch (err) {
    try { monitor?.stop(); } catch {}
    if (m4Services) {
      try { await m4Services.close(); } catch {}
    }
    if (m3Services) {
      try { await m3Services.close(); } catch {}
    }
    if (m2Services) {
      try { await m2Services.close(); } catch {}
    }
    if (m1Services) {
      try { await m1Services.sessionService.closeAll({ park: false }); } catch {}
      for (const fn of m1Services.disposables) {
        try { await fn(); } catch {}
      }
    }
    try { if (runService) await runService.stop({ graceMs: 1_000 }); } catch {}
    if (remoteSubsystem) {
      try { await remoteSubsystem.close(); } catch {}
    }
    try { if (db) closeDatabase(db); } catch {}
    try { await udsServer.close(); } catch {}
    throw err;
  }
}

export const createDaemon = startDaemon;
