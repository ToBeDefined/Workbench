import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import type { DeviceTarget } from '@wb/contracts/devices';
import { DeviceRepo } from './device-repo.js';
import { computeDeviceCapabilities } from './capabilities.js';
import type { DeviceBroker } from './leases.js';
import { defaultAndroidExec, assertSafeAndroidSerial } from './cleanup-android.js';
import type { AndroidExecFn } from './cleanup-android.js';

export interface AndroidAvdPoolSpec {
  pool?: string;
  poolId?: string;
  poolName?: string;
  device?: string;
  systemImage?: string;
  basePort?: number;
  gpu?: string;
  headless?: boolean;
  noWindow?: boolean;
  snapshotName?: string;
  cleanSnapshot?: string;
  emulatorPath?: string;
  avdmanagerPath?: string;
  avdRoot?: string;
  bootTimeoutMs?: number;
  bootPollIntervalMs?: number;
  maxConcurrentStarts?: number;
  [key: string]: unknown;
}

export interface ClockLike {
  now(): number;
}

export interface ManagedProcessSpawnRecord {
  id: string;
  pid: number;
  pgid: number;
  processStartToken: string;
  kind: string;
  cwd: string;
  argv: string[];
  startedAt: number;
}

export interface AndroidPoolDeps {
  db?: DatabaseSync;
  exec?: AndroidExecFn;
  spawnImpl?: (argv: string[], opts?: { env?: Record<string, string>; cwd?: string }) => ChildProcess;
  broker?: DeviceBroker;
  clock?: ClockLike;
  sleep?: (ms: number) => Promise<void>;
  avdRoot?: string;
  readStartToken?: (pid: number) => string | null;
  onManagedProcess?: (rec: ManagedProcessSpawnRecord) => void;
}

export interface AndroidProvisionedAvd {
  deviceId: string;
  avdName: string;
  serial: string;
  port: number;
  avdDir: string;
  avdHome: string;
}

export interface StartAvdOptions {
  avdSpec?: AndroidAvdPoolSpec;
  avdName?: string;
  port?: number;
  record?: AndroidProvisionedAvd;
  noWindow?: boolean;
  snapshotName?: string;
  cwd?: string;
  env?: Record<string, string>;
}

export interface StartedAvdHandle {
  record: AndroidProvisionedAvd & { pid: number | null };
  child: ChildProcess | null;
  argv: string[];
}

const MIN_PORT = 5554;
const MAX_PORT = 5682;

export function validateConsolePort(port: number): number {
  if (!Number.isInteger(port) || port < MIN_PORT || port > MAX_PORT || port % 2 !== 0) {
    throw new Error(`Invalid emulator console port ${port}: must be even integer in ${MIN_PORT}..${MAX_PORT}`);
  }
  return port;
}

export function poolLabelOf(spec: AndroidAvdPoolSpec): string {
  const raw = spec.poolName ?? spec.poolId ?? spec.pool ?? 'default';
  return String(raw).replace(/[^A-Za-z0-9-]/g, '') || 'default';
}

export function avdNameForIndex(spec: AndroidAvdPoolSpec, index: number): string {
  if (!Number.isInteger(index) || index < 0 || index > 64) throw new Error(`Invalid AVD pool index ${index}`);
  return `wb_${poolLabelOf(spec)}_${index}`;
}

export function portForIndex(spec: AndroidAvdPoolSpec, index: number): number {
  const base = spec.basePort ?? MIN_PORT;
  validateConsolePort(base);
  const port = base + index * 2;
  return validateConsolePort(port);
}

export function resolveAndroidToolPaths(env: Record<string, string | undefined> = process.env): { emulator: string; adb: string; avdmanager: string } {
  const sdk = env.ANDROID_HOME || env.ANDROID_SDK_ROOT || '';
  const emulator = sdk && fs.existsSync(path.join(sdk, 'emulator', 'emulator')) ? path.join(sdk, 'emulator', 'emulator') : 'emulator';
  const adb = sdk && fs.existsSync(path.join(sdk, 'platform-tools', 'adb')) ? path.join(sdk, 'platform-tools', 'adb') : 'adb';
  const avdmanagerCandidates = [
    sdk ? path.join(sdk, 'cmdline-tools', 'latest', 'bin', 'avdmanager') : '',
    sdk ? path.join(sdk, 'cmdline-tools', 'bin', 'avdmanager') : '',
    sdk ? path.join(sdk, 'tools', 'bin', 'avdmanager') : '',
  ].filter(Boolean);
  const avdmanager = avdmanagerCandidates.find((p) => fs.existsSync(p)) ?? 'avdmanager';
  return { emulator, adb, avdmanager };
}

export function buildAvdManagerCreateArgv(spec: AndroidAvdPoolSpec, avdName: string, avdmanagerBin: string): string[] {
  const argv = [
    avdmanagerBin,
    'create',
    'avd',
    '-n', avdName,
    '-k', spec.systemImage ?? 'system-images;android-35;google_apis;arm64-v8a',
    '-d', spec.device ?? 'pixel_8',
  ];
  if (spec.forceCreateAvd === true && avdName.startsWith('wb_')) argv.push('--force');
  return argv;
}

export function buildEmulatorLaunchArgv(spec: AndroidAvdPoolSpec, avdName: string, port: number, overrides: { noWindow?: boolean; snapshotName?: string } = {}): string[] {
  validateConsolePort(port);
  const emu = spec.emulatorPath ?? 'emulator';
  const noWindow = overrides.noWindow ?? spec.noWindow ?? spec.headless ?? true;
  const gpu = spec.gpu ?? 'swiftshader_indirect';
  const snapshot = overrides.snapshotName ?? spec.snapshotName ?? spec.cleanSnapshot;
  return [
    emu,
    '-avd', avdName,
    '-port', String(port),
    ...(noWindow ? ['-no-window'] : []),
    '-no-audio',
    '-no-boot-anim',
    '-gpu', gpu,
    ...(snapshot ? ['-snapshot', snapshot] : ['-no-snapshot-save']),
  ];
}

function defaultClock(): ClockLike {
  return { now: () => Date.now() };
}

function defaultSleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

export class AndroidPool {
  private readonly deps: AndroidPoolDeps;
  private readonly exec: AndroidExecFn;
  private readonly clock: ClockLike;
  private readonly sleepFn: (ms: number) => Promise<void>;
  private readonly usedPorts = new Set<number>();
  private readonly usedSerials = new Set<string>();
  private readonly records = new Map<string, AndroidProvisionedAvd & { pid: number | null; running: boolean }>();
  private readonly childrenByAvd = new Map<string, ChildProcess>();

  constructor(deps: AndroidPoolDeps = {}) {
    this.deps = deps;
    this.exec = deps.exec ?? defaultAndroidExec();
    this.clock = deps.clock ?? defaultClock();
    this.sleepFn = deps.sleep ?? defaultSleep;
  }

  private spawnChild(argv: string[], opts?: { env?: Record<string, string>; cwd?: string }): ChildProcess {
    if (this.deps.spawnImpl) return this.deps.spawnImpl(argv, opts);
    return spawn(argv[0], argv.slice(1), {
      stdio: ['ignore', 'pipe', 'pipe'],
      shell: false,
      detached: false,
      env: opts?.env ? { ...process.env, ...opts.env } : process.env,
      cwd: opts?.cwd,
      windowsHide: true,
    });
  }

  private avdRootFor(spec: AndroidAvdPoolSpec): string {
    return spec.avdRoot ?? this.deps.avdRoot ?? path.join(os.tmpdir(), 'wb-android-avd-pool');
  }

  listAvailable(): DeviceTarget[] {
    if (this.deps.db) {
      const repo = new DeviceRepo(this.deps.db);
      return repo.list({ platform: 'android', kind: 'emulator', state: 'clean' });
    }
    const out: DeviceTarget[] = [];
    for (const rec of this.records.values()) {
      if (rec.pid === null || !rec.running) continue;
      out.push(DeviceRepoTargetFromRecord(rec));
    }
    return out;
  }

  async provision(opts: { avdSpec: AndroidAvdPoolSpec; indices: number[] }): Promise<AndroidProvisionedAvd[]> {
    const spec = opts.avdSpec ?? {};
    const indices = [...opts.indices].sort((a, b) => a - b);
    const tools = resolveAndroidToolPaths();
    const avdmanagerBin = spec.avdmanagerPath ?? tools.avdmanager;
    const baseRoot = this.avdRootFor(spec);
    const pool = poolLabelOf(spec);
    const out: AndroidProvisionedAvd[] = [];

    for (const idx of indices) {
      const avdName = avdNameForIndex(spec, idx);
      const port = portForIndex(spec, idx);
      const serial = `emulator-${port}`;
      const avdHome = path.join(baseRoot, avdName + '-home');
      const avdDir = path.join(avdHome, `${avdName}.avd`);
      fs.mkdirSync(avdHome, { recursive: true, mode: 0o700 });

      if (spec.skipCreate !== true) {
        const createArgv = buildAvdManagerCreateArgv(spec, avdName, avdmanagerBin);
        const env = { ANDROID_AVD_HOME: avdHome };
        const r = await this.exec(createArgv, { timeoutMs: 60_000, input: 'no\n', env });
        if (r.exitCode !== 0) {
          const alreadyExists = /already exists|exists/i.test(r.stderr);
          const ownedExisting = alreadyExists && this.isOwnedDeviceInDb(serial, avdName);
          if (!ownedExisting) {
            throw new Error(`avdmanager create avd failed for ${avdName} (exit ${r.exitCode}): ${r.stderr.slice(0, 300)}`);
          }
        }
      }

      const record: AndroidProvisionedAvd = {
        deviceId: 'avd_dev_' + avdName.replace(/[^A-Za-z0-9_-]/g, ''),
        avdName,
        serial,
        port,
        avdDir,
        avdHome,
      };
      this.records.set(avdName, { ...record, pid: null, running: false });
      this.registerAvdDevice(record, pool);
      out.push(record);
    }
    return out;
  }

  private isOwnedDeviceInDb(serial: string, avdName: string): boolean {
    if (!this.deps.db) return false;
    try {
      const r = this.deps.db.prepare('SELECT owned_by_workbench FROM devices WHERE native_id = ? OR name = ?').get(serial, avdName) as { owned_by_workbench: number } | undefined;
      return Boolean(r && Number(r.owned_by_workbench) === 1);
    } catch {
      return false;
    }
  }

  private registerAvdDevice(rec: AndroidProvisionedAvd, pool: string, state: 'clean' | 'offline' | 'dirty' = 'offline'): void {
    if (!this.deps.db) return;
    const repo = new DeviceRepo(this.deps.db);
    const target: DeviceTarget = {
      id: rec.deviceId,
      platform: 'android',
      kind: 'emulator',
      nativeId: rec.serial,
      name: rec.avdName,
      osVersion: '',
      runtimeOrImage: 'android-avd',
      modelIdentifier: '',
      ownedByWorkbench: true,
      poolId: pool,
      hostRunnerId: 'local',
      capabilities: computeDeviceCapabilities('android', 'emulator'),
      labels: {
        avdName: rec.avdName,
        port: String(rec.port),
        avdDir: rec.avdDir,
        avdHome: rec.avdHome,
      },
      state,
    };
    repo.upsertInventory([target]);
  }

  async startAvd(opts: StartAvdOptions): Promise<StartedAvdHandle> {
    const spec = opts.avdSpec ?? {};
    let record = opts.record;
    if (!record) {
      const pool = poolLabelOf(spec);
      const found = [...this.records.values()].find((r) =>
        (opts.avdName && r.avdName === opts.avdName) || (opts.port !== undefined && r.port === opts.port),
      );
      if (found) {
        record = { deviceId: found.deviceId, avdName: found.avdName, serial: found.serial, port: found.port, avdDir: found.avdDir, avdHome: found.avdHome };
      } else {
        const avdName = opts.avdName ?? (opts.port !== undefined ? findAvdNameByPort(this.records, opts.port) : undefined);
        if (!avdName) throw new Error('startAvd requires record or avdName/port of a provisioned AVD');
        record = { avdName, port: opts.port ?? 0, serial: '', avdDir: '', avdHome: '', deviceId: '' };
        const idxMatch = /_(\d+)$/.exec(avdName);
        const idx = idxMatch ? Number(idxMatch[1]) : 0;
        record.port = opts.port ?? portForIndex({ ...spec, poolName: pool }, idx);
        record.serial = `emulator-${record.port}`;
        record.avdHome = path.join(this.avdRootFor(spec), avdName + '-home');
        record.avdDir = path.join(record.avdHome, `${avdName}.avd`);
        record.deviceId = 'avd_dev_' + avdName.replace(/[^A-Za-z0-9_-]/g, '');
        this.records.set(avdName, { ...record, pid: null, running: false });
      }
    }

    assertSafeAndroidSerial(record.serial);
    const port = validateConsolePort(record.port);
    if (this.usedPorts.has(port) || this.usedSerials.has(record.serial)) {
      throw new Error(`Port/serial already allocated by running AVD: port ${port} serial ${record.serial}`);
    }

    this.usedPorts.add(port);
    this.usedSerials.add(record.serial);

    const argv = buildEmulatorLaunchArgv(spec, record.avdName, port, { ...(opts.noWindow !== undefined ? { noWindow: opts.noWindow } : {}), ...(opts.snapshotName !== undefined ? { snapshotName: opts.snapshotName } : {}) });
    const env = {
      ...opts.env,
      ANDROID_AVD_HOME: record.avdHome,
    };
    const cwd = opts.cwd ?? record.avdHome;

    let child: ChildProcess;
    try {
      child = this.spawnChild(argv, { env, cwd });
    } catch (e) {
      this.usedPorts.delete(port);
      this.usedSerials.delete(record.serial);
      throw e;
    }

    const pid = child.pid ?? -1;
    const now = this.clock.now();
    const token = this.deps.readStartToken ? this.deps.readStartToken(pid) : null;
    const processStartToken = token ?? `${pid}:${now}`;
    const recordId = `mp_avd_${record.avdName}_${pid}`;

    const stored = this.records.get(record.avdName);
    if (stored) {
      stored.pid = pid > 0 ? pid : null;
      stored.running = true;
    }
    if (pid > 0) this.childrenByAvd.set(record.avdName, child);

    const mpRecord: ManagedProcessSpawnRecord = {
      id: recordId,
      pid,
      pgid: pid,
      processStartToken,
      kind: 'android-emulator',
      cwd,
      argv: [...argv],
      startedAt: now,
    };
    this.persistManagedProcessStart(mpRecord);
    this.deps.onManagedProcess?.(mpRecord);

    let released = false;
    const onExit = () => {
      if (released) return;
      released = true;
      // Only release port after emulator process has actually exited.
      this.usedPorts.delete(port);
      this.usedSerials.delete(record!.serial);
      const recState = this.records.get(record!.avdName);
      if (recState) {
        recState.running = false;
        recState.pid = null;
      }
      this.childrenByAvd.delete(record!.avdName);
      this.persistManagedProcessExit(recordId, this.clock.now());
    };
    child.once('exit', onExit);
    child.once('close', onExit);
    child.once('error', onExit);

    return {
      record: { ...record, pid: pid > 0 ? pid : null },
      child,
      argv,
    };
  }

  private persistManagedProcessStart(rec: ManagedProcessSpawnRecord): void {
    if (!this.deps.db) return;
    this.deps.db.prepare(
      `INSERT OR REPLACE INTO managed_processes (id, pid, pgid, process_start_token, kind, cwd, argv_json, status, created_at)
       VALUES (?,?,?,?,?,?,?, 'running', ?)`,
    ).run(rec.id, rec.pid, rec.pgid, rec.processStartToken, rec.kind, rec.cwd, JSON.stringify(rec.argv), rec.startedAt);
  }

  private persistManagedProcessExit(id: string, endedAt: number): void {
    if (!this.deps.db) return;
    try {
      this.deps.db.prepare("UPDATE managed_processes SET status = 'exited', ended_at = ? WHERE id = ?").run(endedAt, id);
    } catch { /* table absent in memory-only tests */ }
  }

  async startAndWaitForBoot(opts: { avdSpec?: AndroidAvdPoolSpec; record?: AndroidProvisionedAvd; avdName?: string; port?: number }): Promise<{ ok: boolean; serial: string; booted: boolean; timedOut: boolean; quarantined: boolean }> {
    const handle = await this.startAvd({ ...(opts.avdSpec ? { avdSpec: opts.avdSpec } : {}), ...(opts.record ? { record: opts.record } : {}), ...(opts.avdName ? { avdName: opts.avdName } : {}), ...(opts.port !== undefined ? { port: opts.port } : {}) });
    const spec = opts.avdSpec ?? {};
    const boot = await this.waitForBoot({ serial: handle.record.serial, spec });
    return boot;
  }

  async waitForBoot(opts: { serial: string; spec?: AndroidAvdPoolSpec; timeoutMs?: number; pollIntervalMs?: number }): Promise<{ ok: boolean; serial: string; booted: boolean; timedOut: boolean; quarantined: boolean }> {
    const serial = assertSafeAndroidSerial(opts.serial);
    const spec = opts.spec ?? {};
    const adbBin = (spec as { adbPath?: string }).adbPath ?? 'adb';
    const timeoutMs = opts.timeoutMs ?? spec.bootTimeoutMs ?? 120_000;
    const pollMs = Math.max(10, opts.pollIntervalMs ?? spec.bootPollIntervalMs ?? 1000);
    const start = this.clock.now();

    const wf = await this.exec([adbBin, '-s', serial, 'wait-for-device'], { timeoutMs: Math.min(timeoutMs, 60_000) });
    if (wf.exitCode === 0) {
      while (this.clock.now() - start < timeoutMs) {
        const prop = await this.exec([adbBin, '-s', serial, 'shell', 'getprop', 'sys.boot_completed'], { timeoutMs: Math.min(pollMs * 3, 15_000) });
        if (prop.exitCode === 0 && prop.stdout.trim() === '1') {
          if (this.deps.db) {
            this.deps.db.prepare("UPDATE devices SET state = 'clean', updated_at = ? WHERE native_id = ?").run(this.clock.now(), serial);
          }
          return { ok: true, serial, booted: true, timedOut: false, quarantined: false };
        }
        await this.sleepFn(pollMs);
      }
    }

    // Boot timeout: mark quarantine so device never enters available pool; do NOT release port while process still runs.
    const reason = `emulator boot timeout after ${timeoutMs}ms for ${serial}`;
    if (this.deps.broker) {
      this.deps.broker.quarantine(serial, reason);
    }
    if (this.deps.db) {
      this.deps.db.prepare("UPDATE devices SET state = 'quarantined', updated_at = ? WHERE native_id = ?").run(this.clock.now(), serial);
    }
    return { ok: false, serial, booted: false, timedOut: true, quarantined: true };
  }

  getAllocatedPorts(): number[] {
    return [...this.usedPorts].sort((a, b) => a - b);
  }

  async stopAvd(avdName: string, graceMs = 2000): Promise<void> {
    const child = this.childrenByAvd.get(avdName);
    if (!child || child.exitCode !== null) return;
    await new Promise<void>((resolve) => {
      const t = setTimeout(() => {
        try { child.kill('SIGKILL'); } catch { /* gone */ }
        resolve();
      }, graceMs);
      child.once('exit', () => { clearTimeout(t); resolve(); });
      try { child.kill('SIGTERM'); } catch { clearTimeout(t); resolve(); }
    });
  }
}

function findAvdNameByPort(map: Map<string, { port: number }>, port: number): string | undefined {
  for (const [k, v] of map) if (v.port === port) return k;
  return undefined;
}

function DeviceRepoTargetFromRecord(rec: AndroidProvisionedAvd & { pid: number | null; running: boolean }): DeviceTarget {
  return {
    id: rec.deviceId,
    platform: 'android',
    kind: 'emulator',
    nativeId: rec.serial,
    name: rec.avdName,
    osVersion: '',
    runtimeOrImage: 'android-avd',
    modelIdentifier: '',
    ownedByWorkbench: true,
    poolId: 'default',
    hostRunnerId: 'local',
    capabilities: computeDeviceCapabilities('android', 'emulator'),
    labels: {},
    state: 'clean',
  };
}
