import { spawn } from 'node:child_process';
import type { ChildProcess, SpawnOptions } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const HEADER_BYTES = 4;
export const MAX_FRAME_BYTES = 16 * 1024 * 1024;
export const CIRCUIT_CLOSED = 'closed';
export const CIRCUIT_OPEN = 'circuit_open';

export class SidecarProtocolError extends Error {
  readonly code: string;
  readonly protocolError = true;
  constructor(code: string, message: string) {
    super(message);
    this.name = 'SidecarProtocolError';
    this.code = code;
  }
}

export class SidecarTimeoutError extends Error {
  readonly code = 'timeout';
  readonly timeoutMs: number;
  constructor(message: string, timeoutMs: number) {
    super(message);
    this.name = 'SidecarTimeoutError';
    this.timeoutMs = timeoutMs;
  }
}

export class SidecarCrashedError extends Error {
  readonly code = 'sidecar_crashed';
  readonly exitCode: number | null;
  readonly signal: NodeJS.Signals | null;
  readonly stderrTail: string;
  constructor(message: string, opts: { exitCode?: number | null; signal?: NodeJS.Signals | null; stderrTail?: string } = {}) {
    super(message);
    this.name = 'SidecarCrashedError';
    this.exitCode = opts.exitCode ?? null;
    this.signal = opts.signal ?? null;
    this.stderrTail = opts.stderrTail ?? '';
  }
}

export class SidecarRpcError extends Error {
  readonly code = 'sidecar_rpc_error';
  readonly remoteCode: string | undefined;
  readonly remoteError: unknown;
  constructor(message: string, remoteError?: unknown) {
    super(message);
    this.name = 'SidecarRpcError';
    this.remoteError = remoteError;
    if (remoteError && typeof remoteError === 'object') {
      const rc = (remoteError as Record<string, unknown>).code;
      if (typeof rc === 'string') this.remoteCode = rc;
      else if (typeof rc === 'number') this.remoteCode = String(rc);
    }
  }
}

export class SidecarCircuitOpenError extends Error {
  readonly code = 'circuit_open';
  readonly circuitState = CIRCUIT_OPEN;
  constructor(message = 'sidecar circuit breaker is open (circuit_open); delegating to TS fallback or refusing native call') {
    super(message);
    this.name = 'SidecarCircuitOpenError';
  }
}

export function encodeFrame(message: unknown): Buffer {
  const payload = Buffer.from(JSON.stringify(message), 'utf8');
  if (payload.length === 0 || payload.length > MAX_FRAME_BYTES) {
    throw new SidecarProtocolError('frame_too_large', `frame payload size ${payload.length} exceeds max ${MAX_FRAME_BYTES}`);
  }
  const frame = Buffer.allocUnsafe(HEADER_BYTES + payload.length);
  frame.writeUInt32LE(payload.length, 0);
  payload.copy(frame, HEADER_BYTES);
  return frame;
}

export class FrameDecoder {
  private buf: Buffer = Buffer.alloc(0);

  push(chunk: Buffer | Uint8Array): Array<Record<string, unknown>> {
    const c = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    if (c.length > 0) {
      this.buf = this.buf.length === 0 ? c : Buffer.concat([this.buf, c]);
    }
    const out: Array<Record<string, unknown>> = [];
    let offset = 0;
    while (this.buf.length - offset >= HEADER_BYTES) {
      const n = this.buf.readUInt32LE(offset);
      if (n === 0 || n > MAX_FRAME_BYTES) {
        this.buf = Buffer.alloc(0);
        throw new SidecarProtocolError('frame_length_exceeded', `incoming frame length ${n} exceeds max ${MAX_FRAME_BYTES} or is zero`);
      }
      if (this.buf.length - offset < HEADER_BYTES + n) break;
      const payload = this.buf.subarray(offset + HEADER_BYTES, offset + HEADER_BYTES + n);
      offset += HEADER_BYTES + n;
      let parsed: unknown;
      try {
        parsed = JSON.parse(payload.toString('utf8'));
      } catch (err) {
        this.buf = Buffer.alloc(0);
        throw new SidecarProtocolError('invalid_json_frame', `frame JSON parse failed: ${(err as Error).message}`);
      }
      if (!parsed || typeof parsed !== 'object') {
        throw new SidecarProtocolError('invalid_frame_envelope', 'decoded frame is not a JSON object');
      }
      out.push(parsed as Record<string, unknown>);
    }
    this.buf = offset > 0 ? Buffer.from(this.buf.subarray(offset)) : this.buf;
    return out;
  }

  get bufferedBytes(): number {
    return this.buf.length;
  }
}

export interface SidecarRequestEnvelope {
  id: string | number;
  result?: unknown;
  error?: unknown;
}

export interface SidecarCallOptions {
  timeoutMs?: number;
  signal?: AbortSignal;
  fallback?: (params: unknown, reason?: string) => unknown | Promise<unknown>;
  fallbackOnCrash?: boolean;
  maxTimeoutRestartsPerCall?: number;
}

export type SpawnFn = (command: string, args: readonly string[], options: SpawnOptions) => ChildProcess;

export type FallbackHandler = (params: unknown, reason?: string) => unknown | Promise<unknown>;

export interface SidecarClientOptions {
  binaryPath?: string;
  sidecarPath?: string;
  binary?: string;
  args?: string[];
  env?: Record<string, string | undefined>;
  spawnFn?: SpawnFn;
  requestTimeoutMs?: number;
  timeoutMs?: number;
  crashThreshold?: number;
  maxTimeoutRestartsPerCall?: number;
  fallbackOnCrash?: boolean;
  fallbacks?: Record<string, FallbackHandler | unknown>;
  fallback?: (method: string, params: unknown, reason?: string) => unknown | Promise<unknown>;
  cwd?: string;
  now?: () => number;
}

export interface SidecarClientState {
  circuit: 'closed' | 'circuit_open';
  circuitState: 'closed' | 'circuit_open';
  circuitOpen: boolean;
  consecutiveCrashes: number;
  spawnCount: number;
  currentPid: number | null;
  pendingCount: number;
  totalRequests: number;
  fallbackCount: number;
}

interface PendingEntry {
  gen: number;
  method: string;
  resolve: (env: SidecarRequestEnvelope) => void;
  reject: (err: Error) => void;
  timer: ReturnType<typeof setTimeout>;
  signal?: AbortSignal | undefined;
  onAbort?: (() => void) | undefined;
}

function defaultBinaryCandidates(): string[] {
  const repoRoot = fileURLToPath(new URL('../../../', import.meta.url));
  const exe = process.platform === 'win32' ? 'wb-native-worker.exe' : 'wb-native-worker';
  return [
    path.join(repoRoot, '.workbench-local', 'native-target', 'debug', exe),
    path.join(repoRoot, '.workbench-local', 'native-target', 'release', exe),
    path.join(repoRoot, 'native', 'target', 'debug', exe),
    path.join(repoRoot, 'native', 'target', 'release', exe),
  ];
}

export function resolveSidecarBinaryPath(explicit?: string): string {
  const envBin = process.env.WB_NATIVE_WORKER_BIN;
  const chosen = explicit ?? envBin;
  if (chosen) return path.resolve(chosen);
  const candidates = defaultBinaryCandidates();
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  return candidates[0];
}

export class SidecarClient {
  readonly opts: SidecarClientOptions;
  private readonly binaryPath: string;
  private child: ChildProcess | null = null;
  private decoder = new FrameDecoder();
  private generation = 0;
  private readonly countedCrashedGens = new Set<number>();
  private readonly pending = new Map<string | number, PendingEntry>();
  private _consecutiveCrashes = 0;
  private _circuitState: 'closed' | 'circuit_open' = CIRCUIT_CLOSED;
  private _spawnCount = 0;
  private requestSeq = 0;
  private _totalRequests = 0;
  private _fallbackCount = 0;
  private stderrTail = '';
  private closed = false;
  private readonly crashThreshold: number;

  constructor(opts: SidecarClientOptions = {}) {
    this.opts = opts;
    this.binaryPath = resolveSidecarBinaryPath(opts.binaryPath ?? opts.sidecarPath ?? opts.binary);
    this.crashThreshold = Math.max(1, opts.crashThreshold ?? 3);
  }

  get binary(): string {
    return this.binaryPath;
  }

  get circuitOpen(): boolean {
    return this._circuitState === CIRCUIT_OPEN;
  }

  get circuitState(): 'closed' | 'circuit_open' {
    return this._circuitState;
  }

  get consecutiveCrashes(): number {
    return this._consecutiveCrashes;
  }

  get spawnCount(): number {
    return this._spawnCount;
  }

  get currentPid(): number | null {
    return this.alivePid();
  }

  private alivePid(): number | null {
    if (this.child && this.child.exitCode === null && !this.child.killed && typeof this.child.pid === 'number') {
      return this.child.pid;
    }
    return null;
  }

  getState(): SidecarClientState {
    return {
      circuit: this._circuitState,
      circuitState: this._circuitState,
      circuitOpen: this.circuitOpen,
      consecutiveCrashes: this._consecutiveCrashes,
      spawnCount: this._spawnCount,
      currentPid: this.alivePid(),
      pendingCount: this.pending.size,
      totalRequests: this._totalRequests,
      fallbackCount: this._fallbackCount,
    };
  }

  private spawnSidecar(): ChildProcess {
    if (this.closed) throw new Error('SidecarClient is closed');
    const spawnImpl = this.opts.spawnFn ?? (spawn as unknown as SpawnFn);
    const env: NodeJS.ProcessEnv = { ...process.env };
    if (this.opts.env) {
      for (const [k, v] of Object.entries(this.opts.env)) {
        if (v === undefined) delete env[k];
        else env[k] = v;
      }
    }
    const args = [...(this.opts.args ?? [])];
    const child = spawnImpl(this.binaryPath, args, {
      stdio: ['pipe', 'pipe', 'pipe'],
      env,
      shell: false,
      cwd: this.opts.cwd,
      detached: process.platform !== 'win32',
    });

    this.child = child;
    this.generation += 1;
    const gen = this.generation;
    this._spawnCount += 1;
    this.decoder = new FrameDecoder();
    this.stderrTail = '';

    child.stdout?.on('data', (chunk: Buffer) => {
      if (this.closed) return;
      try {
        const messages = this.decoder.push(chunk);
        for (const m of messages) this.onFrameMessage(gen, m);
      } catch (err) {
        this.failGeneration(gen, err instanceof Error ? err : new SidecarProtocolError('protocol_error', String(err)));
      }
    });

    child.stderr?.on('data', (chunk: Buffer) => {
      this.stderrTail = (this.stderrTail + chunk.toString('utf8')).slice(-16_384);
    });

    child.on('error', (err: Error) => {
      this.failGeneration(gen, new SidecarCrashedError(`sidecar spawn/process error: ${err.message}`, { stderrTail: this.stderrTail }));
    });

    child.on('exit', (code: number | null, signal: NodeJS.Signals | null) => {
      if (this.child === child) this.child = null;
      if (this.closed) {
        this.rejectGenPending(gen, new SidecarCrashedError('sidecar closed', { exitCode: code, signal }));
        return;
      }
      if (this.countedCrashedGens.has(gen)) {
        this.rejectGenPending(gen, new SidecarCrashedError('sidecar process exited after failure', { exitCode: code, signal }));
        return;
      }
      this.failGeneration(gen, new SidecarCrashedError(
        `sidecar exited unexpectedly (code=${String(code)}, signal=${String(signal)})`,
        { exitCode: code, signal, stderrTail: this.stderrTail },
      ));
    });

    return child;
  }

  private killChildGroup(child: ChildProcess): void {
    const pid = child.pid;
    if (pid && process.platform !== 'win32') {
      try {
        process.kill(-pid, 'SIGKILL');
        return;
      } catch {
        // Fall back to direct child kill below.
      }
    }
    try { child.kill('SIGKILL'); } catch { /* already dead */ }
  }

  private ensureProcess(): ChildProcess {
    if (this.child && this.child.exitCode === null && !this.child.killed) return this.child;
    return this.spawnSidecar();
  }

  private rejectGenPending(gen: number, err: Error): void {
    for (const [id, entry] of Array.from(this.pending.entries())) {
      if (entry.gen !== gen) continue;
      this.pending.delete(id);
      clearTimeout(entry.timer);
      if (entry.signal && entry.onAbort) entry.signal.removeEventListener('abort', entry.onAbort);
      entry.reject(err);
    }
  }

  private failGeneration(gen: number, err: Error): void {
    if (this.closed) {
      this.rejectGenPending(gen, err);
      return;
    }
    const alreadyCounted = this.countedCrashedGens.has(gen);
    if (!alreadyCounted) {
      this.countedCrashedGens.add(gen);
      this._consecutiveCrashes += 1;
      if (this._consecutiveCrashes >= this.crashThreshold) {
        this._circuitState = CIRCUIT_OPEN;
      }
    }
    const child = this.child;
    if (child) this.child = null;
    this.rejectGenPending(gen, err);
    if (child && child.exitCode === null) this.killChildGroup(child);
  }

  private onFrameMessage(gen: number, msg: Record<string, unknown>): void {
    if (msg.id === undefined || msg.id === null) return;
    const id = msg.id as string | number;
    const entry = this.pending.get(id);
    if (!entry || entry.gen !== gen) return;

    this.pending.delete(id);
    clearTimeout(entry.timer);
    if (entry.signal && entry.onAbort) entry.signal.removeEventListener('abort', entry.onAbort);

    // A valid response frame from a live child proves the process is healthy -> reset consecutive crash streak.
    this._consecutiveCrashes = 0;
    const envelope: SidecarRequestEnvelope = { id };
    if ('result' in msg) envelope.result = msg.result;
    if ('error' in msg && msg.error !== null && msg.error !== undefined) envelope.error = msg.error;
    entry.resolve(envelope);
  }

  private executeWithTimeout(method: string, params: unknown, timeoutMs: number, signal?: AbortSignal): Promise<SidecarRequestEnvelope> {
    const child = this.ensureProcess();
    const gen = this.generation;
    this._totalRequests += 1;

    return new Promise<SidecarRequestEnvelope>((resolve, reject) => {
      const id = `req_${++this.requestSeq}`;
      const entry: PendingEntry = {
        gen,
        method,
        resolve,
        reject,
        timer: setTimeout(() => {
          this.failGeneration(gen, new SidecarTimeoutError(`sidecar method '${method}' timed out after ${timeoutMs}ms`, timeoutMs));
        }, timeoutMs),
      };
      if (signal) {
        entry.signal = signal;
        entry.onAbort = () => {
          // Cooperative cancel frame first; caller-side abort rejects this request without killing unrelated healthy work.
          try {
            child.stdin?.write(encodeFrame({ id, cancel: true }));
          } catch { /* ignore */ }
          if (this.pending.get(id) === entry) {
            this.pending.delete(id);
            clearTimeout(entry.timer);
            reject(new SidecarTimeoutError(`request ${String(id)} (${method}) aborted by caller signal`, timeoutMs));
          }
        };
        if (signal.aborted) {
          clearTimeout(entry.timer);
          reject(new SidecarTimeoutError(`request aborted before send (${method})`, timeoutMs));
          return;
        }
        signal.addEventListener('abort', entry.onAbort, { once: true });
      }

      this.pending.set(id, entry);
      try {
        const frame = encodeFrame({ id, method, params: params === undefined ? {} : params });
        child.stdin?.write(frame, (err: Error | null | undefined) => {
          if (err && this.pending.get(id) === entry) {
            this.failGeneration(gen, new SidecarCrashedError(`sidecar stdin write failed: ${err.message}`));
          }
        });
      } catch (err) {
        this.failGeneration(gen, err instanceof Error ? err : new SidecarCrashedError(String(err)));
      }
    });
  }

  private resolveFallbackFn(
    method: string,
    params: unknown,
    callFallback?: (params: unknown, reason?: string) => unknown | Promise<unknown>,
  ): ((reason: string) => Promise<unknown>) | null {
    if (callFallback) return (reason) => Promise.resolve(callFallback(params, reason));
    const specific = this.opts.fallbacks?.[method];
    if (specific !== undefined) {
      if (typeof specific === 'function') {
        const fn = specific as FallbackHandler;
        return (reason) => Promise.resolve(fn(params, reason));
      }
      return () => Promise.resolve(specific);
    }
    if (this.opts.fallback) {
      const general = this.opts.fallback;
      return (reason) => Promise.resolve(general(method, params, reason));
    }
    return null;
  }

  async request(method: string, params?: unknown, opts?: { timeoutMs?: number; signal?: AbortSignal }): Promise<SidecarRequestEnvelope> {
    if (this.closed) throw new Error('SidecarClient is closed');
    if (this.circuitOpen) throw new SidecarCircuitOpenError();
    const timeoutMs = opts?.timeoutMs ?? this.opts.requestTimeoutMs ?? this.opts.timeoutMs ?? 5_000;
    const env = await this.executeWithTimeout(method, params, timeoutMs, opts?.signal);
    if (env.error !== undefined && env.error !== null) {
      const msg = env.error && typeof env.error === 'object'
        ? String((env.error as Record<string, unknown>).message ?? JSON.stringify(env.error))
        : String(env.error);
      throw new SidecarRpcError(msg, env.error);
    }
    return env;
  }

  async call<T = unknown>(method: string, params?: unknown, opts?: SidecarCallOptions): Promise<T> {
    if (this.closed) throw new Error('SidecarClient is closed');
    const timeoutMs = opts?.timeoutMs ?? this.opts.requestTimeoutMs ?? this.opts.timeoutMs ?? 5_000;
    const maxRestarts = opts?.maxTimeoutRestartsPerCall ?? this.opts.maxTimeoutRestartsPerCall ?? 1;
    const fallback = this.resolveFallbackFn(method, params, opts?.fallback);

    if (this.circuitOpen) {
      this._fallbackCount += 1;
      if (fallback) return (await fallback('circuit_open')) as T;
      throw new SidecarCircuitOpenError();
    }

    let timeoutRestartsUsed = 0;
    for (;;) {
      if (this.circuitOpen) {
        this._fallbackCount += 1;
        if (fallback) return (await fallback('circuit_open')) as T;
        throw new SidecarCircuitOpenError();
      }
      try {
        const env = await this.executeWithTimeout(method, params, timeoutMs, opts?.signal);
        if (env.error !== undefined && env.error !== null) {
          const msg = env.error && typeof env.error === 'object'
            ? String((env.error as Record<string, unknown>).message ?? JSON.stringify(env.error))
            : String(env.error);
          throw new SidecarRpcError(msg, env.error);
        }
        return env.result as T;
      } catch (err) {
        if (err instanceof SidecarRpcError) throw err;

        if (err instanceof SidecarTimeoutError) {
          if (this.circuitOpen) {
            this._fallbackCount += 1;
            if (fallback) return (await fallback('circuit_open_after_timeout')) as T;
            throw new SidecarCircuitOpenError('circuit opened after timeout kills');
          }
          // Timeout already killed child in failGeneration. Restart once and retry once, then TS fallback.
          if (timeoutRestartsUsed < maxRestarts) {
            timeoutRestartsUsed += 1;
            continue;
          }
          if (fallback) {
            this._fallbackCount += 1;
            return (await fallback('timeout_after_restart_exhausted')) as T;
          }
          throw err;
        }

        if (err instanceof SidecarProtocolError) {
          if (this.circuitOpen) {
            this._fallbackCount += 1;
            if (fallback) return (await fallback('protocol_error_circuit_open')) as T;
            throw new SidecarCircuitOpenError();
          }
          if (timeoutRestartsUsed < maxRestarts) {
            timeoutRestartsUsed += 1;
            continue;
          }
          if (fallback) {
            this._fallbackCount += 1;
            return (await fallback('protocol_error')) as T;
          }
          throw err;
        }

        // Process crash or unexpected exit: current crashing call fails with crash error; subsequent calls hit circuitOpen branch.
        if (opts?.fallbackOnCrash ?? this.opts.fallbackOnCrash ?? false) {
          if (fallback) {
            this._fallbackCount += 1;
            return (await fallback(this.circuitOpen ? 'circuit_open' : 'sidecar_crash')) as T;
          }
        }
        throw err;
      }
    }
  }

  async cancel(id: string | number): Promise<void> {
    if (this.closed || !this.child || !this.child.stdin) return;
    try {
      this.child.stdin.write(encodeFrame({ id, cancel: true }));
    } catch { /* process may have exited */ }
  }

  async close(): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    const err = new Error('SidecarClient closed');
    for (const entry of this.pending.values()) {
      clearTimeout(entry.timer);
      if (entry.signal && entry.onAbort) entry.signal.removeEventListener('abort', entry.onAbort);
      entry.reject(err);
    }
    this.pending.clear();

    const child = this.child;
    this.child = null;
    if (child && child.exitCode === null) {
      await new Promise<void>((resolve) => {
        let finished = false;
        const done = () => {
          if (finished) return;
          finished = true;
          clearTimeout(timer);
          resolve();
        };
        const timer = setTimeout(done, 1_000);
        child.once('exit', done);
        this.killChildGroup(child);
      });
    }
  }

  dispose(): Promise<void> {
    return this.close();
  }
}
