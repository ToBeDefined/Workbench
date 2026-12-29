// Sidecar child-process host speaking line-delimited JSON-RPC 2.0 over stdio.
// Methods called by host on sidecar: 'activate', 'tool', 'job', 'deactivate'.
import { spawn, type ChildProcess } from 'node:child_process';

export const SIDECAR_RPC_METHODS = Object.freeze({
  activate: 'activate',
  tool: 'tool',
  job: 'job',
  deactivate: 'deactivate',
} as const);

export class SidecarUnavailableError extends Error {
  readonly code = 'PACK_UNAVAILABLE';
  readonly reasonCode = 'pack_unavailable';
  constructor(message = 'Sidecar pack is unavailable (process exited or disconnected)') {
    super(message);
    this.name = 'SidecarUnavailableError';
  }
}

interface PendingRpc {
  id: string;
  method: string;
  resolve: (value: unknown) => void;
  reject: (err: Error) => void;
  timer: NodeJS.Timeout;
}

export interface SidecarProcessOptions {
  command: string;
  args?: string[] | undefined;
  cwd?: string | undefined;
  env?: Record<string, string> | undefined;
  defaultRpcTimeoutMs?: number | undefined;
  onNotification?: ((method: string, params: unknown) => void) | undefined;
  onExit?: ((info: { code: number | null; signal: NodeJS.Signals | null; expected: boolean }) => void) | undefined;
}

export class SidecarProcess {
  private child: ChildProcess | null = null;
  private stdoutBuf = '';
  private stderrTail = '';
  private readonly pending = new Map<string, PendingRpc>();
  private seq = 0;
  private started = false;
  private stopping = false;
  private exited = false;
  private exitListeners: Array<() => void> = [];
  private unexpectedExitCb?: ((info: { code: number | null; signal: NodeJS.Signals | null; expected: boolean }) => void) | undefined;

  attachExitListener(fn: () => void): void {
    this.exitListeners.push(fn);
  }

  setUnexpectedExitHandler(fn: (info: { code: number | null; signal: NodeJS.Signals | null; expected: boolean }) => void): void {
    this.unexpectedExitCb = fn;
  }

  constructor(private readonly opts: SidecarProcessOptions) {}

  get pid(): number | undefined {
    return this.child?.pid ?? undefined;
  }

  get stderr(): string {
    return this.stderrTail.slice(-4000);
  }

  isAlive(): boolean {
    return this.started && !this.exited && this.child !== null && this.child.exitCode === null && this.child.signalCode === null;
  }

  async start(): Promise<void> {
    if (this.started) return;
    const command = this.opts.command;
    if (typeof command !== 'string' || !command.trim()) throw new Error('Sidecar command must be a non-empty string');

    await new Promise<void>((resolve, reject) => {
      const env: Record<string, string | undefined> = {
        PATH: process.env.PATH,
        HOME: process.env.HOME,
        TMPDIR: process.env.TMPDIR,
        LANG: process.env.LANG,
        ...this.opts.env,
        NODE_NO_WARNINGS: '1',
      };
      const c = spawn(command, this.opts.args ?? [], {
        cwd: this.opts.cwd,
        env,
        shell: false,
        stdio: ['pipe', 'pipe', 'pipe'],
        windowsHide: true,
      });
      this.child = c;

      let settledStart = false;
      const onErrorStart = (err: Error) => {
        if (settledStart) return;
        settledStart = true;
        this.exited = true;
        reject(new SidecarUnavailableError(`failed to spawn sidecar '${command}': ${err.message}`));
      };
      c.once('error', onErrorStart);
      c.once('spawn', () => {
        if (settledStart) return;
        settledStart = true;
        this.started = true;
        c.off('error', onErrorStart);
        c.on('error', () => { /* runtime error handled via exit */ });
        resolve();
      });

      c.stdout?.setEncoding('utf8');
      c.stdout?.on('data', (chunk: string) => {
        this.stdoutBuf += chunk;
        if (this.stdoutBuf.length > 8 * 1024 * 1024) {
          this.failAllPending(new SidecarUnavailableError('sidecar stdout buffer overflow (malformed sidecar output)'));
          try { c.kill('SIGKILL'); } catch { /* ignore */ }
          this.stdoutBuf = '';
          return;
        }
        let nl: number;
        while ((nl = this.stdoutBuf.indexOf('\n')) >= 0) {
          const line = this.stdoutBuf.slice(0, nl).trim();
          this.stdoutBuf = this.stdoutBuf.slice(nl + 1);
          if (line) this.handleLine(line);
        }
      });

      c.stderr?.setEncoding('utf8');
      c.stderr?.on('data', (chunk: string) => {
        this.stderrTail = (this.stderrTail + chunk).slice(-16_000);
      });

      c.stdin?.on('error', () => { /* broken pipe on dying sidecar */ });

      c.once('exit', (code, signal) => {
        this.exited = true;
        const expected = this.stopping;
        this.failAllPending(new SidecarUnavailableError(`sidecar process exited (code=${String(code)}, signal=${String(signal)}): ${this.stderrTail.slice(-400)}`));
        for (const fn of this.exitListeners.splice(0)) {
          try { fn(); } catch { /* ignore */ }
        }
        if (this.opts.onExit) {
          try { this.opts.onExit({ code, signal, expected }); } catch { /* ignore */ }
        }
        if (this.unexpectedExitCb) {
          try { this.unexpectedExitCb({ code, signal, expected }); } catch { /* ignore */ }
        }
      });
    });
  }

  private handleLine(line: string): void {
    if (!line.startsWith('{')) return; // ignore stray stdout noise from scripts
    let msg: Record<string, unknown>;
    try {
      msg = JSON.parse(line) as Record<string, unknown>;
    } catch {
      return;
    }
    if (typeof msg.id === 'string' && ('result' in msg || 'error' in msg)) {
      const p = this.pending.get(msg.id);
      if (!p) return;
      this.pending.delete(msg.id);
      clearTimeout(p.timer);
      if (msg.error && typeof msg.error === 'object') {
        const errObj = msg.error as Record<string, unknown>;
        const code = errObj.code;
        const err = new Error(String(errObj.message ?? 'sidecar RPC error')) as Error & { rpcCode?: number };
        if (typeof code === 'number') err.rpcCode = code;
        p.reject(err);
      } else {
        p.resolve(msg.result);
      }
      return;
    }
    if (typeof msg.method === 'string' && this.opts.onNotification) {
      try { this.opts.onNotification(msg.method, msg.params); } catch { /* ignore notification handler errors */ }
    }
  }

  private failAllPending(err: Error): void {
    for (const [, p] of this.pending) {
      clearTimeout(p.timer);
      p.reject(err);
    }
    this.pending.clear();
  }

  call(method: string, params?: unknown, timeoutMs?: number): Promise<unknown> {
    if (!this.isAlive()) {
      return Promise.reject(new SidecarUnavailableError());
    }
    const timeout = timeoutMs ?? this.opts.defaultRpcTimeoutMs ?? 15_000;
    const id = `rpc_${++this.seq}_${Date.now().toString(36)}`;
    return new Promise<unknown>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new SidecarUnavailableError(`sidecar RPC '${method}' timed out after ${timeout}ms`));
      }, timeout);
      timer.unref?.();
      this.pending.set(id, { id, method, resolve, reject, timer });
      const line = JSON.stringify({ jsonrpc: '2.0', id, method, params: params ?? null }) + '\n';
      try {
        this.child!.stdin!.write(line, (err) => {
          if (err && this.pending.has(id)) {
            clearTimeout(timer);
            this.pending.delete(id);
            reject(new SidecarUnavailableError(`sidecar stdin write failed: ${err.message}`));
          }
        });
      } catch (err) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(new SidecarUnavailableError(`sidecar stdin write threw: ${String((err as Error)?.message ?? err)}`));
      }
    });
  }

  async stop(opts: { graceMs?: number; sendDeactivateRpc?: boolean } = {}): Promise<void> {
    if (this.stopping) {
      if (this.exitListeners.length > 0 && !this.exited) {
        await this.waitForExit(2_500);
      }
      return;
    }
    this.stopping = true;
    const c = this.child;
    if (!c || this.exited) {
      this.exited = true;
      return;
    }

    if (opts.sendDeactivateRpc !== false && this.isAlive()) {
      try { await this.call(SIDECAR_RPC_METHODS.deactivate, { reason: 'host_stop' }, 800); } catch { /* best effort */ }
    }

    try { c.stdin?.end(); } catch { /* ignore */ }
    const exitedPromise = new Promise<void>((resolve) => {
      if (this.exited || c.exitCode !== null || c.signalCode !== null) { resolve(); return; }
      c.once('exit', () => resolve());
    });

    try { c.kill('SIGTERM'); } catch { /* ignore */ }
    await Promise.race([exitedPromise, sleep(opts.graceMs ?? 1_500)]);

    if (!this.exited && c.exitCode === null && c.signalCode === null) {
      try { c.kill('SIGKILL'); } catch { /* ignore */ }
      await Promise.race([exitedPromise, sleep(1_000)]);
    }
    this.exited = true;
    this.failAllPending(new SidecarUnavailableError('sidecar stopped by host'));
  }

  private async waitForExit(ms: number): Promise<void> {
    if (this.exited || !this.child) return;
    await Promise.race([
      new Promise<void>((r) => this.child!.once('exit', () => r())),
      sleep(ms),
    ]);
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => {
    const t = setTimeout(r, ms);
    t.unref?.();
  });
}
