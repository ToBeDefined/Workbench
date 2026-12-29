import { spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import { UiDriverError } from './types.js';

export type SessionSpawnFn = (argv: string[]) => ChildProcess;

export interface BaguetteSessionOptions {
  bin?: string;
  spawnImpl?: SessionSpawnFn;
  requestTimeoutMs?: number;
  idleTimeoutMs?: number;
}

interface PendingWaiter {
  resolve: (v: Record<string, unknown>) => void;
  reject: (err: unknown) => void;
  timer: NodeJS.Timeout;
}

function defaultSpawn(argv: string[]): ChildProcess {
  return spawn(argv[0], argv.slice(1), {
    stdio: ['pipe', 'pipe', 'pipe'],
    shell: false,
    detached: true,
    windowsHide: true,
  });
}

export class BaguetteSession {
  readonly udid: string;
  private readonly opts: Required<Omit<BaguetteSessionOptions, 'spawnImpl'>> & { spawnImpl: SessionSpawnFn };
  private child: ChildProcess | null = null;
  private stdoutBuf = '';
  private pending: PendingWaiter | null = null;
  private tail: Promise<void> = Promise.resolve();
  private idleTimer: NodeJS.Timeout | null = null;
  private closed = false;
  private stderrTail = '';

  constructor(udid: string, opts: BaguetteSessionOptions = {}) {
    if (!udid) throw new UiDriverError('INVALID_LEASE', 'BaguetteSession requires non-empty udid');
    this.udid = udid;
    this.opts = {
      bin: opts.bin ?? 'baguette',
      requestTimeoutMs: opts.requestTimeoutMs ?? 15_000,
      idleTimeoutMs: opts.idleTimeoutMs ?? 120_000,
      spawnImpl: opts.spawnImpl ?? defaultSpawn,
    };
  }

  get isRunning(): boolean {
    return this.child !== null && this.child.exitCode === null && !this.child.killed;
  }

  send(envelope: Record<string, unknown>): Promise<Record<string, unknown>> {
    if (this.closed) return Promise.reject(new UiDriverError('SESSION_CLOSED', `session for ${this.udid} is closed`));
    const run = this.tail.then(() => this.runOne(envelope));
    this.tail = run.then(() => undefined, () => undefined);
    return run;
  }

  private ensureChild(): ChildProcess {
    if (this.isRunning && this.child) return this.child;
    const child = this.opts.spawnImpl([this.opts.bin, 'input', '--udid', this.udid]);
    this.child = child;
    this.stdoutBuf = '';
    this.stderrTail = '';

    child.stdout?.on('data', (chunk: Buffer | string) => {
      this.stdoutBuf += Buffer.isBuffer(chunk) ? chunk.toString('utf8') : String(chunk);
      let idx = this.stdoutBuf.indexOf('\n');
      while (idx >= 0) {
        const line = this.stdoutBuf.slice(0, idx).trim();
        this.stdoutBuf = this.stdoutBuf.slice(idx + 1);
        if (line) this.handleProtocolLine(line);
        idx = this.stdoutBuf.indexOf('\n');
      }
    });
    // stderr is diagnostics only: never parse stderr lines as JSON protocol replies.
    child.stderr?.on('data', (chunk: Buffer | string) => {
      this.stderrTail = (this.stderrTail + String(chunk)).slice(-4096);
    });

    const onExit = (code: number | null, signal: string | null) => {
      if (this.child !== child) return;
      this.child = null;
      if (this.idleTimer) { clearTimeout(this.idleTimer); this.idleTimer = null; }
      const p = this.pending;
      if (p) {
        this.pending = null;
        clearTimeout(p.timer);
        p.reject(new UiDriverError('BAGUETTE_SESSION_EXITED', `baguette input process exited mid-request (code=${code}, signal=${signal})`, {
          udid: this.udid,
          stderrTail: this.stderrTail.slice(-500),
        }));
      }
    };
    child.once('exit', onExit);
    child.once('error', (err) => onExit(null, String(err.message)));
    return child;
  }

  private handleProtocolLine(line: string): void {
    let parsed: Record<string, unknown>;
    try {
      const v = JSON.parse(line) as unknown;
      if (!v || typeof v !== 'object' || Array.isArray(v)) return;
      parsed = v as Record<string, unknown>;
    } catch {
      // Non-JSON banner/log lines on stdout are ignored, never paired as acks.
      return;
    }
    const p = this.pending;
    if (!p) return;
    this.pending = null;
    clearTimeout(p.timer);
    p.resolve(parsed);
  }

  private runOne(envelope: Record<string, unknown>): Promise<Record<string, unknown>> {
    if (this.closed) return Promise.reject(new UiDriverError('SESSION_CLOSED', 'session closed'));
    const child = this.ensureChild();
    this.armIdleTimer();

    return new Promise<Record<string, unknown>>((resolve, reject) => {
      const timer = setTimeout(() => {
        if (this.pending?.timer !== timer) return;
        this.pending = null;
        this.killChildProcess(child);
        reject(new UiDriverError('BAGUETTE_SESSION_TIMEOUT', `baguette input request timed out after ${this.opts.requestTimeoutMs}ms`, { udid: this.udid }));
      }, this.opts.requestTimeoutMs);
      timer.unref?.();

      this.pending = { resolve, reject, timer };
      const line = JSON.stringify(envelope) + '\n';
      try {
        child.stdin?.write(line, (err?: Error | null) => {
          if (err && this.pending?.timer === timer) {
            this.pending = null;
            clearTimeout(timer);
            reject(new UiDriverError('BAGUETTE_SESSION_WRITE_FAILED', `stdin write failed: ${err.message}`, { udid: this.udid }));
          }
        });
      } catch (err) {
        this.pending = null;
        clearTimeout(timer);
        reject(new UiDriverError('BAGUETTE_SESSION_WRITE_FAILED', `stdin write threw: ${err instanceof Error ? err.message : String(err)}`, { udid: this.udid }));
      }
    });
  }

  private killChildProcess(child: ChildProcess): void {
    try { child.kill('SIGTERM'); } catch { /* already gone */ }
    const t = setTimeout(() => {
      try {
        if (child.exitCode === null) child.kill('SIGKILL');
      } catch { /* already gone */ }
    }, 1500);
    t.unref?.();
  }

  private armIdleTimer(): void {
    if (this.idleTimer) clearTimeout(this.idleTimer);
    this.idleTimer = setTimeout(() => {
      const c = this.child;
      if (!c || this.pending) return;
      this.child = null;
      this.killChildProcess(c);
    }, this.opts.idleTimeoutMs);
    this.idleTimer.unref?.();
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    if (this.idleTimer) { clearTimeout(this.idleTimer); this.idleTimer = null; }
    const c = this.child;
    this.child = null;
    const p = this.pending;
    if (p) {
      this.pending = null;
      clearTimeout(p.timer);
      p.reject(new UiDriverError('SESSION_CLOSED', `session for ${this.udid} closed`));
    }
    if (c) {
      try { c.stdin?.end(); } catch { /* ignore */ }
      this.killChildProcess(c);
    }
  }
}

export class BaguetteSessionPool {
  private readonly sessions = new Map<string, BaguetteSession>();
  private readonly opts: BaguetteSessionOptions;

  constructor(opts: BaguetteSessionOptions = {}) {
    this.opts = opts;
  }

  getSession(udid: string): BaguetteSession {
    let s = this.sessions.get(udid);
    if (!s) {
      s = new BaguetteSession(udid, this.opts);
      this.sessions.set(udid, s);
    }
    return s;
  }

  async send(udid: string, envelope: Record<string, unknown>): Promise<Record<string, unknown>> {
    return this.getSession(udid).send(envelope);
  }

  releaseDevice(udid: string): void {
    const s = this.sessions.get(udid);
    if (s) {
      s.close();
      this.sessions.delete(udid);
    }
  }

  closeDevice(udid: string): void {
    this.releaseDevice(udid);
  }

  closeAll(): void {
    for (const s of this.sessions.values()) s.close();
    this.sessions.clear();
  }

  get activeSessionCount(): number {
    return this.sessions.size;
  }
}
