import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { execFile } from 'node:child_process';
import type { WorkbenchDb } from '@wb/storage/db';
import { readOmpVersion, resolveOmpBinaryPath } from '@wb/runtime-omp/launch';
import type { DaemonConfig } from '../config.js';

export interface MetricCounters {
  pendingRpcRequests: number;
  activeBindings: number;
  runningJobs: number;
  subscriptionsActive: number;
  outboxPending: number;
}

export interface MetricsMonitorOptions {
  config: DaemonConfig;
  getPendingRpcRequests: () => number;
  getCounters?: () => Partial<MetricCounters>;
  now?: () => number;
}

function percentile(sorted: number[], p: number): number {
  if (sorted.length === 0) return 0;
  const idx = Math.min(sorted.length - 1, Math.max(0, Math.ceil(p * sorted.length) - 1));
  return sorted[idx]!;
}

function countOpenFds(): number {
  try { return fs.readdirSync('/dev/fd').length; } catch { return -1; }
}

export class DaemonMetricsMonitor {
  private readonly opts: MetricsMonitorOptions;
  private lagSamples: number[] = [];
  private timer: ReturnType<typeof setInterval> | null = null;
  private consecutiveLagBreaches = 0;
  private lagTickCounter = 0;
  private overloadForced = false;
  private readonly startedAt: number;

  constructor(opts: MetricsMonitorOptions) {
    this.opts = opts;
    this.startedAt = (opts.now ?? Date.now)();
  }

  start(): void {
    if (this.timer) return;
    const intervalMs = this.opts.config.monitorIntervalMs;
    let prev = Date.now();
    this.timer = setInterval(() => {
      const now = Date.now();
      const drift = Math.max(0, now - prev - intervalMs);
      prev = now;
      this.lagSamples.push(drift);
      if (this.lagSamples.length > 200) this.lagSamples.splice(0, this.lagSamples.length - 200);
      this.lagTickCounter += 1;
      if (this.lagTickCounter % 3 === 0 && this.lagSamples.length >= 5) {
        const recent = this.lagSamples.slice(-50).sort((a, b) => a - b);
        const p99 = percentile(recent, 0.99);
        if (p99 > this.opts.config.overload.maxEventLoopLagP99Ms) this.consecutiveLagBreaches += 1;
        else this.consecutiveLagBreaches = 0;
      }
    }, intervalMs);
    this.timer.unref?.();
  }

  stop(): void {
    if (this.timer) {
      clearInterval(this.timer);
      this.timer = null;
    }
  }

  /** Deterministic override hook for tests verifying overload circuit breaking without stalling loop. */
  setOverloadForced(forced: boolean): void {
    this.overloadForced = forced;
  }

  get pendingRpcRequests(): number {
    return this.opts.getPendingRpcRequests();
  }

  eventLoopLagP99Ms(): number {
    const s = [...this.lagSamples].sort((a, b) => a - b);
    return percentile(s, 0.99);
  }

  isOverloaded(): boolean {
    if (this.overloadForced) return true;
    if (this.pendingRpcRequests > this.opts.config.overload.maxPendingRpcRequests) return true;
    return this.consecutiveLagBreaches >= 2;
  }

  counters(): MetricCounters {
    const extra = this.opts.getCounters ? this.opts.getCounters() : {};
    return {
      pendingRpcRequests: this.pendingRpcRequests,
      activeBindings: extra.activeBindings ?? 0,
      runningJobs: extra.runningJobs ?? 0,
      subscriptionsActive: extra.subscriptionsActive ?? 0,
      outboxPending: extra.outboxPending ?? 0,
    };
  }

  snapshot(): Record<string, unknown> & MetricCounters {
    return {
      ...this.counters(),
      overloaded: this.isOverloaded(),
      eventLoopLagP99Ms: this.eventLoopLagP99Ms(),
      rssBytes: process.memoryUsage().rss,
      openFds: countOpenFds(),
      uptimeMs: Math.max(0, (this.opts.now ?? Date.now)() - this.startedAt),
    };
  }
}

export interface DoctorReport {
  ok: boolean;
  checkedAt: number;
  pid: number;
  epoch: string;
  node: { ok: boolean; version: string; execPath: string };
  sqlite: { ok: boolean; version: string; fts5: boolean; integrityCheck: string; dbPath?: string };
  omp: { ok: boolean; path?: string; version?: string; message?: string; driverProbeAvoidedPaidModel: true };
  git: { ok: boolean; version?: string; path?: string; message?: string };
  tools: Record<string, { present: boolean; path?: string }>;
  permissions: { workbenchHomeMode: string; dbMode?: string; ok: boolean };
  metrics: Record<string, unknown>;
}

function findOnPath(exeName: string, pathEnv = process.env.PATH || ''): string | undefined {
  for (const dir of pathEnv.split(path.delimiter).filter(Boolean)) {
    const p = path.join(dir, exeName);
    try {
      fs.accessSync(p, fs.constants.X_OK);
      if (fs.statSync(p).isFile()) return p;
    } catch {}
  }
  return undefined;
}

function runExecText(program: string, args: string[], timeoutMs = 3_000): Promise<{ ok: boolean; stdout: string; stderr: string }> {
  return new Promise((resolve) => {
    execFile(program, args, { timeout: timeoutMs, encoding: 'utf8', shell: false, env: { PATH: process.env.PATH || '', HOME: process.env.HOME || '/tmp' } }, (err, stdout, stderr) => {
      resolve({ ok: !err, stdout: stdout || '', stderr: stderr || (err ? err.message : '') });
    });
  });
}

export interface RunDoctorOptions {
  config: DaemonConfig;
  db?: WorkbenchDb;
  monitor?: DaemonMetricsMonitor;
  now?: () => number;
}

/** Passive checks ONLY: never runs session/new or any model prompt. Safe for CLI `wb doctor`. */
export async function runDoctorChecks(options: RunDoctorOptions): Promise<DoctorReport> {
  const now = options.now ? options.now() : Date.now();
  const cfg = options.config;

  const nodeOk = Number(process.versions.node.split('.')[0]) >= 24;

  let sqliteVersion = '';
  let fts5 = false;
  let integrity = 'unknown';
  let sqliteOk = false;
  if (options.db) {
    try {
      sqliteVersion = (options.db.prepare('SELECT sqlite_version() AS v').get() as { v: string }).v;
      options.db.exec('CREATE VIRTUAL TABLE IF NOT EXISTS temp.wb_doctor_fts_probe USING fts5(content)');
      options.db.exec('DROP TABLE IF EXISTS temp.wb_doctor_fts_probe');
      fts5 = true;
      integrity = String((options.db.prepare('PRAGMA integrity_check').get() as { integrity_check: string }).integrity_check);
      sqliteOk = fts5 && integrity === 'ok';
    } catch {
      sqliteOk = false;
    }
  } else {
    try {
      const mem = new DatabaseSync(':memory:');
      sqliteVersion = (mem.prepare('SELECT sqlite_version() AS v').get() as { v: string }).v;
      mem.exec('CREATE VIRTUAL TABLE ft USING fts5(content)');
      mem.exec('DROP TABLE ft');
      fts5 = true;
      integrity = 'not_checked_no_db_handle';
      sqliteOk = true;
      mem.close();
    } catch {}
  }

  let omp: DoctorReport['omp'];
  try {
    const ompPath = resolveOmpBinaryPath(cfg.ompBinaryPath ? { explicitPath: cfg.ompBinaryPath } : {});
    const ver = await readOmpVersion({ ompPath });
    omp = { ok: true, path: ompPath, version: ver.version, driverProbeAvoidedPaidModel: true };
  } catch (err) {
    omp = { ok: false, message: err instanceof Error ? err.message : String(err), driverProbeAvoidedPaidModel: true };
  }

  const gitPath = findOnPath('git');
  const gitExec = gitPath ?? 'git';
  const gitRun = await runExecText(gitExec, ['--version']);
  const git: DoctorReport['git'] = gitRun.ok
    ? { ok: true, version: gitRun.stdout.trim(), ...(gitPath !== undefined ? { path: gitPath } : {}) }
    : { ok: false, message: gitRun.stderr.slice(0, 200) };

  const tools: DoctorReport['tools'] = {};
  for (const name of ['xcodebuild', 'adb', 'baguette', 'simctl']) {
    const found = name === 'simctl' ? findOnPath('xcrun') : findOnPath(name);
    tools[name] = found ? { present: true, path: found } : { present: false };
  }

  let wbMode = 'missing';
  try { wbMode = '0' + (fs.statSync(cfg.workbenchHome).mode & 0o777).toString(8); } catch {}
  let dbMode: string | undefined;
  if (fs.existsSync(cfg.dbPath)) {
    try { dbMode = '0' + (fs.statSync(cfg.dbPath).mode & 0o777).toString(8); } catch {}
  }
  const permOk = wbMode === '0700' && (!dbMode || dbMode === '0600');

  const metrics = options.monitor
    ? options.monitor.snapshot()
    : { pendingRpcRequests: 0, overloaded: false, rssBytes: process.memoryUsage().rss };

  const ok = nodeOk && sqliteOk && omp.ok && git.ok && permOk;
  return {
    ok,
    checkedAt: now,
    pid: process.pid,
    epoch: cfg.epoch,
    node: { ok: nodeOk, version: process.version, execPath: process.execPath },
    sqlite: { ok: sqliteOk, version: sqliteVersion, fts5, integrityCheck: integrity, ...(cfg.dbPath ? { dbPath: cfg.dbPath } : {}) },
    omp,
    git,
    tools,
    permissions: { workbenchHomeMode: wbMode, ...(dbMode !== undefined ? { dbMode } : {}), ok: permOk },
    metrics,
  };
}
