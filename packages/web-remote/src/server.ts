import http from 'node:http';
import https from 'node:https';
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ZodError } from 'zod';
import {
  sendJson,
  serveStaticFile,
  headerValue,
} from '@wb/web-server/auth';
import { REMOTE_WEB_ROUTES, REMOTE_SECURITY_ROUTES } from '@wb/contracts/control/remote';
import { matchRemoteRoute } from './router.js';
import { HttpError } from './router.js';
import {
  SessionManager,
  extractCookieValue,
  type InviteStorePort,
  type PrincipalStorePort,
  type SessionStorePort,
} from './session.js';
import {
  createRemoteHandlers,
  writeAudit,
  type AuditSink,
  type AuthVerifierPort,
  type BudgetGuardLike,
  type EvidenceQueryPort,
  type GateServicePort,
  type RemoteEventStreamPort,
  type ResourceAclPort,
  type SecurityOpsPort,
  type TaskQueryPort,
  type TaskSubmitPort,
} from './handlers.js';

export type {
  AuditSink, AuthVerifierPort, BudgetGuardLike, EvidenceQueryPort, GateServicePort, RemoteEventStreamPort,
  ResourceAclPort, SecurityOpsPort, TaskQueryPort, TaskSubmitPort,
  InviteStorePort, PrincipalStorePort, SessionStorePort,
};

export { REMOTE_WEB_ROUTES, REMOTE_SECURITY_ROUTES };

export interface AssertExposureConfig {
  bindHost: string;
  unixSocketPath?: string | undefined;
  tls?: unknown;
  publicOrigin?: string | undefined;
  authMode: string;
  tailscaleMode?: 'off' | 'serve' | 'funnel' | undefined;
  trustedProxyCidrs?: string[] | undefined;
}

export class ExposureConfigError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'ExposureConfigError';
    this.code = code;
  }
}

function isLoopbackHost(host: string | undefined | null): boolean {
  if (!host) return false;
  const h = host.replace(/^\[|\]$/g, '').toLowerCase();
  return h === '127.0.0.1' || h === 'localhost' || h === '::1' || h.startsWith('127.');
}

export function assertSecureRemoteExposure(config: AssertExposureConfig): void {
  const hasUds = typeof config.unixSocketPath === 'string' && config.unixSocketPath.length > 0;
  if (!hasUds && config.authMode === 'none') {
    throw new ExposureConfigError('INSECURE_EXPOSURE_REFUSED', 'authMode "none" is forbidden for non-UDS remote exposure');
  }
  if (config.tailscaleMode === 'funnel') {
    throw new ExposureConfigError('FUNNEL_FORBIDDEN', 'Tailscale funnel public internet exposure is forbidden');
  }

  const pubUrl = config.publicOrigin ? (() => {
    try { return new URL(config.publicOrigin!); } catch { return null; }
  })() : null;

  if (config.tailscaleMode === 'serve') {
    if (!pubUrl || pubUrl.protocol !== 'https:') {
      throw new ExposureConfigError('INSECURE_EXPOSURE_REFUSED', 'Tailscale serve mode requires an https:// publicOrigin and still requires session auth');
    }
  }

  const bindLoopback = isLoopbackHost(config.bindHost);
  const pubLoopback = pubUrl ? isLoopbackHost(pubUrl.hostname) : bindLoopback;
  if (!hasUds && (!bindLoopback || !pubLoopback)) {
    const hasTrustedProxy = Array.isArray(config.trustedProxyCidrs) && config.trustedProxyCidrs.length > 0;
    const hasTls = Boolean(config.tls);
    if ((!hasTls && !hasTrustedProxy) || !pubUrl || pubUrl.protocol !== 'https:') {
      throw new ExposureConfigError('INSECURE_EXPOSURE_REFUSED', 'non-loopback exposure requires TLS or trusted proxy termination and an https:// publicOrigin');
    }
  }
}

export interface RemoteRateLimiterLike {
  check(key: string, cost?: number): { allowed: boolean; retryAfterMs?: number };
}

export interface RemoteFailureTrackerLike {
  check?(key: string): { allowed: boolean } | boolean;
  recordFailure?(key: string): void;
  recordSuccess?(key: string): void;
}

export interface RemoteWebServerOptions {
  bindHost?: string | undefined;
  port?: number | undefined;
  publicOrigin?: string | undefined;
  allowInsecureLoopbackCookie?: boolean | undefined;
  staticDir?: string | undefined;
  tls?: https.ServerOptions | undefined;
  trustedProxyCidrs?: string[] | undefined;
  tailscaleMode?: 'off' | 'serve' | undefined;
  authMode?: string | undefined;
  allowedHosts?: string[] | undefined;
  gateService?: GateServicePort | undefined;
  taskQuery?: TaskQueryPort | undefined;
  taskSubmit?: TaskSubmitPort | undefined;
  evidenceQuery?: EvidenceQueryPort | undefined;
  eventStream?: RemoteEventStreamPort | undefined;
  inviteStore?: InviteStorePort | undefined;
  sessionStore?: SessionStorePort | undefined;
  principalStore?: PrincipalStorePort | undefined;
  resourceAcl?: ResourceAclPort | undefined;
  authVerifierPort?: AuthVerifierPort | undefined;
  securityOps?: SecurityOpsPort | undefined;
  rateLimiter?: RemoteRateLimiterLike | undefined;
  failureTracker?: RemoteFailureTrackerLike | undefined;
  budget?: BudgetGuardLike | undefined;
  auditLogger?: AuditSink | undefined;
  serverBudgetCeiling?: Partial<{ maxCostUsd: number; maxTurns: number; timeoutMs: number }> | undefined;
  allowedProjectRefs?: string[] | undefined;
  defaultAccountId?: string | undefined;
  maxBodyBytes?: number | undefined;
  sseKeepaliveMs?: number | undefined;
  sseRevokeCheckMs?: number | undefined;
  maxSseBufferedBytes?: number | undefined;
  unixSocketPath?: string | undefined;
}

export interface RemoteWebServerHandle {
  server: http.Server | https.Server;
  port: number;
  origin: string;
  publicOrigin: string;
  cookieName: string;
  close(): Promise<void>;
  revokeSession(sessionId: string): Promise<void>;
}

function resolveDefaultStaticDir(): string {
  const start = path.dirname(fileURLToPath(import.meta.url));
  let cur = start;
  for (let i = 0; i < 8; i += 1) {
    const cand = path.join(cur, 'clients', 'web', 'index.html');
    if (fs.existsSync(cand)) return path.join(cur, 'clients', 'web');
    const next = path.dirname(cur);
    if (next === cur) break;
    cur = next;
  }
  return path.resolve(start, '../../../clients/web');
}

function buildDefaultInMemorySessionStore(): SessionStorePort & { sessions: Map<string, Record<string, unknown>> } {
  const sessions = new Map<string, Record<string, unknown>>();
  const byId = new Map<string, Record<string, unknown>>();
  return {
    sessions,
    createSession(record) {
      sessions.set(record.tokenHash, { ...record });
      byId.set(record.sessionId, { ...record });
      return record;
    },
    getSessionByTokenHash(hash) {
      return sessions.get(hash) ?? null;
    },
    getSessionById(id) {
      return byId.get(id) ?? null;
    },
    revokeSession(id, now) {
      const r = byId.get(id);
      if (r) {
        r.revokedAt = now;
        sessions.set(String(r.tokenHash), r);
      }
    },
    listSessionsByPrincipal(pid) {
      return Array.from(byId.values()).filter((r) => r.principalId === pid).map((r) => ({ ...r }));
    },
  };
}

function buildDefaultInMemoryPrincipalStore(): PrincipalStorePort & { principals: Map<string, Record<string, unknown>> } {
  const principals = new Map<string, Record<string, unknown>>();
  return {
    principals,
    getPrincipal(pid) { return principals.get(pid) ?? null; },
    upsertPrincipal(rec) {
      const prev = principals.get(rec.principalId) ?? {};
      principals.set(rec.principalId, { ...prev, ...rec, authzVersion: prev.authzVersion ?? 1 });
    },
    createPrincipal(rec) {
      if (!principals.has(rec.principalId)) principals.set(rec.principalId, { ...rec, authzVersion: 1 });
    },
  };
}

class SimpleTokenBucket {
  private readonly buckets = new Map<string, { tokens: number; at: number }>();
  constructor(private readonly ratePerSecond: number, private readonly burst: number) {}

  take(key: string): { allowed: boolean; retryAfterMs: number } {
    const now = Date.now();
    let b = this.buckets.get(key);
    if (!b) {
      b = { tokens: this.burst, at: now };
      this.buckets.set(key, b);
    }
    b.tokens = Math.min(this.burst, b.tokens + ((now - b.at) / 1000) * this.ratePerSecond);
    b.at = now;
    if (b.tokens >= 1) {
      b.tokens -= 1;
      return { allowed: true, retryAfterMs: 0 };
    }
    return { allowed: false, retryAfterMs: Math.ceil((1 - b.tokens) / this.ratePerSecond * 1000) };
  }
}

const STRIPPED_FORWARD_HEADERS = [
  'x-forwarded-for', 'x-forwarded-host', 'x-forwarded-proto', 'forwarded',
  'tailscale-user-login', 'tailscale-user-name', 'tailscale-headers-info', 'tailscale-user-profile-pic',
];

export async function startRemoteWebServer(options: RemoteWebServerOptions): Promise<RemoteWebServerHandle> {
  const bindHost = options.bindHost ?? '127.0.0.1';
  const authMode = options.authMode ?? 'session';
  assertSecureRemoteExposure({
    bindHost,
    ...(options.unixSocketPath ? { unixSocketPath: options.unixSocketPath } : {}),
    ...(options.tls ? { tls: options.tls } : {}),
    ...(options.publicOrigin ? { publicOrigin: options.publicOrigin } : {}),
    authMode,
    tailscaleMode: options.tailscaleMode ?? 'off',
    ...(options.trustedProxyCidrs ? { trustedProxyCidrs: options.trustedProxyCidrs } : {}),
  });

  const isLocalInsecureCookieMode = options.allowInsecureLoopbackCookie === true && isLoopbackHost(bindHost);
  const cookieName = isLocalInsecureCookieMode ? 'wb_local_session' : '__Host-wb_session';
  const cookieSecure = !isLocalInsecureCookieMode;

  const sessionStore = options.sessionStore ?? buildDefaultInMemorySessionStore();
  const principalStore = options.principalStore ?? buildDefaultInMemoryPrincipalStore();
  const auditLogger = options.auditLogger;

  // CIDR matching for trusted proxies via net.BlockList (exact prefix semantics, no suffix games).
  const trustedProxyList = new net.BlockList();
  const trustedProxySpecs: Array<{ subnet: string; prefix: number; family: 'ipv4' | 'ipv6' }> = [];
  for (const cidr of options.trustedProxyCidrs ?? []) {
    const [addr, lenStr] = cidr.split('/');
    const fam = net.isIP(addr);
    if (fam === 4) {
      const prefix = lenStr !== undefined ? Number(lenStr) : 32;
      trustedProxyList.addSubnet(addr, prefix, 'ipv4');
      trustedProxySpecs.push({ subnet: addr, prefix, family: 'ipv4' });
    } else if (fam === 6) {
      const prefix = lenStr !== undefined ? Number(lenStr) : 128;
      trustedProxyList.addSubnet(addr, prefix, 'ipv6');
      trustedProxySpecs.push({ subnet: addr, prefix, family: 'ipv6' });
    }
  }

  const exchangeLimiter = new SimpleTokenBucket(10 / 60, 5);
  const generalLimiter = new SimpleTokenBucket(30, 120);
  const failureBans = new Map<string, number>();

  const sessionManager = new SessionManager({
    sessionStore,
    principalStore,
    inviteStore: options.inviteStore ?? { consume: () => ({ ok: false, reason: 'no_invite_store' }) },
    defaultAccountId: options.defaultAccountId ?? 'account-local-owner',
    cookieName,
    cookieSecure,
    audit: (entry) => writeAudit(auditLogger, entry),
  });

  const defaultAuthVerifier: AuthVerifierPort = {
    verifyDpop() { throw new Error('DPoP verifier not configured'); },
    assertStepUp() { throw new Error('Step-up verifier not configured'); },
  };

  const defaultStream: RemoteEventStreamPort = {
    async *subscribe() { /* idle stream */ },
  };

  let serverPort = 0;
  let expectedOrigin = options.publicOrigin ?? '';
  let origin = options.publicOrigin ?? '';

  const handlers = createRemoteHandlers({
    sessionManager,
    gateService: options.gateService ?? { listGates: () => [], resolveGate: () => ({ status: 'resolved' }) },
    taskQuery: options.taskQuery ?? { listTasks: () => [] },
    taskSubmit: options.taskSubmit ?? { submitTask: (x) => ({ id: `task-${Date.now()}`, ...x }) },
    evidenceQuery: options.evidenceQuery ?? { listEvidence: () => [] },
    eventStream: options.eventStream ?? defaultStream,
    resourceAcl: options.resourceAcl ?? {},
    authVerifierPort: options.authVerifierPort ?? defaultAuthVerifier,
    ...(options.securityOps ? { securityOps: options.securityOps } : {}),
    ...(auditLogger ? { auditLogger } : {}),
    ...(options.budget ? { budget: options.budget } : {}),
    expectedOrigin: '', // replaced lazily per request via wrapper below
    serverBudgetCeiling: {
      maxCostUsd: options.serverBudgetCeiling?.maxCostUsd ?? 20,
      maxTurns: options.serverBudgetCeiling?.maxTurns ?? 200,
      timeoutMs: options.serverBudgetCeiling?.timeoutMs ?? 3600_000,
    },
    allowedProjectRefs: options.allowedProjectRefs ?? [],
    sseKeepaliveMs: options.sseKeepaliveMs ?? 15_000,
    sseRevokeCheckMs: options.sseRevokeCheckMs ?? 300,
    maxSseBufferedBytes: options.maxSseBufferedBytes ?? 2 * 1024 * 1024,
  });

  const staticDir = options.staticDir ?? resolveDefaultStaticDir();
  const maxBodyBytes = options.maxBodyBytes ?? 256 * 1024;
  const activeSseRes = new Set<http.ServerResponse>();
  const tlsEnabled = Boolean(options.tls);

  const handlerFn = async (req: http.IncomingMessage, res: http.ServerResponse): Promise<void> => {
    const isTls = tlsEnabled || Boolean((res.socket as { encrypted?: boolean } | null)?.encrypted);

    // 0. Strip ALL forwarding / identity injection headers before anything else reads them.
    for (const h of STRIPPED_FORWARD_HEADERS) delete req.headers[h];

    // Determine remoteIp (only from trusted proxy socket peer).
    let remoteIp = req.socket.remoteAddress ?? '';
    if (trustedProxySpecs.length > 0 && remoteIp) {
      const normIp = remoteIp.replace(/^::ffff:/, '');
      const fam = net.isIP(normIp) === 6 ? 'ipv6' : 'ipv4';
      if (trustedProxyList.check(normIp, fam)) remoteIp = normIp;
    }

    try {
      // 1. Host exact whitelist (DNS rebinding hard wall).
      const hostHeader = String(req.headers.host ?? '').trim().toLowerCase();
      const publicHost = expectedOrigin ? new URL(expectedOrigin).host.toLowerCase() : '';
      const allowedHosts = new Set<string>([
        ...(publicHost ? [publicHost] : []),
        ...(serverPort ? [`${bindHost.toLowerCase()}:${serverPort}`, `127.0.0.1:${serverPort}`, `localhost:${serverPort}`] : []),
        ...(options.allowedHosts ?? []).map((h) => h.toLowerCase()),
      ]);
      if (!hostHeader || !allowedHosts.has(hostHeader)) {
        writeAudit(auditLogger, { action: 'host_rejected', outcome: 'deny', riskClass: 'high', risk_class: 'high', host: hostHeader });
        sendJson(res, 400, { error: { code: 'HOST_NOT_ALLOWED', message: 'Host header not allowed' } }, { closeConnection: true, secureTransport: isTls });
        return;
      }

      // 2. Rate limit & failure ban checks.
      const banUntil = failureBans.get(remoteIp) ?? 0;
      if (banUntil > Date.now()) {
        sendJson(res, 429, { error: { code: 'RATE_LIMITED', message: 'Too many requests' } }, { extraHeaders: { 'Retry-After': '60' }, secureTransport: isTls });
        return;
      }
      if (options.failureTracker?.check) {
        const fc = options.failureTracker.check(remoteIp);
        const allowed = typeof fc === 'boolean' ? fc : fc.allowed;
        if (!allowed) {
          sendJson(res, 429, { error: { code: 'RATE_LIMITED', message: 'Temporarily blocked' } }, { secureTransport: isTls });
          return;
        }
      }

      const isApi = req.url?.startsWith('/api/') ?? false;
      if (isApi) {
        const apiRl = generalLimiter.take(`api:${remoteIp}`);
        if (!apiRl.allowed) {
          sendJson(res, 429, { error: { code: 'RATE_LIMITED', message: 'API rate limit exceeded' } }, { secureTransport: isTls });
          return;
        }
      }

      // Static files / non-API paths.
      if (!isApi) {
        const pathname = (req.url ?? '/').split('?')[0];
        if (pathname.startsWith('/api')) {
          sendJson(res, 404, { error: { code: 'NOT_FOUND', message: 'Not Found' } }, { secureTransport: isTls });
          return;
        }
        if (pathname.toLowerCase().includes('%2f') || pathname.toLowerCase().includes('%5c')) {
          sendJson(res, 400, { error: { code: 'INVALID_PATH', message: 'Invalid path' } }, { closeConnection: true, secureTransport: isTls });
          return;
        }
        await serveStaticFile(req, res, staticDir, { maxBytes: 16 * 1024 * 1024 });
        return;
      }

      // Route matching from contract constants.
      const pathname = (req.url ?? '/').split('?')[0];
      const matched = matchRemoteRoute(String(req.method ?? 'GET'), pathname);
      if (!matched) {
        sendJson(res, 404, { error: { code: 'NOT_FOUND', message: 'Not Found' } }, { secureTransport: isTls });
        return;
      }
      const { route, params } = matched;
      const method = String(req.method ?? 'GET').toUpperCase();
      const isMutation = method !== 'GET' && method !== 'HEAD';
      const isExchange = route.key === 'exchange';

      // Exchange-specific burst bucket (burst 5 -> 6th returns 429) + injected rateLimiter.
      if (isExchange) {
        const rl = exchangeLimiter.take(remoteIp);
        if (!rl.allowed) {
          sendJson(res, 429, { error: { code: 'RATE_LIMITED', message: 'Exchange rate limit exceeded' } }, { extraHeaders: { 'Retry-After': String(Math.max(1, Math.ceil(rl.retryAfterMs / 1000))) }, secureTransport: isTls });
          return;
        }
      }
      if (options.rateLimiter) {
        const check = options.rateLimiter.check(`${route.key}:${remoteIp}`);
        if (!check.allowed) {
          sendJson(res, 429, { error: { code: 'RATE_LIMITED', message: 'Rate limit exceeded' } }, { extraHeaders: { 'Retry-After': String(Math.max(1, Math.ceil((check.retryAfterMs ?? 1000) / 1000))) }, secureTransport: isTls });
          return;
        }
      }

      // 3. Session validation + authz_version check (mandatory for all non-exchange API routes).
      let session = null as Awaited<ReturnType<SessionManager['findSessionByRawToken']>>;
      let rawSessionToken: string | null = null;
      if (!isExchange) {
        rawSessionToken = extractCookieValue(req.headers.cookie, cookieName) ?? null;
        session = rawSessionToken ? await sessionManager.findSessionByRawToken(rawSessionToken) : null;
        if (!session || !(await sessionManager.isSessionUsableNow(session))) {
          sendJson(res, 401, { error: { code: 'UNAUTHORIZED', message: 'Session is missing, expired or revoked' } }, { secureTransport: isTls });
          return;
        }
      }

      // 4. Origin / Content-Type / CSRF / Idempotency checks.
      const reqOrigin = headerValue(req.headers.origin);
      if (isMutation) {
        if (isExchange) {
          if (reqOrigin !== undefined && (reqOrigin === 'null' || !originMatches(reqOrigin, expectedOrigin, serverPort))) {
            sendJson(res, 403, { error: { code: 'ORIGIN_FORBIDDEN', message: 'Origin not allowed' } }, { closeConnection: true, secureTransport: isTls });
            return;
          }
        } else {
          if (!reqOrigin || reqOrigin === 'null' || !originMatches(reqOrigin, expectedOrigin, serverPort)) {
            sendJson(res, 403, { error: { code: 'ORIGIN_FORBIDDEN', message: 'Origin header required and must match public origin' } }, { closeConnection: true, secureTransport: isTls });
            return;
          }
        }

        const ct = String(headerValue(req.headers['content-type']) ?? '').split(';')[0].trim().toLowerCase();
        if (ct !== 'application/json') {
          sendJson(res, 415, { error: { code: 'UNSUPPORTED_MEDIA_TYPE', message: 'Content-Type must be application/json' } }, { secureTransport: isTls });
          return;
        }

        if (!isExchange) {
          if (!sessionManager.verifyCsrf(session!, headerValue(req.headers['x-csrf-token']))) {
            sendJson(res, 403, { error: { code: 'CSRF_REJECTED', message: 'Invalid or missing CSRF token' } }, { closeConnection: true, secureTransport: isTls });
            return;
          }
          const idem = headerValue(req.headers['idempotency-key']);
          if (!idem || idem.length < 8 || idem.length > 128) {
            sendJson(res, 400, { error: { code: 'IDEMPOTENCY_KEY_REQUIRED', message: 'Idempotency-Key (8..128 chars) required' } }, { secureTransport: isTls });
            return;
          }
        }
      }

      // 5. DPoP sender-constraining check via injected AuthVerifierPort.
      if (session) {
        const cnfJkt = session.cnfJkt ?? null;
        if (cnfJkt) {
          const dpopRaw = req.headers.dpop;
          const proofJwt = typeof dpopRaw === 'string' && !dpopRaw.includes(',') ? dpopRaw.trim() : '';
          if (!proofJwt) {
            sendJson(res, 401, { error: { code: 'DPOP_REQUIRED', message: 'DPoP proof required for this session' } }, { extraHeaders: { 'WWW-Authenticate': 'DPoP error="invalid_token"' }, secureTransport: isTls });
            return;
          }
          try {
            const vres = await options.authVerifierPort?.verifyDpop({
              proofJwt,
              method,
              url: `${expectedOrigin}${req.url ?? '/'}`,
              ...(rawSessionToken !== null ? { accessToken: rawSessionToken } : {}),
              cnfJkt,
              expectedJkt: cnfJkt,
              expectedOrigin,
            });
            if (!vres || vres.jkt !== cnfJkt) throw new Error('jkt mismatch');
          } catch {
            writeAudit(auditLogger, { action: 'dpop_rejected', outcome: 'deny', riskClass: 'high', risk_class: 'high', principalId: session.principalId });
            sendJson(res, 401, { error: { code: 'DPOP_INVALID', message: 'DPoP verification failed' } }, { extraHeaders: { 'WWW-Authenticate': 'DPoP error="invalid_token"' }, secureTransport: isTls });
            return;
          }
        }
      }

      // 6. Bounded JSON body read (<=256KB default; 413 then close connection).
      let body: unknown = undefined;
      if (method !== 'GET' && method !== 'HEAD') {
        const bodyRes = await readJsonBodyLimited(req, maxBodyBytes);
        if (!bodyRes.ok) {
          res.setHeader('Connection', 'close');
          sendJson(res, 413, { error: { code: 'PAYLOAD_TOO_LARGE', message: 'Request body too large' } }, { closeConnection: true, secureTransport: isTls });
          res.on('finish', () => { req.destroy(); });
          req.resume();
          return;
        }
        body = bodyRes.value;
      }

      const url = new URL(`${expectedOrigin}${req.url ?? '/'}`);
      const hfn = (handlers as Record<string, ((hctx: unknown) => Promise<{ status?: number; body?: unknown; headers?: Record<string, string | string[]>; handledRaw?: boolean }>) | undefined>)[route.key];
      if (!hfn) {
        sendJson(res, 404, { error: { code: 'NOT_FOUND', message: 'Not Found' } }, { secureTransport: isTls });
        return;
      }

      const result = await hfn({
        req,
        res,
        params,
        body,
        session,
        rawSessionToken,
        url,
      });

      if (result.handledRaw) {
        if (route.key === 'events') activeSseRes.add(res);
        res.on('close', () => activeSseRes.delete(res));
        return;
      }

      if (isExchange && (result.status ?? 200) < 400) {
        options.failureTracker?.recordSuccess?.(remoteIp);
      }

      sendJson(res, result.status ?? 200, result.body, {
        secureTransport: isTls || expectedOrigin.startsWith('https://'),
        ...(result.headers ? { extraHeaders: result.headers } : {}),
      });
    } catch (err) {
      if (err instanceof ZodError) {
        sendJson(res, 400, { error: { code: 'VALIDATION_ERROR', message: 'Invalid request body: strict schema violation' } }, { secureTransport: isTls });
        return;
      }
      const e = err as { status?: number; code?: string; message?: string };
      if (e && typeof e.status === 'number' && e.status >= 400 && e.status < 600) {
        const headers: Record<string, string> = {};
        if (e.code === 'DPOP_REQUIRED' || e.code === 'DPOP_INVALID' || e.status === 401) {
          if (e.code?.startsWith('DPOP')) headers['WWW-Authenticate'] = 'DPoP error="invalid_token"';
        }
        sendJson(res, e.status, { error: { code: e.code ?? 'REQUEST_ERROR', message: e.message ?? 'Request failed' } }, { extraHeaders: headers, secureTransport: isTls });
        return;
      }
      if (req.url?.startsWith('/api/v1/session/exchange')) {
        options.failureTracker?.recordFailure?.(remoteIp);
      }
      sendJson(res, 500, { error: { code: 'INTERNAL_ERROR', message: 'Internal server error' } }, { secureTransport: isTls });
    }
  };

  const server: http.Server | https.Server = options.tls
    ? https.createServer(options.tls, (req, res) => { void handlerFn(req, res); })
    : http.createServer((req, res) => { void handlerFn(req, res); });

  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    if (options.unixSocketPath) server.listen(options.unixSocketPath, () => { server.off('error', reject); resolve(); });
    else server.listen(options.port ?? 0, bindHost, () => { server.off('error', reject); resolve(); });
  });

  const addr = server.address();
  if (addr && typeof addr === 'object') serverPort = addr.port;
  origin = expectedOrigin || `${tlsEnabled ? 'https' : 'http'}://${bindHost}:${serverPort}`;
  expectedOrigin = origin;

  return {
    server,
    port: serverPort,
    origin,
    publicOrigin: expectedOrigin,
    cookieName,
    async revokeSession(sessionId: string) {
      await sessionManager.revokeSession(sessionId);
    },
    async close() {
      for (const res of activeSseRes) {
        try { res.end(); } catch { /* ignore */ }
      }
      activeSseRes.clear();
      const closeAll = (server as unknown as { closeAllConnections?: () => void }).closeAllConnections;
      await new Promise<void>((resolve) => {
        server.close(() => resolve());
        if (typeof closeAll === 'function') closeAll.call(server);
      });
    },
  };
}

function originMatches(originValue: string, expectedOrigin: string, port: number): boolean {
  try {
    const got = new URL(originValue).origin;
    if (got === new URL(expectedOrigin).origin) return true;
    // Equivalent loopback origins for local dev (only when expectedOrigin itself is loopback).
    const expHost = new URL(expectedOrigin).hostname.toLowerCase();
    if (isLoopbackHost(expHost) && port > 0) {
      const gotUrl = new URL(got);
      if (isLoopbackHost(gotUrl.hostname) && Number(gotUrl.port || (gotUrl.protocol === 'https:' ? 443 : 80)) === port) return true;
    }
    return false;
  } catch {
    return false;
  }
}

async function readJsonBodyLimited(req: http.IncomingMessage, maxBytes: number): Promise<{ ok: true; value: unknown } | { ok: false }> {
  const chunks: Buffer[] = [];
  let total = 0;
  for await (const chunk of req) {
    const b = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    total += b.byteLength;
    if (total > maxBytes) return { ok: false };
    chunks.push(b);
  }
  if (chunks.length === 0) return { ok: true, value: {} };
  const text = Buffer.concat(chunks).toString('utf8');
  if (!text.trim()) return { ok: true, value: {} };
  try {
    return { ok: true, value: JSON.parse(text) as unknown };
  } catch {
    throw new HttpError(400, 'INVALID_JSON', 'Request body is not valid JSON');
  }
}

export { buildSessionCookie as buildRemoteSessionCookie } from '@wb/web-server/auth';
