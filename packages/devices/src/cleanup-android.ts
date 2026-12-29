import { execFile } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';

export type AndroidExecFn = (
  argv: string[],
  opts?: { timeoutMs?: number; input?: string; env?: Record<string, string> },
) => Promise<{ exitCode: number; stdout: string; stderr: string }> | { exitCode: number; stdout: string; stderr: string };

export function defaultAndroidExec(): AndroidExecFn {
  return (argv, opts) =>
    new Promise((resolve) => {
      const child = execFile(argv[0], argv.slice(1), {
        timeout: opts?.timeoutMs ?? 30_000,
        maxBuffer: 16 * 1024 * 1024,
        shell: false,
        env: opts?.env ? { ...process.env, ...opts.env } : process.env,
        windowsHide: true,
      }, (err, stdout, stderr) => {
        const rawCode = err ? (err as NodeJS.ErrnoException).code : undefined;
        resolve({
          exitCode: !err ? 0 : typeof rawCode === 'number' ? rawCode : 1,
          stdout: String(stdout ?? ''),
          stderr: String(stderr ?? ''),
        });
      });
      if (opts?.input !== undefined) {
        try { child.stdin?.end(opts.input); } catch { /* ignore */ }
      }
    });
}

export class AndroidCleanupSafetyError extends Error {
  readonly reasonCode: string;
  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'AndroidCleanupSafetyError';
    this.reasonCode = reasonCode;
  }
}

const PACKAGE_NAME_RE = /^[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z0-9_]+)*$/;
const SERIAL_RE = /^[A-Za-z0-9_.:-]{1,128}$/;

export function assertSafeAndroidSerial(serial: string): string {
  if (typeof serial !== 'string' || !SERIAL_RE.test(serial)) {
    throw new AndroidCleanupSafetyError('ADB_SERIAL_REQUIRED', `invalid Android serial (must be explicit non-empty safe serial): ${JSON.stringify(serial)}`);
  }
  return serial;
}

export function buildAndroidAdbArgv(adbPath: string, serial: string, subArgs: string[]): string[] {
  const s = assertSafeAndroidSerial(serial);
  return [adbPath || 'adb', '-s', s, ...subArgs];
}

export function assertSafePackageName(pkg: string): string {
  if (typeof pkg !== 'string' || pkg.length > 255 || !PACKAGE_NAME_RE.test(pkg)) {
    throw new AndroidCleanupSafetyError('INVALID_PACKAGE_NAME', `invalid Android package name (shell metacharacters rejected): ${JSON.stringify(pkg)}`);
  }
  return pkg;
}

export interface CleanupAndroidOptions {
  serial?: string;
  lease?: { nativeId?: string; deviceId?: string; serial?: string; leaseId?: string; lease_id?: string };
  deviceRow?: { id?: string; native_id?: string; name?: string; owned_by_workbench?: number | boolean; ownedByWorkbench?: boolean };
  mode?: 'L1' | 'L2';
  targetPackages?: string[];
  targetDebugPackages?: string[];
  packages?: string[];
  packageAllowlist?: string[];
  whitelist?: string[];
  allowedPackagePrefixes?: string[];
  ownedByWorkbench?: boolean;
  explicitAllowNonWb?: boolean;
  requireDebugSuffix?: boolean;
  snapshotName?: string;
  allowSnapshotRestore?: boolean;
  adbPath?: string;
  exec?: AndroidExecFn;
  db?: Pick<DatabaseSync, 'prepare'>;
  inputCheck?: boolean;
}

export interface CleanupAndroidResult {
  ok: boolean;
  serial: string;
  clearedPackages: string[];
  skippedPackages: string[];
  imeState: string | null;
  snapshotRestored: string | null;
}

export function verifyAndroidCleanupTarget(opts: CleanupAndroidOptions, pkg: string): { ok: true } {
  assertSafePackageName(pkg);
  const allow = opts.packageAllowlist ?? opts.whitelist;
  if (allow !== undefined) {
    if (!allow.includes(pkg)) {
      throw new AndroidCleanupSafetyError('PACKAGE_NOT_IN_ALLOWLIST', `package '${pkg}' is not in explicit packageAllowlist`);
    }
  }
  if (opts.allowedPackagePrefixes && opts.allowedPackagePrefixes.length > 0) {
    const anyPrefix = opts.allowedPackagePrefixes.some((p) => pkg.startsWith(p));
    if (!anyPrefix) throw new AndroidCleanupSafetyError('PACKAGE_PREFIX_FORBIDDEN', `package '${pkg}' does not match allowedPackagePrefixes`);
  }
  if (opts.requireDebugSuffix && !pkg.endsWith('.debug')) {
    throw new AndroidCleanupSafetyError('DEBUG_SUFFIX_REQUIRED', `package '${pkg}' lacks required debug suffix`);
  }

  const serial = resolveSerial(opts);
  if (opts.lease && (opts.lease.nativeId || opts.lease.serial)) {
    const leaseSerial = opts.lease.serial ?? opts.lease.nativeId;
    if (leaseSerial && leaseSerial.startsWith('emulator-') && leaseSerial !== serial) {
      throw new AndroidCleanupSafetyError('LEASE_SERIAL_MISMATCH', `lease serial ${leaseSerial} does not match target serial ${serial}`);
    }
  }
  return { ok: true };
}

function resolveSerial(opts: CleanupAndroidOptions): string {
  const serial = opts.serial ?? opts.lease?.serial ?? (opts.lease?.nativeId && opts.lease.nativeId.startsWith('emulator-') ? opts.lease.nativeId : undefined) ?? (opts.deviceRow?.native_id && opts.deviceRow.native_id.startsWith('emulator-') ? opts.deviceRow.native_id : undefined);
  if (!serial) throw new AndroidCleanupSafetyError('ADB_SERIAL_REQUIRED', 'explicit serial (e.g. emulator-5554) is required for Android cleanup');
  return assertSafeAndroidSerial(serial);
}

function resolveOwnership(opts: CleanupAndroidOptions): boolean {
  if (opts.ownedByWorkbench !== undefined) return opts.ownedByWorkbench === true;
  if (opts.deviceRow) {
    if (opts.deviceRow.ownedByWorkbench !== undefined) return opts.deviceRow.ownedByWorkbench === true;
    if (opts.deviceRow.owned_by_workbench !== undefined) return Number(opts.deviceRow.owned_by_workbench) === 1;
  }
  return false;
}

export async function cleanupAndroidDevice(opts: CleanupAndroidOptions): Promise<CleanupAndroidResult> {
  const exec = opts.exec ?? defaultAndroidExec();
  const adbPath = opts.adbPath ?? 'adb';
  const serial = resolveSerial(opts);
  const mode = opts.mode === 'L2' ? 'L2' : 'L1';
  const owned = resolveOwnership(opts);

  if (!owned && opts.explicitAllowNonWb !== true) {
    throw new AndroidCleanupSafetyError('NOT_WB_OWNED_WITHOUT_AUTH', `device serial ${serial} is not ownedByWorkbench; explicitAllowNonWb=true required for L1 clear`);
  }

  const requested = opts.targetPackages ?? opts.targetDebugPackages ?? opts.packages ?? [];
  const uniquePackages = [...new Set(requested)];
  for (const pkg of uniquePackages) verifyAndroidCleanupTarget(opts, pkg);

  const res: CleanupAndroidResult = {
    ok: true,
    serial,
    clearedPackages: [],
    skippedPackages: [],
    imeState: null,
    snapshotRestored: null,
  };

  for (const pkg of uniquePackages) {
    // Always build argv through buildAndroidAdbArgv so `-s <serial>` is guaranteed and argv is never a shell string.
    const r = await exec(buildAndroidAdbArgv(adbPath, serial, ['shell', 'pm', 'clear', pkg]), { timeoutMs: 30_000 });
    if (r.exitCode === 0) res.clearedPackages.push(pkg);
    else {
      res.skippedPackages.push(pkg);
      res.ok = false;
    }
  }

  if (opts.inputCheck !== false) {
    const ime = await exec(buildAndroidAdbArgv(adbPath, serial, ['shell', 'settings', 'get', 'secure', 'show_ime_with_hard_keyboard']), { timeoutMs: 10_000 });
    res.imeState = ime.exitCode === 0 ? ime.stdout.trim() : null;
  }

  if (mode === 'L2' && opts.snapshotName) {
    if (opts.allowSnapshotRestore !== true || !owned) {
      throw new AndroidCleanupSafetyError('SNAPSHOT_RESTORE_FORBIDDEN', 'snapshot restore requires ownedByWorkbench and explicit allowSnapshotRestore=true');
    }
    if (!/^[A-Za-z0-9_.-]{1,64}$/.test(opts.snapshotName)) {
      throw new AndroidCleanupSafetyError('INVALID_SNAPSHOT_NAME', 'invalid snapshotName');
    }
    const sr = await exec(buildAndroidAdbArgv(adbPath, serial, ['emu', 'snapshot', 'restore', opts.snapshotName]), { timeoutMs: 60_000 });
    if (sr.exitCode !== 0) res.ok = false;
    else res.snapshotRestored = opts.snapshotName;
  }

  return res;
}

export async function tryCleanupAndroidDevice(opts: CleanupAndroidOptions): Promise<CleanupAndroidResult & { error?: string }> {
  try {
    return await cleanupAndroidDevice(opts);
  } catch (e) {
    const serial = opts.serial ?? opts.lease?.nativeId ?? 'unknown';
    return {
      ok: false,
      serial,
      clearedPackages: [],
      skippedPackages: [],
      imeState: null,
      snapshotRestored: null,
      error: e instanceof Error ? e.message : String(e),
    };
  }
}
