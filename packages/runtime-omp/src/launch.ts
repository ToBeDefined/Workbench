import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, execFile, type ChildProcess, type SpawnOptions } from 'node:child_process';
import { isUuid } from '@wb/contracts/ids';
import { resolveSpawnCommand } from '@wb/runtime-core/instance-config';
import { OmpRpcError } from './errors.js';

export const DEFAULT_TERN_MANAGED_OMP_REL = path.join('Library', 'Application Support', 'Tern', 'omp', 'bin', 'omp');

export interface ResolveOmpBinaryOptions {
  explicitPath?: string;
  ternManagedPath?: string;
  pathEnv?: string;
  homeDir?: string;
}

function isExecutableFile(p: string): boolean {
  try {
    const st = fs.statSync(p);
    if (!st.isFile()) return false;
    fs.accessSync(p, fs.constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

export function resolveTernManagedOmpPath(homeDir = os.homedir()): string {
  return path.join(homeDir, DEFAULT_TERN_MANAGED_OMP_REL);
}

export function findOmpBinaryOnPath(pathEnv = process.env.PATH || ''): string | undefined {
  for (const dir of pathEnv.split(path.delimiter).filter(Boolean)) {
    const candidate = path.join(dir, process.platform === 'win32' ? 'omp.exe' : 'omp');
    if (isExecutableFile(candidate)) return candidate;
  }
  return undefined;
}

export function resolveOmpBinaryPath(options: ResolveOmpBinaryOptions = {}): string {
  if (options.explicitPath) {
    if (!options.explicitPath.includes('/') && !options.explicitPath.includes('\\')) {
      const found = findOmpBinaryOnPath(options.pathEnv);
      if (found) return found;
      throw new OmpRpcError({ domainCode: 'INFRA_ERROR', reasonCode: 'omp_binary_not_found', retryable: false, message: `Command "${options.explicitPath}" not found on PATH` });
    }
    const resolved = path.resolve(options.explicitPath);
    if (!isExecutableFile(resolved)) {
      throw new OmpRpcError({
        domainCode: 'INFRA_ERROR',
        reasonCode: 'omp_binary_not_found',
        retryable: false,
        message: `Explicit omp binary path is missing or not executable: ${resolved}`,
      });
    }
    return resolved;
  }
  const ternPath = options.ternManagedPath || resolveTernManagedOmpPath(options.homeDir);
  if (isExecutableFile(ternPath)) return ternPath;

  const onPath = findOmpBinaryOnPath(options.pathEnv);
  if (onPath) return onPath;

  throw new OmpRpcError({
    domainCode: 'INFRA_ERROR',
    reasonCode: 'omp_binary_not_found',
    retryable: false,
    message: `Could not resolve omp binary (checked Tern managed path ${ternPath} and PATH). Pass binaryPath explicitly.`,
  });
}

export interface BuildLaunchArgsInput {
  cwd: string;
  overlayPath: string;
  sessionDir?: string;
  model?: string;
  thinkingLevel?: string;
  systemPromptAppend?: string;
  resumeSessionId?: string;
  resumeSessionFile?: string;
  sessionId?: string;
  ephemeral?: boolean;
  additionalDirectories?: string[];
  maxCostUsd?: number;
  maxTime?: string;
  extraArgs?: string[];
}

export function buildLaunchArgs(input: BuildLaunchArgsInput): string[] {
  const args: string[] = ['--mode', 'rpc', '--cwd', input.cwd, '--config', input.overlayPath];

  const hasResumeFile = Boolean(input.resumeSessionFile);
  const hasResumeId = Boolean(input.resumeSessionId);
  if (hasResumeFile && hasResumeId) {
    throw new OmpRpcError({
      domainCode: 'INVALID_INPUT',
      reasonCode: 'conflicting_resume_selectors',
      retryable: false,
      message: 'resumeSessionId and resumeSessionFile are mutually exclusive for omp RPC launch',
    });
  }

  if (input.ephemeral && (hasResumeFile || hasResumeId)) {
    throw new OmpRpcError({
      domainCode: 'INVALID_INPUT',
      reasonCode: 'ephemeral_resume_conflict',
      retryable: false,
      message: 'Cannot combine ephemeral (--no-session) with resumeSessionId/resumeSessionFile',
    });
  }

  if (hasResumeFile) {
    args.push('--resume', input.resumeSessionFile!);
  } else if (hasResumeId) {
    const rid = input.resumeSessionId!;
    if (isUuid(rid)) args.push('--session-id', rid.toLowerCase());
    else args.push('--resume', rid);
  } else if (input.ephemeral) {
    args.push('--no-session');
  } else if (input.sessionId) {
    if (!isUuid(input.sessionId)) {
      throw new OmpRpcError({ domainCode: 'INVALID_INPUT', reasonCode: 'session_id_not_uuid', retryable: false, message: `--session-id requires a UUID, got ${input.sessionId}` });
    }
    args.push('--session-id', input.sessionId.toLowerCase());
  }

  if (input.sessionDir && !input.ephemeral) args.push('--session-dir', input.sessionDir);
  if (input.model) args.push('--model', input.model);
  if (input.thinkingLevel) args.push('--thinking', input.thinkingLevel);
  if (input.systemPromptAppend) args.push('--append-system-prompt', input.systemPromptAppend);
  for (const dir of input.additionalDirectories ?? []) args.push('--add-dir', dir);
  if (input.maxCostUsd !== undefined && Number.isFinite(input.maxCostUsd) && input.maxCostUsd > 0) {
    args.push('--max-cost', String(input.maxCostUsd));
  }
  if (input.maxTime) args.push('--max-time', input.maxTime);
  for (const extra of input.extraArgs ?? []) {
    if (extra === '--tools' || extra === '--no-tools') {
      throw new OmpRpcError({ domainCode: 'POLICY_DENIED', reasonCode: 'tools_flag_forbidden', retryable: false, message: 'OmpRpcDriver never passes --tools/--no-tools (would restrict native/host tool surface)' });
    }
    args.push(extra);
  }
  return args;
}

export function sanitizeOmpLaunchEnv(baseEnv: NodeJS.ProcessEnv, explicitEnv: Record<string, string> = {}): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(baseEnv)) {
    if (typeof v !== 'string') continue;
    if (k.startsWith('PI_') || k.startsWith('OMP_')) continue;
    out[k] = v;
  }
  for (const [k, v] of Object.entries(explicitEnv)) {
    if (typeof v === 'string') out[k] = v;
  }
  out.GIT_TERMINAL_PROMPT = '0';
  out.GIT_PAGER = 'cat';
  return out;
}

export interface SessionLeaseResult {
  held: string[];
  unknown: string[];
}

export type ExecFileLike = (
  file: string,
  args: readonly string[],
  options: { cwd?: string; env?: NodeJS.ProcessEnv; timeout?: number; encoding: 'utf8'; shell: false },
  callback: (error: (Error & { code?: number | string }) | null, stdout: string, stderr: string) => void,
) => unknown;

export async function querySessionLease(input: {
  ompPath: string;
  sessionId: string;
  cwd?: string;
  env?: NodeJS.ProcessEnv;
  execFileImpl?: ExecFileLike;
}): Promise<SessionLeaseResult> {
  const execImpl = input.execFileImpl ?? (execFile as unknown as ExecFileLike);
  return new Promise<SessionLeaseResult>((resolve, reject) => {
    execImpl(
      input.ompPath,
      ['session', 'lease', '--json', '--', input.sessionId],
      { ...(input.cwd ? { cwd: input.cwd } : {}), ...(input.env ? { env: input.env } : {}), timeout: 10_000, encoding: 'utf8', shell: false },
      (error, stdout) => {
        if (error) {
          reject(new OmpRpcError({
            domainCode: 'INFRA_ERROR',
            reasonCode: 'session_lease_check_failed',
            retryable: true,
            message: `omp session lease check failed for ${input.sessionId}: ${error.message}`,
            cause: error,
          }));
          return;
        }
        try {
          const parsed = JSON.parse(stdout) as { held?: unknown; unknown?: unknown };
          const held = Array.isArray(parsed.held) ? parsed.held.filter((x): x is string => typeof x === 'string') : [];
          const unknown = Array.isArray(parsed.unknown) ? parsed.unknown.filter((x): x is string => typeof x === 'string') : [];
          resolve({ held, unknown });
        } catch {
          reject(new OmpRpcError({
            domainCode: 'INFRA_ERROR',
            reasonCode: 'session_lease_invalid_output',
            retryable: true,
            message: `omp session lease --json returned non-JSON output: ${stdout.slice(0, 200)}`,
          }));
        }
      },
    );
  });
}

export async function assertSessionLeaseFree(input: {
  ompPath: string;
  sessionId: string;
  cwd?: string;
  env?: NodeJS.ProcessEnv;
  execFileImpl?: ExecFileLike;
}): Promise<void> {
  const lease = await querySessionLease(input);
  if (lease.held.length > 0) {
    throw new OmpRpcError({
      domainCode: 'SESSION_LEASED',
      reasonCode: 'session_lease_held',
      retryable: true,
      message: `omp session ${input.sessionId} is currently leased/owned by another running omp process (held=${lease.held.join(',')})`,
      details: { sessionId: input.sessionId, held: lease.held },
    });
  }
}

export interface OmpManagedProcess {
  child: ChildProcess;
  pid: number;
  pgid: number;
  stdout: NodeJS.ReadableStream;
  stderr: NodeJS.ReadableStream;
  stdin: NodeJS.WritableStream;
  exited: Promise<{ code: number | null; signal: NodeJS.Signals | null }>;
  terminate: (graceMs?: number) => Promise<{ code: number | null; signal: NodeJS.Signals | null }>;
}

export type SpawnProcessImpl = (program: string, args: readonly string[], options: SpawnOptions) => ChildProcess;

export function spawnOmpProcess(input: {
  program: string;
  args: string[];
  cwd: string;
  env: Record<string, string>;
  spawnImpl?: SpawnProcessImpl;
  platform?: NodeJS.Platform;
}): OmpManagedProcess {
  const spawnFn = input.spawnImpl ?? (spawn as unknown as SpawnProcessImpl);
  const platform = input.platform ?? process.platform;
  const resolved = resolveSpawnCommand({ program: input.program, args: input.args }, platform);
  const child = spawnFn(resolved.program, resolved.args, {
    cwd: input.cwd,
    env: input.env,
    shell: false,
    detached: platform !== 'win32',
    stdio: ['pipe', 'pipe', 'pipe'],
    windowsHide: true,
  });

  if (!child.stdout || !child.stderr || !child.stdin) {
    throw new OmpRpcError({ domainCode: 'INFRA_ERROR', reasonCode: 'omp_stdio_missing', retryable: false, message: 'spawned omp process does not expose piped stdio' });
  }

  const pid = child.pid ?? -1;
  const pgid = pid;
  let exitedFlag = false;
  const exited = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((resolve) => {
    child.once('exit', (code, signal) => {
      exitedFlag = true;
      resolve({ code, signal });
    });
    child.once('error', () => {
      exitedFlag = true;
      resolve({ code: null, signal: null });
    });
  });
  // Prevent unhandled errors on stdin EPIPE if child exits while we are writing.
  child.stdin.on('error', () => {});

  const signalGroup = (sig: NodeJS.Signals) => {
    try {
      if (platform !== 'win32' && pgid > 0) process.kill(-pgid, sig);
      else child.kill(sig);
    } catch {
      try { child.kill(sig); } catch {}
    }
  };

  return {
    child,
    pid,
    pgid,
    stdout: child.stdout,
    stderr: child.stderr,
    stdin: child.stdin,
    exited,
    terminate: async (graceMs = 2000) => {
      if (exitedFlag) return exited;
      signalGroup('SIGTERM');
      if (graceMs > 0) {
        await Promise.race([exited, new Promise<void>((r) => { const t = setTimeout(r, graceMs); t.unref?.(); })]);
      }
      if (!exitedFlag) signalGroup('SIGKILL');
      return exited;
    },
  };
}

export async function readOmpVersion(input: {
  ompPath: string;
  cwd?: string;
  execFileImpl?: ExecFileLike;
}): Promise<{ version: string; rawVersion: string }> {
  const execImpl = input.execFileImpl ?? (execFile as unknown as ExecFileLike);
  return new Promise((resolve, reject) => {
    execImpl(
      input.ompPath,
      ['--version'],
      { ...(input.cwd ? { cwd: input.cwd } : {}), timeout: 10_000, encoding: 'utf8', shell: false },
      (error, stdout, stderr) => {
        if (error) {
          reject(new OmpRpcError({ domainCode: 'INFRA_ERROR', reasonCode: 'omp_version_probe_failed', retryable: true, message: `omp --version failed: ${stderr || error.message}` }));
          return;
        }
        const rawVersion = stdout.trim().split('\n')[0] || '';
        const version = rawVersion.replace(/^omp\//, '');
        resolve({ version, rawVersion });
      },
    );
  });
}
