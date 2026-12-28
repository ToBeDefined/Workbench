import fs from 'node:fs';
import path from 'node:path';
import http, { type Server as HttpServer } from 'node:http';
import https from 'node:https';
import type { AddressInfo } from 'node:net';
import type { SecureContextOptions } from 'node:tls';
import { createWebRequestHandler, type GateServiceLike } from './routes.js';
import {
  DEFAULT_COOKIE_NAME,
  ExchangeGuard,
  TokenExchangeStore,
  issueTokenExchange,
  type IssueExchangeOptions,
  type TokenStoreLike,
} from './auth.js';

export interface CreateApprovalUrlOptions {
  principalId?: string | undefined;
  scopes?: string[] | undefined;
  ttlMs?: number | undefined;
}

export interface StartApprovalWebServerOptions {
  bind?: string | undefined;
  port?: number | undefined;
  gateService: GateServiceLike;
  tokenStore?: (TokenStoreLike & Partial<TokenExchangeStore>) | TokenExchangeStore | undefined;
  taskQuery?: unknown;
  staticDir?: string | undefined;
  publicOrigin?: string | undefined;
  trustedProxyCidrs?: string[] | undefined;
  allowedHosts?: string[] | undefined;
  tls?: Pick<SecureContextOptions, 'key' | 'cert'> | undefined;
  allowNonLoopback?: boolean | undefined;
  cookieName?: string | undefined;
  maxBodyBytes?: number | undefined;
  exchangeGuard?: ExchangeGuard | undefined;
}

export interface ApprovalWebServerHandle {
  server: HttpServer;
  bind: string;
  port: number;
  origin: string;
  url: string;
  approvalUrl: string;
  cookieName: string;
  tokenStore: TokenStoreLike;
  createApprovalUrl(opts?: CreateApprovalUrlOptions): string;
  close(): Promise<void>;
}

function isLoopbackBind(bind: string): boolean {
  const b = bind.trim().toLowerCase().replace(/^\[|\]$/g, '');
  return b === '127.0.0.1' || b === '::1' || b === 'localhost' || b.startsWith('127.');
}

function hostForUrl(bind: string): string {
  const clean = bind.replace(/^\[|\]$/g, '');
  if (clean.includes(':')) return `[${clean}]`;
  return clean;
}

function defaultStaticDir(): string {
  return path.resolve(import.meta.dirname, '..', '..', '..', 'clients', 'web');
}

export async function startApprovalWebServer(options: StartApprovalWebServerOptions): Promise<ApprovalWebServerHandle> {
  if (!options || !options.gateService || typeof options.gateService.resolveGate !== 'function') {
    throw new Error('startApprovalWebServer requires a gateService with resolveGate');
  }

  const bind = options.bind ?? '127.0.0.1';
  const requestedPort = options.port ?? 0;
  if (!Number.isInteger(requestedPort) || requestedPort < 0 || requestedPort > 65535) {
    throw new Error(`invalid port '${requestedPort}'`);
  }

  let publicOriginNormalized: string | undefined;
  if (options.publicOrigin !== undefined) {
    try {
      publicOriginNormalized = new URL(options.publicOrigin).origin;
    } catch {
      throw new Error(`invalid publicOrigin '${options.publicOrigin}'`);
    }
  }

  const loopbackBind = isLoopbackBind(bind);
  if (!loopbackBind) {
    const hasTls = Boolean(options.tls && options.tls.key && options.tls.cert);
    const httpsOrigin = Boolean(publicOriginNormalized && publicOriginNormalized.startsWith('https://'));
    const hasExplicitAuth = options.tokenStore !== undefined;
    if (!hasTls || !httpsOrigin || !hasExplicitAuth || options.allowNonLoopback !== true) {
      const err = new Error(
        'INSECURE_EXPOSURE_REFUSED: non-loopback bind requires TLS key/cert, https publicOrigin, explicit tokenStore and allowNonLoopback=true'
      );
      Object.assign(err, { code: 'INSECURE_EXPOSURE_REFUSED' });
      throw err;
    }
  } else if (publicOriginNormalized && !publicOriginNormalized.startsWith('http://') && !publicOriginNormalized.startsWith('https://')) {
    throw new Error(`publicOrigin must be http(s): ${publicOriginNormalized}`);
  }

  const staticDir = path.resolve(options.staticDir ?? defaultStaticDir());
  if (!fs.existsSync(path.join(staticDir, 'index.html'))) {
    throw new Error(`staticDir self-check failed: index.html not found in ${staticDir}`);
  }

  const tokenStore = (options.tokenStore ?? new TokenExchangeStore()) as TokenExchangeStore;
  const cookieName = options.cookieName ?? DEFAULT_COOKIE_NAME;
  let boundPort = requestedPort;
  let server: HttpServer;

  const requestHandler = createWebRequestHandler({
    gateService: options.gateService,
    tokenStore,
    staticDir,
    bindHost: bind,
    getBoundPort: () => boundPort,
    publicOrigin: publicOriginNormalized,
    allowedHosts: options.allowedHosts,
    trustedProxyCidrs: options.trustedProxyCidrs ?? [],
    cookieName,
    maxBodyBytes: options.maxBodyBytes,
    isTls: Boolean(options.tls),
    exchangeGuard: options.exchangeGuard,
    taskQuery: options.taskQuery,
  });

  if (options.tls) {
    server = https.createServer({ key: options.tls.key, cert: options.tls.cert } as SecureContextOptions, requestHandler) as unknown as HttpServer;
  } else {
    server = http.createServer(requestHandler);
  }

  server.on('clientError', (_err, socket) => {
    socket.destroy();
  });

  await new Promise<void>((resolve, reject) => {
    const onError = (err: Error) => {
      server.off('listening', onListening);
      reject(err);
    };
    const onListening = () => {
      server.off('error', onError);
      resolve();
    };
    server.once('error', onError);
    server.once('listening', onListening);
    server.listen(requestedPort, bind);
  });

  const addr = server.address() as AddressInfo | string | null;
  boundPort = typeof addr === 'object' && addr !== null ? addr.port : requestedPort;
  const scheme = options.tls ? 'https' : 'http';
  const origin = publicOriginNormalized ?? `${scheme}://${hostForUrl(bind)}:${boundPort}`;

  const createApprovalUrl = (opts?: CreateApprovalUrlOptions): string => {
    const issueOpts: IssueExchangeOptions = {};
    if (opts?.principalId !== undefined) issueOpts.principalId = opts.principalId;
    if (opts?.scopes !== undefined) issueOpts.scopes = opts.scopes;
    if (opts?.ttlMs !== undefined) issueOpts.ttlMs = opts.ttlMs;
    const minted = issueTokenExchange(tokenStore, issueOpts);
    return `${origin}/#t=${minted.token}`;
  };

  const initialApprovalUrl = createApprovalUrl();
  let closePromise: Promise<void> | null = null;

  return {
    server,
    bind,
    port: boundPort,
    origin,
    url: origin,
    approvalUrl: initialApprovalUrl,
    cookieName,
    tokenStore,
    createApprovalUrl,
    close(): Promise<void> {
      if (closePromise) return closePromise;
      closePromise = new Promise<void>((resolve) => {
        server.close(() => resolve());
        if (typeof server.closeAllConnections === 'function') server.closeAllConnections();
      });
      return closePromise;
    },
  };
}

export { WEB_API_ROUTES } from '@wb/contracts/control/core';
