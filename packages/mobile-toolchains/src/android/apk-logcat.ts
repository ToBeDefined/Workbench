import { spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import { execFile } from 'node:child_process';
import { MobileToolchainError, TOOLCHAIN_ERROR_CODES } from '../errors.js';

export function assertSafeSerial(serial: string): string {
  if (typeof serial !== 'string' || !/^[A-Za-z0-9_.:-]{1,128}$/.test(serial)) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.ADB_SERIAL_REQUIRED, 'adb serial is required and must be a safe identifier (adb -s <serial>)');
  }
  return serial;
}

export function buildAdbArgv(adbPath: string, serial: string, subArgs: string[]): string[] {
  const bin = adbPath && adbPath.trim() !== '' ? adbPath : 'adb';
  const s = assertSafeSerial(serial);
  return [bin, '-s', s, ...subArgs];
}

export function buildAdbInstallArgv(opts: { adbPath?: string; serial: string; apkPath: string; reinstall?: boolean }): string[] {
  if (!opts.apkPath || typeof opts.apkPath !== 'string') throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'apkPath required');
  return buildAdbArgv(opts.adbPath ?? 'adb', opts.serial, ['install', ...(opts.reinstall !== false ? ['-r'] : []), opts.apkPath]);
}

export function buildAdbLogcatArgv(opts: { adbPath?: string; serial: string; pid?: number | string | null }): string[] {
  return buildAdbArgv(opts.adbPath ?? 'adb', opts.serial, [
    'logcat',
    '-v',
    'threadtime',
    ...(opts.pid !== undefined && opts.pid !== null && String(opts.pid) !== '' ? [`--pid=${String(opts.pid)}`] : []),
  ]);
}

export function buildPidofArgv(opts: { adbPath?: string; serial: string; packageName: string }): string[] {
  if (!opts.packageName || !/^[A-Za-z0-9_.]+$/.test(opts.packageName)) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, `invalid Android packageName: ${JSON.stringify(opts.packageName)}`);
  }
  return buildAdbArgv(opts.adbPath ?? 'adb', opts.serial, ['shell', 'pidof', opts.packageName]);
}

export interface ApkBadgingInfo {
  packageName: string | null;
  versionCode: string | null;
  versionName: string | null;
  sdkVersion: string | null;
  targetSdkVersion: string | null;
  launchableActivity: string | null;
}

export function parseApkBadging(text: string): ApkBadgingInfo {
  const pick = (re: RegExp): string | null => {
    const m = re.exec(text);
    return m ? m[1] : null;
  };
  const pkgLine = text.split(/\r?\n/).find((l) => l.startsWith('package:')) ?? '';
  const pkgName = (field: string): string | null => {
    const r = new RegExp(`${field}=['"]([^'"]+)['"]`).exec(pkgLine);
    return r ? r[1] : null;
  };
  return {
    packageName: pkgName('name'),
    versionCode: pkgName('versionCode'),
    versionName: pkgName('versionName'),
    sdkVersion: pick(/sdkVersion:\s*['"]([^'"]+)['"]/),
    targetSdkVersion: pick(/targetSdkVersion:\s*['"]([^'"]+)['"]/),
    launchableActivity: pick(/launchable-activity:\s*name=['"]([^'"]+)['"]/),
  };
}

export interface LogcatCrashSegment {
  kind: 'fatal_exception' | 'anr' | 'crash';
  startLine: number;
  endLine: number;
  packageName?: string | undefined;
  exceptionType?: string | undefined;
  text: string;
}

function isContinuationLine(line: string): boolean {
  if (line.trim() === '') return false;
  if (/FATAL EXCEPTION\b/.test(line)) return false;
  if (/ANR in\s/.test(line)) return false;
  if (line.includes('AndroidRuntime:') || line.includes('AndroidRuntime\t')) return true;
  const t = line.trimStart();
  if (line.startsWith(' ') || line.startsWith('\t')) {
    return /^(?:at\s|Caused by:|Suppressed:|\.\.\.|java\.|kotlin\.|android\.|[A-Za-z_$][\w$]*(?:Exception|Error))/.test(t);
  }
  return false;
}

export function extractLogcatCrashSegments(input: string | readonly string[], opts: { maxSegments?: number; maxSegmentChars?: number } = {}): LogcatCrashSegment[] {
  const lines = typeof input === 'string' ? input.split(/\r?\n/) : [...input];
  const out: LogcatCrashSegment[] = [];
  const maxSegments = opts.maxSegments ?? 100;
  const maxChars = opts.maxSegmentChars ?? 32_768;

  let i = 0;
  while (i < lines.length && out.length < maxSegments) {
    const line = lines[i];
    if (/\bFATAL EXCEPTION\b/.test(line)) {
      const start = i;
      const buf = [line];
      let j = i + 1;
      while (j < lines.length && isContinuationLine(lines[j])) {
        buf.push(lines[j]);
        j += 1;
      }
      const joined = buf.join('\n');
      const procM = /Process:\s*([A-Za-z0-9_.]+)/.exec(joined);
      const excM = /([a-zA-Z_$][\w$]*(?:\.[a-zA-Z_$][\w$]*)+(?:Exception|Error|Throwable))\b/.exec(joined);
      out.push({
        kind: 'fatal_exception',
        startLine: start,
        endLine: j,
        ...(procM ? { packageName: procM[1] } : {}),
        ...(excM ? { exceptionType: excM[1] } : {}),
        text: joined.slice(0, maxChars),
      });
      i = j;
      continue;
    }
    if (/\bANR in\s+/.test(line) || /\bam_anr\b/.test(line)) {
      const start = i;
      const buf = [line];
      let j = i + 1;
      let count = 1;
      while (j < lines.length && count < 60) {
        const l = lines[j];
        if (/\bFATAL EXCEPTION\b/.test(l) || /\bANR in\s+/.test(l)) break;
        if (l.trim() === '' && count > 1) { j += 1; break; }
        buf.push(l);
        j += 1;
        count += 1;
      }
      const joined = buf.join('\n');
      const anrPkg = /\bANR in\s+([A-Za-z0-9_.]+)/.exec(joined);
      out.push({
        kind: 'anr',
        startLine: start,
        endLine: j,
        ...(anrPkg ? { packageName: anrPkg[1] } : {}),
        text: joined.slice(0, maxChars),
      });
      i = j;
      continue;
    }
    i += 1;
  }
  return out;
}

type SpawnFn = (argv: string[]) => ChildProcess;
type ExecFn = (argv: string[]) => Promise<{ exitCode: number; stdout: string; stderr: string }>;

export interface LogcatCollectorOptions {
  adbPath?: string;
  serial: string;
  packageName: string;
  durationMs?: number;
  pidPollIntervalMs?: number;
  maxLines?: number;
  spawnImpl?: SpawnFn;
  execImpl?: ExecFn;
}

export interface LogcatCollectResult {
  ok: boolean;
  serial: string;
  packageName: string;
  lastPid: number | null;
  pidChanges: number;
  lines: string[];
  logcatText: string;
  crashes: LogcatCrashSegment[];
  droppedLines: number;
}

function defaultExecImpl(): ExecFn {
  return (argv) =>
    new Promise((resolve) => {
      execFile(argv[0], argv.slice(1), { timeout: 10_000, maxBuffer: 4 * 1024 * 1024, shell: false }, (err, stdout, stderr) => {
        const rawCode = err ? (err as Error & { code?: unknown }).code : undefined;
        const exitCode = !err ? 0 : typeof rawCode === 'number' ? rawCode : 1;
        resolve({
          exitCode,
          stdout: String(stdout ?? ''),
          stderr: String(stderr ?? ''),
        });
      });
    });
}

function defaultSpawnImpl(): SpawnFn {
  return (argv) => spawn(argv[0], argv.slice(1), { stdio: ['ignore', 'pipe', 'pipe'], shell: false });
}

export interface LogcatCollectorHandle {
  readonly done: Promise<LogcatCollectResult>;
  readonly pid: number | null;
  stop(reason?: string): Promise<LogcatCollectResult>;
  currentPid(): number | null;
}

export function startLogcatCollector(opts: LogcatCollectorOptions): LogcatCollectorHandle {
  const adbPath = opts.adbPath ?? 'adb';
  const serial = assertSafeSerial(opts.serial);
  const packageName = opts.packageName;
  if (!packageName || !/^[A-Za-z0-9_.]+$/.test(packageName)) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, `invalid packageName for logcat collector: ${JSON.stringify(packageName)}`);
  }
  const durationMs = Math.max(50, opts.durationMs ?? 5000);
  const pollMs = Math.max(50, opts.pidPollIntervalMs ?? 500);
  const maxLines = Math.max(100, opts.maxLines ?? 20_000);

  const execImpl = opts.execImpl ?? defaultExecImpl();
  const spawnImpl = opts.spawnImpl ?? defaultSpawnImpl();

  const lines: string[] = [];
  let droppedLines = 0;
  let partial = '';
  let lastPid: number | null = null;
  let pidChanges = 0;
  let running = true;
  let generation = 0;
  let child: ChildProcess | null = null;
  let childKillTimer: NodeJS.Timeout | null = null;
  let durationTimer: NodeJS.Timeout | null = null;
  let watchTimer: NodeJS.Timeout | null = null;
  let restartTimer: NodeJS.Timeout | null = null;
  let resolveDone!: (r: LogcatCollectResult) => void;
  let finishStarted = false;
  const done = new Promise<LogcatCollectResult>((r) => { resolveDone = r; });

  const killCurrentChild = () => {
    const c = child;
    if (!c) return;
    child = null;
    try { c.kill('SIGTERM'); } catch { /* already exited */ }
    const t = setTimeout(() => {
      try { c.kill('SIGKILL'); } catch { /* already exited */ }
    }, 800);
    t.unref?.();
    childKillTimer = t;
  };

  const queryPid = async (): Promise<number | null> => {
    try {
      const argv = buildPidofArgv({ adbPath, serial, packageName });
      const r = await execImpl(argv);
      if (r.exitCode !== 0) return null;
      const m = /\b(\d+)\b/.exec(String(r.stdout || '').trim());
      return m ? Number(m[1]) : null;
    } catch {
      return null;
    }
  };

  const attachStream = (pidNum: number | null) => {
    if (!running) return;
    const myGen = ++generation;
    killCurrentChild();

    const argv = buildAdbLogcatArgv({ adbPath, serial, pid: pidNum });
    let proc: ChildProcess;
    try {
      proc = spawnImpl(argv);
    } catch {
      scheduleRestart(myGen);
      return;
    }
    child = proc;
    let closedFired = false;

    proc.stdout?.on('data', (chunk: Buffer | string) => {
      partial += Buffer.isBuffer(chunk) ? chunk.toString('utf8') : String(chunk);
      let idx = partial.indexOf('\n');
      while (idx >= 0) {
        const line = partial.slice(0, idx).replace(/\r$/, '');
        partial = partial.slice(idx + 1);
        lines.push(line);
        if (lines.length > maxLines) {
          lines.shift();
          droppedLines += 1;
        }
        idx = partial.indexOf('\n');
      }
      if (partial.length > 64 * 1024) {
        lines.push(partial.slice(0, 64 * 1024));
        partial = '';
        if (lines.length > maxLines) { lines.shift(); droppedLines += 1; }
      }
    });
    proc.stderr?.on('data', () => { /* drain stderr to prevent pipe backpressure */ });
    const onClosed = () => {
      if (closedFired) return;
      closedFired = true;
      if (running && myGen === generation) {
        scheduleRestart(myGen);
      }
    };
    proc.once('close', onClosed);
    proc.once('error', onClosed);
  };

  const scheduleRestart = (_gen: number) => {
    if (!running || restartTimer) return;
    restartTimer = setTimeout(() => {
      restartTimer = null;
      if (!running) return;
      void queryPid().then((p) => {
        if (running) attachStream(p);
      });
    }, 300);
    restartTimer.unref?.();
  };

  const finish = async (): Promise<LogcatCollectResult> => {
    if (finishStarted) return done;
    finishStarted = true;
    running = false;
    if (durationTimer) clearTimeout(durationTimer);
    if (watchTimer) clearInterval(watchTimer);
    if (restartTimer) clearTimeout(restartTimer);

    if (partial) {
      lines.push(partial);
      partial = '';
    }
    const c = child;
    if (c) {
      killCurrentChild();
      await new Promise<void>((resolve) => {
        const t = setTimeout(resolve, 600);
        c.once('close', () => { clearTimeout(t); resolve(); });
        c.once('exit', () => { clearTimeout(t); resolve(); });
      });
    }
    if (childKillTimer) clearTimeout(childKillTimer);

    const text = lines.join('\n');
    const boundedText = Buffer.byteLength(text, 'utf8') > 512 * 1024
      ? Buffer.from(text, 'utf8').subarray(-512 * 1024).toString('utf8')
      : text;

    const result: LogcatCollectResult = {
      ok: true,
      serial,
      packageName,
      lastPid,
      pidChanges,
      lines: [...lines],
      logcatText: boundedText,
      crashes: extractLogcatCrashSegments(lines),
      droppedLines,
    };
    resolveDone(result);
    return result;
  };

  void (async () => {
    lastPid = await queryPid();
    if (!running) return;
    attachStream(lastPid);
    watchTimer = setInterval(() => {
      if (!running) return;
      void queryPid().then((newPid) => {
        if (!running) return;
        if (newPid !== lastPid) {
          lastPid = newPid;
          pidChanges += 1;
          attachStream(newPid);
        }
      });
    }, pollMs);
    durationTimer = setTimeout(() => {
      void finish();
    }, durationMs);
  })();

  return {
    get pid(): number | null { return lastPid; },
    get done(): Promise<LogcatCollectResult> { return done; },
    stop: () => finish(),
    currentPid: () => lastPid,
  };
}
