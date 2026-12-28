import { spawn } from 'node:child_process';
import { getDefaultGitLimiter, type GitLimiter, type GitPriority } from './limiter.js';

export interface GitRunOptions {
  cwd?: string;
  timeoutMs?: number;
  maxOutputBytes?: number;
  env?: Record<string, string>;
  stdin?: string | Buffer;
  limiter?: GitLimiter;
  priority?: GitPriority;
  allowNonZero?: boolean;
  disableHooks?: boolean;
}

export interface GitResult {
  stdout: string;
  stdoutBuffer: Buffer;
  stderr: string;
  exitCode: number;
}

export class GitCommandError extends Error {
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly exitCode: number | null;
  readonly signal: NodeJS.Signals | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly argv: string[];

  constructor(input: {
    message: string;
    domainCode?: string;
    reasonCode?: string;
    exitCode?: number | null;
    signal?: NodeJS.Signals | null;
    stdout?: string;
    stderr?: string;
    argv: string[];
  }) {
    super(input.message);
    this.name = 'GitCommandError';
    this.domainCode = input.domainCode ?? 'INFRA_ERROR';
    this.reasonCode = input.reasonCode ?? 'git_exit_nonzero';
    this.exitCode = input.exitCode ?? null;
    this.signal = input.signal ?? null;
    this.stdout = input.stdout ?? '';
    this.stderr = input.stderr ?? '';
    this.argv = [...input.argv];
  }
}

function signalChildGroup(child: { pid?: number | undefined; kill: (sig?: NodeJS.Signals | number) => boolean }): void {
  const pid = child.pid;
  try {
    if (pid && process.platform !== 'win32') process.kill(-pid, 'SIGKILL');
    else child.kill('SIGKILL');
  } catch {
    try { child.kill('SIGKILL'); } catch {}
  }
}

/**
 * Runs `git` with array argv (never shell strings), GIT_TERMINAL_PROMPT=0, GIT_PAGER=cat,
 * GIT_OPTIONAL_LOCKS=0 (never refreshes user .git/index stat cache), timeout + process-group kill,
 * output byte caps, and global GitLimiter throttling.
 */
export async function runGit(args: string[], options: GitRunOptions = {}): Promise<GitResult> {
  if (!Array.isArray(args) || args.length === 0) throw new Error('runGit requires non-empty argv array');
  for (const a of args) {
    if (typeof a !== 'string' || a.includes('\0')) throw new Error('git argv entries must be strings without NUL');
  }
  const limiter = options.limiter ?? getDefaultGitLimiter();
  const priority = options.priority ?? 'normal';
  return limiter.run(() => execGitOnce(args, options), priority);
}

function execGitOnce(args: string[], options: GitRunOptions): Promise<GitResult> {
  const timeoutMs = options.timeoutMs ?? 60_000;
  const maxOutputBytes = options.maxOutputBytes ?? 64 * 1024 * 1024;
  const fullArgs = [
    '-c', 'core.quotepath=false',
    ...(options.disableHooks !== false ? ['-c', 'core.hooksPath=/dev/null'] : []),
    ...args,
  ];

  return new Promise<GitResult>((resolve, reject) => {
    let child;
    try {
      child = spawn('git', fullArgs, {
        ...(options.cwd !== undefined ? { cwd: options.cwd } : {}),
        env: {
          ...process.env,
          GIT_TERMINAL_PROMPT: '0',
          GIT_PAGER: 'cat',
          GIT_OPTIONAL_LOCKS: '0',
          LC_ALL: 'C',
          ...(options.env),
        },
        shell: false,
        detached: process.platform !== 'win32',
        stdio: ['pipe', 'pipe', 'pipe'],
      });
    } catch (e) {
      reject(new GitCommandError({
        message: `Failed to spawn git: ${(e as Error).message}`,
        domainCode: 'INFRA_ERROR',
        reasonCode: 'git_spawn_failed',
        argv: ['git', ...fullArgs],
      }));
      return;
    }

    const outChunks: Buffer[] = [];
    const errChunks: Buffer[] = [];
    let outBytes = 0;
    let errBytes = 0;
    let settled = false;
    let failureKind: { domainCode: string; reasonCode: string; message: string } | null = null;

    const finishReject = (info: { domainCode: string; reasonCode: string; message: string }, exitCode: number | null, signal: NodeJS.Signals | null) => {
      const stdoutBuffer = Buffer.concat(outChunks);
      const stderr = Buffer.concat(errChunks).toString('utf8');
      reject(new GitCommandError({
        message: info.message,
        domainCode: info.domainCode,
        reasonCode: info.reasonCode,
        exitCode,
        signal,
        stdout: stdoutBuffer.toString('utf8'),
        stderr,
        argv: ['git', ...fullArgs],
      }));
    };

    const timer = setTimeout(() => {
      if (settled) return;
      failureKind = { domainCode: 'TIMEOUT', reasonCode: 'git_timeout', message: `git command timed out after ${timeoutMs}ms: git ${args.slice(0, 4).join(' ')}` };
      signalChildGroup(child);
    }, timeoutMs);
    timer.unref?.();

    child.stdout!.on('data', (d: Buffer) => {
      if (settled) return;
      outBytes += d.length;
      if (outBytes + errBytes > maxOutputBytes) {
        failureKind = { domainCode: 'FRAME_TOO_LARGE', reasonCode: 'git_output_limit_exceeded', message: `git output exceeded ${maxOutputBytes} bytes limit` };
        signalChildGroup(child);
        return;
      }
      outChunks.push(Buffer.from(d));
    });

    child.stderr!.on('data', (d: Buffer) => {
      if (settled) return;
      errBytes += d.length;
      if (outBytes + errBytes > maxOutputBytes) {
        failureKind = { domainCode: 'FRAME_TOO_LARGE', reasonCode: 'git_output_limit_exceeded', message: `git output exceeded ${maxOutputBytes} bytes limit` };
        signalChildGroup(child);
        return;
      }
      errChunks.push(Buffer.from(d));
    });

    child.on('error', (err) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      reject(new GitCommandError({
        message: `git spawn error: ${err.message}`,
        domainCode: 'INFRA_ERROR',
        reasonCode: 'git_spawn_error',
        exitCode: null,
        stdout: Buffer.concat(outChunks).toString('utf8'),
        stderr: err.message,
        argv: ['git', ...fullArgs],
      }));
    });

    child.on('close', (code, signal) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      const stdoutBuffer = Buffer.concat(outChunks);
      const stdout = stdoutBuffer.toString('utf8');
      const stderr = Buffer.concat(errChunks).toString('utf8');

      if (failureKind) {
        finishReject(failureKind, code, signal);
        return;
      }
      const exitCode = code ?? 1;
      if (exitCode !== 0 && !options.allowNonZero) {
        reject(new GitCommandError({
          message: `git exited with code ${exitCode}: ${stderr.slice(-400) || stdout.slice(-200)}`,
          domainCode: 'INFRA_ERROR',
          reasonCode: 'git_exit_nonzero',
          exitCode,
          signal,
          stdout,
          stderr,
          argv: ['git', ...fullArgs],
        }));
        return;
      }
      resolve({ stdout, stdoutBuffer, stderr, exitCode });
    });

    if (options.stdin !== undefined) {
      child.stdin!.on('error', () => {});
      child.stdin!.write(options.stdin);
    }
    child.stdin!.end();
  });
}

/** Resolves any committish/branch to a full commit SHA (40 hex), rejecting option-like refs starting with '-'. */
export async function resolveCommitSha(repoRoot: string, ref: string, opts: { limiter?: GitLimiter } = {}): Promise<string> {
  if (!ref || ref.startsWith('-')) {
    throw new GitCommandError({ message: `Invalid git ref (empty or starts with '-'): ${ref}`, reasonCode: 'invalid_git_ref', domainCode: 'INVALID_INPUT', argv: ['rev-parse'] });
  }
  const r = await runGit(['rev-parse', '--verify', `${ref}^{commit}`], {
    cwd: repoRoot,
    priority: 'high',
    ...(opts.limiter ? { limiter: opts.limiter } : {}),
  });
  const sha = r.stdout.trim();
  if (!/^[0-9a-f]{40}$/i.test(sha)) {
    throw new GitCommandError({ message: `Resolved ref "${ref}" to non-sha output: ${sha}`, reasonCode: 'invalid_sha_output', domainCode: 'INTERNAL_ERROR', argv: ['rev-parse'] });
  }
  return sha.toLowerCase();
}
