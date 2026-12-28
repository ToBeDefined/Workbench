import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';

export interface DaemonOverloadLimits {
  maxPendingRpcRequests: number;
  maxEventLoopLagP99Ms: number;
}

export interface DaemonConfig {
  workbenchHome: string;
  stateDir: string;
  dbPath: string;
  socketPath: string;
  worktreeStateDir: string;
  ompSessionDir: string;
  ompOverlayDir: string;
  artifactCasDir: string;
  hostLockDir: string;
  epoch: string;
  runnerId: string;
  ompBinaryPath?: string;
  ompEnv?: Record<string, string>;
  ompExtraArgs?: string[];
  ompEphemeral: boolean;
  ompApprovalMode?: 'always-ask' | 'always-ask-cached' | 'write' | 'yolo';
  ompMaxCostUsd?: number;
  pollIntervalMs: number;
  outboxLeaseMs: number;
  interruptTimeoutMs: number;
  closeGraceMs: number;
  gateTimeoutMs: number;
  shutdownGraceMs: number;
  closeBindingsOnShutdown: 'terminate' | 'park';
  overload: DaemonOverloadLimits;
  maxBufferedEvents: number;
  maxBufferedBytes: number;
  monitorIntervalMs: number;
  extraRouteDirs?: string[];
  logStderr?: boolean;
}

export interface ResolveDaemonConfigInput {
  workbenchHome?: string;
  dbPath?: string;
  socketPath?: string;
  epoch?: string;
  runnerId?: string;
  ompBinaryPath?: string;
  ompEnv?: Record<string, string>;
  ompExtraArgs?: string[];
  ompEphemeral?: boolean;
  ompApprovalMode?: 'always-ask' | 'always-ask-cached' | 'write' | 'yolo';
  ompMaxCostUsd?: number;
  pollIntervalMs?: number;
  outboxLeaseMs?: number;
  interruptTimeoutMs?: number;
  closeGraceMs?: number;
  gateTimeoutMs?: number;
  shutdownGraceMs?: number;
  closeBindingsOnShutdown?: 'terminate' | 'park';
  overload?: Partial<DaemonOverloadLimits>;
  maxBufferedEvents?: number;
  maxBufferedBytes?: number;
  monitorIntervalMs?: number;
  extraRouteDirs?: string[];
  logStderr?: boolean;
}

function resolveMaxCost(v: number | undefined, envVal: string | undefined): number | undefined {
  if (v !== undefined && Number.isFinite(v) && v > 0) return v;
  if (envVal) {
    const n = Number(envVal);
    if (Number.isFinite(n) && n > 0) return n;
  }
  return undefined;
}

export function ensurePrivateDir(dir: string): string {
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  try { fs.chmodSync(dir, 0o700); } catch {}
  return dir;
}

export function resolveDaemonConfig(input: ResolveDaemonConfigInput = {}, env: NodeJS.ProcessEnv = process.env): DaemonConfig {
  const workbenchHome = path.resolve(input.workbenchHome ?? env.WORKBENCH_HOME ?? path.join(os.homedir(), '.workbench'));
  const stateDir = path.join(workbenchHome, 'state');
  const dbPath = path.resolve(input.dbPath ?? env.WORKBENCH_DB_PATH ?? path.join(stateDir, 'workbench.db'));
  // Keep socket filename short so macOS sun_path (104 bytes) never overflows with deep temp paths.
  const socketPath = path.resolve(input.socketPath ?? env.WORKBENCH_SOCKET_PATH ?? path.join(workbenchHome, 'd.sock'));
  const ompBinaryPath = input.ompBinaryPath ?? env.WB_OMP_BINARY ?? undefined;

  return {
    workbenchHome,
    stateDir,
    dbPath,
    socketPath,
    worktreeStateDir: path.join(stateDir, 'worktrees-root'),
    ompSessionDir: path.join(stateDir, 'omp-sessions'),
    ompOverlayDir: path.join(stateDir, 'omp-overlays'),
    artifactCasDir: path.join(workbenchHome, 'cas'),
    hostLockDir: path.join(workbenchHome, 'host-locks'),
    epoch: input.epoch ?? env.WORKBENCH_EPOCH ?? `ep_${crypto.randomUUID().slice(0, 12)}`,
    runnerId: input.runnerId ?? `runner_${crypto.randomUUID().slice(0, 8)}`,
    ...(ompBinaryPath !== undefined ? { ompBinaryPath } : {}),
    ...(input.ompEnv !== undefined ? { ompEnv: { ...input.ompEnv } } : {}),
    ...(input.ompExtraArgs !== undefined ? { ompExtraArgs: [...input.ompExtraArgs] } : {}),
    ompEphemeral: input.ompEphemeral ?? env.WB_OMP_EPHEMERAL === '1',
    ...(input.ompApprovalMode !== undefined ? { ompApprovalMode: input.ompApprovalMode } : {}),
    ...(resolveMaxCost(input.ompMaxCostUsd, env.WB_OMP_MAX_COST_USD) !== undefined
      ? { ompMaxCostUsd: resolveMaxCost(input.ompMaxCostUsd, env.WB_OMP_MAX_COST_USD)! }
      : {}),
    pollIntervalMs: input.pollIntervalMs ?? 100,
    outboxLeaseMs: input.outboxLeaseMs ?? 120_000,
    interruptTimeoutMs: input.interruptTimeoutMs ?? 10_000,
    closeGraceMs: input.closeGraceMs ?? 2_500,
    gateTimeoutMs: input.gateTimeoutMs ?? 30_000,
    shutdownGraceMs: input.shutdownGraceMs ?? 5_000,
    closeBindingsOnShutdown: input.closeBindingsOnShutdown ?? 'terminate',
    overload: {
      maxPendingRpcRequests: input.overload?.maxPendingRpcRequests ?? 5_000,
      maxEventLoopLagP99Ms: input.overload?.maxEventLoopLagP99Ms ?? 500,
    },
    maxBufferedEvents: input.maxBufferedEvents ?? 2_000,
    maxBufferedBytes: input.maxBufferedBytes ?? 4 * 1024 * 1024,
    monitorIntervalMs: input.monitorIntervalMs ?? 100,
    ...(input.extraRouteDirs !== undefined ? { extraRouteDirs: [...input.extraRouteDirs] } : {}),
    logStderr: input.logStderr ?? true,
  };
}

export function ensureDaemonDirectories(cfg: DaemonConfig): void {
  for (const dir of [
    cfg.workbenchHome,
    cfg.stateDir,
    path.dirname(cfg.dbPath),
    path.dirname(cfg.socketPath),
    cfg.worktreeStateDir,
    cfg.ompSessionDir,
    cfg.ompOverlayDir,
    cfg.artifactCasDir,
    cfg.hostLockDir,
  ]) {
    ensurePrivateDir(dir);
  }
}
