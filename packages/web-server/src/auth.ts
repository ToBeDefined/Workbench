import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import type { IncomingMessage, ServerResponse } from 'node:http';

export const SECURITY_CSP =
  "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

export const DEFAULT_COOKIE_NAME = 'wb_session';

export interface AuthSession {
  sessionId: string;
  tokenHash: string;
  csrfTokenHash: string;
  principalId: string;
  scopes: string[];
  expiresAt: number;
  idleExpiresAt: number;
  revokedAt?: number | null | undefined;
  channelKind?: string | undefined;
  authzVersion?: number | undefined;
}

export interface ExchangeTokenRecord {
  tokenHash: string;
  principalId: string;
  scopes: string[];
  expiresAt: number;
  usedAt: number | null;
}

export interface ConsumeExchangeResult {
  session: AuthSession;
  sessionToken: string;
  csrfToken: string;
}

export interface TokenStoreLike {
  getSessionByTokenHash?(tokenHash: string): AuthSession | Record<string, unknown> | null | undefined;
  findSessionByTokenHash?(tokenHash: string): AuthSession | Record<string, unknown> | null | undefined;
  createExchangeToken?(opts?: IssueExchangeOptions): { token: string; expiresAt: number };
  consumeExchangeToken?(rawToken: string, opts?: { now?: number }): ConsumeExchangeResult | null;
}

export interface IssueExchangeOptions {
  principalId?: string;
  scopes?: string[];
  ttlMs?: number;
}

export interface BuildCookieOptions {
  cookieName?: string;
  secure?: boolean;
  maxAgeSeconds?: number;
}

export interface RequireAuthOptions {
  cookieName?: string;
  expectedOrigin?: string;
  now?: number;
}

export interface StaticServeOptions {
  maxBytes?: number;
}

const COOKIE_NAME_RE = /^[!#$%&'*+\-.^_`|~A-Za-z0-9]+$/;
const COOKIE_VALUE_RE = /^[A-Za-z0-9._~-]+$/;

export function sha256Hex(value: string): string {
  return crypto.createHash('sha256').update(value, 'utf8').digest('hex');
}

export function timingSafeEqualHex(a: string, b: string): boolean {
  if (typeof a !== 'string' || typeof b !== 'string' || a.length === 0 || a.length !== b.length) return false;
  const bufA = Buffer.from(a, 'utf8');
  const bufB = Buffer.from(b, 'utf8');
  if (bufA.length !== bufB.length) return false;
  return crypto.timingSafeEqual(bufA, bufB);
}

export function securityHeaders(opts?: { secureTransport?: boolean }): Record<string, string> {
  const out: Record<string, string> = {
    'Content-Security-Policy': SECURITY_CSP,
    'X-Frame-Options': 'DENY',
    'X-Content-Type-Options': 'nosniff',
    'Referrer-Policy': 'no-referrer',
    'Cache-Control': 'no-store',
    'Cross-Origin-Opener-Policy': 'same-origin',
  };
  if (opts?.secureTransport) {
    out['Strict-Transport-Security'] = 'max-age=31536000; includeSubDomains';
  }
  return out;
}

export function applySecurityHeaders(res: ServerResponse, opts?: { secureTransport?: boolean }): void {
  const h = securityHeaders(opts);
  for (const [k, v] of Object.entries(h)) res.setHeader(k, v);
}

export function sendJson(
  res: ServerResponse,
  status: number,
  body: unknown,
  opts?: { extraHeaders?: Record<string, string | string[]>; closeConnection?: boolean; secureTransport?: boolean }
): void {
  const payload = JSON.stringify(body);
  const headers: Record<string, string | string[]> = {
    ...securityHeaders(opts?.secureTransport ? { secureTransport: true } : {}),
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': String(Buffer.byteLength(payload, 'utf8')),
  };
  if (opts?.closeConnection) {
    headers.Connection = 'close';
    res.shouldKeepAlive = false;
  }
  if (opts?.extraHeaders) {
    for (const [k, v] of Object.entries(opts.extraHeaders)) headers[k] = v;
  }
  res.writeHead(status, headers);
  res.end(payload);
}

export function buildSessionCookie(token: string, opts?: BuildCookieOptions): string {
  const name = opts?.cookieName ?? DEFAULT_COOKIE_NAME;
  if (!COOKIE_NAME_RE.test(name)) throw new Error(`invalid cookie name '${name}'`);
  if (typeof token !== 'string' || !COOKIE_VALUE_RE.test(token)) throw new Error('invalid cookie token characters');

  const isHostPrefixed = name.startsWith('__Host-');
  const secure = isHostPrefixed ? true : opts?.secure === true;

  const parts: string[] = [`${name}=${token}`];
  if (secure) parts.push('Secure');
  parts.push('HttpOnly');
  parts.push('Path=/');
  parts.push('SameSite=Strict');
  if (opts?.maxAgeSeconds !== undefined && Number.isFinite(opts.maxAgeSeconds)) {
    parts.push(`Max-Age=${Math.max(0, Math.floor(opts.maxAgeSeconds))}`);
  }
  return parts.join('; ');
}

export function parseCookieHeader(header: string | string[] | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  if (typeof header !== 'string' || header.length === 0) return out;
  for (const rawPart of header.split(';')) {
    const part = rawPart.trim();
    if (!part) continue;
    const eq = part.indexOf('=');
    if (eq <= 0) continue;
    const key = part.slice(0, eq).trim();
    const val = part.slice(eq + 1).trim();
    if (!(key in out)) out[key] = val;
  }
  return out;
}

function readStringHeader(v: string | string[] | undefined): string | undefined {
  if (typeof v !== 'string') return undefined;
  return v;
}

interface RequestLike {
  headers: { [key: string]: string | string[] | undefined };
  method?: string | undefined;
  url?: string | undefined;
}

function sessionFieldString(rec: Record<string, unknown>, camel: string, snake: string): string | undefined {
  const v = rec[camel] ?? rec[snake];
  return typeof v === 'string' && v ? v : undefined;
}

function sessionFieldNumber(rec: Record<string, unknown>, camel: string, snake: string): number | undefined {
  const v = rec[camel] ?? rec[snake];
  return typeof v === 'number' && Number.isFinite(v) ? v : undefined;
}

export function readSessionCsrfHash(session: unknown): string | undefined {
  if (!session || typeof session !== 'object') return undefined;
  const rec = session as Record<string, unknown>;
  return (
    sessionFieldString(rec, 'csrfTokenHash', 'csrf_token_hash') ??
    (typeof rec.csrf_secret_hash === 'string' ? rec.csrf_secret_hash : undefined) ??
    (typeof rec.csrfSecretHash === 'string' ? rec.csrfSecretHash : undefined)
  );
}

export function readSessionPrincipalId(session: unknown): string {
  if (!session || typeof session !== 'object') return '';
  const rec = session as Record<string, unknown>;
  return sessionFieldString(rec, 'principalId', 'principal_id') ?? '';
}

export function readSessionScopes(session: unknown): string[] {
  if (!session || typeof session !== 'object') return [];
  const rec = session as Record<string, unknown>;
  const raw = rec.scopes ?? (typeof rec.scopes_json === 'string' ? safeJsonArray(rec.scopes_json) : undefined);
  if (!Array.isArray(raw)) return [];
  return raw.filter((s): s is string => typeof s === 'string');
}

function safeJsonArray(text: string): unknown[] | null {
  try {
    const v = JSON.parse(text) as unknown;
    return Array.isArray(v) ? v : null;
  } catch {
    return null;
  }
}

export function sessionHasScope(session: unknown, required: string): boolean {
  return readSessionScopes(session).includes(required);
}

function isSessionUsable(session: unknown, now: number): boolean {
  if (!session || typeof session !== 'object') return false;
  const rec = session as Record<string, unknown>;
  const revoked = rec.revokedAt ?? rec.revoked_at;
  if (revoked !== null && revoked !== undefined && revoked !== 0) return false;
  const exp = sessionFieldNumber(rec, 'expiresAt', 'expires_at');
  if (exp !== undefined && exp <= now) return false;
  const idleExp = sessionFieldNumber(rec, 'idleExpiresAt', 'idle_expires_at');
  if (idleExp !== undefined && idleExp <= now) return false;
  return true;
}

function lookupSessionByHash(store: TokenStoreLike, tokenHash: string): Record<string, unknown> | null {
  let found: unknown;
  if (typeof store.getSessionByTokenHash === 'function') found = store.getSessionByTokenHash(tokenHash);
  else if (typeof store.findSessionByTokenHash === 'function') found = store.findSessionByTokenHash(tokenHash);
  if (!found || typeof found !== 'object') return null;
  return found as Record<string, unknown>;
}

export function getSessionFromRequest(req: RequestLike, store: TokenStoreLike, opts?: { cookieName?: string; now?: number }): Record<string, unknown> | null {
  const cookieName = opts?.cookieName ?? DEFAULT_COOKIE_NAME;
  const cookies = parseCookieHeader(req.headers.cookie);
  const token = cookies[cookieName];
  if (!token || token.length < 16) return null;
  const now = opts?.now ?? Date.now();
  const session = lookupSessionByHash(store, sha256Hex(token));
  if (!session) return null;
  if (!isSessionUsable(session, now)) return null;
  return session;
}

export function requireCookieAndCsrf(req: RequestLike, store: TokenStoreLike, opts?: RequireAuthOptions): Record<string, unknown> | null {
  const now = opts?.now ?? Date.now();
  const cookieName = opts?.cookieName ?? DEFAULT_COOKIE_NAME;
  const session = getSessionFromRequest(req, store, { cookieName, now });
  if (!session) return null;

  const method = String(req.method || 'GET').toUpperCase();
  const isSafeMethod = method === 'GET' || method === 'HEAD';
  const secFetchSite = readStringHeader(req.headers['sec-fetch-site']);
  if (secFetchSite === 'cross-site') return null;

  if (!isSafeMethod && opts?.expectedOrigin !== undefined && opts.expectedOrigin !== '') {
    const origin = readStringHeader(req.headers.origin);
    if (!origin || origin === 'null') return null;
    try {
      if (new URL(origin).origin !== new URL(opts.expectedOrigin).origin) return null;
    } catch {
      return null;
    }
  }

  if (!isSafeMethod) {
    const csrfHeader = readStringHeader(req.headers['x-csrf-token']);
    if (!csrfHeader) return null;
    const expectedHash = readSessionCsrfHash(session);
    if (!expectedHash) return null;
    if (!timingSafeEqualHex(sha256Hex(csrfHeader), expectedHash)) return null;
  }

  return session;
}

export class TokenExchangeStore implements TokenStoreLike {
  private readonly nowFn: () => number;
  private readonly sessionTtlMs: number;
  private readonly idleTtlMs: number;
  private readonly exchangeTtlMs: number;
  private readonly defaultScopes: string[];
  private readonly exchanges = new Map<string, ExchangeTokenRecord>();
  private readonly sessions = new Map<string, AuthSession>();

  constructor(opts?: { now?: () => number; sessionTtlMs?: number; idleTtlMs?: number; exchangeTtlMs?: number; defaultScopes?: string[] }) {
    this.nowFn = opts?.now ?? (() => Date.now());
    this.sessionTtlMs = opts?.sessionTtlMs ?? 8 * 60 * 60 * 1000;
    this.idleTtlMs = opts?.idleTtlMs ?? 15 * 60 * 1000;
    this.exchangeTtlMs = opts?.exchangeTtlMs ?? 5 * 60 * 1000;
    this.defaultScopes = opts?.defaultScopes ? [...opts.defaultScopes] : ['task:read', 'gate:resolve'];
  }

  createExchangeToken(opts?: IssueExchangeOptions): { token: string; expiresAt: number } {
    this.pruneExpired();
    const now = this.nowFn();
    const token = crypto.randomBytes(32).toString('base64url');
    const tokenHash = sha256Hex(token);
    const expiresAt = now + (opts?.ttlMs ?? this.exchangeTtlMs);
    const rec: ExchangeTokenRecord = {
      tokenHash,
      principalId: opts?.principalId ?? 'local-owner',
      scopes: opts?.scopes ? [...opts.scopes] : [...this.defaultScopes],
      expiresAt,
      usedAt: null,
    };
    this.exchanges.set(tokenHash, rec);
    return { token, expiresAt };
  }

  consumeExchangeToken(rawToken: string, opts?: { now?: number }): ConsumeExchangeResult | null {
    if (typeof rawToken !== 'string' || rawToken.length < 16) return null;
    const now = opts?.now ?? this.nowFn();
    const tokenHash = sha256Hex(rawToken);
    const rec = this.exchanges.get(tokenHash);
    if (!rec || rec.usedAt !== null || rec.expiresAt <= now) return null;

    // Synchronous check-and-set before any await: atomic single-use consumption on the Node event loop.
    rec.usedAt = now;

    const sessionToken = crypto.randomBytes(32).toString('base64url');
    const csrfToken = crypto.randomBytes(32).toString('base64url');
    const session: AuthSession = {
      sessionId: `sess_${crypto.randomBytes(12).toString('hex')}`,
      tokenHash: sha256Hex(sessionToken),
      csrfTokenHash: sha256Hex(csrfToken),
      principalId: rec.principalId,
      scopes: [...rec.scopes],
      expiresAt: now + this.sessionTtlMs,
      idleExpiresAt: now + Math.min(this.sessionTtlMs, this.idleTtlMs),
      channelKind: 'tcp',
    };
    this.sessions.set(session.tokenHash, session);
    return { session: { ...session, scopes: [...session.scopes] }, sessionToken, csrfToken };
  }

  getSessionByTokenHash(tokenHash: string): AuthSession | null {
    const s = this.sessions.get(tokenHash);
    if (!s || !isSessionUsable(s, this.nowFn())) return null;
    return { ...s, scopes: [...s.scopes] };
  }

  createSessionDirect(opts?: IssueExchangeOptions & { sessionToken?: string; csrfToken?: string }): ConsumeExchangeResult {
    const now = this.nowFn();
    const sessionToken = opts?.sessionToken ?? crypto.randomBytes(32).toString('base64url');
    const csrfToken = opts?.csrfToken ?? crypto.randomBytes(32).toString('base64url');
    const session: AuthSession = {
      sessionId: `sess_${crypto.randomBytes(12).toString('hex')}`,
      tokenHash: sha256Hex(sessionToken),
      csrfTokenHash: sha256Hex(csrfToken),
      principalId: opts?.principalId ?? 'local-owner',
      scopes: opts?.scopes ? [...opts.scopes] : [...this.defaultScopes],
      expiresAt: now + (opts?.ttlMs ?? this.sessionTtlMs),
      idleExpiresAt: now + Math.min(opts?.ttlMs ?? this.sessionTtlMs, this.idleTtlMs),
      channelKind: 'tcp',
    };
    this.sessions.set(session.tokenHash, session);
    return { session: { ...session }, sessionToken, csrfToken };
  }

  revokeSession(sessionId: string): void {
    for (const s of this.sessions.values()) {
      if (s.sessionId === sessionId) s.revokedAt = this.nowFn();
    }
  }

  private pruneExpired(): void {
    const now = this.nowFn();
    for (const [k, v] of this.exchanges) {
      if (v.expiresAt <= now || (v.usedAt !== null && now - v.usedAt > 3_600_000)) this.exchanges.delete(k);
    }
    for (const [k, s] of this.sessions) {
      if (!isSessionUsable(s, now)) this.sessions.delete(k);
    }
  }
}

export { TokenExchangeStore as MemoryTokenStore };

export function issueTokenExchange(
  storeOrOpts: TokenStoreLike | ({ store: TokenStoreLike } & IssueExchangeOptions),
  maybeOpts?: IssueExchangeOptions
): { token: string; expiresAt: number } {
  let store: TokenStoreLike;
  let opts: IssueExchangeOptions | undefined;
  if (storeOrOpts && typeof (storeOrOpts as { store?: unknown }).store === 'object') {
    const { store: s, ...rest } = storeOrOpts as { store: TokenStoreLike } & IssueExchangeOptions;
    store = s;
    opts = rest;
  } else {
    store = storeOrOpts as TokenStoreLike;
    opts = maybeOpts;
  }
  if (!store || typeof store.createExchangeToken !== 'function') {
    throw new Error('issueTokenExchange requires a TokenStore with createExchangeToken');
  }
  return store.createExchangeToken(opts);
}

function exchangeStoreConsume(store: TokenStoreLike, rawToken: string): ConsumeExchangeResult | null {
  if (typeof store.consumeExchangeToken === 'function') return store.consumeExchangeToken(rawToken);
  return null;
}

export function redeemExchangeToken(store: TokenStoreLike, rawToken: string): ConsumeExchangeResult | null {
  return exchangeStoreConsume(store, rawToken);
}

function safeNormalizeOrigin(origin: string): string | null {
  try {
    return new URL(origin).origin;
  } catch {
    return null;
  }
}

export class ExchangeGuard {
  private readonly nowFn: () => number;
  private readonly capacity: number;
  private readonly refillPerMs: number;
  private readonly maxConsecutiveFailures: number;
  private readonly banMs: number;
  private readonly buckets = new Map<string, { tokens: number; updatedAt: number }>();
  private readonly failures = new Map<string, { count: number; bannedUntil: number; lastSeenAt: number }>();

  constructor(opts?: { now?: () => number; capacity?: number; perMinute?: number; maxConsecutiveFailures?: number; banMs?: number }) {
    this.nowFn = opts?.now ?? (() => Date.now());
    this.capacity = opts?.capacity ?? 5;
    this.refillPerMs = (opts?.perMinute ?? 10) / 60_000;
    this.maxConsecutiveFailures = opts?.maxConsecutiveFailures ?? 5;
    this.banMs = opts?.banMs ?? 900_000;
  }

  private isExempt(channelKind?: string): boolean {
    return channelKind === 'uds-owner';
  }

  checkBefore(ip: string, channelKind = 'tcp'): { allowed: boolean; retryAfterSeconds?: number; reason?: string } {
    if (this.isExempt(channelKind)) return { allowed: true };
    const now = this.nowFn();
    this.pruneIfNeeded(now);

    const f = this.failures.get(ip);
    if (f && f.bannedUntil > now) {
      return { allowed: false, reason: 'banned', retryAfterSeconds: Math.max(1, Math.ceil((f.bannedUntil - now) / 1000)) };
    }

    const b = this.buckets.get(ip) ?? { tokens: this.capacity, updatedAt: now };
    const elapsed = Math.max(0, now - b.updatedAt);
    b.tokens = Math.min(this.capacity, b.tokens + elapsed * this.refillPerMs);
    b.updatedAt = now;
    if (b.tokens < 1) {
      this.buckets.set(ip, b);
      const neededMs = Math.ceil((1 - b.tokens) / this.refillPerMs);
      return { allowed: false, reason: 'rate_limit', retryAfterSeconds: Math.max(1, Math.ceil(neededMs / 1000)) };
    }
    b.tokens -= 1;
    this.buckets.set(ip, b);
    return { allowed: true };
  }

  recordFailure(ip: string, channelKind = 'tcp'): void {
    if (this.isExempt(channelKind)) return;
    const now = this.nowFn();
    const cur = this.failures.get(ip) ?? { count: 0, bannedUntil: 0, lastSeenAt: now };
    cur.count += 1;
    cur.lastSeenAt = now;
    if (cur.count >= this.maxConsecutiveFailures) {
      cur.bannedUntil = now + this.banMs;
    }
    this.failures.set(ip, cur);
  }

  recordSuccess(ip: string, channelKind = 'tcp'): void {
    if (this.isExempt(channelKind)) return;
    this.failures.set(ip, { count: 0, bannedUntil: 0, lastSeenAt: this.nowFn() });
  }

  isBanned(ip: string): boolean {
    return (this.failures.get(ip)?.bannedUntil ?? 0) > this.nowFn();
  }

  private pruneIfNeeded(now: number): void {
    if (this.failures.size < 10_000 && this.buckets.size < 10_000) return;
    for (const [ip, f] of this.failures) {
      if (f.bannedUntil <= now && now - f.lastSeenAt > 3_600_000) this.failures.delete(ip);
    }
    for (const [ip, b] of this.buckets) {
      if (now - b.updatedAt > 3_600_000) this.buckets.delete(ip);
    }
  }
}

export function sendStaticError(res: ServerResponse, status: number, code: string, message: string, closeConnection = false): void {
  sendJson(res, status, { error: { code, message } }, { closeConnection });
}

function isPathSegmentSafe(seg: string): boolean {
  return seg.length > 0 && seg !== '.' && seg !== '..' && !seg.startsWith('.') && !seg.includes('\\') && !seg.includes('\0');
}

export function resolveStaticRelativePath(rawUrl: string): string | null {
  if (typeof rawUrl !== 'string' || rawUrl.length === 0) return null;
  const hashIdx = rawUrl.indexOf('#');
  const noHash = hashIdx >= 0 ? rawUrl.slice(0, hashIdx) : rawUrl;
  const qIdx = noHash.indexOf('?');
  const rawPath = qIdx >= 0 ? noHash.slice(0, qIdx) : noHash;
  if (rawPath.includes('\\') || rawPath.includes('\0')) return null;

  const rawSegments = rawPath.split('/');
  for (const seg of rawSegments) {
    if (seg === '..' || seg === '.') return null;
  }

  let decoded: string;
  try {
    decoded = decodeURIComponent(rawPath);
  } catch {
    return null;
  }
  if (decoded.includes('\\') || decoded.includes('\0')) return null;
  const decSegments = decoded.split('/');
  for (const seg of decSegments) {
    if (seg === '..' || seg === '.' || seg.startsWith('.')) return null;
  }

  if (decoded === '/' || decoded === '') return 'index.html';
  if (decoded === '/index.html') return 'index.html';
  if (decoded === '/styles.css') return 'styles.css';
  if (decoded.startsWith('/src/') && decoded.endsWith('.js')) {
    const sub = decoded.slice('/src/'.length);
    const parts = sub.split('/');
    if (parts.length === 0 || !parts.every(isPathSegmentSafe)) return null;
    return `src/${parts.join('/')}`;
  }
  return null;
}

export async function serveStaticFile(
  reqOrUrl: RequestLike | string,
  res: ServerResponse,
  staticDir: string,
  opts?: StaticServeOptions
): Promise<boolean> {
  const method = typeof reqOrUrl === 'string' ? 'GET' : String(reqOrUrl.method || 'GET').toUpperCase();
  const rawUrl = typeof reqOrUrl === 'string' ? reqOrUrl : reqOrUrl.url || '/';
  const isHttps = Boolean((res.socket as { encrypted?: boolean } | null)?.encrypted);
  const headers = securityHeaders(isHttps ? { secureTransport: true } : {});

  if (method !== 'GET' && method !== 'HEAD') {
    headers.Allow = 'GET, HEAD';
    const body = JSON.stringify({ error: { code: 'METHOD_NOT_ALLOWED', message: 'Method not allowed' } });
    headers['Content-Type'] = 'application/json; charset=utf-8';
    headers['Content-Length'] = String(Buffer.byteLength(body, 'utf8'));
    res.writeHead(405, headers);
    res.end(body);
    return false;
  }

  const rel = resolveStaticRelativePath(rawUrl);
  if (!rel) {
    sendStaticError(res, 404, 'NOT_FOUND', 'Static resource not found');
    return false;
  }

  let rootReal: string;
  try {
    rootReal = fs.realpathSync(path.resolve(staticDir));
  } catch {
    sendStaticError(res, 500, 'STATIC_ROOT_UNAVAILABLE', 'Static root unavailable');
    return false;
  }

  const candidate = path.resolve(rootReal, rel);
  if (candidate !== rootReal && !candidate.startsWith(rootReal + path.sep)) {
    sendStaticError(res, 404, 'NOT_FOUND', 'Static resource not found');
    return false;
  }

  let fileReal: string;
  let st: fs.Stats;
  try {
    fileReal = fs.realpathSync(candidate);
    if (fileReal !== rootReal && !fileReal.startsWith(rootReal + path.sep)) {
      sendStaticError(res, 404, 'NOT_FOUND', 'Static resource not found');
      return false;
    }
    st = fs.statSync(fileReal);
    if (!st.isFile()) {
      sendStaticError(res, 404, 'NOT_FOUND', 'Static resource not found');
      return false;
    }
  } catch {
    sendStaticError(res, 404, 'NOT_FOUND', 'Static resource not found');
    return false;
  }

  const maxBytes = opts?.maxBytes ?? 1024 * 1024;
  if (st.size > maxBytes) {
    sendStaticError(res, 413, 'STATIC_TOO_LARGE', 'Static resource exceeds size limit');
    return false;
  }

  const content = fs.readFileSync(fileReal);
  if (content.byteLength > maxBytes) {
    sendStaticError(res, 413, 'STATIC_TOO_LARGE', 'Static resource exceeds size limit');
    return false;
  }

  const ext = path.extname(rel).toLowerCase();
  const mime = ext === '.html' ? 'text/html; charset=utf-8' : ext === '.css' ? 'text/css; charset=utf-8' : 'text/javascript; charset=utf-8';
  headers['Content-Type'] = mime;
  headers['Content-Length'] = String(content.byteLength);
  res.writeHead(200, headers);
  if (method === 'HEAD') res.end();
  else res.end(content);
  return true;
}

export function normalizeOriginOrNull(origin: string | undefined): string | null {
  if (!origin || origin === 'null') return null;
  return safeNormalizeOrigin(origin);
}

export function headerValue(v: string | string[] | undefined): string | undefined {
  return readStringHeader(v);
}

export type { IncomingMessage };
