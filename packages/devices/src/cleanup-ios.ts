import { execFile } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';

export type SimctlExecFn = (
  argv: string[],
  opts?: { timeoutMs?: number },
) => Promise<{ exitCode: number; stdout: string; stderr: string }> | { exitCode: number; stdout: string; stderr: string };

export interface IosDeviceRowLike {
  id?: string;
  native_id?: string;
  nativeId?: string;
  name: string;
  owned_by_workbench?: number | boolean;
  ownedByWorkbench?: boolean;
  state?: string;
  activeLeaseId?: string;
  activeFencingToken?: number;
  active_lease_id?: string;
  active_fencing_token?: number;
  [key: string]: unknown;
}

export interface LeaseLike {
  leaseId?: string;
  lease_id?: string;
  deviceId?: string;
  device_id?: string;
  nativeId?: string;
  fencingToken?: number;
  fencing_token?: number;
  status?: string;
  state?: string;
  [key: string]: unknown;
}

export class IosDeviceSafetyError extends Error {
  readonly reasonCode: string;
  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'IosDeviceSafetyError';
    this.reasonCode = reasonCode;
  }
}

function deviceIdOf(d: IosDeviceRowLike): string {
  return String(d.id ?? '');
}

function leaseIdOf(l: LeaseLike): string {
  return String(l.leaseId ?? l.lease_id ?? '');
}

function fencingOf(l: LeaseLike): number {
  const t = l.fencingToken ?? l.fencing_token;
  return typeof t === 'number' ? t : Number(t);
}

export function verifyWbDeviceForDestructiveAction(
  deviceRow: IosDeviceRowLike | null | undefined,
  lease: LeaseLike | null | undefined,
  ctx?: { activeLease?: LeaseLike | null; db?: Pick<DatabaseSync, 'prepare'> | null },
): { ok: true } {
  if (!deviceRow || typeof deviceRow !== 'object') {
    throw new IosDeviceSafetyError('DEVICE_ROW_MISSING', 'deviceRow is required before any destructive simulator action');
  }
  const owned = deviceRow.ownedByWorkbench !== undefined
    ? deviceRow.ownedByWorkbench === true
    : Number(deviceRow.owned_by_workbench) === 1;
  if (owned !== true) {
    throw new IosDeviceSafetyError('NOT_WB_OWNED', `device ${deviceIdOf(deviceRow) || deviceRow.name} is not ownedByWorkbench; destructive action forbidden`);
  }
  if (typeof deviceRow.name !== 'string' || !deviceRow.name.startsWith('WB-')) {
    throw new IosDeviceSafetyError('MISSING_WB_PREFIX', `device name '${deviceRow.name}' lacks required 'WB-' prefix`);
  }
  if (!lease || typeof lease !== 'object') {
    throw new IosDeviceSafetyError('LEASE_REQUIRED', 'an active matching lease is required for destructive simulator action');
  }

  const lid = leaseIdOf(lease);
  const ftoken = fencingOf(lease);
  const state = String(lease.status ?? lease.state ?? 'active');
  if (!lid || !Number.isFinite(ftoken) || ftoken <= 0) {
    throw new IosDeviceSafetyError('LEASE_ID_OR_TOKEN_INVALID', 'lease must carry non-empty leaseId and positive fencingToken');
  }
  if (state !== 'active') {
    throw new IosDeviceSafetyError('LEASE_NOT_ACTIVE', `lease ${lid} is in state '${state}', expected 'active'`);
  }

  const devId = deviceIdOf(deviceRow);
  const devNative = String(deviceRow.native_id ?? deviceRow.nativeId ?? '');
  const leaseDevId = String(lease.deviceId ?? lease.device_id ?? '');
  const leaseNative = String(lease.nativeId ?? '');
  const matchesDevice = leaseDevId !== ''
    ? (leaseDevId === devId || leaseDevId === devNative)
    : (leaseNative !== '' && leaseNative === devNative);
  if (!matchesDevice) {
    throw new IosDeviceSafetyError('LEASE_DEVICE_MISMATCH', `lease ${lid} belongs to device '${leaseDevId || leaseNative}', not '${devId || devNative}'`);
  }

  let activeRef: LeaseLike | null | undefined = ctx?.activeLease ?? undefined;
  if (!activeRef && ctx?.db && devId) {
    activeRef = ctx.db
      .prepare("SELECT lease_id, fencing_token, state, device_id FROM device_leases WHERE device_id = ? AND state IN ('active','releasing') LIMIT 1")
      .get(devId) as unknown as LeaseLike | undefined;
  }
  if (!activeRef && (deviceRow.activeLeaseId ?? deviceRow.active_lease_id) !== undefined) {
    activeRef = {
      leaseId: String(deviceRow.activeLeaseId ?? deviceRow.active_lease_id ?? ''),
      fencingToken: Number(deviceRow.activeFencingToken ?? deviceRow.active_fencing_token),
      status: 'active',
      deviceId: devId,
    };
  }

  if (activeRef) {
    const activeState = String(activeRef.status ?? activeRef.state ?? 'active');
    if (leaseIdOf(activeRef) !== lid || fencingOf(activeRef) !== ftoken || activeState !== 'active') {
      throw new IosDeviceSafetyError(
        'NOT_CURRENT_ACTIVE_LEASE',
        `provided lease ${lid} (token ${ftoken}) is not the current active lease for device ${devId}`,
      );
    }
  }

  return { ok: true };
}

export function defaultSimctlExec(): SimctlExecFn {
  return (argv, opts) =>
    new Promise((resolve) => {
      execFile(argv[0], argv.slice(1), {
        timeout: opts?.timeoutMs ?? 60_000,
        maxBuffer: 16 * 1024 * 1024,
        shell: false,
        windowsHide: true,
      }, (err, stdout, stderr) => {
        const rawCode = err ? (err as NodeJS.ErrnoException).code : undefined;
        resolve({
          exitCode: !err ? 0 : typeof rawCode === 'number' ? rawCode : 1,
          stdout: String(stdout ?? ''),
          stderr: String(stderr ?? ''),
        });
      });
    });
}

const DESTRUCTIVE_SIMCTL_SUBCOMMANDS = new Set(['erase', 'shutdown', 'delete']);

// Single choke point for all simctl erase/shutdown/delete calls: verification runs before argv is passed to exec.
async function execGuardedSimctlDestructive(
  exec: SimctlExecFn,
  deviceRow: IosDeviceRowLike,
  lease: LeaseLike,
  subcommand: 'erase' | 'shutdown' | 'delete',
  ctx: { activeLease?: LeaseLike | null; db?: Pick<DatabaseSync, 'prepare'> | null },
  extraArgs: string[] = [],
): Promise<{ exitCode: number; stdout: string; stderr: string }> {
  if (!DESTRUCTIVE_SIMCTL_SUBCOMMANDS.has(subcommand)) {
    throw new IosDeviceSafetyError('UNEXPECTED_SUBCOMMAND', `unexpected destructive subcommand ${subcommand}`);
  }
  verifyWbDeviceForDestructiveAction(deviceRow, lease, ctx);
  return exec(['xcrun', 'simctl', subcommand, String(deviceRow.native_id ?? deviceRow.nativeId ?? ''), ...extraArgs], { timeoutMs: 60_000 });
}

export function assertValidBundleId(bundleId: string): string {
  if (typeof bundleId !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9_.-]{0,253}$/.test(bundleId) || bundleId.includes('..')) {
    throw new IosDeviceSafetyError('INVALID_BUNDLE_ID', `invalid bundle identifier (shell metacharacters rejected): ${JSON.stringify(bundleId)}`);
  }
  return bundleId;
}

export interface CleanupIosOptions {
  lease: LeaseLike;
  mode: 'L1' | 'L2';
  targetBundleIds?: string[];
  deviceRow?: IosDeviceRowLike;
  activeLease?: LeaseLike | null;
  db?: Pick<DatabaseSync, 'prepare'>;
  exec?: SimctlExecFn;
  allowErase?: boolean;
  appInstallPath?: string;
  useBaguetteDefaults?: boolean;
  baguetteBin?: string;
  defaultsWrites?: Array<{ bundleId: string; key: string; value: unknown }>;
  allowNonWbTerminate?: boolean;
}

export interface CleanupIosResult {
  ok: boolean;
  mode: 'L1' | 'L2';
  deviceId: string;
  terminated: string[];
  uninstalled: string[];
  baguetteCleaned: string[];
  erased: boolean;
  shutdown: boolean;
  skippedReason?: string;
}

export async function cleanupIosDevice(opts: CleanupIosOptions): Promise<CleanupIosResult> {
  const exec = opts.exec ?? defaultSimctlExec();
  const mode = opts.mode === 'L2' ? 'L2' : 'L1';
  const bundleIds = (opts.targetBundleIds ?? []).map(assertValidBundleId);

  let deviceRow = opts.deviceRow;
  if (!deviceRow && opts.db) {
    const lid = leaseIdOf(opts.lease);
    deviceRow = opts.db
      .prepare('SELECT d.* FROM devices d JOIN device_leases dl ON dl.device_id = d.id WHERE dl.lease_id = ? LIMIT 1')
      .get(lid) as unknown as IosDeviceRowLike | undefined;
  }
  if (!deviceRow) {
    throw new IosDeviceSafetyError('DEVICE_ROW_MISSING', 'cannot resolve deviceRow for cleanup (pass deviceRow or db)');
  }
  const udid = String(deviceRow.native_id ?? deviceRow.nativeId ?? '');
  if (!udid) throw new IosDeviceSafetyError('DEVICE_UDID_MISSING', 'device native UDID is missing');

  const res: CleanupIosResult = {
    ok: true,
    mode,
    deviceId: String(deviceRow.id ?? udid),
    terminated: [],
    uninstalled: [],
    baguetteCleaned: [],
    erased: false,
    shutdown: false,
  };

  const owned = deviceRow.ownedByWorkbench !== undefined
    ? deviceRow.ownedByWorkbench === true
    : Number(deviceRow.owned_by_workbench) === 1;

  const ctx = { activeLease: opts.activeLease ?? null, db: opts.db ?? null };

  if (mode === 'L1') {
    for (const bundleId of bundleIds) {
      // L1 terminates only whitelisted targetBundleIds.
      const t = await exec(['xcrun', 'simctl', 'terminate', udid, bundleId], { timeoutMs: 30_000 });
      if (t.exitCode === 0) res.terminated.push(bundleId);
      else res.skippedReason = `terminate exit ${t.exitCode} for ${bundleId}`;

      if (opts.useBaguetteDefaults) {
        for (const w of opts.defaultsWrites ?? []) {
          if (w.bundleId !== bundleId) continue;
          const vType = typeof w.value === 'boolean' ? 'bool' : Number.isInteger(w.value) ? 'int' : typeof w.value === 'number' ? 'float' : 'string';
          const b = await exec([opts.baguetteBin ?? 'baguette', 'defaults', 'write', '--udid', udid, '--bundle-id', bundleId, '--key', w.key, '--type', vType, '--value', String(w.value)], { timeoutMs: 30_000 });
          if (b.exitCode === 0 && !res.baguetteCleaned.includes(bundleId)) res.baguetteCleaned.push(bundleId);
        }
      }
      if (owned) {
        // App data reset via uninstall only on WB-owned devices and strictly whitelisted bundleIds.
        const u = await exec(['xcrun', 'simctl', 'uninstall', udid, bundleId], { timeoutMs: 30_000 });
        if (u.exitCode === 0) {
          res.uninstalled.push(bundleId);
          if (opts.appInstallPath) await exec(['xcrun', 'simctl', 'install', udid, opts.appInstallPath], { timeoutMs: 120_000 });
        }
      }
    }
    return res;
  }

  // L2: destructive instance reset requires explicit erase permission, WB ownership, prefix and active lease.
  if (opts.allowErase !== true) {
    return { ...res, ok: false, skippedReason: 'erase_not_explicitly_allowed' };
  }
  // verifyWbDeviceForDestructiveAction runs before shutdown and before erase inside the guarded helper.
  const sd = await execGuardedSimctlDestructive(exec, deviceRow, opts.lease, 'shutdown', ctx);
  res.shutdown = true;
  if (sd.exitCode !== 0 && !/shutdown|not booted|current state/i.test(sd.stderr)) {
    res.skippedReason = `shutdown stderr: ${sd.stderr.slice(0, 200)}`;
  }
  const er = await execGuardedSimctlDestructive(exec, deviceRow, opts.lease, 'erase', ctx);
  res.erased = er.exitCode === 0;
  res.ok = er.exitCode === 0;
  if (!res.ok) res.skippedReason = `erase failed exit ${er.exitCode}: ${er.stderr.slice(0, 200)}`;
  return res;
}
