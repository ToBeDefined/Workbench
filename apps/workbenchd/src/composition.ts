import fs from 'node:fs';
import path from 'node:path';
import { coreControlSpecs } from '@wb/contracts/control/core';
import { registry } from '@wb/contracts/control/registry';
import type { AgentDriver } from '@wb/contracts/agent';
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
import { DaemonMetricsMonitor, runDoctorChecks, type DoctorReport } from './services/doctor-service.js';

export interface StartDaemonOptions extends ResolveDaemonConfigInput {
  driver?: AgentDriver;
  bridge?: HostToolBridge;
  policyEngine?: PolicyEngine;
  routesDirs?: string[];
  hooks?: RunServiceHooks;
  outboundHighWaterBytes?: number;
}

export interface DaemonRuntime {
  config: DaemonConfig;
  db: WorkbenchDb;
  router: DefaultControlRouter;
  udsServer: UdsServer;
  runService: RunService;
  monitor: DaemonMetricsMonitor;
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

  try {
    db = openDatabase(cfg.dbPath);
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

    const rs = runService;
    const monitorRef = monitor;
    const dbRef = db;
    const routeContext: Record<string, unknown> = {
      runService: rs,
      coreControlSpecs,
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
      socketPath: cfg.socketPath,
      epoch: cfg.epoch,
      startedAt,
      runDoctor: () => runDoctorChecks({ config: cfg, db: dbRef, monitor: monitorRef }),
      stop(opts: { graceMs?: number } = {}) {
        if (stopPromise) return stopPromise;
        stopPromise = (async () => {
          try { monitorRef.stop(); } catch {}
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
    try { if (runService) await runService.stop({ graceMs: 1_000 }); } catch {}
    try { if (db) closeDatabase(db); } catch {}
    try { await udsServer.close(); } catch {}
    throw err;
  }
}

export const createDaemon = startDaemon;
