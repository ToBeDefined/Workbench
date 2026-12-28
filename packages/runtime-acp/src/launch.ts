import fs from 'node:fs';
import { spawn, type ChildProcess } from 'node:child_process';
import { buildChildEnv } from '@wb/runtime-core/supervisor';
import { AcpRuntimeError } from './errors.js';

export class StderrRingBuffer {
  private chunks: string[] = [];
  private bytes = 0;
  totalBytes = 0;
  readonly maxBytes: number;

  constructor(maxBytes = 64 * 1024) {
    this.maxBytes = maxBytes;
  }

  append(data: Buffer | string): void {
    const s = typeof data === 'string' ? data : data.toString('utf8');
    const b = Buffer.byteLength(s, 'utf8');
    this.chunks.push(s);
    this.bytes += b;
    this.totalBytes += b;
    while (this.bytes > this.maxBytes && this.chunks.length > 1) {
      const removed = this.chunks.shift()!;
      this.bytes -= Buffer.byteLength(removed, 'utf8');
    }
    if (this.bytes > this.maxBytes && this.chunks.length === 1) {
      const cur = this.chunks[0]!;
      this.chunks[0] = cur.slice(-this.maxBytes);
      this.bytes = Buffer.byteLength(this.chunks[0], 'utf8');
    }
  }

  text(): string {
    return this.chunks.join('');
  }
}

export interface AcpLaunchSpec {
  program: string;
  args?: string[];
  cwd: string;
  env?: Record<string, string>;
  scopeId?: string;
  maxStderrBytes?: number;
}

export interface AcpManagedProcess {
  child: ChildProcess;
  pid: number;
  pgid: number;
  exited: Promise<{ code: number | null; signal: NodeJS.Signals | null; error?: string }>;
  terminate(graceMs?: number): Promise<{ code: number | null; signal: NodeJS.Signals | null }>;
  stderrRing: StderrRingBuffer;
}

const livePgids = new Set<number>();
let exitHookInstalled = false;

function ensureExitHook(): void {
  if (exitHookInstalled) return;
  exitHookInstalled = true;
  process.once('exit', () => {
    for (const pgid of livePgids) {
      try { process.kill(-pgid, 'SIGKILL'); } catch {}
    }
  });
}

export function resolveAcpCommand(input: {
  program?: string | undefined;
  args?: string[] | undefined;
  command?: { program: string; args?: string[] } | undefined;
  instanceProgram?: string | undefined;
  instanceArgs?: string[] | undefined;
}): { program: string; args: string[] } {
  const program = input.command?.program ?? input.program ?? input.instanceProgram ?? '';
  const args = input.command?.args ?? input.args ?? input.instanceArgs ?? [];
  if (!program || typeof program !== 'string' || program.includes('\0')) {
    throw new AcpRuntimeError('ACP launch program must be a non-empty path without NUL bytes (set AcpV1DriverOptions.program or command)', {
      domainCode: 'INVALID_INPUT',
      reasonCode: 'missing_acp_program',
      rpcCode: -32602,
    });
  }
  if (!Array.isArray(args) || args.some((a) => typeof a !== 'string' || a.includes('\0'))) {
    throw new AcpRuntimeError('ACP launch args must be an array of strings without NUL bytes', {
      domainCode: 'INVALID_INPUT',
      reasonCode: 'invalid_acp_args',
      rpcCode: -32602,
    });
  }
  return { program, args: [...args] };
}

export function launchAcpProcess(spec: AcpLaunchSpec): AcpManagedProcess {
  if (!fs.existsSync(spec.cwd)) {
    throw new AcpRuntimeError(`ACP session cwd does not exist: ${spec.cwd}`, {
      domainCode: 'INVALID_INPUT',
      reasonCode: 'cwd_not_found',
      rpcCode: -32602,
    });
  }
  const env = buildChildEnv({ explicitEnv: { ...spec.env } });
  const child = spawn(spec.program, spec.args ?? [], {
    cwd: spec.cwd,
    env,
    shell: false,
    detached: process.platform !== 'win32',
    stdio: ['pipe', 'pipe', 'pipe'],
    windowsHide: true,
  });

  const pid = child.pid ?? -1;
  const pgid = pid;
  const stderrRing = new StderrRingBuffer(spec.maxStderrBytes ?? 64 * 1024);
  child.stderr?.on('data', (d: Buffer) => stderrRing.append(d));

  if (pid > 0) {
    livePgids.add(pgid);
    ensureExitHook();
  }

  let settled = false;
  let terminateStarted = false;
  let spawnedErr: string | undefined;

  const exited = new Promise<{ code: number | null; signal: NodeJS.Signals | null; error?: string }>((resolve) => {
    const done = (info: { code: number | null; signal: NodeJS.Signals | null; error?: string }) => {
      if (settled) return;
      settled = true;
      livePgids.delete(pgid);
      resolve(info);
    };
    child.once('exit', (code, signal) => {
      done({ code, signal, ...(spawnedErr !== undefined ? { error: spawnedErr } : {}) });
    });
    child.once('error', (err) => {
      spawnedErr = err.message;
      done({ code: null, signal: null, error: err.message });
    });
  });

  const signalGroup = (sig: NodeJS.Signals) => {
    try {
      if (process.platform !== 'win32' && pgid > 0) process.kill(-pgid, sig);
      else child.kill(sig);
    } catch {
      try { child.kill(sig); } catch {}
    }
  };

  const terminate = async (graceMs = 2_000): Promise<{ code: number | null; signal: NodeJS.Signals | null }> => {
    if (terminateStarted) return exited.then((e) => ({ code: e.code, signal: e.signal }));
    terminateStarted = true;
    if (!settled) {
      signalGroup('SIGTERM');
      const res = await Promise.race([
        exited.then((e) => ({ ...e, exited: true as const })),
        new Promise<{ exited: false }>((r) => {
          const t = setTimeout(() => r({ exited: false }), graceMs);
          t.unref?.();
        }),
      ]);
      if (!res.exited) signalGroup('SIGKILL');
    }
    const fin = await Promise.race([
      exited.then((e) => ({ code: e.code, signal: e.signal })),
      new Promise<{ code: null; signal: 'SIGKILL' }>((r) => {
        const t = setTimeout(() => r({ code: null, signal: 'SIGKILL' }), 1_000);
        t.unref?.();
      }),
    ]);
    return fin;
  };

  return { child, pid, pgid, exited, terminate, stderrRing };
}
