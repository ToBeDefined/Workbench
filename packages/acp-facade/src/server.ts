import {
  FACADE_PROTOCOL_VERSION,
  buildInitializeResult,
  isFacadeForkEnabled,
} from './caps.js';
import type { FacadeCapsOptions } from './caps.js';
import {
  RPC_ERROR_CODES,
  RequestError,
  isValidRpcId,
  jsonRpcErrorResponse,
  jsonRpcSuccessResponse,
} from './rpc-errors.js';
import type { JsonRpcId, JsonRpcResponseObject } from './rpc-errors.js';

export type ConnectionLifecycleState = 'new' | 'initialized' | 'closed';

export interface FacadeConnectionContext {
  connectionId: string;
  state: ConnectionLifecycleState;
  role: 'controller' | 'observer' | null;
  initializedProtocolVersion: number | null;
  clientCapabilities: Record<string, unknown> | null;
  clientInfo: Record<string, unknown> | null;
  subscriptions: Set<string>;
  meta: Record<string, unknown>;
}

export interface FacadeRequestContext {
  connection: FacadeConnectionContext;
  method: string;
  signal: AbortSignal;
}

export type FacadeRequestHandler = (params: unknown, ctx: FacadeRequestContext) => unknown | Promise<unknown>;

export interface FacadeBackendPort {
  onInitialize?(params: unknown, ctx: FacadeRequestContext): Promise<void> | void;
  handleRequest?(method: string, params: unknown, ctx: FacadeRequestContext): Promise<unknown> | unknown;
  handleNotification?(method: string, params: unknown, ctx: FacadeRequestContext): Promise<void> | void;
  onDetach?(ctx: FacadeConnectionContext): Promise<void> | void;
  onClose?(ctx: FacadeConnectionContext): Promise<void> | void;
}

export interface FacadeLogger {
  debug(message: string, meta?: Record<string, unknown>): void;
  error(message: string, meta?: Record<string, unknown>): void;
}

export function createStderrLogger(enabled = process.env.WB_FACADE_DEBUG === '1'): FacadeLogger {
  return {
    debug(message, meta) {
      if (!enabled) return;
      process.stderr.write(`[wb-acp-facade] ${message}${meta ? ` ${JSON.stringify(meta)}` : ''}\n`);
    },
    error(message, meta) {
      process.stderr.write(`[wb-acp-facade:error] ${message}${meta ? ` ${JSON.stringify(meta)}` : ''}\n`);
    },
  };
}

export interface AcpFacadeServerOptions {
  connectionId?: string;
  backend?: FacadeBackendPort;
  handlers?: Record<string, FacadeRequestHandler>;
  caps?: FacadeCapsOptions;
  env?: Record<string, string | undefined>;
  logger?: FacadeLogger;
  onCloseHook?(ctx: FacadeConnectionContext): void | Promise<void>;
  onOutboundMessage?: (message: Record<string, unknown>) => void | Promise<void>;
}

let connectionSeq = 0;

export function createConnectionContext(connectionId?: string): FacadeConnectionContext {
  connectionSeq += 1;
  return {
    connectionId: connectionId ?? `facade-conn-${process.pid}-${connectionSeq}`,
    state: 'new',
    role: null,
    initializedProtocolVersion: null,
    clientCapabilities: null,
    clientInfo: null,
    subscriptions: new Set<string>(),
    meta: {},
  };
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

export class AcpFacadeServer {
  readonly connection: FacadeConnectionContext;
  readonly closed: Promise<void>;
  private readonly backend: FacadeBackendPort | undefined;
  private readonly handlers: Record<string, FacadeRequestHandler>;
  private readonly capsOpts: FacadeCapsOptions | undefined;
  private readonly env: Record<string, string | undefined> | undefined;
  private readonly logger: FacadeLogger;
  private readonly externalCloseHook: ((ctx: FacadeConnectionContext) => void | Promise<void>) | undefined;
  private readonly abortController = new AbortController();
  private closePromise: Promise<void> | null = null;
  private resolveClosed!: () => void;
  private readonly outboundMessage: ((message: Record<string, unknown>) => void | Promise<void>) | undefined;
  private readonly pendingOutbound = new Map<string, { resolve: (v: unknown) => void; reject: (e: unknown) => void }>();
  private outboundSeq = 0;

  constructor(options: AcpFacadeServerOptions = {}) {
    this.connection = createConnectionContext(options.connectionId);
    this.backend = options.backend;
    this.handlers = options.handlers ?? {};
    this.capsOpts = options.caps;
    this.env = options.env;
    this.logger = options.logger ?? createStderrLogger(false);
    this.externalCloseHook = options.onCloseHook;
    this.outboundMessage = options.onOutboundMessage;
    this.closed = new Promise<void>((resolve) => {
      this.resolveClosed = resolve;
    });
  }

  get isClosed(): boolean {
    return this.connection.state === 'closed';
  }

  private requestContext(method: string): FacadeRequestContext {
    return { connection: this.connection, method, signal: this.abortController.signal };
  }

  async handleRawLine(line: string): Promise<string | null> {
    const trimmed = line.trim();
    if (trimmed.length === 0) return null;
    let parsed: unknown;
    try {
      parsed = JSON.parse(trimmed);
    } catch {
      return JSON.stringify(jsonRpcErrorResponse(null, new RequestError(RPC_ERROR_CODES.PARSE_ERROR, 'Parse error')));
    }
    const response = await this.handleMessage(parsed);
    return response === null ? null : JSON.stringify(response);
  }

  private emitOutbound(message: Record<string, unknown>): void {
    if (this.connection.state === 'closed' || !this.outboundMessage) return;
    try {
      void Promise.resolve(this.outboundMessage(message)).catch(() => undefined);
    } catch {
      // outbound transport write failure is handled by transport close
    }
  }

  sendNotification(method: string, params: unknown): void {
    this.emitOutbound({ jsonrpc: '2.0', method, params });
  }

  requestClient(method: string, params: unknown): Promise<unknown> {
    if (this.connection.state === 'closed') {
      return Promise.reject(new RequestError(RPC_ERROR_CODES.REQUEST_CANCELLED, 'Connection is closed'));
    }
    this.outboundSeq += 1;
    const id = `fac_out_${process.pid}_${Date.now().toString(36)}_${this.outboundSeq}_${Math.random().toString(36).slice(2, 8)}`;
    return new Promise<unknown>((resolve, reject) => {
      this.pendingOutbound.set(id, { resolve, reject });
      this.emitOutbound({ jsonrpc: '2.0', id, method, params });
    });
  }

  cancelClientRequest(requestId: string, reason = 'request_cancelled'): boolean {
    const key = String(requestId);
    const entry = this.pendingOutbound.get(key);
    if (!entry) return false;
    this.pendingOutbound.delete(key);
    this.sendNotification('$/cancel_request', { requestId: key, reason });
    entry.reject(new RequestError(RPC_ERROR_CODES.REQUEST_CANCELLED, reason));
    return true;
  }

  pendingOutboundRequestIds(): string[] {
    return [...this.pendingOutbound.keys()];
  }

  async handleMessage(message: unknown): Promise<JsonRpcResponseObject | null> {
    if (isPlainObject(message) && !('method' in message) && 'id' in message && ('result' in message || 'error' in message)) {
      const key = String(message.id);
      const entry = this.pendingOutbound.get(key);
      if (entry) {
        this.pendingOutbound.delete(key);
        if (isPlainObject(message.error)) {
          const code = typeof message.error.code === 'number' ? message.error.code : RPC_ERROR_CODES.INTERNAL_ERROR;
          const m = typeof message.error.message === 'string' ? message.error.message : 'Client request failed';
          entry.reject(new RequestError(code, m, message.error.data));
        } else {
          entry.resolve(message.result);
        }
      }
      return null;
    }

    if (!isPlainObject(message)) {
      return jsonRpcErrorResponse(null, new RequestError(RPC_ERROR_CODES.INVALID_REQUEST, 'Invalid Request: ACP expects a single JSON object, not batches'));
    }
    if (message.jsonrpc !== undefined && message.jsonrpc !== '2.0') {
      const id = isValidRpcId(message.id) ? (message.id as JsonRpcId) : null;
      return jsonRpcErrorResponse(id, new RequestError(RPC_ERROR_CODES.INVALID_REQUEST, 'Invalid Request: jsonrpc must be "2.0"'));
    }

    const hasId = Object.prototype.hasOwnProperty.call(message, 'id') && message.id !== undefined;
    const rawId = message.id as unknown;
    const id: JsonRpcId = hasId && isValidRpcId(rawId) ? rawId : null;

    if (typeof message.method !== 'string' || message.method.length === 0 || (hasId && !isValidRpcId(rawId))) {
      return hasId || typeof message.method !== 'string'
        ? jsonRpcErrorResponse(id, new RequestError(RPC_ERROR_CODES.INVALID_REQUEST, 'Invalid Request: method must be a non-empty string and id valid'))
        : null;
    }

    const method = message.method;
    const params: unknown = message.params;
    if (params !== undefined && !isPlainObject(params)) {
      return hasId
        ? jsonRpcErrorResponse(id, new RequestError(RPC_ERROR_CODES.INVALID_PARAMS, 'Invalid params: params must be a JSON object'))
        : null;
    }

    if (this.connection.state === 'closed') {
      return hasId
        ? jsonRpcErrorResponse(id, new RequestError(RPC_ERROR_CODES.INVALID_REQUEST, 'Invalid request: connection is closed'))
        : null;
    }

    if (method === 'initialize') {
      if (this.connection.state !== 'new') {
        return hasId
          ? jsonRpcErrorResponse(id, new RequestError(RPC_ERROR_CODES.INVALID_REQUEST, 'Invalid request: initialize already completed on this connection'))
          : null;
      }
      const p = (params ?? {}) as Record<string, unknown>;
      const pv = p.protocolVersion;
      if (typeof pv !== 'number' || !Number.isInteger(pv) || pv < 1) {
        return hasId
          ? jsonRpcErrorResponse(id, new RequestError(RPC_ERROR_CODES.INVALID_PARAMS, 'Invalid params: protocolVersion must be a positive integer'))
          : null;
      }

      this.connection.state = 'initialized';
      this.connection.initializedProtocolVersion = Math.min(FACADE_PROTOCOL_VERSION, pv);
      this.connection.clientCapabilities = isPlainObject(p.clientCapabilities) ? p.clientCapabilities : {};
      this.connection.clientInfo = isPlainObject(p.clientInfo) ? p.clientInfo : null;

      const rctx = this.requestContext(method);
      try {
        await this.backend?.onInitialize?.(params, rctx);
      } catch (err) {
        if (hasId) return jsonRpcErrorResponse(id, err);
        return null;
      }
      if (!hasId) return null;

      const negotiated = this.connection.initializedProtocolVersion ?? FACADE_PROTOCOL_VERSION;
      const capsResult = buildInitializeResult({
        ...this.capsOpts,
        forkEnabled: this.capsOpts?.forkEnabled ?? isFacadeForkEnabled(this.env),
      });
      capsResult.protocolVersion = negotiated;
      return jsonRpcSuccessResponse(id, capsResult);
    }

    if (this.connection.state !== 'initialized') {
      if (!hasId) return null;
      return jsonRpcErrorResponse(
        id,
        new RequestError(RPC_ERROR_CODES.INVALID_REQUEST, 'Invalid request: initialize must complete before session or agent methods')
      );
    }

    const rctx = this.requestContext(method);
    const custom = this.handlers[method];
    try {
      if (custom) {
        const result = await custom(params, rctx);
        return hasId ? jsonRpcSuccessResponse(id, result) : null;
      }
      if (this.backend?.handleRequest) {
        const result = await this.backend.handleRequest(method, params, rctx);
        return hasId ? jsonRpcSuccessResponse(id, result) : null;
      }
      if (!hasId) {
        await this.backend?.handleNotification?.(method, params, rctx);
        return null;
      }
      return jsonRpcErrorResponse(id, RequestError.methodNotFound(method));
    } catch (err) {
      this.logger.error('request handler error', { method, code: err instanceof RequestError ? err.code : undefined });
      if (!hasId) return null;
      return jsonRpcErrorResponse(id, err);
    }
  }

  close(reason = 'connection_closed'): Promise<void> {
    if (this.closePromise) return this.closePromise;
    this.closePromise = this.performClose(reason);
    return this.closePromise;
  }

  private async performClose(_reason: string): Promise<void> {
    this.connection.state = 'closed';
    this.connection.subscriptions.clear();
    for (const entry of this.pendingOutbound.values()) {
      try {
        entry.reject(new RequestError(RPC_ERROR_CODES.REQUEST_CANCELLED, 'Connection closed'));
      } catch {
        // ignore reject error
      }
    }
    this.pendingOutbound.clear();
    if (!this.abortController.signal.aborted) this.abortController.abort();

    try {
      await this.backend?.onDetach?.(this.connection);
    } catch (err) {
      this.logger.error('onDetach hook failed', { message: err instanceof Error ? err.message : String(err) });
    }
    try {
      await this.backend?.onClose?.(this.connection);
    } catch (err) {
      this.logger.error('backend onClose hook failed', { message: err instanceof Error ? err.message : String(err) });
    }
    try {
      await this.externalCloseHook?.(this.connection);
    } catch (err) {
      this.logger.error('external close hook failed', { message: err instanceof Error ? err.message : String(err) });
    }
    this.resolveClosed();
  }
}

export function createAcpFacadeServer(options: AcpFacadeServerOptions = {}): AcpFacadeServer {
  return new AcpFacadeServer(options);
}
