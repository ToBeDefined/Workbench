import { WebSocket, type RawData } from 'ws';
import { isLoopbackIp } from './rate-limit.js';

export interface WssClientTlsOptions {
  ca?: string | Buffer | Array<string | Buffer> | undefined;
  cert?: string | Buffer | undefined;
  key?: string | Buffer | undefined;
  servername?: string | undefined;
  minVersion?: string | undefined;
}

export type AuthProviderResult = string | Record<string, string> | { headers: Record<string, string> };
export type AuthProvider = () => Promise<AuthProviderResult> | AuthProviderResult;

export interface WssClientConnectOptions {
  url: string;
  tls?: WssClientTlsOptions | undefined;
  headers?: Record<string, string> | undefined;
  authProvider?: AuthProvider | undefined;
  authHeaders?: Record<string, string> | undefined;
  heartbeatMs?: number | undefined;
  connectTimeoutMs?: number | undefined;
  maxFrameBytes?: number | undefined;
  authFirstFrame?: unknown | (() => unknown) | undefined;
  onMessage?: ((data: string | Buffer, meta: { isBinary: boolean }) => void) | undefined;
  onClose?: ((code: number, reason: string) => void) | undefined;
  onOpen?: (() => void) | undefined;
  onError?: ((err: Error) => void) | undefined;
}

export type WssClientEventName = 'open' | 'message' | 'close' | 'error' | 'rtt' | 'disconnect' | 'pong';

export class WssClientError extends Error {
  readonly code: string;
  readonly causeError?: unknown | undefined;

  constructor(code: string, message: string, cause?: unknown) {
    super(message);
    this.name = 'WssClientError';
    this.code = code;
    this.causeError = cause;
  }
}

function normalizeHostname(host: string): string {
  return host.replace(/^\[|\]$/g, '').toLowerCase();
}

function toBufferClient(data: RawData): Buffer {
  if (Buffer.isBuffer(data)) return data;
  if (Array.isArray(data)) return Buffer.concat(data);
  return Buffer.from(data as ArrayBuffer);
}

export class WssClient {
  private opts: WssClientConnectOptions;
  private socket: WebSocket | null = null;
  private opened = false;
  private closedFlag = false;
  private rttMsValue: number | null = null;
  private lastPingSentAt = 0;
  private heartbeatTimer: ReturnType<typeof setInterval> | undefined;
  private closeResolve: (() => void) | null = null;
  private readonly closePromise: Promise<void>;

  readonly rttHistory: number[] = [];
  private readonly listeners = new Map<WssClientEventName, Set<(...args: unknown[]) => void>>();
  private readonly messageSubs = new Set<(data: string | Buffer, meta: { isBinary: boolean }) => void>();
  private readonly closeSubs = new Set<(code: number, reason: string) => void>();
  private readonly openSubs = new Set<() => void>();

  constructor(opts?: WssClientConnectOptions) {
    this.opts = opts ?? { url: '' };
    this.closePromise = new Promise<void>((resolve) => {
      this.closeResolve = resolve;
    });
  }

  static async connect(opts: WssClientConnectOptions): Promise<WssClient> {
    const client = new WssClient(opts);
    await client.connect(opts);
    return client;
  }

  get ws(): WebSocket | null {
    return this.socket;
  }

  get rawSocket(): WebSocket | null {
    return this.socket;
  }

  get readyState(): number {
    return this.socket ? this.socket.readyState : WebSocket.CLOSED;
  }

  get isOpen(): boolean {
    return Boolean(this.socket && this.socket.readyState === WebSocket.OPEN);
  }

  get rttMs(): number | null {
    return this.rttMsValue;
  }

  get lastRttMs(): number | null {
    return this.rttMsValue;
  }

  on(event: WssClientEventName, fn: (...args: unknown[]) => void): () => void {
    let set = this.listeners.get(event);
    if (!set) {
      set = new Set();
      this.listeners.set(event, set);
    }
    set.add(fn);
    return () => this.off(event, fn);
  }

  off(event: WssClientEventName, fn: (...args: unknown[]) => void): void {
    this.listeners.get(event)?.delete(fn);
  }

  private emitLocal(event: WssClientEventName, ...args: unknown[]): void {
    const set = this.listeners.get(event);
    if (!set) return;
    for (const fn of set) {
      try { fn(...args); } catch { /* isolate listener errors */ }
    }
  }

  onMessage(fn: (data: string | Buffer, meta: { isBinary: boolean }) => void): () => void {
    this.messageSubs.add(fn);
    return () => this.messageSubs.delete(fn);
  }

  onClose(fn: (code: number, reason: string) => void): () => void {
    this.closeSubs.add(fn);
    return () => this.closeSubs.delete(fn);
  }

  onOpen(fn: () => void): () => void {
    this.openSubs.add(fn);
    return () => this.openSubs.delete(fn);
  }

  async connect(opts?: Partial<WssClientConnectOptions>): Promise<this> {
    if (opts) this.opts = { ...this.opts, ...opts } as WssClientConnectOptions;
    if (this.opened || this.socket) return this;
    const url = this.opts.url;
    if (!url || typeof url !== 'string') {
      throw new WssClientError('WS_URL_REQUIRED', 'WssClient requires a valid ws:// or wss:// url');
    }

    let u: URL;
    try {
      u = new URL(url);
    } catch {
      throw new WssClientError('WS_URL_INVALID', `Invalid WebSocket URL: ${url}`);
    }
    if (u.protocol !== 'wss:' && u.protocol !== 'ws:') {
      throw new WssClientError('WS_SCHEME_INVALID', `Unsupported WebSocket scheme ${u.protocol}`);
    }
    if (u.protocol === 'ws:') {
      const h = normalizeHostname(u.hostname);
      const loopbackOk = h === '127.0.0.1' || h === '::1' || h === 'localhost' || isLoopbackIp(h);
      if (!loopbackOk) {
        throw new WssClientError('INSECURE_WS_FORBIDDEN', `Refusing plaintext ws:// to non-loopback host '${u.hostname}'; use wss:// with pinned CA`);
      }
    }

    let authHeaders: Record<string, string> = {};
    if (this.opts.authProvider) {
      const provided = await this.opts.authProvider();
      if (typeof provided === 'string') {
        const trimmed = provided.trim();
        if (trimmed) {
          const value = /^bearer\s+/i.test(trimmed) ? trimmed : `Bearer ${trimmed}`;
          authHeaders = { authorization: value };
        }
      } else if (provided && typeof provided === 'object') {
        if ('headers' in provided && provided.headers && typeof provided.headers === 'object') {
          authHeaders = { ...(provided as { headers: Record<string, string> }).headers };
        } else {
          authHeaders = { ...(provided as Record<string, string>) };
        }
      }
    }

    const headers: Record<string, string> = {
      ...this.opts.authHeaders,
      ...authHeaders,
      ...this.opts.headers,
    };

    const tls = this.opts.tls;
    const connectTimeoutMs = this.opts.connectTimeoutMs ?? 5_000;
    const wsOptions: Record<string, unknown> = {
      headers,
      perMessageDeflate: false,
      handshakeTimeout: connectTimeoutMs,
      maxPayload: this.opts.maxFrameBytes ?? 2 * 1024 * 1024,
    };

    if (u.protocol === 'wss:') {
      if (tls?.ca !== undefined) wsOptions.ca = tls.ca;
      if (tls?.cert !== undefined) wsOptions.cert = tls.cert;
      if (tls?.key !== undefined) wsOptions.key = tls.key;
      if (tls?.servername !== undefined) wsOptions.servername = tls.servername;
      wsOptions.minVersion = tls?.minVersion ?? 'TLSv1.2';
    }

    return new Promise<this>((resolve, reject) => {
      let settled = false;
      let ws: WebSocket;
      try {
        ws = new WebSocket(url, wsOptions as never);
      } catch (err) {
        reject(new WssClientError('WS_CONNECT_FAILED', err instanceof Error ? err.message : String(err), err));
        return;
      }
      this.socket = ws;

      const timer = setTimeout(() => {
        if (settled) return;
        settled = true;
        try { ws.terminate(); } catch { /* ignore */ }
        reject(new WssClientError('WS_CONNECT_TIMEOUT', `WebSocket connect timed out after ${connectTimeoutMs}ms`));
      }, connectTimeoutMs);

      ws.on('error', (err: Error) => {
        this.opts.onError?.(err);
        this.emitLocal('error', err);
        if (!settled) {
          settled = true;
          clearTimeout(timer);
          reject(new WssClientError('WS_HANDSHAKE_FAILED', err.message || 'WebSocket handshake failed', err));
        }
      });

      ws.on('open', () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        this.opened = true;
        this.closedFlag = false;
        this.attachOpenSocketHandlers(ws);
        if (this.opts.authFirstFrame !== undefined) {
          const frame = typeof this.opts.authFirstFrame === 'function' ? (this.opts.authFirstFrame as () => unknown)() : this.opts.authFirstFrame;
          try {
            ws.send(typeof frame === 'string' ? frame : JSON.stringify(frame));
          } catch { /* ignore */ }
        }
        if (this.opts.heartbeatMs !== undefined && this.opts.heartbeatMs > 0) {
          this.heartbeatTimer = setInterval(() => {
            if (ws.readyState !== WebSocket.OPEN) return;
            this.lastPingSentAt = Date.now();
            try {
              ws.ping();
              ws.send(JSON.stringify({ v: 1, type: 'ping', ts: this.lastPingSentAt }));
            } catch { /* ignore */ }
          }, this.opts.heartbeatMs);
          this.heartbeatTimer.unref?.();
        }
        this.opts.onOpen?.();
        for (const fn of this.openSubs) {
          try { fn(); } catch { /* ignore */ }
        }
        this.emitLocal('open');
        resolve(this);
      });
    });
  }

  private attachOpenSocketHandlers(ws: WebSocket): void {
    ws.on('pong', () => {
      if (this.lastPingSentAt > 0) {
        const rtt = Math.max(0, Date.now() - this.lastPingSentAt);
        this.rttMsValue = rtt;
        this.rttHistory.push(rtt);
        this.emitLocal('rtt', rtt);
      }
      this.emitLocal('pong');
    });

    ws.on('message', (data: RawData, isBinary: boolean) => {
      const buf = toBufferClient(data);
      if (!isBinary) {
        const text = buf.toString('utf8');
        try {
          const parsed = JSON.parse(text) as { v?: number; type?: string; ts?: number };
          if (parsed && typeof parsed === 'object' && parsed.v === 1 && parsed.type === 'ping') {
            if (ws.readyState === WebSocket.OPEN) {
              ws.send(JSON.stringify({ v: 1, type: 'pong', ts: typeof parsed.ts === 'number' ? parsed.ts : Date.now() }));
            }
            return;
          }
          if (parsed && typeof parsed === 'object' && parsed.v === 1 && parsed.type === 'pong') {
            if (typeof parsed.ts === 'number') {
              const rtt = Math.max(0, Date.now() - parsed.ts);
              this.rttMsValue = rtt;
              this.rttHistory.push(rtt);
              this.emitLocal('rtt', rtt);
            }
            return;
          }
        } catch {
          // normal text payload
        }
        const meta = { isBinary: false };
        this.opts.onMessage?.(text, meta);
        for (const fn of this.messageSubs) {
          try { fn(text, meta); } catch { /* ignore */ }
        }
        this.emitLocal('message', text, meta);
      } else {
        const meta = { isBinary: true };
        this.opts.onMessage?.(buf, meta);
        for (const fn of this.messageSubs) {
          try { fn(buf, meta); } catch { /* ignore */ }
        }
        this.emitLocal('message', buf, meta);
      }
    });

    ws.on('close', (code: number, reason: Buffer) => {
      this.cleanupAfterClose(code, reason.toString('utf8'));
    });
  }

  private cleanupAfterClose(code: number, reason: string): void {
    if (this.closedFlag) return;
    this.closedFlag = true;
    this.opened = false;
    if (this.heartbeatTimer !== undefined) clearInterval(this.heartbeatTimer);
    this.heartbeatTimer = undefined;
    this.opts.onClose?.(code, reason);
    for (const fn of this.closeSubs) {
      try { fn(code, reason); } catch { /* ignore */ }
    }
    this.emitLocal('close', code, reason);
    this.emitLocal('disconnect', code, reason);
    this.closeResolve?.();
  }

  send(data: string | Buffer | Record<string, unknown>): boolean {
    if (!this.socket || this.socket.readyState !== WebSocket.OPEN) return false;
    const payload = Buffer.isBuffer(data) || typeof data === 'string' ? data : JSON.stringify(data);
    try {
      this.socket.send(payload);
      return true;
    } catch {
      return false;
    }
  }

  sendJson(value: unknown): boolean {
    if (!this.socket || this.socket.readyState !== WebSocket.OPEN) return false;
    try {
      this.socket.send(JSON.stringify(value));
      return true;
    } catch {
      return false;
    }
  }

  ping(): void {
    if (!this.socket || this.socket.readyState !== WebSocket.OPEN) return;
    this.lastPingSentAt = Date.now();
    this.socket.ping();
  }

  measureRtt(timeoutMs = 2_000): Promise<number> {
    return new Promise<number>((resolve, reject) => {
      if (!this.socket || this.socket.readyState !== WebSocket.OPEN) {
        reject(new WssClientError('WS_NOT_OPEN', 'cannot measure RTT on closed socket'));
        return;
      }
      let timer: ReturnType<typeof setTimeout> | undefined;
      let unsub: () => void = () => {};
      const cleanup = () => {
        if (timer !== undefined) clearTimeout(timer);
        unsub();
      };
      unsub = this.on('rtt', (...args: unknown[]) => {
        cleanup();
        resolve(Number(args[0]));
      });
      timer = setTimeout(() => {
        cleanup();
        reject(new WssClientError('WS_RTT_TIMEOUT', `ping RTT timed out after ${timeoutMs}ms`));
      }, timeoutMs);
      this.lastPingSentAt = Date.now();
      this.socket.ping();
    });
  }

  close(code = 1000, reason = 'client_close'): void {
    if (this.heartbeatTimer !== undefined) clearInterval(this.heartbeatTimer);
    if (this.socket && (this.socket.readyState === WebSocket.OPEN || this.socket.readyState === WebSocket.CONNECTING)) {
      try {
        this.socket.close(code, reason);
      } catch {
        try { this.socket.terminate(); } catch { /* ignore */ }
      }
    }
  }

  terminate(): void {
    if (this.heartbeatTimer !== undefined) clearInterval(this.heartbeatTimer);
    if (this.socket) {
      try { this.socket.terminate(); } catch { /* ignore */ }
    }
    this.cleanupAfterClose(1006, 'terminated');
  }

  waitClosed(timeoutMs?: number): Promise<void> {
    if (this.closedFlag) return Promise.resolve();
    if (timeoutMs === undefined) return this.closePromise;
    return new Promise<void>((resolve) => {
      const timer = setTimeout(resolve, timeoutMs);
      this.closePromise.then(() => {
        clearTimeout(timer);
        resolve();
      });
    });
  }
}

export async function connectWssClient(opts: WssClientConnectOptions): Promise<WssClient> {
  return WssClient.connect(opts);
}

export default WssClient;
