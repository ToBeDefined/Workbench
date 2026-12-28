import { spawn, type ChildProcess, type SpawnOptions } from 'node:child_process';

export interface SpawnGroupRequest {
  argv: string[];
  cwd: string;
  env: Record<string, string>;
  stdio?: SpawnOptions['stdio'];
}

export function spawnDetachedGroup(req: SpawnGroupRequest): ChildProcess {
  if (!req.argv || req.argv.length === 0 || !req.argv[0]) {
    throw new Error('spawnDetachedGroup requires non-empty argv');
  }
  return spawn(req.argv[0], req.argv.slice(1), {
    cwd: req.cwd,
    env: req.env,
    shell: false,
    detached: process.platform !== 'win32',
    stdio: req.stdio ?? ['ignore', 'pipe', 'pipe'],
    windowsHide: true,
  });
}

export function isPidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 1) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    const code = (e as NodeJS.ErrnoException).code;
    return code === 'EPERM';
  }
}

export function signalGroupSafely(pgid: number, signal: NodeJS.Signals): boolean {
  if (!Number.isInteger(pgid) || pgid <= 1 || pgid === process.pid) return false;
  try {
    process.kill(-Math.abs(pgid), signal);
    return true;
  } catch (e) {
    const code = (e as NodeJS.ErrnoException).code;
    if (code === 'ESRCH') return false;
    if (code === 'EPERM') return false;
    return false;
  }
}

export function isGroupAlive(pgid: number): boolean {
  if (!Number.isInteger(pgid) || pgid <= 1 || pgid === process.pid) return false;
  try {
    process.kill(-Math.abs(pgid), 0);
    return true;
  } catch (e) {
    return (e as NodeJS.ErrnoException).code === 'EPERM';
  }
}

export function sleepUnref(ms: number): Promise<void> {
  return new Promise<void>((resolve) => {
    const t = setTimeout(resolve, ms);
    t.unref?.();
  });
}

export interface TerminateGroupResult {
  escalatedToSigkill: boolean;
  childExited: boolean;
}

export function terminateChildProcessGroup(
  child: ChildProcess,
  graceMs: number,
  onSignal?: (sig: NodeJS.Signals) => void
): Promise<TerminateGroupResult> {
  const pid = child.pid ?? -1;
  const pgid = pid;

  return new Promise<TerminateGroupResult>((resolve) => {
    if (child.exitCode !== null || child.signalCode !== null) {
      resolve({ escalatedToSigkill: false, childExited: true });
      return;
    }

    let finished = false;
    let escalated = false;
    let timer: NodeJS.Timeout | null = null;

    const done = () => {
      if (finished) return;
      finished = true;
      if (timer) clearTimeout(timer);
      resolve({ escalatedToSigkill: escalated, childExited: true });
    };

    child.once('exit', () => {
      // Give SIGKILL follow-through a moment if group still alive after child exit
      if (timer) clearTimeout(timer);
      const t1 = setTimeout(() => {
        if (!isGroupAlive(pgid)) {
          done();
        } else if (!escalated) {
          escalated = true;
          signalGroupSafely(pgid, 'SIGKILL');
          const t2 = setTimeout(done, 500);
          t2.unref?.();
          timer = t2;
        } else {
          done();
        }
      }, 50);
      t1.unref?.();
      timer = t1;
    });

    signalGroupSafely(pgid, 'SIGTERM');
    onSignal?.('SIGTERM');
    if (child.exitCode === null && child.signalCode === null) {
      try {
        child.kill('SIGTERM');
      } catch {}
    }

    timer = setTimeout(() => {
      escalated = true;
      signalGroupSafely(pgid, 'SIGKILL');
      onSignal?.('SIGKILL');
      if (child.exitCode === null && child.signalCode === null) {
        try {
          child.kill('SIGKILL');
        } catch {}
      }
      const hardStop = setTimeout(done, 2000);
      hardStop.unref?.();
    }, graceMs);
    timer.unref?.();
  });
}

export async function waitForGroupGone(pgid: number, timeoutMs = 2000): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (!isGroupAlive(pgid)) return true;
    await sleepUnref(25);
  }
  return !isGroupAlive(pgid);
}
