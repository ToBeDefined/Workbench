import { randomUUID } from 'node:crypto';
import { ChunkReassembler, OMP_MAX_FRAME_BYTES, OMP_MAX_REASSEMBLED_BYTES, DEFAULT_CHUNK_TIMEOUT_MS } from './chunks.js';
import { OmpModelRestoreError, OmpRpcError, toOmpRpcError } from './errors.js';
import { WireTransport, type ReadableLike, type WritableLike } from './transport.js';
import type { WireLogger } from './wire-log.js';

export type { ReadableLike, WritableLike } from './transport.js';

export interface ResponseFrame {
  type: 'response';
  id?: string;
  command: string;
  success: boolean;
  data?: unknown;
  error?: string;
  code?: string;
}

export interface OmpRpcStreams {
  stdout: ReadableLike;
  stdin: WritableLike;
  stderr?: ReadableLike;
  exited?: Promise<{ code: number | null; signal?: string | null }>;
}

export interface OmpRequestOptions {
  timeoutMs?: number;
  signal?: AbortSignal;
}

export interface OmpRpcClientOptions {
  maxFrameBytes?: number;
  maxReassembledFrameBytes?: number;
  handshakeTimeoutMs?: number;
  defaultRequestTimeoutMs?: number;
  chunkTimeoutMs?: number;
  stderrTailLimit?: number;
  maxLineBytes?: number;
  maxEarlyFrames?: number;
  wireLogger?: WireLogger;
}

export interface CloseInfo {
  reason: string;
  code: number | null;
  error?: OmpRpcError;
}

interface PendingEntry {
  id: string;
  command: string;
  resolve: (frame: ResponseFrame) => void;
  reject: (err: unknown) => void;
  timer: ReturnType<typeof setTimeout> | null;
  signal?: AbortSignal;
  onAbort?: () => void;
}

export type ClientState = 'starting' | 'negotiating' | 'ready' | 'closed';

function deferred<T>(): { promise: Promise<T>; resolve: (v: T) => void; reject: (e: unknown) => void } {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

/**
 * omp RPC v2 request multiplexer and stream dispatcher over stdio NDJSON.
 * - Waits for `ready` then negotiates protocol v2 (`negotiate_protocol`).
 * - Correlates command `response` frames strictly by `id` (never FIFO order).
 * - Streams non-response frames (and `ready`) via `onFrame` without blocking command responses.
 * - Strictly reassembles `rpc_chunk` sequences; enforces send-side maxFrameBytes (< 1 MiB by default).
 */
export class OmpRpcClient {
  private readonly streams: OmpRpcStreams;
  private readonly options: OmpRpcClientOptions;
  private readonly transport: WireTransport;
  private reassembler: ChunkReassembler;
  private readonly pending = new Map<string, PendingEntry>();
  private readonly frameListeners = new Set<(frame: Record<string, unknown>) => void>();
  private readonly errorListeners = new Set<(err: OmpRpcError) => void>();
  private readonly closeListeners = new Set<(info: CloseInfo) => void>();
  private earlyFrames: Record<string, unknown>[] = [];
  private readonly preReadyFrameTypes: string[] = [];
  private stderrTailText = '';
  private readyFrameRaw: Record<string, unknown> | null = null;
  private clientState: ClientState = 'starting';
  private negotiatedProtocolVersion = 1;
  private currentMaxFrameBytes: number;
  private currentMaxReassembledBytes: number;
  private chunkTimer: ReturnType<typeof setInterval> | null = null;
  private handshakeTimer: ReturnType<typeof setTimeout> | null = null;
  private closedInfo: CloseInfo | null = null;
  private idCounter = 0;
  private exitInfo: { code: number | null; signal?: string | null } | null = null;
  private readonly readyDeferred = deferred<void>();
  private readonly closeDeferred = deferred<CloseInfo>();

  readonly whenClosed: Promise<CloseInfo>;
  readonly ready: Promise<void>;

  private constructor(streams: OmpRpcStreams, options: OmpRpcClientOptions) {
    this.streams = streams;
    this.options = options;
    this.currentMaxFrameBytes = options.maxFrameBytes ?? OMP_MAX_FRAME_BYTES;
    this.currentMaxReassembledBytes = options.maxReassembledFrameBytes ?? OMP_MAX_REASSEMBLED_BYTES;
    this.whenClosed = this.closeDeferred.promise;
    this.ready = this.readyDeferred.promise;
    // Prevent unhandled rejection warnings if callers never await client.ready after a failed connect().
    this.readyDeferred.promise.catch(() => {});

    this.reassembler = new ChunkReassembler({
      maxFrameBytes: options.maxFrameBytes ?? OMP_MAX_FRAME_BYTES,
      maxReassembledFrameBytes: this.currentMaxReassembledBytes,
      chunkTimeoutMs: options.chunkTimeoutMs ?? DEFAULT_CHUNK_TIMEOUT_MS,
    });

    this.transport = new WireTransport({
      stdout: streams.stdout,
      stdin: streams.stdin,
      ...(streams.stderr !== undefined ? { stderr: streams.stderr } : {}),
      maxLineBytes: options.maxLineBytes ?? Math.max(OMP_MAX_FRAME_BYTES, options.maxFrameBytes ?? 0),
      maxFrameBytes: this.currentMaxFrameBytes,
      onFrame: (f) => this.handleIncomingFrame(f),
      onProtocolError: (err) => this.handleTransportProtocolError(err),
      onStdoutEnd: () => this.handleStdoutEnd(),
      onStderrChunk: (buf) => this.appendStderr(buf),
    });
    this.transport.start();
    this.startChunkWatchdog();

    if (streams.exited) {
      streams.exited.then(
        (info) => {
          this.exitInfo = info;
          if (this.clientState !== 'closed' && this.clientState !== 'ready') {
            this.failStartupOrHandleExit(info);
          } else if (this.clientState !== 'closed') {
            this.handleDisconnect(this.makeExitError('process_exited', info), 'process_exited');
          }
        },
        () => {},
      );
    }
  }

  static async connect(streams: OmpRpcStreams, opts: OmpRpcClientOptions = {}): Promise<OmpRpcClient> {
    const client = new OmpRpcClient(streams, opts);
    try {
      await client.performHandshake();
      return client;
    } catch (err) {
      client.close();
      throw err;
    }
  }

  private startChunkWatchdog(): void {
    const timeoutMs = this.options.chunkTimeoutMs ?? DEFAULT_CHUNK_TIMEOUT_MS;
    const intervalMs = Math.max(25, Math.min(2000, Math.floor(timeoutMs / 3)));
    this.chunkTimer = setInterval(() => {
      if (this.clientState === 'closed') return;
      const expired = this.reassembler.expireIfStale();
      if (expired) {
        const oe = toOmpRpcError(expired, 'chunk_timeout');
        this.notifyError(oe);
        this.handleDisconnect(oe, 'chunk_timeout');
      }
    }, intervalMs);
    this.chunkTimer.unref?.();
  }

  private async performHandshake(): Promise<void> {
    const timeoutMs = this.options.handshakeTimeoutMs ?? 20_000;

    // 1. Wait for `ready` (reject early if child exits or stdout closes during startup).
    let readyTimer: ReturnType<typeof setTimeout> | null = null;
    try {
      await new Promise<void>((resolve, reject) => {
        const check = () => {
          if (this.readyFrameRaw) {
            cleanup();
            resolve();
            return;
          }
          if (this.closedInfo) {
            cleanup();
            reject(this.buildStartupClosedError());
          }
        };
        const cleanup = () => {
          if (readyTimer) clearTimeout(readyTimer);
          this.readyWatchers.delete(check);
        };
        this.readyWatchers.add(check);
        readyTimer = setTimeout(() => {
          cleanup();
          reject(
            new OmpRpcError({
              domainCode: 'TIMEOUT',
              reasonCode: 'ready_timeout',
              retryable: false,
              message: `Timed out waiting for omp ready frame after ${timeoutMs}ms. stderrTail: ${this.stderrTailText.slice(-400)}`,
              stderrTail: this.stderrTailText,
              details: {
                stderrTail: this.stderrTailText,
                preReadyFrameTypes: [...this.preReadyFrameTypes],
              },
            }),
          );
        }, timeoutMs);
        readyTimer.unref?.();
        check();
      });
    } catch (err) {
      this.handleDisconnect(toOmpRpcError(err, 'ready_timeout'), 'handshake_failed');
      throw err;
    }

    const readyFrame = this.readyFrameRaw!;
    const supported = readyFrame.supportedProtocolVersions;
    if (Array.isArray(supported) && !supported.includes(2)) {
      const e = new OmpRpcError({
        domainCode: 'UNSUPPORTED_CAPABILITY',
        reasonCode: 'protocol_v2_unsupported',
        retryable: false,
        message: `omp server does not support RPC protocol v2 (supportedProtocolVersions=${JSON.stringify(supported)})`,
        details: { supportedProtocolVersions: supported },
      });
      this.handleDisconnect(e, 'protocol_v2_unsupported');
      throw e;
    }

    if (this.options.maxFrameBytes === undefined && typeof readyFrame.maxFrameBytes === 'number' && readyFrame.maxFrameBytes > 0) {
      this.currentMaxFrameBytes = Math.floor(readyFrame.maxFrameBytes);
    }
    if (this.options.maxReassembledFrameBytes === undefined && typeof readyFrame.maxReassembledFrameBytes === 'number' && readyFrame.maxReassembledFrameBytes > 0) {
      this.currentMaxReassembledBytes = Math.floor(readyFrame.maxReassembledFrameBytes);
    }
    this.transport.setMaxFrameBytes(this.currentMaxFrameBytes);
    this.reassembler = new ChunkReassembler({
      maxFrameBytes: this.currentMaxFrameBytes,
      maxReassembledFrameBytes: this.currentMaxReassembledBytes,
      minChunkedByteLength: this.currentMaxFrameBytes,
      chunkTimeoutMs: this.options.chunkTimeoutMs ?? DEFAULT_CHUNK_TIMEOUT_MS,
    });

    // Ensure buffered pre-ready frames and `ready` are replayed to the first subscriber on onFrame().
    const readyObj = this.readyFrameRaw as Record<string, unknown>;
    this.earlyFrames = [readyObj, ...this.earlyFrames.filter((f) => f.type !== 'ready')];

    this.clientState = 'negotiating';
    try {
      const negResp = await this.performRequest(
        { type: 'negotiate_protocol', protocolVersion: 2 },
        { timeoutMs },
      );
      if (!negResp.success || negResp.data === undefined || (negResp.data as Record<string, unknown>).protocolVersion !== 2) {
        throw new OmpRpcError({
          domainCode: 'UNSUPPORTED_CAPABILITY',
          reasonCode: 'protocol_v2_rejected',
          retryable: false,
          message: `omp rejected negotiate_protocol(2): success=${negResp.success}, error=${negResp.error || ''}, data=${JSON.stringify(negResp.data ?? null)}`,
          details: { response: negResp },
        });
      }
      this.negotiatedProtocolVersion = 2;
      this.clientState = 'ready';
      this.readyDeferred.resolve();
    } catch (err) {
      const oe = err instanceof OmpRpcError ? err : toOmpRpcError(err, 'negotiate_failed');
      this.handleDisconnect(oe, 'handshake_failed');
      throw oe;
    }
  }

  private readonly readyWatchers = new Set<() => void>();

  private handleIncomingFrame(frame: Record<string, unknown>): void {
    if (this.clientState === 'closed') return;

    if (!this.readyFrameRaw) {
      if (frame.type === 'ready') {
        this.readyFrameRaw = frame;
        for (const w of [...this.readyWatchers]) w();
        return;
      }
      if (this.preReadyFrameTypes.length < 64) this.preReadyFrameTypes.push(String(frame.type));
      if (this.earlyFrames.length < this.maxEarlyBuffer()) this.earlyFrames.push(frame);
      return;
    }

    // ALL frames pass through ChunkReassembler so interleaved non-chunk frames inside a chunk sequence are caught.
    let complete: Record<string, unknown> | undefined;
    try {
      complete = this.reassembler.push(frame);
    } catch (err) {
      const oe = toOmpRpcError(err, 'chunk_sequence_error');
      this.notifyError(oe);
      this.handleDisconnect(oe, 'chunk_protocol_error');
      return;
    }
    if (!complete) return;

    this.safeRecord('in', complete);

    if (complete.type === 'response') {
      const rid = typeof complete.id === 'string' ? complete.id : undefined;
      if (rid && this.pending.has(rid)) {
        const entry = this.pending.get(rid)!;
        this.cleanupPending(entry);
        entry.resolve(complete as unknown as ResponseFrame);
        return;
      }
      // Unknown-id response (e.g. server error with no matching pending request): surface to error listeners for visibility.
      if (complete.success === false && typeof complete.id !== 'string') {
        this.notifyError(
          new OmpRpcError({
            domainCode: 'INFRA_ERROR',
            reasonCode: 'uncorrelated_error_response',
            retryable: false,
            message: `Uncorrelated omp error response: ${String(complete.error || '')}`,
            details: { response: complete },
          }),
        );
      }
      return;
    }

    this.emitFrame(complete);
  }

  private safeRecord(dir: 'in' | 'out', frame: Record<string, unknown>): void {
    try {
      this.options.wireLogger?.record(dir, frame);
    } catch {
      // Wire logging failures must never affect protocol processing.
    }
  }

  private maxEarlyBuffer(): number {
    return this.options.maxEarlyFrames ?? 1000;
  }

  private emitFrame(frame: Record<string, unknown>): void {
    if (this.frameListeners.size === 0) {
      if (this.earlyFrames.length < this.maxEarlyBuffer()) this.earlyFrames.push(frame);
      return;
    }
    for (const listener of [...this.frameListeners]) {
      try { listener(frame); } catch { /* subscriber error must not break protocol loop */ }
    }
  }

  private appendStderr(buf: Buffer): void {
    const limit = this.options.stderrTailLimit ?? 16 * 1024;
    this.stderrTailText += buf.toString('utf8');
    if (this.stderrTailText.length > limit) this.stderrTailText = this.stderrTailText.slice(-limit);
  }

  private handleTransportProtocolError(err: Error): void {
    const oe = toOmpRpcError(err, 'transport_protocol_error');
    this.notifyError(oe);
  }

  private notifyError(err: OmpRpcError): void {
    for (const listener of [...this.errorListeners]) {
      try { listener(err); } catch {}
    }
  }

  private handleStdoutEnd(): void {
    if (this.clientState === 'closed') return;
    if (this.clientState !== 'ready') {
      // Give process exit code a microtask turn to be recorded from streams.exited if pending.
      queueMicrotask(() => {
        if (this.clientState === 'closed') return;
        if (this.clientState !== 'ready') {
          const err = this.buildStartupClosedError();
          this.handleDisconnect(err, 'omp_exited_before_ready');
        }
      });
      return;
    }
    this.handleDisconnect(this.makeExitError('omp_stdout_closed', this.exitInfo), 'stdout_closed');
  }

  private failStartupOrHandleExit(info: { code: number | null; signal?: string | null }): void {
    if (this.clientState === 'closed') return;
    // Flush stderr microtasks queued before exit notification, then reject startup.
    queueMicrotask(() => {
      if (this.clientState === 'closed' || this.clientState === 'ready') return;
      const err = this.buildStartupClosedError();
      this.handleDisconnect(err, 'startup_process_exited');
    });
  }

  private makeExitError(reasonCode: string, info: { code: number | null; signal?: string | null } | null): OmpRpcError {
    return new OmpRpcError({
      domainCode: 'INFRA_ERROR',
      reasonCode,
      retryable: false,
      message: `omp RPC stream closed (exitCode=${String(info?.code ?? null)}, signal=${String(info?.signal ?? null)}). stderrTail: ${this.stderrTailText.slice(-400)}`,
      stderrTail: this.stderrTailText,
      details: {
        exitCode: info?.code ?? null,
        signal: info?.signal ?? null,
        stderrTail: this.stderrTailText,
      },
    });
  }

  private buildStartupClosedError(): OmpRpcError {
    const code = this.exitInfo?.code ?? null;
    const stderr = this.stderrTailText;
    if (code === 1) {
      return new OmpModelRestoreError({ exitCode: code, signal: this.exitInfo?.signal ?? null, stderrTail: stderr });
    }
    return new OmpRpcError({
      domainCode: 'INFRA_ERROR',
      reasonCode: code !== null ? 'omp_exited_before_ready' : 'omp_closed_before_ready',
      retryable: false,
      message: `omp exited or closed stdout before RPC handshake completed (exitCode=${String(code)}, signal=${String(this.exitInfo?.signal ?? null)}). stderrTail: ${stderr.slice(-400)}`,
      stderrTail: stderr,
      details: {
        exitCode: code,
        signal: this.exitInfo?.signal ?? null,
        stderrTail: stderr,
        preReadyFrameTypes: [...this.preReadyFrameTypes],
      },
    });
  }

  private handleDisconnect(err: OmpRpcError, reason: string): void {
    if (this.clientState === 'closed') return;
    this.clientState = 'closed';
    if (this.handshakeTimer) {
      clearTimeout(this.handshakeTimer);
      this.handshakeTimer = null;
    }
    if (this.chunkTimer) {
      clearInterval(this.chunkTimer);
      this.chunkTimer = null;
    }
    this.reassembler.reset();

    for (const entry of [...this.pending.values()]) {
      this.cleanupPending(entry);
      entry.reject(err);
    }
    this.pending.clear();

    this.transport.close();
    if (this.options.wireLogger) {
      this.options.wireLogger.flush().catch(() => {});
    }

    const code = this.exitInfo?.code ?? null;
    const info: CloseInfo = { reason, code, error: err };
    this.closedInfo = info;
    for (const listener of [...this.closeListeners]) {
      try { listener(info); } catch {}
    }
    this.closeDeferred.resolve(info);
    this.readyDeferred.reject(err);
    for (const w of [...this.readyWatchers]) {
      try { w(); } catch {}
    }
  }

  private cleanupPending(entry: PendingEntry): void {
    this.pending.delete(entry.id);
    if (entry.timer) {
      clearTimeout(entry.timer);
      entry.timer = null;
    }
    if (entry.signal && entry.onAbort) entry.signal.removeEventListener('abort', entry.onAbort);
  }

  private mintId(): string {
    this.idCounter += 1;
    return `wb_${this.idCounter}_${randomUUID()}`;
  }

  private async performRequest(cmd: Record<string, unknown>, opts: OmpRequestOptions): Promise<ResponseFrame> {
    if (this.clientState === 'closed') {
      throw this.closedInfo?.error ?? new OmpRpcError({ domainCode: 'CANCELLED', reasonCode: 'client_closed', retryable: false, message: 'OmpRpcClient is closed' });
    }
    if (opts.signal?.aborted) {
      throw new OmpRpcError({ domainCode: 'CANCELLED', reasonCode: 'request_aborted_before_send', retryable: false, message: `Request aborted before send (${String(cmd.type)})` });
    }

    const outgoing: Record<string, unknown> = { ...cmd };
    let id: string;
    if (typeof cmd.id === 'string' && cmd.id.length > 0) {
      if (this.pending.has(cmd.id)) {
        throw new OmpRpcError({
          domainCode: 'IDEMPOTENCY_CONFLICT',
          reasonCode: 'duplicate_inflight_request_id',
          retryable: false,
          message: `Request id "${cmd.id}" is already in flight`,
          details: { requestId: cmd.id },
        });
      }
      id = cmd.id;
    } else {
      do {
        id = this.mintId();
      } while (this.pending.has(id));
    }
    outgoing.id = id;

    return new Promise<ResponseFrame>((resolve, reject) => {
      const timeoutMs = opts.timeoutMs ?? this.options.defaultRequestTimeoutMs ?? 30_000;
      const entry: PendingEntry = {
        id,
        command: String(cmd.type),
        resolve,
        reject,
        timer: null,
        ...(opts.signal !== undefined ? { signal: opts.signal } : {}),
      };
      if (timeoutMs > 0) {
        entry.timer = setTimeout(() => {
          if (!this.pending.has(id)) return;
          this.cleanupPending(entry);
          entry.reject(
            new OmpRpcError({
              domainCode: 'TIMEOUT',
              reasonCode: 'request_timeout',
              retryable: false,
              message: `omp command "${String(cmd.type)}" (id=${id}) timed out after ${timeoutMs}ms`,
              details: { command: String(cmd.type), requestId: id, timeoutMs },
            }),
          );
        }, timeoutMs);
        entry.timer.unref?.();
      }
      if (opts.signal) {
        const onAbort = () => {
          if (!this.pending.has(id)) return;
          this.cleanupPending(entry);
          entry.reject(new OmpRpcError({ domainCode: 'CANCELLED', reasonCode: 'request_aborted', retryable: false, message: `Request "${String(cmd.type)}" (id=${id}) aborted by signal`, details: { command: String(cmd.type), requestId: id } }));
        };
        entry.onAbort = onAbort;
        opts.signal.addEventListener('abort', onAbort, { once: true });
      }

      this.pending.set(id, entry);
      try {
        // transport.send enforces byteLength < maxFrameBytes BEFORE touching stdin.
        this.transport.send(outgoing);
      } catch (err) {
        this.cleanupPending(entry);
        reject(err);
        return;
      }
      this.safeRecord('out', outgoing);
    });
  }

  /** Sends a command with unique id injection and awaits its matching `response` frame by id. */
  async request(cmd: Record<string, unknown>, opts: OmpRequestOptions = {}): Promise<ResponseFrame> {
    if (this.clientState === 'starting' || this.clientState === 'negotiating') {
      await this.ready;
    }
    return this.performRequest(cmd, opts);
  }

  /** Subscribe to non-response logical frames (`ready`, agent events, host requests, prompt_result, session_settled, etc.). */
  onFrame(listener: (frame: Record<string, unknown>) => void): () => void {
    this.frameListeners.add(listener);
    if (this.earlyFrames.length > 0) {
      const backlog = this.earlyFrames.splice(0);
      for (const f of backlog) {
        try { listener(f); } catch {}
      }
    }
    return () => {
      this.frameListeners.delete(listener);
    };
  }

  onError(listener: (err: OmpRpcError) => void): () => void {
    this.errorListeners.add(listener);
    return () => { this.errorListeners.delete(listener); };
  }

  onClose(listener: (info: CloseInfo) => void): () => void {
    this.closeListeners.add(listener);
    return () => { this.closeListeners.delete(listener); };
  }

  get state(): ClientState {
    return this.clientState;
  }

  get isReady(): boolean {
    return this.clientState === 'ready';
  }

  get protocolVersion(): number {
    return this.negotiatedProtocolVersion;
  }

  get maxFrameBytes(): number {
    return this.currentMaxFrameBytes;
  }

  get maxReassembledFrameBytes(): number {
    return this.currentMaxReassembledBytes;
  }

  get stderrTail(): string {
    return this.stderrTailText;
  }

  get readyFrame(): Record<string, unknown> | null {
    return this.readyFrameRaw;
  }

  get pendingRequestCount(): number {
    return this.pending.size;
  }

  get activeTimerCount(): number {
    let count = 0;
    for (const e of this.pending.values()) if (e.timer !== null) count += 1;
    if (this.chunkTimer !== null) count += 1;
    if (this.handshakeTimer !== null) count += 1;
    return count;
  }

  get hasPendingChunks(): boolean {
    return this.reassembler.hasPending;
  }

  async close(opts: { endStdin?: boolean } = {}): Promise<void> {
    if (this.clientState !== 'closed') {
      this.handleDisconnect(
        new OmpRpcError({ domainCode: 'CANCELLED', reasonCode: 'client_closed', retryable: false, message: 'OmpRpcClient closed by caller' }),
        'client_closed',
      );
    }
    if (opts.endStdin !== false && this.streams.stdin.end) {
      try { this.streams.stdin.end(); } catch {}
    }
    if (this.options.wireLogger) {
      try { await this.options.wireLogger.flush(); } catch {}
    }
  }
}
