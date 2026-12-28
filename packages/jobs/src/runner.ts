import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { StringDecoder } from 'node:string_decoder';
import type { ChildProcess } from 'node:child_process';
import { redactSecrets } from '@wb/policy/redact';
import { spawnDetachedGroup, terminateChildProcessGroup } from './process-group.js';
import { CommandOutputHub } from './output-hub.js';
import { ProcessReaper } from './reaper.js';

export type JobStatus = 'running' | 'succeeded' | 'failed' | 'timed_out' | 'cancelled' | 'spawn_error';

export interface JobSpec {
  id: string;
  kind: string;
  argv: string[];
  cwd: string;
  env?: Record<string, string>;
  timeoutMs: number;
  maxInlineBytes?: number;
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
  tail: JobTail;
  envSnapshotRedacted: Record<string, string>;
  error?: string;
}

export interface JobHandle {
  id: string;
  done: Promise<JobResult>;
  cancel(reason: string): Promise<void>;
  tail(): JobTail;
}

export interface JobRunnerOptions {
  spoolDir?: string;
  hub?: CommandOutputHub;
  reaper?: ProcessReaper;
  envAllowlist?: string[];
  killGraceMs?: number;
  stdioDrainGraceMs?: number;
  now?: () => number;
}

const DEFAULT_ENV_ALLOWLIST = [
  'PATH', 'HOME', 'USER', 'LOGNAME', 'LANG', 'LC_ALL', 'TMPDIR', 'TEMP', 'TMP',
  'SHELL', 'TERM', 'DEVELOPER_DIR', 'ANDROID_HOME', 'JAVA_HOME',
];

const RING_BYTES = 64 * 1024;

class RingBuffer {
  private buf = Buffer.alloc(0);
  constructor(private readonly maxBytes: number) {}

  push(chunk: Buffer): void {
    if (chunk.length >= this.maxBytes) {
      this.buf = Buffer.from(chunk.subarray(chunk.length - this.maxBytes));
      return;
    }
    this.buf = Buffer.concat([this.buf, chunk]);
    if (this.buf.length > this.maxBytes) {
      this.buf = this.buf.subarray(this.buf.length - this.maxBytes);
    }
  }

  toString(): string {
    return this.buf.toString('utf8');
  }
}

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

export class JobRunner {
  private readonly envAllowlist: string[];
  private readonly killGraceMs: number;
  private readonly stdioDrainGraceMs: number;
  private readonly nowFn: () => number;
  private readonly hub: CommandOutputHub;
  private readonly reaper: ProcessReaper;
  private readonly spoolDir: string;
  private readonly active = new Map<string, { pid: number; pgid: number; child: ChildProcess }>();

  constructor(options: JobRunnerOptions = {}) {
    this.envAllowlist = options.envAllowlist ?? DEFAULT_ENV_ALLOWLIST;
    this.killGraceMs = options.killGraceMs ?? 1000;
    this.stdioDrainGraceMs = options.stdioDrainGraceMs ?? 300;
    this.nowFn = options.now ?? Date.now;
    this.hub = options.hub ?? new CommandOutputHub();
    this.reaper = options.reaper ?? new ProcessReaper();
    this.spoolDir = path.resolve(options.spoolDir ?? path.join(process.cwd(), '.workbench-spool'));
  }

  get activeCount(): number {
    return this.active.size;
  }

  get outputHub(): CommandOutputHub {
    return this.hub;
  }

  getProcessInfo(id: string): { pid: number; pgid: number } | null {
    const e = this.active.get(id);
    return e ? { pid: e.pid, pgid: e.pgid } : null;
  }

  async terminateAllActive(): Promise<void> {
    await Promise.all([...this.active.values()].map((entry) => terminateChildProcessGroup(entry.child, this.killGraceMs).catch(() => {})));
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
    const outFd = fs.openSync(stdoutPath, 'w', 0o600);
    const errFd = fs.openSync(stderrPath, 'w', 0o600);

    const outHash = crypto.createHash('sha256');
    const errHash = crypto.createHash('sha256');
    const outDec = new StringDecoder('utf8');
    const errDec = new StringDecoder('utf8');
    const outHead: Buffer[] = [];
    const errHead: Buffer[] = [];
    let outHeadLen = 0;
    let errHeadLen = 0;
    const outTail = new RingBuffer(RING_BYTES);
    const errTail = new RingBuffer(RING_BYTES);
    let stdoutBytes = 0;
    let stderrBytes = 0;
    let streamsClosed = false;

    const startedAt = this.nowFn();
    let child: ChildProcess | null = null;
    let timedOut = false;
    let cancelled = false;
    let cancelReason: string | null = null;
    let spawnError: string | null = null;
    let escalatedToSigkill = false;
    let settled = false;
    let exitInfo: { code: number | null; signal: NodeJS.Signals | null } | null = null;
    let drainTimer: NodeJS.Timeout | null = null;
    let terminatingPromise: Promise<unknown> | null = null;

    const buildTail = (): JobTail => {
      let stdoutStr = outTail.toString();
      let stderrStr = errTail.toString();
      const maxInline = Math.max(0, spec.maxInlineBytes ?? RING_BYTES * 2);
      const truncated = stdoutBytes > RING_BYTES || stderrBytes > RING_BYTES || stdoutStr.length + stderrStr.length > maxInline;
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
        stdoutHead: Buffer.concat(outHead).toString('utf8'),
        stderrHead: Buffer.concat(errHead).toString('utf8'),
        truncated,
        stdoutBytes,
        stderrBytes,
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
      try {
        fs.closeSync(outFd);
      } catch {}
      try {
        fs.closeSync(errFd);
      } catch {}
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

      const result: JobResult = {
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
        stdoutSha256: outHash.digest('hex'),
        stderrSha256: errHash.digest('hex'),
        tail: buildTail(),
        envSnapshotRedacted: redactSecrets(spec.env ?? {}) as Record<string, string>,
        ...(spawnError ? { error: spawnError } : {}),
      };
      void this.hub.complete(spec.id).catch(() => {});
      resolveDone(result);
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
      if (settled || !child) return;
      if (!terminatingPromise) {
        terminatingPromise = terminateChildProcessGroup(child, this.optsKillGrace(), () => {}).then((r) => {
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

      this.reaper.register({
        id: spec.id,
        pid,
        pgid,
        startedAt,
        timeoutMs: spec.timeoutMs,
        kind: spec.kind,
        ownedByThisInstance: true,
      });

      child.stdout?.on('data', (chunk: Buffer) => {
        const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
        stdoutBytes += buf.length;
        outHash.update(buf);
        try {
          fs.writeSync(outFd, buf);
        } catch {}
        if (outHeadLen < RING_BYTES) {
          const take = Buffer.from(buf.subarray(0, Math.min(buf.length, RING_BYTES - outHeadLen)));
          if (take.length > 0) {
            outHead.push(take);
            outHeadLen += take.length;
          }
        }
        outTail.push(buf);
        this.hub.publish(spec.id, outDec.write(buf), 'stdout');
      });

      child.stderr?.on('data', (chunk: Buffer) => {
        const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
        stderrBytes += buf.length;
        errHash.update(buf);
        try {
          fs.writeSync(errFd, buf);
        } catch {}
        if (errHeadLen < RING_BYTES) {
          const take = Buffer.from(buf.subarray(0, Math.min(buf.length, RING_BYTES - errHeadLen)));
          if (take.length > 0) {
            errHead.push(take);
            errHeadLen += take.length;
          }
        }
        errTail.push(buf);
        this.hub.publish(spec.id, errDec.write(buf), 'stderr');
      });

      child.once('exit', (code, signal) => {
        exitInfo = { code, signal };
        // Bound post-exit stdio drain wait: if grandchildren hold pipes open, still settle and clean group.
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

  private optsKillGrace(): number {
    return this.killGraceMs;
  }
}
