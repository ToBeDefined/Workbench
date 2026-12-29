import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import { StringDecoder } from 'node:string_decoder';
import { redactSecrets } from '@wb/policy/redact';
import { spawnDetachedGroup, terminateChildProcessGroup, isPidAlive, signalGroupSafely } from './process-group.js';
import { CommandOutputHub } from './output-hub.js';
import type { JobOutputBatch, OutputStreamKind } from './output-hub.js';
import { ProcessReaper } from './reaper.js';
import { SpoolStreamWriter } from './spool-writer.js';
import type { SpoolCasSink } from './spool-writer.js';

export type JobStatus = 'running' | 'succeeded' | 'failed' | 'timed_out' | 'cancelled' | 'spawn_error';

export interface JobSpec {
  id: string;
  kind: string;
  argv: string[];
  cwd: string;
  env?: Record<string, string>;
  timeoutMs: number;
  maxInlineBytes?: number;
  ownerTaskId?: string;
  ownerBindingId?: string;
}

export interface JobTail {
  stdout: string;
  stderr: string;
  stdoutHead: string;
  stderrHead: string;
  truncated: boolean;
  stdoutBytes: number;
  stderrBytes: number;
}

export interface JobResult {
  id: string;
  kind: string;
  status: Exclude<JobStatus, 'running'>;
  exitCode: number | null;
  signal: NodeJS.Signals | null;
  pid: number;
  pgid: number;
  cwd: string;
  startedAt: number;
  endedAt: number;
  durationMs: number;
  timedOut: boolean;
  cancelled: boolean;
  cancelReason?: string;
  escalatedToSigkill: boolean;
  spoolPaths: { stdout: string; stderr: string };
  stdoutSha256: string;
  stderrSha256: string;
  stdoutBytes: number;
  stderrBytes: number;
  truncated: boolean;
  headTailSummary: string;
  tail: JobTail;
  envSnapshotRedacted: Record<string, string>;
  processStartToken?: string | null;
  casArtifacts?: {
    stdout?: { sha256: string; bytes: number };
    stderr?: { sha256: string; bytes: number };
  };
  casError?: string;
  error?: string;
}

export interface JobHandle {
  id: string;
  done: Promise<JobResult>;
  cancel(reason: string): Promise<void>;
  tail(): JobTail;
}

export interface JobOutputHubPort {
  publish(jobId: string, text: string, stream?: OutputStreamKind): unknown;
  complete(jobId: string): Promise<void>;
}

export interface ManagedProcessRegistration {
  id: string;
  pid: number;
  pgid: number;
  processStartToken: string;
  kind: string;
  cwd: string;
  argv: string[];
  ownerJobId: string;
  ownerTaskId?: string;
  ownerBindingId?: string;
  startedAt: number;
  timeoutMs: number;
  status: 'running';
}

export interface ManagedProcessExitInfo {
  endedAt: number;
  exitCode: number | null;
  signal: NodeJS.Signals | null;
  status: JobResult['status'];
}

export interface ManagedProcessPort {
  register?(rec: ManagedProcessRegistration): void | Promise<void>;
  markExited?(recordId: string, info: ManagedProcessExitInfo): void | Promise<void>;
}

export interface JobRunnerOptions {
  spoolDir?: string;
  hub?: CommandOutputHub | JobOutputHubPort | { publish: (jobId: string, text: string, stream?: OutputStreamKind) => unknown; complete: (jobId: string) => Promise<void> };
  reaper?: ProcessReaper;
  envAllowlist?: string[];
  killGraceMs?: number;
  stdioDrainGraceMs?: number;
  now?: () => number;
  cas?: SpoolCasSink;
  casStore?: SpoolCasSink;
  managedProcesses?: ManagedProcessPort;
  readStartToken?: (pid: number) => string | null;
}

const DEFAULT_ENV_ALLOWLIST = [
  'PATH', 'HOME', 'USER', 'LOGNAME', 'LANG', 'LC_ALL', 'TMPDIR', 'TEMP', 'TMP',
  'SHELL', 'TERM', 'DEVELOPER_DIR', 'ANDROID_HOME', 'JAVA_HOME',
];

const RING_BYTES = 64 * 1024;
const SUMMARY_HEAD_CHARS = 512;
const SUMMARY_TAIL_CHARS = 1024;

export function buildJobEnv(explicit: Record<string, string> | undefined, allowlist = DEFAULT_ENV_ALLOWLIST): Record<string, string> {
  const out: Record<string, string> = {};
  for (const k of allowlist) {
    const v = process.env[k];
    if (typeof v === 'string') out[k] = v;
  }
  for (const [k, v] of Object.entries(explicit ?? {})) {
    if (typeof v === 'string') out[k] = v;
  }
  return out;
}

export function readProcessStartToken(pid: number): string | null {
  if (!Number.isInteger(pid) || pid <= 1 || process.platform === 'win32') return null;
  if (!isPidAlive(pid)) return null;
  try {
    const out = execFileSync('ps', ['-o', 'lstart=', '-p', String(pid)], {
      encoding: 'utf8',
      timeout: 2000,
      stdio: ['ignore', 'pipe', 'ignore'],
      env: { ...process.env, LC_ALL: 'C' },
    });
    const normalized = String(out || '').trim().replace(/\s+/g, ' ');
    return normalized ? `${pid}:${normalized}` : null;
  } catch {
    return null;
  }
}

export function verifyProcessStartToken(pid: number, expectedToken: string): boolean {
  if (!expectedToken || !isPidAlive(pid)) return false;
  const cur = readProcessStartToken(pid);
  return cur !== null && cur === expectedToken;
}

export interface TokenVerifiedSignalInput {
  pid: number;
  pgid?: number;
  processStartToken: string;
  signal?: NodeJS.Signals;
  verifyFn?: (pid: number, token: string) => boolean;
}

export function signalProcessIfStartTokenMatches(input: TokenVerifiedSignalInput): { signalled: boolean; reason?: string } {
  if (!input.processStartToken) return { signalled: false, reason: 'missing_start_token' };
  const verify = input.verifyFn ?? verifyProcessStartToken;
  if (!verify(input.pid, input.processStartToken)) {
    return { signalled: false, reason: 'start_token_mismatch' };
  }
  const sig = input.signal ?? 'SIGTERM';
  const targetGroup = input.pgid ?? input.pid;
  if (targetGroup > 1 && targetGroup !== process.pid) {
    const ok = signalGroupSafely(targetGroup, sig);
    return ok ? { signalled: true } : { signalled: false, reason: 'group_signal_failed' };
  }
  if (!isPidAlive(input.pid)) return { signalled: false, reason: 'process_not_alive' };
  try {
    process.kill(input.pid, sig);
    return { signalled: true };
  } catch {
    return { signalled: false, reason: 'signal_failed' };
  }
}

export function buildHeadTailSummary(stdoutHead: string, stdoutTail: string, stderrTail: string, stdoutBytes: number, stderrBytes: number): string {
  const lines = [
    `stdoutBytes=${stdoutBytes} stderrBytes=${stderrBytes}`,
  ];
  if (stdoutHead) lines.push(`[stdout head] ${stdoutHead.slice(0, SUMMARY_HEAD_CHARS)}`);
  if (stdoutTail) lines.push(`[stdout tail] ${stdoutTail.slice(-SUMMARY_TAIL_CHARS)}`);
  if (stderrTail) lines.push(`[stderr tail] ${stderrTail.slice(-SUMMARY_TAIL_CHARS)}`);
  return lines.join('\n');
}

export class JobRunner {
  private readonly envAllowlist: string[];
  private readonly killGraceMs: number;
  private readonly stdioDrainGraceMs: number;
  private readonly nowFn: () => number;
  private readonly hub: JobOutputHubPort;
  private readonly reaper: ProcessReaper;
  private readonly spoolDir: string;
  private readonly casSink: SpoolCasSink | null;
  private readonly managedProcesses: ManagedProcessPort | null;
  private readonly readStartTokenFn: (pid: number) => string | null;
  private readonly active = new Map<string, { pid: number; pgid: number; child: ChildProcess }>();

  constructor(options: JobRunnerOptions = {}) {
    this.envAllowlist = options.envAllowlist ?? DEFAULT_ENV_ALLOWLIST;
    this.killGraceMs = options.killGraceMs ?? 1000;
    this.stdioDrainGraceMs = options.stdioDrainGraceMs ?? 300;
    this.nowFn = options.now ?? Date.now;
    this.hub = (options.hub ?? new CommandOutputHub()) as JobOutputHubPort;
    this.reaper = options.reaper ?? new ProcessReaper();
    this.spoolDir = path.resolve(options.spoolDir ?? path.join(process.cwd(), '.workbench-spool'));
    this.casSink = options.cas ?? options.casStore ?? null;
    this.managedProcesses = options.managedProcesses ?? null;
    this.readStartTokenFn = options.readStartToken ?? readProcessStartToken;
  }

  get activeCount(): number {
    return this.active.size;
  }

  get outputHub(): CommandOutputHub | JobOutputHubPort {
    return this.hub;
  }

  getProcessInfo(id: string): { pid: number; pgid: number } | null {
    const e = this.active.get(id);
    return e ? { pid: e.pid, pgid: e.pgid } : null;
  }

  async terminateAllActive(): Promise<void> {
    await Promise.all([...this.active.values()].map((entry) => terminateChildProcessGroup(entry.child, this.killGraceMs).catch(() => {})));
  }

  killByPidWithToken(input: TokenVerifiedSignalInput): { signalled: boolean; reason?: string } {
    return signalProcessIfStartTokenMatches(input);
  }

  start(spec: JobSpec): JobHandle {
    if (!spec.id) throw new Error('JobSpec.id required');
    if (!Array.isArray(spec.argv) || spec.argv.length === 0 || !spec.argv[0]) {
      throw new Error('JobSpec.argv must be non-empty argv array (no shell string)');
    }
    if (!Number.isFinite(spec.timeoutMs) || spec.timeoutMs <= 0) {
      throw new Error('JobSpec.timeoutMs must be positive');
    }

    fs.mkdirSync(this.spoolDir, { recursive: true, mode: 0o700 });
    const stdoutPath = path.join(this.spoolDir, `${spec.id}.stdout.log`);
    const stderrPath = path.join(this.spoolDir, `${spec.id}.stderr.log`);
    const outWriter = new SpoolStreamWriter(stdoutPath, { headWindowBytes: RING_BYTES, tailWindowBytes: RING_BYTES });
    const errWriter = new SpoolStreamWriter(stderrPath, { headWindowBytes: RING_BYTES, tailWindowBytes: RING_BYTES });
    const outDec = new StringDecoder('utf8');
    const errDec = new StringDecoder('utf8');
    let streamsClosed = false;

    const startedAt = this.nowFn();
    let child: ChildProcess | null = null;
    let timedOut = false;
    let cancelled = false;
    let cancelReason: string | null = null;
    let spawnError: string | null = null;
    let escalatedToSigkill = false;
    let settled = false;
    let managedRecordId: string | null = null;
    let processStartToken: string | null = null;
    let exitInfo: { code: number | null; signal: NodeJS.Signals | null } | null = null;
    let drainTimer: NodeJS.Timeout | null = null;
    let terminatingPromise: Promise<unknown> | null = null;

    const buildTail = (): JobTail => {
      let stdoutStr = outWriter.tailBuffer().toString('utf8');
      let stderrStr = errWriter.tailBuffer().toString('utf8');
      const maxInline = Math.max(0, spec.maxInlineBytes ?? RING_BYTES * 2);
      const truncated = outWriter.bytes > RING_BYTES || errWriter.bytes > RING_BYTES || stdoutStr.length + stderrStr.length > maxInline;
      if (stdoutStr.length + stderrStr.length > maxInline) {
        if (stdoutStr.length >= maxInline) {
          stdoutStr = stdoutStr.slice(0, maxInline);
          stderrStr = '';
        } else {
          stderrStr = stderrStr.slice(0, Math.max(0, maxInline - stdoutStr.length));
        }
      }
      return {
        stdout: stdoutStr,
        stderr: stderrStr,
        stdoutHead: outWriter.headBuffer().toString('utf8'),
        stderrHead: errWriter.headBuffer().toString('utf8'),
        truncated,
        stdoutBytes: outWriter.bytes,
        stderrBytes: errWriter.bytes,
      };
    };

    let resolveDone!: (r: JobResult) => void;
    const done = new Promise<JobResult>((resolve) => {
      resolveDone = resolve;
    });

    const closeStreamsOnce = () => {
      if (streamsClosed) return;
      streamsClosed = true;
      try {
        const tOut = outDec.end();
        if (tOut) this.hub.publish(spec.id, tOut, 'stdout');
      } catch {}
      try {
        const tErr = errDec.end();
        if (tErr) this.hub.publish(spec.id, tErr, 'stderr');
      } catch {}
      outWriter.close();
      errWriter.close();
    };

    const finalize = (code: number | null, signal: NodeJS.Signals | null) => {
      if (settled) return;
      settled = true;
      clearTimeout(timeoutHandle);
      if (drainTimer) clearTimeout(drainTimer);
      this.reaper.deregister(spec.id);
      this.active.delete(spec.id);
      closeStreamsOnce();

      const endedAt = this.nowFn();
      const status: JobResult['status'] = spawnError
        ? 'spawn_error'
        : timedOut
          ? 'timed_out'
          : cancelled
            ? 'cancelled'
            : code === 0 && !signal
              ? 'succeeded'
              : 'failed';

      if (managedRecordId && this.managedProcesses?.markExited) {
        try {
          void Promise.resolve(this.managedProcesses.markExited(managedRecordId, {
            endedAt,
            exitCode: code,
            signal,
            status,
          })).catch(() => {});
        } catch {}
      }

      const tail = buildTail();
      const buildResult = (casFields: Pick<JobResult, 'casArtifacts' | 'casError'>): JobResult => ({
        id: spec.id,
        kind: spec.kind,
        status,
        exitCode: code,
        signal,
        pid,
        pgid,
        cwd: spec.cwd,
        startedAt,
        endedAt,
        durationMs: Math.max(0, endedAt - startedAt),
        timedOut,
        cancelled,
        ...(cancelReason ? { cancelReason } : {}),
        escalatedToSigkill,
        spoolPaths: { stdout: stdoutPath, stderr: stderrPath },
        stdoutSha256: outWriter.close().sha256,
        stderrSha256: errWriter.close().sha256,
        stdoutBytes: outWriter.bytes,
        stderrBytes: errWriter.bytes,
        truncated: tail.truncated,
        headTailSummary: buildHeadTailSummary(tail.stdoutHead, tail.stdout, tail.stderr, outWriter.bytes, errWriter.bytes),
        tail,
        envSnapshotRedacted: redactSecrets(spec.env ?? {}) as Record<string, string>,
        processStartToken,
        ...(spawnError ? { error: spawnError } : {}),
        ...casFields,
      });

      const finish = async (): Promise<void> => {
        const casFields: Pick<JobResult, 'casArtifacts' | 'casError'> = {};
        if (this.casSink) {
          try {
            const [casOut, casErr] = await Promise.all([
              outWriter.uploadToCas(this.casSink, 'text/plain; charset=utf-8'),
              errWriter.uploadToCas(this.casSink, 'text/plain; charset=utf-8'),
            ]);
            casFields.casArtifacts = {
              stdout: { sha256: casOut.casSha256 ?? casOut.sha256, bytes: casOut.casBytes ?? casOut.bytes },
              stderr: { sha256: casErr.casSha256 ?? casErr.sha256, bytes: casErr.casBytes ?? casErr.bytes },
            };
          } catch (e) {
            casFields.casError = e instanceof Error ? e.message : String(e);
          }
        }
        void this.hub.complete(spec.id).catch(() => {});
        resolveDone(buildResult(casFields));
      };
      void finish();
    };

    let pid = -1;
    let pgid = -1;

    const timeoutHandle = setTimeout(() => {
      if (settled) return;
      timedOut = true;
      cancelReason = `timeout exceeded ${spec.timeoutMs}ms`;
      requestTermination();
    }, spec.timeoutMs);

    const requestTermination = () => {
      if (settled || !child) return Promise.resolve();
      if (!terminatingPromise) {
        terminatingPromise = terminateChildProcessGroup(child, this.killGraceMs, () => {}).then((r) => {
          escalatedToSigkill = escalatedToSigkill || r.escalatedToSigkill;
          if (exitInfo && !settled) {
            if (drainTimer) clearTimeout(drainTimer);
            finalize(exitInfo.code, exitInfo.signal);
          }
        });
      }
      return terminatingPromise;
    };

    try {
      const env = buildJobEnv(spec.env, this.envAllowlist);
      child = spawnDetachedGroup({ argv: spec.argv, cwd: spec.cwd, env });
      pid = child.pid ?? -1;
      pgid = pid;
      this.active.set(spec.id, { pid, pgid, child });
      processStartToken = pid > 1 ? this.readStartTokenFn(pid) : null;

      this.reaper.register({
        id: spec.id,
        pid,
        pgid,
        startedAt,
        timeoutMs: spec.timeoutMs,
        kind: spec.kind,
        ownedByThisInstance: true,
        ...(processStartToken ? { processStartToken } : {}),
      });

      if (this.managedProcesses?.register && pid > 1) {
        managedRecordId = `mp_${spec.id}_${pid}`;
        const rec: ManagedProcessRegistration = {
          id: managedRecordId,
          pid,
          pgid,
          processStartToken: processStartToken ?? `${pid}:${startedAt}`,
          kind: spec.kind,
          cwd: spec.cwd,
          argv: [...spec.argv],
          ownerJobId: spec.id,
          ...(spec.ownerTaskId !== undefined ? { ownerTaskId: spec.ownerTaskId } : {}),
          ...(spec.ownerBindingId !== undefined ? { ownerBindingId: spec.ownerBindingId } : {}),
          startedAt,
          timeoutMs: spec.timeoutMs,
          status: 'running',
        };
        try {
          void Promise.resolve(this.managedProcesses.register(rec)).catch(() => {});
        } catch {}
      }

      child.stdout?.on('data', (chunk: Buffer) => {
        if (streamsClosed) return;
        const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
        outWriter.write(buf);
        this.hub.publish(spec.id, outDec.write(buf), 'stdout');
      });

      child.stderr?.on('data', (chunk: Buffer) => {
        if (streamsClosed) return;
        const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
        errWriter.write(buf);
        this.hub.publish(spec.id, errDec.write(buf), 'stderr');
      });

      child.once('exit', (code, signal) => {
        exitInfo = { code, signal };
        drainTimer = setTimeout(() => {
          if (settled) return;
          try {
            child?.stdout?.destroy();
            child?.stderr?.destroy();
          } catch {}
          if (child) void terminateChildProcessGroup(child, 0);
          finalize(code, signal);
        }, this.stdioDrainGraceMs);
        drainTimer.unref?.();
      });

      child.once('close', (code, signal) => {
        const c = exitInfo ? exitInfo.code : code;
        const s = exitInfo ? exitInfo.signal : signal;
        exitInfo = { code: c, signal: s };
        finalize(c, s);
      });

      child.on('error', (err) => {
        spawnError = err.message;
        finalize(null, null);
      });
    } catch (err) {
      spawnError = err instanceof Error ? err.message : String(err);
      setImmediate(() => finalize(null, null));
    }

    return {
      id: spec.id,
      done,
      tail: buildTail,
      cancel: async (reason: string): Promise<void> => {
        if (settled) return;
        cancelled = true;
        cancelReason = reason || 'cancelled';
        requestTermination();
        await done;
      },
    };
  }
}

export type { JobOutputBatch };
