import net from 'node:net';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { WEB_API_ROUTES } from '@wb/contracts/control/core';
import {
  DEFAULT_COOKIE_NAME,
  ExchangeGuard,
  buildSessionCookie,
  getSessionFromRequest,
  headerValue,
  normalizeOriginOrNull,
  readSessionPrincipalId,
  redeemExchangeToken,
  requireCookieAndCsrf,
  serveStaticFile,
  sessionHasScope,
  sha256Hex,
  sendJson,
  type TokenStoreLike,
} from './auth.js';

export interface GateServiceLike {
  listGates?(query?: Record<string, unknown>): unknown;
  resolveGate(input: Record<string, unknown>): unknown;
}

export interface WebRouteHandlerConfig {
  gateService: GateServiceLike;
  tokenStore: TokenStoreLike;
  staticDir: string;
  bindHost: string;
  getBoundPort: () => number;
  publicOrigin?: string | undefined;
  allowedHosts?: string[] | undefined;
  trustedProxyCidrs?: string[] | undefined;
  cookieName?: string | undefined;
  channelKind?: string | undefined;
  maxBodyBytes?: number | undefined;
  isTls?: boolean | undefined;
  exchangeGuard?: ExchangeGuard | undefined;
  taskQuery?: unknown;
}

interface RouteSpec {
  key: 'exchange' | 'gates' | 'gateResolve' | 'tasks';
  method: string;
  pathTemplate: string;
  segments: string[];
}

function pathOfRoute(routeEntry: string): string {
  const spaceIdx = routeEntry.indexOf(' ');
  return spaceIdx >= 0 ? routeEntry.slice(spaceIdx + 1) : routeEntry;
}

function buildRouteTable(): { specs: RouteSpec[]; apiBase: string } {
  const keys: Array<RouteSpec['key']> = ['exchange', 'gates', 'gateResolve', 'tasks'];
  const specs: RouteSpec[] = [];
  for (const key of keys) {
    const entry = WEB_API_ROUTES[key];
    const spaceIdx = entry.indexOf(' ');
    const method = entry.slice(0, spaceIdx).toUpperCase();
    const pathTemplate = pathOfRoute(entry);
    specs.push({ key, method, pathTemplate, segments: pathTemplate.split('/') });
  }
  const gatesPath = pathOfRoute(WEB_API_ROUTES.gates);
  const apiBase = gatesPath.slice(0, gatesPath.lastIndexOf('/'));
  return { specs, apiBase };
}

function matchSpec(spec: RouteSpec, method: string, rawPath: string): Record<string, string> | null {
  if (spec.method !== method) return null;
  const pathSegments = rawPath.split('/');
  if (pathSegments.length !== spec.segments.length) return null;
  const params: Record<string, string> = {};
  for (let i = 0; i < spec.segments.length; i++) {
    const expected = spec.segments[i]!;
    const actual = pathSegments[i]!;
    if (expected.startsWith(':')) {
      const name = expected.slice(1);
      if (!actual || actual.includes('%2f') || actual.includes('%2F') || actual.includes('%5c') || actual.includes('%5C')) return null;
      try {
        const decoded = decodeURIComponent(actual);
        if (!decoded || decoded.includes('/') || decoded.includes('\\') || decoded.includes('\0')) return null;
        params[name] = decoded;
      } catch {
        return null;
      }
    } else if (expected !== actual) {
      return null;
    }
  }
  return params;
}

function findRoute(specs: RouteSpec[], method: string, rawPath: string): { spec: RouteSpec; params: Record<string, string> } | null {
  for (const spec of specs) {
    const params = matchSpec(spec, method, rawPath);
    if (params) return { spec, params };
  }
  return null;
}

function formatHostWithPort(host: string, port: number): string {
  if (host.startsWith('[')) return host.includes(']:') ? host : `${host}:${port}`;
  if (host.includes(':')) return `[${host}]:${port}`;
  return `${host}:${port}`;
}

function normalizeHostPort(host: string, defaultPort: number): string | null {
  if (!host || host.includes(',') || /\s/.test(host)) return null;
  if (host.includes('@') || host.includes('/') || host.includes('\\') || host.includes('\0')) return null;
  if (host.startsWith('[')) {
    const closeIdx = host.indexOf(']');
    if (closeIdx < 0) return null;
    const after = host.slice(closeIdx + 1);
    if (after === '') return `${host.slice(0, closeIdx + 1)}:${defaultPort}`;
    if (/^:\d+$/.test(after)) return `${host.slice(0, closeIdx + 1)}${after}`;
    return null;
  }
  const colonCount = (host.match(/:/g) ?? []).length;
  if (colonCount > 1) return null; // bare IPv6 without brackets is not a valid Host header with port
  if (colonCount === 1) {
    const idx = host.lastIndexOf(':');
    const p = host.slice(idx + 1);
    if (!/^\d+$/.test(p) || Number(p) < 1 || Number(p) > 65535) return null;
    return host;
  }
  return `${host}:${defaultPort}`;
}

function buildAllowedHosts(config: WebRouteHandlerConfig, port: number, defaultPort: number): Set<string> {
  const set = new Set<string>();
  const add = (host: string | undefined) => {
    if (!host) return;
    const norm = normalizeHostPort(host.toLowerCase(), defaultPort);
    if (norm) set.add(norm);
  };
  const bindLower = config.bindHost.toLowerCase().replace(/^\[|\]$/g, '');
  add(formatHostWithPort(bindLower, port));
  const loopbackBind = bindLower === '127.0.0.1' || bindLower === 'localhost' || bindLower === '::1' || bindLower.startsWith('127.');
  if (loopbackBind) {
    add(formatHostWithPort('127.0.0.1', port));
    add(formatHostWithPort('localhost', port));
    add(formatHostWithPort('[::1]', port));
  }
  if (config.publicOrigin) {
    try {
      add(new URL(config.publicOrigin).host);
    } catch {
      // invalid publicOrigin rejected at startup
    }
  }
  if (config.allowedHosts) {
    for (const h of config.allowedHosts) add(h);
  }
  return set;
}

function ipv4ToInt(ip: string): number | null {
  const parts = ip.split('.');
  if (parts.length !== 4) return null;
  let acc = 0;
  for (const p of parts) {
    if (!/^\d+$/.test(p)) return null;
    const n = Number(p);
    if (n < 0 || n > 255) return null;
    acc = (acc * 256 + n) >>> 0;
  }
  return acc >>> 0;
}

function isIpInCidr(ip: string, cidr: string): boolean {
  if (!cidr) return false;
  const slash = cidr.indexOf('/');
  if (slash < 0) {
    return net.isIP(ip) !== 0 && ip.toLowerCase() === cidr.toLowerCase();
  }
  const base = cidr.slice(0, slash);
  const prefixStr = cidr.slice(slash + 1);
  if (!/^\d+$/.test(prefixStr)) return false;
  const prefix = Number(prefixStr);
  const family = net.isIP(ip);
  if (family === 4) {
    const ipInt = ipv4ToInt(ip);
    const baseInt = ipv4ToInt(base);
    if (ipInt === null || baseInt === null || prefix > 32) return false;
    if (prefix === 0) return true;
    const mask = (~0 << (32 - prefix)) >>> 0;
    return ((ipInt & mask) >>> 0) === ((baseInt & mask) >>> 0);
  }
  if (family === 6) {
    return ip.toLowerCase() === base.toLowerCase();
  }
  return false;
}

function resolveClientIp(req: IncomingMessage, trustedProxyCidrs: readonly string[]): string {
  const rawRemote = req.socket.remoteAddress || '';
  const remote = rawRemote.startsWith('::ffff:') ? rawRemote.slice('::ffff:'.length) : rawRemote;
  if (trustedProxyCidrs.length === 0 || remote.length === 0) return remote || 'unknown';

  const directTrusted = trustedProxyCidrs.some((cidr) => isIpInCidr(remote, cidr));
  if (!directTrusted) return remote;

  const xff = req.headers['x-forwarded-for'];
  const xffStr = typeof xff === 'string' ? xff : Array.isArray(xff) ? xff[0] : undefined;
  if (xffStr) {
    const first = xffStr.split(',')[0]?.trim() ?? '';
    if (net.isIP(first) !== 0) return first;
  }
  return remote;
}

function stripForwardingHeaders(req: IncomingMessage): void {
  for (const key of Object.keys(req.headers)) {
    const lower = key.toLowerCase();
    if (
      lower.startsWith('x-forwarded-') ||
      lower.startsWith('tailscale-') ||
      lower === 'forwarded' ||
      lower === 'x-real-ip'
    ) {
      delete req.headers[key];
    }
  }
}

const MAX_STATIC_BODY_BYTES = 1024 * 1024;

function readJsonBody(req: IncomingMessage, maxBytes: number): Promise<{ ok: true; value: unknown } | { ok: false; status: number; code: string }> {
  const contentLengthRaw = headerValue(req.headers['content-length']);
  if (contentLengthRaw !== undefined && /^\d+$/.test(contentLengthRaw) && Number(contentLengthRaw) > maxBytes) {
    return Promise.resolve({ ok: false, status: 413, code: 'PAYLOAD_TOO_LARGE' });
  }

  return new Promise((resolve) => {
    const chunks: Buffer[] = [];
    let total = 0;
    let settled = false;

    const cleanup = () => {
      req.off('data', onData);
      req.off('end', onEnd);
      req.off('error', onError);
      req.off('aborted', onAborted);
    };
    const finish = (result: { ok: true; value: unknown } | { ok: false; status: number; code: string }) => {
      if (settled) return;
      settled = true;
      cleanup();
      resolve(result);
    };
    const onData = (chunk: Buffer) => {
      if (settled) return;
      total += chunk.byteLength;
      if (total > maxBytes) {
        req.pause();
        finish({ ok: false, status: 413, code: 'PAYLOAD_TOO_LARGE' });
        return;
      }
      chunks.push(chunk);
    };
    const onEnd = () => {
      if (settled) return;
      const text = Buffer.concat(chunks).toString('utf8').trim();
      if (text === '') {
        finish({ ok: true, value: {} });
        return;
      }
      try {
        finish({ ok: true, value: JSON.parse(text) as unknown });
      } catch {
        finish({ ok: false, status: 400, code: 'INVALID_JSON' });
      }
    };
    const onError = () => finish({ ok: false, status: 400, code: 'BODY_READ_ERROR' });
    const onAborted = () => finish({ ok: false, status: 400, code: 'BODY_ABORTED' });

    req.on('data', onData);
    req.on('end', onEnd);
    req.on('error', onError);
    req.on('aborted', onAborted);
  });
}

function isJsonContentType(req: IncomingMessage): boolean {
  const ct = headerValue(req.headers['content-type']);
  if (!ct) return false;
  return ct.split(';')[0]!.trim().toLowerCase() === 'application/json';
}

function hasControlChars(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const code = s.charCodeAt(i);
    if (code < 32 || code === 127) return true;
  }
  return false;
}

function checkOriginHeader(req: IncomingMessage, expectedOrigin: string): boolean {
  const origin = headerValue(req.headers.origin);
  if (!origin || origin === 'null') return false;
  const norm = normalizeOriginOrNull(origin);
  if (!norm || norm !== expectedOrigin) return false;
  const secFetchSite = headerValue(req.headers['sec-fetch-site']);
  if (secFetchSite === 'cross-site') return false;
  return true;
}

const GATE_DTO_KEYS = [
  'id',
  'taskId',
  'runId',
  'workUnitKey',
  'gateKey',
  'kind',
  'status',
  'title',
  'summary',
  'question',
  'choices',
  'recommended',
  'riskClass',
  'timeoutPolicy',
  'expiresAt',
  'resolution',
  'openedAt',
  'resolvedAt',
  'revision',
] as const;

function projectGateDto(g: unknown): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (!g || typeof g !== 'object') return out;
  const rec = g as Record<string, unknown>;
  for (const key of GATE_DTO_KEYS) {
    if (rec[key] !== undefined) out[key] = rec[key];
  }
  return out;
}

const TASK_DTO_KEYS = [
  'id',
  'title',
  'goal',
  'summary',
  'status',
  'phase',
  'priority',
  'riskClass',
  'createdAt',
  'updatedAt',
  'completedAt',
  'repo',
  'project',
  'branch',
] as const;

function projectTaskDto(t: unknown): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (!t || typeof t !== 'object') return out;
  const rec = t as Record<string, unknown>;
  for (const key of TASK_DTO_KEYS) {
    if (rec[key] !== undefined) out[key] = rec[key];
  }
  return out;
}

function isPlainRecord(v: unknown): v is Record<string, unknown> {
  return !!v && typeof v === 'object' && !Array.isArray(v);
}

function mapErrorStatus(err: unknown): { status: number; code: string; message: string } {
  const rec = (err && typeof err === 'object' ? err : {}) as Record<string, unknown>;
  const code = typeof rec.code === 'string' ? rec.code : typeof rec.domainCode === 'string' ? rec.domainCode : 'INTERNAL_ERROR';
  const message = err instanceof Error && err.message ? err.message : typeof rec.message === 'string' ? rec.message : 'Internal error';
  const httpStatus = typeof rec.httpStatus === 'number' ? rec.httpStatus : undefined;

  if (httpStatus !== undefined && httpStatus >= 400 && httpStatus < 600) return { status: httpStatus, code, message };
  if (code === 'GATE_ALREADY_RESOLVED' || code === 'VERSION_CONFLICT') return { status: 409, code, message };
  if (code === 'NOT_FOUND' || code === 'GATE_NOT_FOUND') return { status: 404, code, message };
  if (code === 'INVALID_PARAMS' || code === 'INVALID_INPUT' || code === 'VALIDATION_FAILED') return { status: 400, code, message };
  if (code === 'POLICY_DENIED' || code === 'SCOPE_DENIED') return { status: 403, code, message };
  return { status: 500, code: 'INTERNAL_ERROR', message: 'Internal server error' };
}

export function createWebRequestHandler(config: WebRouteHandlerConfig): (req: IncomingMessage, res: ServerResponse) => void {
  const { specs, apiBase } = buildRouteTable();
  const maxBodyBytes = Math.min(config.maxBodyBytes ?? 64 * 1024, MAX_STATIC_BODY_BYTES);
  const cookieName = config.cookieName ?? DEFAULT_COOKIE_NAME;
  const channelKind = config.channelKind ?? 'tcp';
  const exchangeGuard = config.exchangeGuard ?? new ExchangeGuard();
  const trustedProxyCidrs = config.trustedProxyCidrs ?? [];

  const completedIdem = new Map<string, { status: number; body: unknown; at: number }>();
  const inFlightIdem = new Map<string, Promise<{ status: number; body: unknown }>>();
  const IDEM_CACHE_TTL_MS = 60_000;
  const IDEM_CACHE_MAX = 5000;

  const runResolveOnce = async (
    gateId: string,
    body: Record<string, unknown>,
    principalId: string,
    hashedKey: string
  ): Promise<{ status: number; body: unknown }> => {
    const input: Record<string, unknown> = {
      gateId,
      choice: body.choice,
      actorPrincipalId: principalId,
      idempotencyKey: hashedKey,
      source: 'web-approval',
      channelKind: 'web',
    };
    if (typeof body.note === 'string' && body.note.length > 0) input.note = body.note;
    if (typeof body.expectedRevision === 'number') input.expectedRevision = body.expectedRevision;

    try {
      const result = (await Promise.resolve(config.gateService.resolveGate(input))) as Record<string, unknown> | null;
      const out: Record<string, unknown> = {};
      if (result && typeof result === 'object') {
        for (const k of ['gateId', 'status', 'choice', 'alreadyResolved', 'replayed', 'resolution'] as const) {
          if (result[k] !== undefined) out[k] = result[k];
        }
        if (result.gate !== undefined) out.gate = projectGateDto(result.gate);
      } else {
        out.result = result;
      }
      return { status: 200, body: out };
    } catch (err) {
      const mapped = mapErrorStatus(err);
      return { status: mapped.status, body: { error: { code: mapped.code, message: mapped.message } } };
    }
  };

  const handle = async (req: IncomingMessage, res: ServerResponse): Promise<void> => {
    const isTls = Boolean(config.isTls || (res.socket as { encrypted?: boolean } | null)?.encrypted);
    const clientIp = resolveClientIp(req, trustedProxyCidrs);
    stripForwardingHeaders(req);

    // 1. Host exact whitelist (DNS rebinding hard wall) before any routing or auth.
    const defaultSchemePort = isTls ? 443 : 80;
    const port = config.getBoundPort();
    const rawHost = headerValue(req.headers.host);
    if (!rawHost) {
      sendJson(res, 400, { error: { code: 'HOST_REQUIRED', message: 'Host header required' } }, { closeConnection: true, secureTransport: isTls });
      return;
    }
    const hostLower = rawHost.toLowerCase();
    const normHost = normalizeHostPort(hostLower, defaultSchemePort);
    const allowedHosts = buildAllowedHosts(config, port, defaultSchemePort);
    if (!normHost || !allowedHosts.has(normHost)) {
      sendJson(res, 403, { error: { code: 'HOST_FORBIDDEN', message: 'Host header not in allowlist' } }, { closeConnection: true, secureTransport: isTls });
      return;
    }

    // Parse path manually so `//evil` never becomes an authority host.
    const rawUrl = req.url || '/';
    const qIdx = rawUrl.indexOf('?');
    const rawPath = qIdx >= 0 ? rawUrl.slice(0, qIdx) : rawUrl.split('#')[0]!;
    const rawQuery = qIdx >= 0 ? rawUrl.slice(qIdx + 1).split('#')[0]! : '';
    const method = String(req.method || 'GET').toUpperCase();
    const expectedOrigin = config.publicOrigin
      ? new URL(config.publicOrigin).origin
      : `${isTls ? 'https' : 'http'}://${hostLower}`;

    // API namespace is derived from WEB_API_ROUTES (never a second hardcoded route table).
    if (rawPath === apiBase || rawPath.startsWith(`${apiBase}/`)) {
      const matched = findRoute(specs, method, rawPath);
      if (!matched) {
        sendJson(res, 404, { error: { code: 'NOT_FOUND', message: 'Route not found' } }, { secureTransport: isTls });
        return;
      }

      if (matched.spec.key === 'exchange') {
        const before = exchangeGuard.checkBefore(clientIp, channelKind);
        if (!before.allowed) {
          const retry = String(before.retryAfterSeconds ?? 60);
          sendJson(res, 429, { error: { code: 'RATE_LIMITED', message: 'Too many exchange attempts' } }, {
            extraHeaders: { 'Retry-After': retry },
            secureTransport: isTls,
          });
          return;
        }
        if (!checkOriginHeader(req, expectedOrigin)) {
          sendJson(res, 403, { error: { code: 'FORBIDDEN_ORIGIN', message: 'Origin header missing or not allowed' } }, { secureTransport: isTls });
          return;
        }
        if (!isJsonContentType(req)) {
          sendJson(res, 415, { error: { code: 'UNSUPPORTED_MEDIA_TYPE', message: 'Content-Type must be application/json' } }, { secureTransport: isTls });
          return;
        }

        const bodyResult = await readJsonBody(req, maxBodyBytes);
        if (!bodyResult.ok) {
          sendJson(res, bodyResult.status, { error: { code: bodyResult.code, message: 'Invalid request body' } }, {
            closeConnection: bodyResult.status === 413,
            secureTransport: isTls,
          });
          return;
        }
        if (!isPlainRecord(bodyResult.value)) {
          exchangeGuard.recordFailure(clientIp, channelKind);
          sendJson(res, 400, { error: { code: 'INVALID_PARAMS', message: 'Body must be a JSON object' } }, { secureTransport: isTls });
          return;
        }
        const keys = Object.keys(bodyResult.value);
        const token = bodyResult.value.token;
        if (keys.some((k) => k !== 'token') || typeof token !== 'string' || token.length === 0) {
          exchangeGuard.recordFailure(clientIp, channelKind);
          sendJson(res, 400, { error: { code: 'INVALID_PARAMS', message: 'Body must be { token: string }' } }, { secureTransport: isTls });
          return;
        }

        const consumed = redeemExchangeToken(config.tokenStore, token);
        if (!consumed) {
          exchangeGuard.recordFailure(clientIp, channelKind);
          sendJson(res, 401, { error: { code: 'EXCHANGE_INVALID_OR_EXPIRED', message: 'Token is invalid, expired or already used' } }, { secureTransport: isTls });
          return;
        }

        exchangeGuard.recordSuccess(clientIp, channelKind);
        const cookie = buildSessionCookie(consumed.sessionToken, {
          cookieName,
          secure: isTls || cookieName.startsWith('__Host-'),
        });
        sendJson(
          res,
          200,
          {
            principalId: readSessionPrincipalId(consumed.session),
            scopes: readScopesFromRecord(consumed.session),
            csrfToken: consumed.csrfToken,
            expiresAt: consumed.session.expiresAt,
            idleExpiresAt: consumed.session.idleExpiresAt,
          },
          { extraHeaders: { 'Set-Cookie': cookie }, secureTransport: isTls }
        );
        return;
      }

      // Non-exchange API routes: session cookie -> Origin/Sec-Fetch-Site -> CSRF -> Content-Type -> scope.
      const session = getSessionFromRequest(req, config.tokenStore, { cookieName });
      if (!session) {
        sendJson(res, 401, { error: { code: 'UNAUTHORIZED', message: 'Valid session cookie required' } }, { secureTransport: isTls });
        return;
      }

      const secFetchSite = headerValue(req.headers['sec-fetch-site']);
      if (secFetchSite === 'cross-site') {
        sendJson(res, 403, { error: { code: 'FORBIDDEN_CROSS_SITE', message: 'Cross-site requests are forbidden' } }, { secureTransport: isTls });
        return;
      }

      const isSafeMethod = method === 'GET' || method === 'HEAD';
      if (!isSafeMethod && !checkOriginHeader(req, expectedOrigin)) {
        sendJson(res, 403, { error: { code: 'FORBIDDEN_ORIGIN', message: 'Origin header missing or not allowed' } }, { secureTransport: isTls });
        return;
      }
      if (!isSafeMethod && !requireCookieAndCsrf(req, config.tokenStore, { cookieName })) {
        sendJson(res, 403, { error: { code: 'CSRF_INVALID', message: 'CSRF token missing or invalid' } }, { secureTransport: isTls });
        return;
      }
      if (!isSafeMethod && !isJsonContentType(req)) {
        sendJson(res, 415, { error: { code: 'UNSUPPORTED_MEDIA_TYPE', message: 'Content-Type must be application/json' } }, { secureTransport: isTls });
        return;
      }

      if (matched.spec.key === 'gates') {
        if (!sessionHasScope(session, 'task:read') && !sessionHasScope(session, 'gate:resolve')) {
          sendJson(res, 403, { error: { code: 'SCOPE_DENIED', message: 'Missing scope to list gates' } }, { secureTransport: isTls });
          return;
        }
        const query: Record<string, unknown> = {};
        const params = new URLSearchParams(rawQuery);
        const status = params.get('status');
        if (status === 'open' || status === 'resolved' || status === 'expired' || status === 'cancelled') query.status = status;
        const taskId = params.get('taskId');
        if (taskId) query.taskId = taskId;
        const rawList = config.gateService.listGates ? await Promise.resolve(config.gateService.listGates(query)) : [];
        const arr = Array.isArray(rawList) ? rawList : isPlainRecord(rawList) && Array.isArray(rawList.gates) ? rawList.gates : [];
        sendJson(res, 200, { gates: arr.map(projectGateDto) }, { secureTransport: isTls });
        return;
      }

      if (matched.spec.key === 'tasks') {
        if (!sessionHasScope(session, 'task:read')) {
          sendJson(res, 403, { error: { code: 'SCOPE_DENIED', message: 'Missing task:read scope' } }, { secureTransport: isTls });
          return;
        }
        const tq = config.taskQuery as
          | ((q: Record<string, unknown>) => unknown)
          | { listTasks?: (q: Record<string, unknown>) => unknown }
          | undefined;
        let rawTasks: unknown = [];
        if (typeof tq === 'function') rawTasks = await Promise.resolve(tq({}));
        else if (tq && typeof tq.listTasks === 'function') rawTasks = await Promise.resolve(tq.listTasks({}));
        const arr = Array.isArray(rawTasks) ? rawTasks : isPlainRecord(rawTasks) && Array.isArray(rawTasks.tasks) ? rawTasks.tasks : [];
        sendJson(res, 200, { tasks: arr.map(projectTaskDto) }, { secureTransport: isTls });
        return;
      }

      // gateResolve mutation
      if (!sessionHasScope(session, 'gate:resolve')) {
        sendJson(res, 403, { error: { code: 'SCOPE_DENIED', message: 'Missing gate:resolve scope' } }, { secureTransport: isTls });
        return;
      }

      const bodyResult = await readJsonBody(req, maxBodyBytes);
      if (!bodyResult.ok) {
        sendJson(res, bodyResult.status, { error: { code: bodyResult.code, message: 'Invalid request body' } }, {
          closeConnection: bodyResult.status === 413,
          secureTransport: isTls,
        });
        return;
      }
      if (!isPlainRecord(bodyResult.value)) {
        sendJson(res, 400, { error: { code: 'INVALID_PARAMS', message: 'Body must be a JSON object' } }, { secureTransport: isTls });
        return;
      }
      const body = bodyResult.value;
      const allowedBodyKeys = new Set(['choice', 'note', 'expectedRevision']);
      if (Object.keys(body).some((k) => !allowedBodyKeys.has(k)) || typeof body.choice !== 'string' || body.choice.length === 0 || body.choice.length > 256) {
        sendJson(res, 400, { error: { code: 'INVALID_PARAMS', message: 'Invalid gate resolve body' } }, { secureTransport: isTls });
        return;
      }
      if (body.note !== undefined && (typeof body.note !== 'string' || body.note.length > 4096)) {
        sendJson(res, 400, { error: { code: 'INVALID_PARAMS', message: 'Invalid note field' } }, { secureTransport: isTls });
        return;
      }
      if (body.expectedRevision !== undefined && (typeof body.expectedRevision !== 'number' || !Number.isInteger(body.expectedRevision) || body.expectedRevision < 0)) {
        sendJson(res, 400, { error: { code: 'INVALID_PARAMS', message: 'Invalid expectedRevision' } }, { secureTransport: isTls });
        return;
      }

      const idemHeader = headerValue(req.headers['idempotency-key']);
      if (!idemHeader || idemHeader.length < 8 || idemHeader.length > 128 || hasControlChars(idemHeader)) {
        sendJson(res, 400, { error: { code: 'IDEMPOTENCY_KEY_REQUIRED', message: 'Idempotency-Key header (8..128 chars) required' } }, { secureTransport: isTls });
        return;
      }

      const principalId = readSessionPrincipalId(session);
      const scopedKey = sha256Hex(`${principalId}:${idemHeader}`);
      const now = Date.now();
      const cached = completedIdem.get(scopedKey);
      if (cached && now - cached.at < IDEM_CACHE_TTL_MS) {
        sendJson(res, cached.status, cached.body, { secureTransport: isTls });
        return;
      }
      const inflight = inFlightIdem.get(scopedKey);
      if (inflight) {
        const result = await inflight;
        sendJson(res, result.status, result.body, { secureTransport: isTls });
        return;
      }

      const gateId = matched.params.id ?? '';
      const taskPromise = runResolveOnce(gateId, body, principalId, scopedKey);
      inFlightIdem.set(scopedKey, taskPromise);
      try {
        const result = await taskPromise;
        if (result.status >= 200 && result.status < 300) {
          if (completedIdem.size >= IDEM_CACHE_MAX) {
            const oldestKey = completedIdem.keys().next().value;
            if (oldestKey !== undefined) completedIdem.delete(oldestKey);
          }
          completedIdem.set(scopedKey, { status: result.status, body: result.body, at: Date.now() });
        }
        sendJson(res, result.status, result.body, { secureTransport: isTls });
      } finally {
        inFlightIdem.delete(scopedKey);
      }
      return;
    }

    const apiRoot = apiBase.slice(0, apiBase.lastIndexOf('/'));
    if (rawPath === apiRoot || rawPath.startsWith(`${apiRoot}/`)) {
      sendJson(res, 404, { error: { code: 'NOT_FOUND', message: 'Route not found' } }, { secureTransport: isTls });
      return;
    }

    await serveStaticFile(req, res, config.staticDir);
  };

  return (req: IncomingMessage, res: ServerResponse) => {
    handle(req, res).catch(() => {
      try {
        if (!res.headersSent) {
          sendJson(res, 500, { error: { code: 'INTERNAL_ERROR', message: 'Internal server error' } }, { closeConnection: true });
        } else {
          res.end();
        }
      } catch {
        res.destroy();
      }
    });
  };
}

function readScopesFromRecord(session: unknown): string[] {
  if (!session || typeof session !== 'object') return [];
  const scopes = (session as { scopes?: unknown }).scopes;
  return Array.isArray(scopes) ? scopes.filter((s): s is string => typeof s === 'string') : [];
}
