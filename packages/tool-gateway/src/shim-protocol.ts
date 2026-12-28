import net from 'node:net';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { StringDecoder } from 'node:string_decoder';
import type { CallerScope } from '@wb/contracts/policy';

export interface ToolCatalogItemLike {
  name: string;
  description?: string;
  inputSchema?: Record<string, unknown>;
  parameters?: Record<string, unknown>;
  annotations?: Record<string, unknown>;
}

export interface McpToolDescriptor {
  name: string;
  description: string;
  inputSchema: Record<string, unknown>;
  annotations?: Record<string, unknown>;
}

export interface ToolResultContentLike {
  type: string;
  text?: string;
  data?: string;
  mimeType?: string;
  uri?: string;
}

export interface ToolResultLikeLocal {
  content: ToolResultContentLike[];
  isError?: boolean;
  structuredContent?: Record<string, unknown>;
  details?: unknown;
}

export interface ToolRegistryBridgePort {
  listForRole(filter?: any, role?: any): ToolCatalogItemLike[];
  execute(name: string, rawArgs: any, ctx: any): Promise<ToolResultLikeLocal>;
}

export interface TokenVerifierPort {
  verify(token: string): (CallerScope & { grants?: readonly string[] }) | null;
}

export function toMcpToolDescriptor(item: ToolCatalogItemLike): McpToolDescriptor {
  return {
    name: item.name,
    description: item.description ?? item.name,
    inputSchema: item.inputSchema ?? item.parameters ?? { type: 'object' },
    ...(item.annotations !== undefined ? { annotations: item.annotations } : {}),
  };
}

export function toMcpCallToolResult(result: ToolResultLikeLocal): { content: Array<Record<string, unknown>>; isError: boolean; structuredContent?: Record<string, unknown> } {
  const content: Array<Record<string, unknown>> = [];
  for (const b of result.content ?? []) {
    if (b.type === 'text') content.push({ type: 'text', text: String(b.text ?? '') });
    else if (b.type === 'image' && typeof b.data === 'string') content.push({ type: 'image', data: b.data, mimeType: b.mimeType ?? 'image/png' });
    else if (b.type === 'audio' && typeof b.data === 'string') content.push({ type: 'audio', data: b.data, mimeType: b.mimeType ?? 'audio/wav' });
    else if (b.type === 'resource') content.push({ type: 'text', text: String(b.text ?? b.uri ?? '') });
  }
  if (content.length === 0) content.push({ type: 'text', text: '' });
  return {
    content,
    isError: result.isError === true,
    ...(result.structuredContent !== undefined ? { structuredContent: result.structuredContent } : {}),
  };
}

interface ServerConnState {
  id: string;
  socket: net.Socket;
  authenticated: boolean;
  rawToken: string;
  closed: boolean;
  decoder: StringDecoder;
  lineBuf: string;
  pending: Map<string, { controller: AbortController }>;
}

export interface ToolBridgeServerOptions {
  registry: ToolRegistryBridgePort;
  tokenVault: TokenVerifierPort;
  role?: string;
  socketDir?: string;
  socketPath?: string;
  maxLineBytes?: number;
}

/**
 * Core-side UDS NDJSON ToolBridge server. Authenticates with TokenVault on hello AND re-verifies token
 * on every call_tool (so mid-connection revoke/expiry immediately denies execution). Aborts all pending
 * tool calls when shim disconnects/exits.
 */
export class ToolBridgeServer {
  readonly options: ToolBridgeServerOptions;
  private server: net.Server | null = null;
  private readonly connections = new Set<ServerConnState>();
  private ownedDir: string | null = null;
  private socketPathValue = '';
  private connSeq = 0;
  totalCancelledOnDisconnect = 0;
  totalCompletedCalls = 0;

  constructor(options: ToolBridgeServerOptions) {
    this.options = options;
  }

  get socketPath(): string {
    return this.socketPathValue;
  }

  get connectionCount(): number {
    return this.connections.size;
  }

  get pendingCallCount(): number {
    let n = 0;
    for (const c of this.connections) n += c.pending.size;
    return n;
  }

  async listen(explicitSocketPath?: string): Promise<string> {
    if (this.server) throw new Error('ToolBridgeServer already listening');
    let socketPath = explicitSocketPath ?? this.options.socketPath;
    if (!socketPath) {
      this.ownedDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-tb-'));
      fs.chmodSync(this.ownedDir, 0o700);
      socketPath = path.join(this.ownedDir, 'b.sock');
    } else {
      const dir = path.dirname(socketPath);
      fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
    }
    // Remove stale socket file at our own target path before listening
    try { fs.rmSync(socketPath, { force: true }); } catch {}

    this.server = net.createServer((sock) => this.onConnection(sock));
    await new Promise<void>((resolve, reject) => {
      const s = this.server!;
      const onErr = (e: Error) => { s.off('listening', onOk); reject(e); };
      const onOk = () => { s.off('error', onErr); resolve(); };
      s.once('error', onErr);
      s.once('listening', onOk);
      s.listen(socketPath!);
    });
    try { fs.chmodSync(socketPath, 0o600); } catch {}
    this.socketPathValue = socketPath;
    return socketPath;
  }

  async start(): Promise<string> {
    return this.listen();
  }

  private onConnection(socket: net.Socket): void {
    const state: ServerConnState = {
      id: `conn_${++this.connSeq}`,
      socket,
      authenticated: false,
      rawToken: '',
      closed: false,
      decoder: new StringDecoder('utf8'),
      lineBuf: '',
      pending: new Map(),
    };
    this.connections.add(state);
    const maxLine = this.options.maxLineBytes ?? 32 * 1024 * 1024;

    const send = (obj: unknown) => {
      if (state.closed || socket.destroyed || !socket.writable) return;
      try { socket.write(JSON.stringify(obj) + '\n', 'utf8'); } catch {}
    };

    const cleanup = () => {
      if (state.closed) return;
      state.closed = true;
      let cancelled = 0;
      for (const entry of state.pending.values()) {
        cancelled += 1;
        try { entry.controller.abort(); } catch {}
      }
      this.totalCancelledOnDisconnect += cancelled;
      state.pending.clear();
      this.connections.delete(state);
      try { socket.destroy(); } catch {}
    };

    socket.on('close', cleanup);
    socket.on('error', cleanup);
    socket.on('data', (chunk: Buffer) => {
      if (state.closed) return;
      state.lineBuf += state.decoder.write(chunk);
      if (state.lineBuf.length > maxLine && !state.lineBuf.includes('\n')) {
        cleanup();
        return;
      }
      let idx;
      while ((idx = state.lineBuf.indexOf('\n')) >= 0) {
        const line = state.lineBuf.slice(0, idx).trim();
        state.lineBuf = state.lineBuf.slice(idx + 1);
        if (!line) continue;
        let msg: Record<string, unknown>;
        try { msg = JSON.parse(line); } catch { continue; }
        void this.handleMessage(state, msg, send);
      }
    });
  }

  private async handleMessage(state: ServerConnState, msg: Record<string, unknown>, send: (o: unknown) => void): Promise<void> {
    const type = typeof msg.type === 'string' ? msg.type : '';

    if (!state.authenticated) {
      if (type !== 'hello' || typeof msg.token !== 'string') {
        send({ type: 'hello_ack', ok: false, error: { code: 'FORBIDDEN', message: 'expected hello with valid token' } });
        try { state.socket.end(); } catch {}
        return;
      }
      const scope = this.options.tokenVault.verify(msg.token);
      if (!scope) {
        send({ type: 'hello_ack', ok: false, error: { code: 'FORBIDDEN', message: 'token invalid, expired or revoked' } });
        try { state.socket.end(); } catch {}
        return;
      }
      state.authenticated = true;
      state.rawToken = msg.token; // kept in memory only for per-call re-verification; never persisted or logged
      send({ type: 'hello_ack', ok: true, principalId: scope.principalId });
      return;
    }

    if (type === 'list_tools') {
      try {
        const items = this.options.registry.listForRole(undefined, this.options.role ?? undefined);
        send({ type: 'tools', id: msg.id, tools: items.map(toMcpToolDescriptor) });
      } catch (err) {
        send({ type: 'tools', id: msg.id, isError: true, error: { code: 'INTERNAL_ERROR', message: err instanceof Error ? err.message.slice(0, 200) : String(err) } });
      }
      return;
    }

    if (type === 'cancel') {
      const idKey = String(msg.id);
      const entry = state.pending.get(idKey);
      if (entry) {
        try { entry.controller.abort(); } catch {}
      }
      return;
    }

    if (type === 'call_tool') {
      // Re-verify token on every call so revoke/expiry immediately blocks execution
      const freshScope = this.options.tokenVault.verify(state.rawToken);
      if (!freshScope) {
        send({
          type: 'tool_result',
          id: msg.id,
          isError: true,
          error: { code: 'FORBIDDEN', message: 'Permission denied: token expired or revoked', reasonCode: 'token_expired_or_revoked' },
        });
        return;
      }

      const idKey = String(msg.id);
      if (state.pending.has(idKey)) {
        send({ type: 'tool_result', id: msg.id, isError: true, error: { code: 'IDEMPOTENCY_CONFLICT', message: 'duplicate in-flight tool call id' } });
        return;
      }

      const controller = new AbortController();
      const pendEntry = { controller };
      state.pending.set(idKey, pendEntry);
      try {
        const result = await this.options.registry.execute(
          String(msg.name ?? ''),
          msg.arguments ?? {},
          {
            callerScope: freshScope,
            signal: controller.signal,
            reportProgress: (textOrData: string | Record<string, unknown>) => {
              send({ type: 'progress', id: msg.id, progress: textOrData });
            },
          },
        );
        if (controller.signal.aborted) {
          send({ type: 'tool_result', id: msg.id, isError: true, error: { code: 'CANCELLED', message: 'tool call cancelled', reasonCode: 'cancelled' } });
        } else {
          this.totalCompletedCalls += 1;
          send({ type: 'tool_result', id: msg.id, result: toMcpCallToolResult(result), isError: result.isError === true });
        }
      } catch (err) {
        const e = err as { code?: unknown; reasonCode?: unknown; message?: unknown };
        send({
          type: 'tool_result',
          id: msg.id,
          isError: true,
          error: {
            code: typeof e?.code === 'string' ? e.code : 'INTERNAL_ERROR',
            message: String(e?.message ?? 'tool execution error').slice(0, 1_000),
            ...(typeof e?.reasonCode === 'string' ? { reasonCode: e.reasonCode } : {}),
          },
        });
      } finally {
        if (state.pending.get(idKey) === pendEntry) state.pending.delete(idKey);
      }
      return;
    }

    send({ type: 'error', id: msg.id, error: { code: -32601, message: `unknown bridge message type '${type}'` } });
  }

  async close(): Promise<void> {
    for (const c of this.connections) {
      try { c.socket.destroy(); } catch {}
    }
    this.connections.clear();
    if (this.server) {
      const s = this.server;
      this.server = null;
      await new Promise<void>((resolve) => {
        try { s.close(() => resolve()); } catch { resolve(); }
      });
    }
    if (this.socketPathValue) {
      try { fs.rmSync(this.socketPathValue, { force: true }); } catch {}
    }
    if (this.ownedDir) {
      try { fs.rmSync(this.ownedDir, { recursive: true, force: true }); } catch {}
      this.ownedDir = null;
    }
  }
}

interface ClientPendingCall {
  resolve: (v: any) => void;
  reject: (e: Error) => void;
  timer?: ReturnType<typeof setTimeout>;
  onProgress?: (p: unknown) => void;
}

export class ShimCallError extends Error {
  readonly code: string;
  readonly reasonCode?: string;
  constructor(message: string, code = 'INFRA_ERROR', reasonCode?: string) {
    super(message);
    this.name = 'ShimCallError';
    this.code = code;
    if (reasonCode !== undefined) this.reasonCode = reasonCode;
  }
}

/** Lightweight UDS client for tests and Core-internal bridge callers. */
export class ShimClient {
  private readonly socketPath: string;
  private readonly token: string;
  private readonly defaultTimeoutMs: number;
  private socket: net.Socket | null = null;
  private decoder = new StringDecoder('utf8');
  private lineBuf = '';
  private reqSeq = 0;
  private readonly pending = new Map<string, ClientPendingCall>();
  private connected = false;

  constructor(options: { socketPath: string; token: string; defaultTimeoutMs?: number }) {
    this.socketPath = options.socketPath;
    this.token = options.token;
    this.defaultTimeoutMs = options.defaultTimeoutMs ?? 10_000;
  }

  get isConnected(): boolean {
    return this.connected;
  }

  get pendingCount(): number {
    return this.pending.size;
  }

  connect(): Promise<ShimClient> {
    return new Promise<ShimClient>((resolve, reject) => {
      const sock = net.createConnection({ path: this.socketPath });
      this.socket = sock;
      sock.on('connect', () => {
        sock.write(JSON.stringify({ type: 'hello', token: this.token, pid: process.pid }) + '\n');
      });
      sock.on('data', (chunk: Buffer) => {
        this.lineBuf += this.decoder.write(chunk);
        let idx;
        while ((idx = this.lineBuf.indexOf('\n')) >= 0) {
          const line = this.lineBuf.slice(0, idx).trim();
          this.lineBuf = this.lineBuf.slice(idx + 1);
          if (!line) continue;
          let msg: Record<string, unknown>;
          try { msg = JSON.parse(line); } catch { continue; }
          if (msg.type === 'hello_ack') {
            if (msg.ok !== true) {
              reject(new ShimCallError('hello rejected: invalid token', 'FORBIDDEN'));
              sock.destroy();
              return;
            }
            this.connected = true;
            resolve(this);
            continue;
          }
          this.handleFrame(msg);
        }
      });
      sock.on('error', (err) => {
        if (!this.connected) reject(err);
        this.failAllPending(new ShimCallError(`shim socket error: ${err.message}`, 'INFRA_ERROR'));
      });
      sock.on('close', () => {
        this.connected = false;
        this.failAllPending(new ShimCallError('shim socket closed by peer', 'INFRA_ERROR'));
      });
    });
  }

  private failAllPending(err: Error): void {
    for (const [, p] of this.pending) {
      if (p.timer) clearTimeout(p.timer);
      p.reject(err);
    }
    this.pending.clear();
  }

  private handleFrame(msg: Record<string, unknown>): void {
    const id = msg.id !== undefined ? String(msg.id) : undefined;
    if (!id) return;
    const p = this.pending.get(id);
    if (!p) return;

    if (msg.type === 'progress') {
      try { p.onProgress?.(msg.progress); } catch {}
      return;
    }
    if (msg.type === 'tools' || msg.type === 'tool_result') {
      this.pending.delete(id);
      if (p.timer) clearTimeout(p.timer);
      if (msg.type === 'tools') {
        if (msg.isError === true) p.reject(new ShimCallError('list_tools failed', 'INTERNAL_ERROR'));
        else p.resolve(msg.tools ?? []);
      } else {
        if (msg.result && typeof msg.result === 'object') {
          p.resolve(msg.result);
        } else {
          const errObj = msg.error as { message?: string; code?: string; reasonCode?: string } | undefined;
          p.resolve({
            content: [{ type: 'text', text: errObj?.message ?? 'tool error' }],
            isError: true,
            details: { code: errObj?.code ?? 'FORBIDDEN', reasonCode: errObj?.reasonCode },
          });
        }
      }
    }
  }

  listTools(timeoutMs?: number): Promise<McpToolDescriptor[]> {
    const id = `c_${++this.reqSeq}`;
    return new Promise<McpToolDescriptor[]>((resolve, reject) => {
      this.registerPending(id, resolve, reject, undefined, timeoutMs);
      this.writeFrame({ type: 'list_tools', id });
    });
  }

  callTool(name: string, args: Record<string, unknown>, opts: { timeoutMs?: number; signal?: AbortSignal; onProgress?: (p: unknown) => void } = {}): Promise<ToolResultLikeLocal> {
    const id = `c_${++this.reqSeq}`;
    return new Promise<ToolResultLikeLocal>((resolve, reject) => {
      const timeoutMs = opts.timeoutMs ?? this.defaultTimeoutMs;
      const timer = setTimeout(() => {
        this.pending.delete(id);
        this.writeFrame({ type: 'cancel', id });
        reject(new ShimCallError(`call_tool '${name}' timed out after ${timeoutMs}ms`, 'TIMEOUT'));
      }, timeoutMs);
      timer.unref?.();
      this.pending.set(id, { resolve, reject, timer, ...(opts.onProgress ? { onProgress: opts.onProgress } : {}) });
      if (opts.signal) {
        const onAbort = () => {
          if (!this.pending.has(id)) return;
          this.pending.delete(id);
          clearTimeout(timer);
          this.writeFrame({ type: 'cancel', id });
          reject(new ShimCallError('call_tool aborted by caller', 'CANCELLED'));
        };
        if (opts.signal.aborted) onAbort();
        else opts.signal.addEventListener('abort', onAbort, { once: true });
      }
      this.writeFrame({ type: 'call_tool', id, name, arguments: args });
    });
  }

  private registerPending(id: string, resolve: (v: any) => void, reject: (e: Error) => void, _onProgress: unknown, timeoutMs?: number): void {
    const ms = timeoutMs ?? this.defaultTimeoutMs;
    const timer = setTimeout(() => {
      this.pending.delete(id);
      reject(new ShimCallError('request timed out', 'TIMEOUT'));
    }, ms);
    timer.unref?.();
    this.pending.set(id, { resolve, reject, timer });
  }

  private writeFrame(obj: unknown): void {
    if (!this.socket || this.socket.destroyed || !this.socket.writable) return;
    try { this.socket.write(JSON.stringify(obj) + '\n'); } catch {}
  }

  /** Graceful close (end socket). */
  close(): void {
    try { this.socket?.end(); } catch {}
    this.connected = false;
  }

  /** Abrupt destroy simulating shim crash / process exit. */
  destroy(): void {
    try { this.socket?.destroy(); } catch {}
    this.connected = false;
    this.failAllPending(new ShimCallError('shim client destroyed', 'INFRA_ERROR'));
  }
}

/**
 * Standalone zero-heavy-dependency MCP stdio <-> UDS shim entry (.mjs source string).
 * Uses only node:net / node:fs / node:string_decoder so it starts in milliseconds with tiny RSS.
 * Compatible with official MCP Client + StdioClientTransport (newline-delimited JSON MCP stdio).
 */
export const SHIM_STANDALONE_ENTRY_SOURCE = `import net from 'node:net';
import fs from 'node:fs';
import { StringDecoder } from 'node:string_decoder';

const argv = process.argv.slice(2);
function argVal(flag) { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; }

const tokenFile = process.env.WB_MCP_TOKEN_FILE || argVal('--token-file');
const socketPath = process.env.WB_MCP_UDS_SOCKET || argVal('--socket');
let token = process.env.WB_MCP_TOKEN || '';

if (tokenFile) {
  let readFailed = false;
  let permBad = false;
  try {
    const st = fs.statSync(tokenFile);
    if ((st.mode & 0o077) !== 0) permBad = true;
    else token = fs.readFileSync(tokenFile, 'utf8').trim();
  } catch (e) {
    readFailed = true;
  }
  try { fs.unlinkSync(tokenFile); } catch {}
  if (permBad) {
    process.stderr.write('shim token file must have 0600 permissions\\n');
    process.exit(4);
  }
  if (readFailed || !token) {
    process.stderr.write('shim token file read failed\\n');
    process.exit(5);
  }
}

if (!token || !socketPath) {
  process.stderr.write('shim requires WB_MCP_TOKEN(_FILE) and WB_MCP_UDS_SOCKET\\n');
  process.exit(2);
}

const uds = net.createConnection({ path: socketPath });
uds.setNoDelay(true);
let bridgeReady = false;
let udsSeq = 0;
const udsDecoder = new StringDecoder('utf8');
let udsBuf = '';
const pendingByUdsId = new Map(); // udsId -> { mcpId, progressToken, isCall }
const udsIdByMcpKey = new Map(); // mcpKey -> udsId
const preAuthLines = [];

function mcpKey(id) { return typeof id + ':' + String(id); }
function writeMcp(obj) {
  if (process.stdout.writable) process.stdout.write(JSON.stringify(obj) + '\\n');
}
function writeUds(obj) {
  if (uds.writable && !uds.destroyed) uds.write(JSON.stringify(obj) + '\\n');
}

function finishMcp(uId) {
  const ent = pendingByUdsId.get(uId);
  pendingByUdsId.delete(uId);
  if (ent) udsIdByMcpKey.delete(mcpKey(ent.mcpId));
  return ent;
}

uds.on('connect', () => {
  writeUds({ type: 'hello', token, pid: process.pid });
  token = ''; // scrub after synchronous JSON.stringify + socket write queued
});

uds.on('data', (chunk) => {
  udsBuf += udsDecoder.write(chunk);
  let i;
  while ((i = udsBuf.indexOf('\\n')) >= 0) {
    const line = udsBuf.slice(0, i).trim();
    udsBuf = udsBuf.slice(i + 1);
    if (!line) continue;
    let m;
    try { m = JSON.parse(line); } catch { continue; }
    if (m.type === 'hello_ack') {
      if (m.ok !== true) { process.stderr.write('shim auth rejected by Core\\n'); process.exit(3); }
      bridgeReady = true;
      const queued = preAuthLines.splice(0);
      for (const l of queued) handleMcpLine(l);
      continue;
    }
    if (m.type === 'tools') {
      const ent = finishMcp(String(m.id));
      if (ent) writeMcp({ jsonrpc: '2.0', id: ent.mcpId, result: { tools: Array.isArray(m.tools) ? m.tools : [] } });
      continue;
    }
    if (m.type === 'progress') {
      const ent = pendingByUdsId.get(String(m.id));
      if (ent && ent.progressToken !== undefined && ent.progressToken !== null) {
        const p = m.progress;
        writeMcp({ jsonrpc: '2.0', method: 'notifications/progress', params: { progressToken: ent.progressToken, progress: typeof p === 'number' ? p : 0, message: typeof p === 'string' ? p : JSON.stringify(p) } });
      }
      continue;
    }
    if (m.type === 'tool_result') {
      const ent = finishMcp(String(m.id));
      if (!ent) continue;
      const result = m.result && typeof m.result === 'object'
        ? m.result
        : { content: [{ type: 'text', text: (m.error && m.error.message) || 'tool error' }], isError: true };
      if (m.isError === true && result.isError !== true) result.isError = true;
      writeMcp({ jsonrpc: '2.0', id: ent.mcpId, result });
      continue;
    }
  }
});

uds.on('close', () => { process.exit(1); });
uds.on('error', () => {});

function handleMcpLine(line) {
  let msg;
  try { msg = JSON.parse(line); } catch { return; }
  const hasId = msg.id !== undefined && msg.id !== null;
  const method = msg.method || '';

  if (!hasId) {
    if (method === 'notifications/cancelled') {
      const reqId = msg.params && msg.params.requestId;
      const uId = udsIdByMcpKey.get(mcpKey(reqId));
      if (uId) {
        finishMcp(uId);
        writeUds({ type: 'cancel', id: uId });
      }
    }
    return;
  }

  if (method === 'initialize') {
    writeMcp({ jsonrpc: '2.0', id: msg.id, result: {
      protocolVersion: (msg.params && msg.params.protocolVersion) || '2024-11-05',
      capabilities: { tools: { listChanged: false } },
      serverInfo: { name: 'workbench-mcp-shim', version: '1.0.0' },
      instructions: 'Workbench ToolRegistry exposed via local Core ToolBridge with scoped token verification.',
    } });
    return;
  }
  if (method === 'ping') {
    writeMcp({ jsonrpc: '2.0', id: msg.id, result: {} });
    return;
  }
  if (method === 'tools/list') {
    const uId = 'b_' + (++udsSeq);
    pendingByUdsId.set(uId, { mcpId: msg.id, progressToken: undefined, isCall: false });
    udsIdByMcpKey.set(mcpKey(msg.id), uId);
    writeUds({ type: 'list_tools', id: uId });
    return;
  }
  if (method === 'tools/call') {
    const uId = 'b_' + (++udsSeq);
    const p = msg.params || {};
    const progressToken = p._meta && p._meta.progressToken !== undefined ? p._meta.progressToken : undefined;
    pendingByUdsId.set(uId, { mcpId: msg.id, progressToken, isCall: true });
    udsIdByMcpKey.set(mcpKey(msg.id), uId);
    writeUds({ type: 'call_tool', id: uId, name: p.name, arguments: p.arguments || {} });
    return;
  }
  writeMcp({ jsonrpc: '2.0', id: msg.id, error: { code: -32601, message: 'Method not found: ' + method } });
}

const inDecoder = new StringDecoder('utf8');
let inBuf = '';
process.stdin.on('data', (chunk) => {
  inBuf += inDecoder.write(chunk);
  let i;
  while ((i = inBuf.indexOf('\\n')) >= 0) {
    const line = inBuf.slice(0, i).trim();
    inBuf = inBuf.slice(i + 1);
    if (!line) continue;
    if (!bridgeReady) preAuthLines.push(line);
    else handleMcpLine(line);
  }
});
process.stdin.on('end', () => { try { uds.end(); } catch {} process.exit(0); });
process.stdin.on('close', () => { try { uds.destroy(); } catch {} process.exit(0); });
process.on('SIGTERM', () => { try { uds.destroy(); } catch {} process.exit(0); });
process.on('SIGINT', () => { try { uds.destroy(); } catch {} process.exit(0); });
process.stdin.resume();
`;

export function writeShimEntryScript(dirPath: string): string {
  fs.mkdirSync(dirPath, { recursive: true, mode: 0o700 });
  const filePath = path.join(dirPath, 'workbench-tool-shim.mjs');
  fs.writeFileSync(filePath, SHIM_STANDALONE_ENTRY_SOURCE, { mode: 0o700 });
  try { fs.chmodSync(filePath, 0o700); } catch {}
  return filePath;
}
