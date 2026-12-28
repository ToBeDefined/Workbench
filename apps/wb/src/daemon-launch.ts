import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawn as nodeSpawn, type ChildProcess } from 'node:child_process';
import { DaemonUnreachableError } from './cli-kit.js';
import { WbClient, resolveSocketPath, resolveWorkbenchHome } from './client.js';

export interface ConnectOrLaunchOptions {
  socketPath?: string;
  workbenchHome?: string;
  ompBinaryPath?: string;
  noSpawn?: boolean;
  healthTimeoutMs?: number;
  lockTimeoutMs?: number;
  env?: NodeJS.ProcessEnv;
  spawnImpl?: typeof nodeSpawn;
  workbenchdEntry?: string;
}

export interface ConnectOrLaunchResult {
  client: WbClient;
  health: Record<string, unknown>;
  spawned: boolean;
  socketPath: string;
}

function isPidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return (err as NodeJS.ErrnoException).code === 'EPERM';
  }
}

export function resolveWorkbenchdEntry(env: NodeJS.ProcessEnv = process.env, explicit?: string): string {
  if (explicit) return path.resolve(explicit);
  if (env.WB_WORKBENCHD_ENTRY) return path.resolve(env.WB_WORKBENCHD_ENTRY);
  return path.resolve(import.meta.dirname, '..', '..', 'workbenchd', 'src', 'main.ts');
}

export function resolveTsxLoaderSpecifier(): string {
  try {
    return import.meta.resolve('tsx');
  } catch {
    return path.resolve(import.meta.dirname, '..', '..', '..', 'node_modules', 'tsx', 'dist', 'loader.mjs');
  }
}

export async function tryConnectWithHealth(
  socketPath: string,
  timeoutMs = 600,
): Promise<{ client: WbClient; health: Record<string, unknown> } | null> {
  let client: WbClient | null = null;
  try {
    client = await WbClient.connect({
      socketPath,
      connectTimeoutMs: Math.min(1_500, Math.max(200, timeoutMs)),
      requestTimeoutMs: timeoutMs,
    });
    const health = await client.request<Record<string, unknown>>('system.health', {}, { timeoutMs });
    return { client, health };
  } catch {
    if (client) await client.close();
    return null;
  }
}

interface LockOwner {
  pid: number;
  token: string;
  createdAt: number;
}

function readLockOwner(lockDir: string): LockOwner | null {
  try {
    const raw = fs.readFileSync(path.join(lockDir, 'owner.json'), 'utf8');
    const parsed = JSON.parse(raw) as Partial<LockOwner>;
    if (typeof parsed.pid === 'number' && typeof parsed.token === 'string') return parsed as LockOwner;
    return null;
  } catch {
    return null;
  }
}

/**
 * Cross-process atomic directory mutex with owner-pid liveness check and atomic rename-based stale takeover.
 * Returns a release function that only removes the lock if this holder's token still owns it.
 */
export async function acquireSpawnLock(
  lockDir: string,
  opts: { timeoutMs?: number; staleMs?: number } = {},
): Promise<() => void> {
  const timeoutMs = opts.timeoutMs ?? 12_000;
  const staleMs = opts.staleMs ?? 30_000;
  const token = crypto.randomBytes(12).toString('hex');
  const t0 = Date.now();

  for (;;) {
    try {
      fs.mkdirSync(lockDir, { mode: 0o700 });
      try {
        fs.writeFileSync(
          path.join(lockDir, 'owner.json'),
          JSON.stringify({ pid: process.pid, token, createdAt: Date.now() } satisfies LockOwner),
          { mode: 0o600 },
        );
      } catch {}
      let released = false;
      return () => {
        if (released) return;
        released = true;
        const owner = readLockOwner(lockDir);
        if (owner && owner.token !== token) return;
        try { fs.rmSync(lockDir, { recursive: true, force: true }); } catch {}
      };
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== 'EEXIST') {
        throw new DaemonUnreachableError(`failed to create spawn lock ${lockDir}: ${(err as Error).message}`);
      }
    }

    let mtimeMs: number;
    try {
      mtimeMs = fs.statSync(lockDir).mtimeMs;
    } catch {
      continue;
    }
    const owner = readLockOwner(lockDir);
    const age = Date.now() - mtimeMs;
    const ownerDead = owner ? !isPidAlive(owner.pid) : false;
    const isStale =
      (ownerDead && age > 3_000) ||
      age > staleMs ||
      (!owner && age > 10_000);

    if (isStale) {
      const tomb = `${lockDir}.stale.${process.pid}.${crypto.randomBytes(4).toString('hex')}`;
      try {
        fs.renameSync(lockDir, tomb);
        try { fs.rmSync(tomb, { recursive: true, force: true }); } catch {}
      } catch {}
      continue;
    }

    if (Date.now() - t0 > timeoutMs) {
      // Degrade gracefully: caller will re-check daemon health (peer may already have finished spawning).
      return () => {};
    }
    await new Promise((r) => setTimeout(r, 30 + Math.floor(Math.random() * 30)));
  }
}

function readTail(filePath: string, maxBytes = 2_000): string {
  try {
    const buf = fs.readFileSync(filePath);
    return buf.subarray(Math.max(0, buf.length - maxBytes)).toString('utf8');
  } catch {
    return '';
  }
}

export async function connectOrLaunch(opts: ConnectOrLaunchOptions = {}): Promise<ConnectOrLaunchResult> {
  const env = opts.env ?? process.env;
  const pathOpts: { socketPath?: string; workbenchHome?: string; env: NodeJS.ProcessEnv } = { env };
  if (opts.socketPath) pathOpts.socketPath = opts.socketPath;
  if (opts.workbenchHome) pathOpts.workbenchHome = opts.workbenchHome;
  const socketPath = resolveSocketPath(pathOpts);
  const workbenchHome = resolveWorkbenchHome(pathOpts);

  const fast = await tryConnectWithHealth(socketPath, 800);
  if (fast) return { client: fast.client, health: fast.health, spawned: false, socketPath };

  if (opts.noSpawn) {
    throw new DaemonUnreachableError(`workbenchd is not reachable at ${socketPath} and --no-spawn was set`);
  }

  fs.mkdirSync(workbenchHome, { recursive: true, mode: 0o700 });
  try { fs.chmodSync(workbenchHome, 0o700); } catch {}
  fs.mkdirSync(path.dirname(socketPath), { recursive: true, mode: 0o700 });

  const lockDir = path.join(workbenchHome, 'spawn.lock.d');
  const releaseLock = await acquireSpawnLock(lockDir, {
    timeoutMs: opts.lockTimeoutMs ?? 12_000,
  });

  try {
    // Double-check after acquiring lock: another CLI may have just started the daemon.
    const afterLock = await tryConnectWithHealth(socketPath, 800);
    if (afterLock) return { client: afterLock.client, health: afterLock.health, spawned: false, socketPath };

    const entry = resolveWorkbenchdEntry(env, opts.workbenchdEntry);
    if (!fs.existsSync(entry)) {
      throw new DaemonUnreachableError(`workbenchd entry point not found at ${entry}`);
    }

    const logPath = path.join(workbenchHome, 'daemon.log');
    const fd = fs.openSync(logPath, 'a', 0o600);
    try { fs.chmodSync(logPath, 0o600); } catch {}

    const ompBinaryPath = opts.ompBinaryPath ?? env.WB_OMP_BINARY;
    const args = [
      '--conditions=source',
      '--import',
      resolveTsxLoaderSpecifier(),
      entry,
      '--home',
      workbenchHome,
      '--socket',
      socketPath,
    ];
    if (ompBinaryPath) args.push('--omp', ompBinaryPath);

    let child: ChildProcess;
    try {
      child = (opts.spawnImpl ?? nodeSpawn)(process.execPath, args, {
        detached: true,
        stdio: ['ignore', fd, fd],
        env: {
          ...process.env,
          ...env,
          WORKBENCH_HOME: workbenchHome,
          WORKBENCH_SOCKET_PATH: socketPath,
          ...(ompBinaryPath ? { WB_OMP_BINARY: ompBinaryPath } : {}),
        },
      });
    } finally {
      try { fs.closeSync(fd); } catch {}
    }

    let spawnError: Error | null = null;
    child.once('error', (err) => {
      spawnError = err;
    });
    child.unref();

    const healthTimeoutMs = opts.healthTimeoutMs ?? 10_000;
    const t0 = Date.now();
    while (Date.now() - t0 < healthTimeoutMs) {
      if (spawnError) {
        throw new DaemonUnreachableError(`failed to spawn workbenchd: ${(spawnError as Error).message}`);
      }
      if (child.exitCode !== null && child.exitCode !== 0) {
        throw new DaemonUnreachableError(
          `workbenchd exited early with code ${child.exitCode}; log tail: ${readTail(logPath).trim()}`,
        );
      }
      const attempt = await tryConnectWithHealth(socketPath, 800);
      if (attempt) {
        return { client: attempt.client, health: attempt.health, spawned: true, socketPath };
      }
      await new Promise((r) => setTimeout(r, 80));
    }

    // Timed out: try to clean up the child we spawned if still alive so we don't leave a broken daemon behind.
    if (child.exitCode === null && child.pid) {
      try { process.kill(child.pid, 'SIGTERM'); } catch {}
    }
    throw new DaemonUnreachableError(
      `workbenchd did not become healthy within ${healthTimeoutMs}ms at ${socketPath}; log tail: ${readTail(logPath).trim()}`,
    );
  } finally {
    releaseLock();
  }
}
