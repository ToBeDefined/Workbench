import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import {
  TernCliRunner,
  buildIsolatedTernEnv,
  defaultTernConfigDir,
  isSameOrChildPath,
} from './tern-cli.js';
import type { CliExecResult } from './tern-cli.js';

export interface FileFingerprint {
  exists: boolean;
  sha256: string | null;
  mtimeMs: number | null;
  size: number | null;
}

export interface DefaultTernSnapshot {
  settingsPath: string;
  configDir: string;
  settings: FileFingerprint;
  configDirMtimeMs: number | null;
}

export function defaultTernSettingsPath(): string {
  return path.join(defaultTernConfigDir(), 'settings.json');
}

export function fileFingerprint(filePath: string): FileFingerprint {
  try {
    if (!fs.existsSync(filePath)) return { exists: false, sha256: null, mtimeMs: null, size: null };
    const st = fs.statSync(filePath);
    const hash = crypto.createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');
    return { exists: true, sha256: hash, mtimeMs: st.mtimeMs, size: st.size };
  } catch {
    return { exists: false, sha256: null, mtimeMs: null, size: null };
  }
}

export function snapshotDefaultTern(): DefaultTernSnapshot {
  const configDir = defaultTernConfigDir();
  const settingsPath = defaultTernSettingsPath();
  let configDirMtimeMs: number | null = null;
  try {
    if (fs.existsSync(configDir)) configDirMtimeMs = fs.statSync(configDir).mtimeMs;
  } catch {
    configDirMtimeMs = null;
  }
  return { settingsPath, configDir, settings: fileFingerprint(settingsPath), configDirMtimeMs };
}

export function assertDefaultTernUnchanged(before: DefaultTernSnapshot): void {
  const after = snapshotDefaultTern();
  if (after.settings.sha256 !== before.settings.sha256 || after.settings.exists !== before.settings.exists || after.settings.mtimeMs !== before.settings.mtimeMs) {
    throw new Error(
      `Real default Tern settings.json changed during isolated test! path=${before.settingsPath} before=${JSON.stringify(before.settings)} after=${JSON.stringify(after.settings)}`
    );
  }
}

export function resolveDefaultTernBin(): string {
  const candidates = [
    process.env.WB_TERN_BIN,
    process.env.TERN_BIN,
    '/Applications/Tern.app/Contents/MacOS/tern',
  ].filter((x): x is string => typeof x === 'string' && x.length > 0);
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  return 'tern';
}

export interface StartIsolatedTernOptions {
  ternBin?: string;
  tmpRoot?: string;
  readyTimeoutMs?: number;
  keepAliveEvents?: boolean;
}

export interface IsolatedTernHarness {
  ternBin: string;
  rootDir: string;
  configDir: string;
  socketPath: string;
  daemonPid: number;
  leasePid: number | null;
  runner: TernCliRunner;
  beforeSnapshot: DefaultTernSnapshot;
  cli(args: string[]): Promise<CliExecResult>;
  newSessionWithCommand(opts: { name: string; cwd: string; argv: string[]; keepOpen?: boolean }): ReturnType<TernCliRunner['newSessionWithCommand']>;
  run(blockId: string | number, argv: string[]): ReturnType<TernCliRunner['run']>;
  sendText(blockId: string | number, text: string): Promise<void>;
  sendKeys(blockId: string | number, keys: string[] | string): Promise<void>;
  waitBlock(blockId: string | number, until: string, timeoutSec: number): ReturnType<TernCliRunner['waitBlock']>;
  captureSurfaces(blockId: string | number): Promise<string>;
  captureBlock(blockId: string | number): ReturnType<TernCliRunner['captureBlock']>;
  inspectJson(): Promise<unknown>;
  lsJson(): Promise<unknown>;
  assertIsolationClean(): void;
  stop(): Promise<void>;
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function terminateExactChild(child: ChildProcess, pid: number | undefined, timeoutMs: number): Promise<void> {
  if (pid === undefined || pid <= 0) return;
  const isExited = () => child.exitCode !== null || child.signalCode !== null;
  try {
    process.kill(pid, 0);
  } catch {
    return;
  }
  try {
    process.kill(pid, 'SIGTERM');
  } catch {
    return;
  }
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (isExited()) return;
    try {
      process.kill(pid, 0);
    } catch {
      return;
    }
    await delay(50);
  }
  try {
    process.kill(pid, 'SIGKILL');
  } catch {
    // already gone
  }
}

export async function startIsolatedTern(options: StartIsolatedTernOptions = {}): Promise<IsolatedTernHarness> {
  const ternBin = options.ternBin ?? resolveDefaultTernBin();
  const beforeSnapshot = snapshotDefaultTern();

  const ownsRoot = options.tmpRoot === undefined;
  let rootDir: string;
  if (options.tmpRoot !== undefined) {
    rootDir = path.resolve(options.tmpRoot);
    fs.mkdirSync(rootDir, { recursive: true, mode: 0o700 });
  } else {
    fs.mkdirSync('/tmp', { recursive: true, mode: 0o1777 });
    rootDir = fs.mkdtempSync(path.join('/tmp', 'wb-tst-'));
  }
  const configDir = path.join(rootDir, 'config');
  const workDir = path.join(rootDir, 'work');
  const xdgConfig = path.join(rootDir, 'xdg-config');
  const xdgState = path.join(rootDir, 'xdg-state');
  for (const d of [configDir, workDir, xdgConfig, xdgState]) {
    fs.mkdirSync(d, { recursive: true, mode: 0o700 });
  }
  const socketPath = path.join(rootDir, 'daemon.sock');

  const env = buildIsolatedTernEnv({
    configDir,
    socketPath,
    cwd: workDir,
    xdgConfigHome: xdgConfig,
    xdgStateHome: xdgState,
  });

  const runner = new TernCliRunner({
    ternBin,
    configDir,
    socketPath,
    cwd: workDir,
  });

  const outFd = fs.openSync(path.join(rootDir, 'daemon.stdout.log'), 'w', 0o600);
  const errFd = fs.openSync(path.join(rootDir, 'daemon.stderr.log'), 'w', 0o600);

  let daemonChild: ChildProcess;
  try {
    daemonChild = spawn(ternBin, ['daemon', '--socket', socketPath], {
      cwd: workDir,
      env,
      stdio: ['ignore', outFd, errFd],
      shell: false,
    });
  } finally {
    fs.closeSync(outFd);
    fs.closeSync(errFd);
  }

  const daemonPid = daemonChild.pid ?? -1;
  let daemonExited = false;
  daemonChild.once('exit', () => {
    daemonExited = true;
  });
  daemonChild.once('error', () => {
    daemonExited = true;
  });

  const cleanupSpawnFailure = async () => {
    await terminateExactChild(daemonChild, daemonPid, 1500);
    try {
      if (ownsRoot) {
        fs.rmSync(rootDir, { recursive: true, force: true });
      } else {
        for (const target of [socketPath, `${socketPath}.lock`, configDir, workDir, xdgConfig, xdgState]) {
          fs.rmSync(target, { recursive: true, force: true });
        }
      }
    } catch { /* best effort */ }
  };

  const readyTimeoutMs = options.readyTimeoutMs ?? 10_000;
  const deadline = Date.now() + readyTimeoutMs;
  let ready = false;
  let lastErr = '';
  while (Date.now() < deadline) {
    if (daemonExited || daemonChild.exitCode !== null) {
      let errTail = '';
      try {
        errTail = fs.readFileSync(path.join(rootDir, 'daemon.stderr.log'), 'utf8').slice(-2000);
      } catch {
        // ignore
      }
      await cleanupSpawnFailure();
      throw new Error(`Isolated tern daemon exited early before socket ready (code=${daemonChild.exitCode}). stderr=${errTail}`);
    }
    if (fs.existsSync(socketPath)) {
      try {
        const probe = await runner.lsJson();
        if (probe && typeof probe === 'object') {
          ready = true;
          break;
        }
      } catch (e) {
        lastErr = e instanceof Error ? e.message : String(e);
      }
    }
    await delay(60);
  }

  if (!ready) {
    await cleanupSpawnFailure();
    throw new Error(`Isolated tern daemon did not become ready within ${readyTimeoutMs}ms: ${lastErr}`);
  }

  let leaseChild: ChildProcess | null = null;
  if (options.keepAliveEvents !== false) {
    try {
      leaseChild = spawn(ternBin, ['events'], {
        cwd: workDir,
        env,
        stdio: 'ignore',
        shell: false,
      });
    } catch {
      leaseChild = null;
    }
  }

  let stopPromise: Promise<void> | null = null;

  const assertIsolationClean = () => {
    assertDefaultTernUnchanged(beforeSnapshot);
    if (isSameOrChildPath(configDir, beforeSnapshot.configDir)) {
      throw new Error('Isolation violation: harness configDir overlaps user default Tern config dir');
    }
  };

  const stop = (): Promise<void> => {
    if (stopPromise) return stopPromise;
    stopPromise = (async () => {
      if (leaseChild) {
        await terminateExactChild(leaseChild, leaseChild.pid, 1500);
        leaseChild = null;
      }
      try {
        await runner.cli(['daemon', 'stop']);
      } catch {
        // daemon may already be down; fall back to exact PID signal below
      }

      const stopDeadline = Date.now() + 4000;
      while (Date.now() < stopDeadline) {
        if (daemonExited || daemonChild.exitCode !== null || daemonChild.signalCode !== null) break;
        try {
          process.kill(daemonPid, 0);
        } catch {
          break;
        }
        await delay(50);
      }

      if (daemonPid > 0 && !daemonExited) {
        await terminateExactChild(daemonChild, daemonPid, 1500);
      }

      let isolationError: unknown;
      try {
        assertIsolationClean();
      } catch (e) {
        isolationError = e;
      }

      if (ownsRoot) {
        fs.rmSync(rootDir, { recursive: true, force: true });
      } else {
        for (const target of [
          socketPath,
          `${socketPath}.lock`,
          configDir,
          workDir,
          xdgConfig,
          xdgState,
          path.join(rootDir, 'daemon.stdout.log'),
          path.join(rootDir, 'daemon.stderr.log'),
        ]) {
          try { fs.rmSync(target, { recursive: true, force: true }); } catch { /* best effort */ }
        }
        try { fs.rmdirSync(rootDir); } catch { /* keep caller dir if non-empty */ }
      }
      if (isolationError) throw isolationError;
    })();
    return stopPromise;
  };

  return {
    ternBin,
    rootDir,
    configDir,
    socketPath,
    daemonPid,
    leasePid: leaseChild?.pid ?? null,
    runner,
    beforeSnapshot,
    cli: (args: string[]) => runner.cli(args),
    newSessionWithCommand: (opts) => runner.newSessionWithCommand(opts),
    run: (blockId, argv) => runner.run(blockId, argv),
    sendText: (blockId, text) => runner.sendText(blockId, text),
    sendKeys: (blockId, keys) => runner.sendKeys(blockId, keys),
    waitBlock: (blockId, until, timeoutSec) => runner.waitBlock(blockId, until, timeoutSec),
    captureSurfaces: (blockId) => runner.captureSurfaces(blockId),
    captureBlock: (blockId) => runner.captureBlock(blockId),
    inspectJson: () => runner.inspectJson(),
    lsJson: () => runner.lsJson(),
    assertIsolationClean,
    stop,
  };
}
