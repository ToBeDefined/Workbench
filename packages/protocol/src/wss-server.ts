import http from 'node:http';
import https from 'node:https';
import fs from 'node:fs';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import type { Socket } from 'node:net';
import { WebSocket, WebSocketServer, type RawData } from 'ws';
import { FrameBroadcaster } from './broadcast.js';
import { REMOTE_RATE_LIMITS, TokenBucketLimiter } from './rate-limit.js';

export interface HandshakeContext {
  req: http.IncomingMessage;
  url: URL;
  path: string;
  query: URLSearchParams;
  headers: http.IncomingHttpHeaders;
  remoteIp: string;
  remoteAddress: string;
}

export interface AuthenticatedPeer {
  id?: string | undefined;
  peerId?: string | undefined;
  principalId?: string | undefined;
  accountId?: string | undefined;
  scopes?: readonly string[] | undefined;
  metadata?: Record<string, unknown> | undefined;
  [key: string]: unknown;
}

export interface TlsServerConfig {
  cert: string | Buffer;
  key: string | Buffer;
  ca?: string | Buffer | Array<string | Buffer> | undefined;
  requestCert?: boolean | undefined;
}

export interface CloseEventInfo {
  peerId: string;
  id: string;
  connectionId: string;
  code: number;
  reason: string;
  peer: AuthenticatedPeer;
}

export interface MessageContext {
  peerId: string;
  id: string;
  connectionId: string;
  peer: AuthenticatedPeer;
  isBinary: boolean;
  text?: string | undefined;
}

export interface InboundLimiterLike {
  check(key: string, cost?: number, now?: number): { allowed: boolean };
}

export interface StartWssServerOptions {
  host?: string | undefined;
  port?: number | undefined;
  tls?: TlsServerConfig | undefined;
  unixSocketPath?: string | undefined;
  allowPlaintextLoopbackWsForTests?: boolean | undefined;
  verifyClient: (ctx: HandshakeContext) => Promise<AuthenticatedPeer | null> | AuthenticatedPeer | null;
  maxFrameBytes?: number | undefined;
  maxLineBytes?: number | undefined;
  outboundHighWaterBytes?: number | undefined;
  heartbeatMs?: number | undefined;
  maxMissedPongs?: number | undefined;
  handshakeTimeoutMs?: number | undefined;
  maxUnauthPerIp?: number | undefined;
  allowedPaths?: string[] | undefined;
  pathWhitelist?: string[] | undefined;
  defaultPath?: string | undefined;
  limiter?: InboundLimiterLike | undefined;
  inboundRatePerSecond?: number | undefined;
  inboundBurst?: number | undefined;
  onMessage?: ((data: string | Buffer, ctx: MessageContext) => void) | undefined;
  onClose?: ((ev: CloseEventInfo) => void) | undefined;
  onConnection?: ((peer: { peerId: string; connectionId: string; peer: AuthenticatedPeer }) => void) | undefined;
  onSlowConsumer?: ((info: { peerId: string; connectionId: string; reason: string }) => void) | undefined;
  onError?: ((err: Error) => void) | undefined;
}

interface ConnState {
  connectionId: string;
  peerId: string;
  peer: AuthenticatedPeer;
  ws: WebSocket;
  remoteIp: string;
  missedHeartbeats: number;
  awaitingPong: boolean;
  lastPingAtMs: number;
  rttMs: number | null;
  closed: boolean;
  heartbeatTimer?: ReturnType<typeof setInterval> | undefined;
}

export interface WssServerHandle {
  readonly server: http.Server | https.Server;
  readonly wss: WebSocketServer;
  readonly port: number;
  readonly host: string;
  readonly url: string;
  readonly wsUrl: string;
  readonly wssUrl: string;
  readonly path: string;
  readonly unixSocketPath?: string | undefined;
  readonly outboundHighWaterBytes: number;
  readonly maxFrameBytes: number;
  send(peerId: string, frame: unknown): number;
  sendToConnection(connectionId: string, frame: unknown): boolean;
  broadcast(frame: unknown): number;
  onMessage(fn: (data: string | Buffer, ctx: MessageContext) => void): () => void;
  onClose(fn: (ev: CloseEventInfo) => void): () => void;
  onConnection(fn: (peer: { peerId: string; connectionId: string; peer: AuthenticatedPeer }) => void): () => void;
  listPeers(): Array<{ peerId: string; connectionId: string; rttMs: number | null; bufferedAmount: number }>;
  getConnectionStats(connectionId: string): { rttMs: number | null } | undefined;
  get rttMs(): number | null;
  get peerCount(): number;
  close(): Promise<void>;
}

export class WssServerConfigError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.name = 'WssServerConfigError';
    this.code = code;
  }
}

export const DEFAULT_WSS_PATHS = Object.freeze(['/ws', '/wss', '/', '/api/v1/ws', '/api/v1/events/ws', '/remote/ws']);

function normalizeIp(raw: string | undefined): string {
  if (!raw) return 'unknown';
  if (raw.startsWith('::ffff:127.')) return raw.slice(7);
  return raw;
}

function rejectUpgrade(socket: Socket, statusCode: number, statusText: string, extraHeaders = ''): void {
  try {
    if (!socket.writable || socket.destroyed) {
      socket.destroy();
      return;
    }
    socket.write(`HTTP/1.1 ${statusCode} ${statusText}\r\nConnection: close\r\nContent-Length: 0\r\n${extraHeaders}\r\n`);
    socket.destroy();
  } catch {
    try { socket.destroy(); } catch { /* ignore */ }
  }
}

function toBuffer(data: RawData): Buffer {
  if (Buffer.isBuffer(data)) return data;
  if (Array.isArray(data)) return Buffer.concat(data);
  return Buffer.from(data as ArrayBuffer);
}

function encodeFrame(frame: unknown): string | Buffer {
  if (Buffer.isBuffer(frame)) return frame;
  if (typeof frame === 'string') return frame;
  return JSON.stringify(frame);
}

export async function startWssServer(opts: StartWssServerOptions): Promise<WssServerHandle> {
  if (!opts || typeof opts.verifyClient !== 'function') {
    throw new WssServerConfigError('WSS_VERIFY_CLIENT_REQUIRED', 'startWssServer requires a verifyClient callback');
  }

  const unixSocketPath = opts.unixSocketPath;
  const host = opts.host ?? '127.0.0.1';
  const port = opts.port ?? 0;
  const hasTls = Boolean(opts.tls && opts.tls.cert && opts.tls.key);

  if (!unixSocketPath) {
    if (!hasTls) {
      const loopbackTestAllowed = opts.allowPlaintextLoopbackWsForTests === true && (host === '127.0.0.1' || host === '::1');
      if (!loopbackTestAllowed) {
        throw new WssServerConfigError('WSS_TLS_REQUIRED', `Non-UDS WSS server requires TLS; plaintext WS only allowed for 127.0.0.1/::1 tests with allowPlaintextLoopbackWsForTests=true (got host=${host})`);
      }
    }
  }

  const maxFrameBytes = opts.maxFrameBytes ?? REMOTE_RATE_LIMITS.wssInbound.maxFrameBytes;
  const outboundHighWaterBytes = opts.outboundHighWaterBytes ?? 4 * 1024 * 1024;
  const handshakeTimeoutMs = opts.handshakeTimeoutMs ?? REMOTE_RATE_LIMITS.handshake.handshakeTimeoutMs;
  const maxUnauthPerIp = opts.maxUnauthPerIp ?? REMOTE_RATE_LIMITS.handshake.maxUnauthPerIp;
  const heartbeatMs = opts.heartbeatMs ?? 15_000;
  const maxMissedPongs = opts.maxMissedPongs ?? 2;
  const defaultPath = opts.defaultPath ?? '/ws';
  const allowedPaths = new Set(opts.allowedPaths ?? opts.pathWhitelist ?? [...DEFAULT_WSS_PATHS, defaultPath]);

  const httpServer: http.Server | https.Server = hasTls
    ? https.createServer({
        cert: opts.tls!.cert,
        key: opts.tls!.key,
        ...(opts.tls?.ca !== undefined ? { ca: opts.tls.ca } : {}),
        requestCert: Boolean(opts.tls?.requestCert),
        minVersion: 'TLSv1.3',
      })
    : http.createServer();

  // Minimal HTTP response for plain non-upgrade requests (healthz only; never leaks data).
  httpServer.on('request', (req, res) => {
    if (req.url === '/healthz') {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ ok: true, transport: hasTls ? 'wss' : 'ws' }));
      return;
    }
    res.writeHead(404, { 'content-type': 'text/plain' });
    res.end('not found');
  });

  const wss = new WebSocketServer({ noServer: true, maxPayload: maxFrameBytes, perMessageDeflate: false });

  const conns = new Map<string, ConnState>();
  const byPeerId = new Map<string, Set<string>>();
  const pendingByIp = new Map<string, number>();
  let lastMeasuredRttMs: number | null = null;
  let connSeq = 0;

  const messageListeners = new Set<(data: string | Buffer, ctx: MessageContext) => void>();
  if (opts.onMessage) messageListeners.add(opts.onMessage);
  const closeListeners = new Set<(ev: CloseEventInfo) => void>();
  if (opts.onClose) closeListeners.add(opts.onClose);
  const connectionListeners = new Set<(peer: { peerId: string; connectionId: string; peer: AuthenticatedPeer }) => void>();
  if (opts.onConnection) connectionListeners.add(opts.onConnection);

  const broadcaster = new FrameBroadcaster({
    outboundHighWaterBytes,
    onSlowConsumer: (info) => {
      const conn = findConnByTarget(info.target);
      if (conn) {
        const payload = { peerId: conn.peerId, connectionId: conn.connectionId, reason: info.reason };
        opts.onSlowConsumer?.(payload);
      }
    },
  });

  function findConnByTarget(target: unknown): ConnState | undefined {
    for (const c of conns.values()) {
      if (c.ws === target || (target && typeof target === 'object' && (target as { ws?: unknown }).ws === c.ws)) return c;
    }
    return undefined;
  }

  const inboundLimiter: InboundLimiterLike =
    opts.limiter ??
    new TokenBucketLimiter({
      ratePerSecond: opts.inboundRatePerSecond ?? REMOTE_RATE_LIMITS.wssInbound.ratePerSecond,
      burst: opts.inboundBurst ?? REMOTE_RATE_LIMITS.wssInbound.burst,
    });

  function cleanupConn(conn: ConnState, code: number, reason: string): void {
    if (conn.closed) return;
    conn.closed = true;
    if (conn.heartbeatTimer !== undefined) clearInterval(conn.heartbeatTimer);
    conns.delete(conn.connectionId);
    const set = byPeerId.get(conn.peerId);
    if (set) {
      set.delete(conn.connectionId);
      if (set.size === 0) byPeerId.delete(conn.peerId);
    }
    const ev: CloseEventInfo = {
      peerId: conn.peerId,
      id: conn.peerId,
      connectionId: conn.connectionId,
      code,
      reason,
      peer: conn.peer,
    };
    for (const fn of closeListeners) {
      try { fn(ev); } catch { /* listener errors isolated */ }
    }
  }

  function checkSlowConsumer(conn: ConnState): boolean {
    if (conn.ws.bufferedAmount > outboundHighWaterBytes) {
      const info = { peerId: conn.peerId, connectionId: conn.connectionId, reason: 'outbound_high_water_exceeded' };
      opts.onSlowConsumer?.(info);
      try { conn.ws.terminate(); } catch { /* ignore */ }
      cleanupConn(conn, 1001, info.reason);
      return true;
    }
    return false;
  }

  function sendOnConn(conn: ConnState, frame: unknown): boolean {
    if (conn.closed || conn.ws.readyState !== WebSocket.OPEN) return false;
    if (checkSlowConsumer(conn)) return false;
    const encoded = encodeFrame(frame);
    try {
      if (typeof encoded === 'string') conn.ws.send(encoded, { binary: false });
      else conn.ws.send(encoded, { binary: true });
      return true;
    } catch {
      try { conn.ws.terminate(); } catch { /* ignore */ }
      cleanupConn(conn, 1006, 'send_error');
      return false;
    }
  }

  function wireConnection(conn: ConnState): void {
    const ws = conn.ws;

    ws.on('error', (err: Error & { code?: string }) => {
      opts.onError?.(err);
      // ws closes connection on error; ensure cleanup runs even if close event shape differs
      if (ws.readyState === WebSocket.CLOSED || (err.code && err.code.startsWith('WS_ERR'))) {
        cleanupConn(conn, 1009, String(err.message || 'ws_error').slice(0, 120));
      }
    });

    ws.on('pong', () => {
      conn.awaitingPong = false;
      conn.missedHeartbeats = 0;
      if (conn.lastPingAtMs > 0) {
        conn.rttMs = Math.max(0, Date.now() - conn.lastPingAtMs);
        lastMeasuredRttMs = conn.rttMs;
      }
    });

    ws.on('message', (data: RawData, isBinary: boolean) => {
      if (conn.closed) return;
      if (!inboundLimiter.check(`conn:${conn.connectionId}`, 1).allowed) {
        try { ws.close(1008, 'inbound_rate_limit'); } catch { /* ignore */ }
        return;
      }

      const buf = toBuffer(data);
      if (!isBinary) {
        const text = buf.toString('utf8');
        if (text.length <= (opts.maxLineBytes ?? 4 * 1024 * 1024)) {
          try {
            const parsed = JSON.parse(text) as { v?: number; type?: string; ts?: number };
            if (parsed && typeof parsed === 'object' && parsed.v === 1 && parsed.type === 'ping') {
              sendOnConn(conn, { v: 1, type: 'pong', ts: typeof parsed.ts === 'number' ? parsed.ts : Date.now(), serverTs: Date.now() });
              return;
            }
            if (parsed && typeof parsed === 'object' && parsed.v === 1 && parsed.type === 'pong') {
              conn.awaitingPong = false;
              conn.missedHeartbeats = 0;
              if (typeof parsed.ts === 'number') {
                conn.rttMs = Math.max(0, Date.now() - parsed.ts);
                lastMeasuredRttMs = conn.rttMs;
              }
              return;
            }
          } catch {
            // ordinary text frame (or JSON not ping/pong control)
          }
        }
        const ctx: MessageContext = { peerId: conn.peerId, id: conn.peerId, connectionId: conn.connectionId, peer: conn.peer, isBinary: false, text };
        for (const fn of messageListeners) {
          try { fn(text, ctx); } catch { /* isolate listener errors */ }
        }
      } else {
        const ctx: MessageContext = { peerId: conn.peerId, id: conn.peerId, connectionId: conn.connectionId, peer: conn.peer, isBinary: true };
        for (const fn of messageListeners) {
          try { fn(buf, ctx); } catch { /* isolate listener errors */ }
        }
      }
    });

    ws.on('close', (code: number, reason: Buffer) => {
      cleanupConn(conn, code, reason.toString('utf8'));
    });

    ws.on('unexpected-response', () => {
      try { ws.terminate(); } catch { /* ignore */ }
    });

    if (heartbeatMs > 0) {
      conn.heartbeatTimer = setInterval(() => {
        if (conn.closed || ws.readyState !== WebSocket.OPEN) return;
        if (conn.awaitingPong) conn.missedHeartbeats += 1;
        else conn.missedHeartbeats = 0;

        if (conn.missedHeartbeats > maxMissedPongs) {
          try { ws.terminate(); } catch { /* ignore */ }
          cleanupConn(conn, 1006, 'heartbeat_timeout');
          return;
        }
        conn.awaitingPong = true;
        conn.lastPingAtMs = Date.now();
        try {
          ws.ping();
          ws.send(JSON.stringify({ v: 1, type: 'ping', ts: conn.lastPingAtMs }));
        } catch {
          try { ws.terminate(); } catch { /* ignore */ }
        }
      }, heartbeatMs);
      conn.heartbeatTimer.unref?.();
    }
  }

  httpServer.on('upgrade', (req: http.IncomingMessage, socket: Socket, head: Buffer) => {
    const remoteIp = normalizeIp(req.socket.remoteAddress);
    let reqUrl: URL;
    try {
      reqUrl = new URL(req.url ?? '/', 'http://wss.local');
    } catch {
      rejectUpgrade(socket, 400, 'Bad Request');
      return;
    }

    if (!allowedPaths.has(reqUrl.pathname)) {
      rejectUpgrade(socket, 404, 'Not Found');
      return;
    }

    // Long-lived bearer tokens in URL query are NEVER accepted (proxy/access-log leakage).
    for (const banned of ['token', 'access_token', 'bearer', 'bearer_token']) {
      if (reqUrl.searchParams.has(banned)) {
        rejectUpgrade(socket, 401, 'Unauthorized');
        return;
      }
    }

    const pendingForIp = pendingByIp.get(remoteIp) ?? 0;
    if (pendingForIp >= maxUnauthPerIp) {
      rejectUpgrade(socket, 429, 'Too Many Requests', 'Retry-After: 1\r\n');
      return;
    }

    pendingByIp.set(remoteIp, pendingForIp + 1);
    let settled = false;

    const releasePending = (): void => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      const cur = pendingByIp.get(remoteIp) ?? 0;
      if (cur <= 1) pendingByIp.delete(remoteIp);
      else pendingByIp.set(remoteIp, cur - 1);
    };

    const timer = setTimeout(() => {
      releasePending();
      rejectUpgrade(socket, 401, 'Handshake Timeout');
    }, handshakeTimeoutMs);
    timer.unref?.();

    socket.once('close', releasePending);
    socket.once('error', releasePending);

    const ctx: HandshakeContext = {
      req,
      url: reqUrl,
      path: reqUrl.pathname,
      query: reqUrl.searchParams,
      headers: req.headers,
      remoteIp,
      remoteAddress: remoteIp,
    };

    let verifyPromise: Promise<AuthenticatedPeer | null>;
    try {
      verifyPromise = Promise.resolve(opts.verifyClient(ctx));
    } catch {
      verifyPromise = Promise.resolve(null);
    }

    verifyPromise.then(
      (peer) => {
        if (settled || socket.destroyed) return;
        releasePending();
        if (!peer || typeof peer !== 'object') {
          rejectUpgrade(socket, 401, 'Unauthorized');
          return;
        }
        wss.handleUpgrade(req, socket, head, (ws: WebSocket) => {
          connSeq += 1;
          const basePeerId = String(peer.id ?? peer.peerId ?? randomUUID());
          const connectionId = `wss-conn-${connSeq}`;
          const conn: ConnState = {
            connectionId,
            peerId: basePeerId,
            peer,
            ws,
            remoteIp,
            missedHeartbeats: 0,
            awaitingPong: false,
            lastPingAtMs: 0,
            rttMs: null,
            closed: false,
          };
          conns.set(connectionId, conn);
          let set = byPeerId.get(basePeerId);
          if (!set) {
            set = new Set<string>();
            byPeerId.set(basePeerId, set);
          }
          set.add(connectionId);
          wireConnection(conn);
          const connInfo = { peerId: conn.peerId, connectionId: conn.connectionId, peer: conn.peer };
          for (const fn of connectionListeners) {
            try { fn(connInfo); } catch { /* ignore */ }
          }
        });
      },
      () => {
        if (settled || socket.destroyed) return;
        releasePending();
        rejectUpgrade(socket, 401, 'Unauthorized');
      },
    );
  });

  await new Promise<void>((resolve, reject) => {
    const onListenError = (err: Error) => {
      httpServer.off('listening', onListening);
      reject(err);
    };
    const onListening = () => {
      httpServer.off('error', onListenError);
      resolve();
    };
    httpServer.once('error', onListenError);
    httpServer.once('listening', onListening);

    if (unixSocketPath) {
      fs.mkdirSync(path.dirname(unixSocketPath), { recursive: true, mode: 0o700 });
      try { fs.chmodSync(path.dirname(unixSocketPath), 0o700); } catch { /* ignore */ }
      httpServer.listen(unixSocketPath);
    } else {
      httpServer.listen(port, host);
    }
  });

  if (unixSocketPath) {
    try { fs.chmodSync(unixSocketPath, 0o600); } catch { /* ignore */ }
  }

  const addr = httpServer.address();
  const boundPort = typeof addr === 'object' && addr !== null ? addr.port : 0;
  const scheme = hasTls ? 'wss' : 'ws';
  const hostForUrl = host.includes(':') ? `[${host}]` : host;
  const wsUrl = `${scheme}://${hostForUrl}:${boundPort}${defaultPath}`;

  const handle: WssServerHandle = {
    server: httpServer,
    wss,
    port: boundPort,
    host,
    url: wsUrl,
    wsUrl,
    wssUrl: hasTls ? wsUrl : '',
    path: defaultPath,
    ...(unixSocketPath !== undefined ? { unixSocketPath } : {}),
    outboundHighWaterBytes,
    maxFrameBytes,
    send(peerId: string, frame: unknown): number {
      const ids = byPeerId.get(peerId);
      if (!ids) return 0;
      let n = 0;
      for (const cid of Array.from(ids)) {
        const c = conns.get(cid);
        if (c && sendOnConn(c, frame)) n += 1;
      }
      return n;
    },
    sendToConnection(connectionId: string, frame: unknown): boolean {
      const c = conns.get(connectionId);
      return c ? sendOnConn(c, frame) : false;
    },
    broadcast(frame: unknown): number {
      const targets = Array.from(conns.values()).map((c) => ({ peerId: c.peerId, ws: c.ws, get bufferedAmount() { return c.ws.bufferedAmount; } }));
      const res = broadcaster.broadcast(targets, frame);
      return res.sent;
    },
    onMessage(fn: (data: string | Buffer, ctx: MessageContext) => void): () => void {
      messageListeners.add(fn);
      return () => messageListeners.delete(fn);
    },
    onClose(fn: (ev: CloseEventInfo) => void): () => void {
      closeListeners.add(fn);
      return () => closeListeners.delete(fn);
    },
    onConnection(fn: (peer: { peerId: string; connectionId: string; peer: AuthenticatedPeer }) => void): () => void {
      connectionListeners.add(fn);
      return () => connectionListeners.delete(fn);
    },
    listPeers() {
      return Array.from(conns.values()).map((c) => ({ peerId: c.peerId, connectionId: c.connectionId, rttMs: c.rttMs, bufferedAmount: c.ws.bufferedAmount }));
    },
    getConnectionStats(connectionId: string) {
      const c = conns.get(connectionId);
      return c ? { rttMs: c.rttMs } : undefined;
    },
    get rttMs() {
      if (lastMeasuredRttMs !== null) return lastMeasuredRttMs;
      for (const c of conns.values()) if (c.rttMs !== null) return c.rttMs;
      return null;
    },
    get peerCount() {
      return conns.size;
    },
    async close(): Promise<void> {
      for (const c of conns.values()) {
        if (c.heartbeatTimer !== undefined) clearInterval(c.heartbeatTimer);
        try { c.ws.terminate(); } catch { /* ignore */ }
      }
      conns.clear();
      byPeerId.clear();
      await new Promise<void>((resolve) => {
        wss.close(() => resolve());
      });
      await new Promise<void>((resolve) => {
        httpServer.close(() => resolve());
        if (typeof (httpServer as unknown as { closeAllConnections?: () => void }).closeAllConnections === 'function') {
          (httpServer as unknown as { closeAllConnections: () => void }).closeAllConnections();
        }
      });
      if (unixSocketPath && fs.existsSync(unixSocketPath)) {
        try { fs.unlinkSync(unixSocketPath); } catch { /* ignore */ }
      }
    },
  };

  return handle;
}

export function createWssServer(opts: StartWssServerOptions): Promise<WssServerHandle> {
  return startWssServer(opts);
}
