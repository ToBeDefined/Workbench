import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { WEB_API_ROUTES } from '@wb/contracts/control/core';
import { startApprovalWebServer, type ApprovalWebServerHandle } from '../src/server.js';
import {
  DEFAULT_COOKIE_NAME,
  ExchangeGuard,
  SECURITY_CSP,
  TokenExchangeStore,
  buildSessionCookie,
  issueTokenExchange,
  requireCookieAndCsrf,
  serveStaticFile,
} from '../src/auth.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..', '..');
const webClientDir = path.join(repoRoot, 'clients', 'web');
const webServerSrcDir = path.join(here, '..', 'src');

interface FakeGate {
  id: string;
  taskId: string | null;
  status: string;
  title: string;
  summary: string | null;
  riskClass: string;
  revision: number;
  internalSecret: string;
}

function makeFakeGateService() {
  const gates = new Map<string, FakeGate>([
    ['g1', { id: 'g1', taskId: 't1', status: 'open', title: 'Approve push', summary: 'Push wb/x branch', riskClass: 'A3', revision: 3, internalSecret: 'TOP_SECRET_INTERNAL_FIELD' }],
    ['g2', { id: 'g2', taskId: 't2', status: 'open', title: 'Install app', summary: null, riskClass: 'A2', revision: 1, internalSecret: 'SECOND_SECRET' }],
  ]);
  const state = {
    gates,
    resolveCalls: [] as Array<Record<string, unknown>>,
    listCalls: 0,
    simulateLatencyMs: 0,
  };

  const gateService = {
    async listGates() {
      state.listCalls += 1;
      return [...state.gates.values()].map((g) => ({ ...g }));
    },
    async resolveGate(input: Record<string, unknown>) {
      state.resolveCalls.push({ ...input });
      if (state.simulateLatencyMs > 0) await new Promise((r) => setTimeout(r, state.simulateLatencyMs));
      const gateId = String(input.gateId);
      const g = state.gates.get(gateId);
      if (!g) {
        throw Object.assign(new Error('gate not found'), { code: 'NOT_FOUND', httpStatus: 404 });
      }
      const choice = String(input.choice);
      if (g.status !== 'open') {
        const prevChoice = (g as unknown as { choice?: string }).choice;
        if (prevChoice && prevChoice === choice) {
          return { gateId, status: g.status, choice, replayed: true, alreadyResolved: true, gate: { ...g } };
        }
        throw Object.assign(new Error('gate already resolved with different choice'), {
          code: 'GATE_ALREADY_RESOLVED',
          httpStatus: 409,
        });
      }
      if (typeof input.expectedRevision === 'number' && input.expectedRevision !== g.revision) {
        throw Object.assign(new Error('revision mismatch'), { code: 'VERSION_CONFLICT', httpStatus: 409 });
      }
      g.status = choice === 'reject' ? 'rejected' : 'resolved';
      (g as unknown as { choice?: string }).choice = choice;
      g.revision += 1;
      return { gateId, status: g.status, choice, replayed: false, alreadyResolved: false, gate: { ...g } };
    },
  };

  return { state, gateService };
}

interface RawResponse {
  status: number;
  headers: http.IncomingHttpHeaders;
  text: string;
  json(): Record<string, unknown>;
}

function rawHttp(
  port: number,
  opts: { method?: string; path: string; headers?: Record<string, string | undefined>; body?: string; omitHost?: boolean }
): Promise<RawResponse> {
  return new Promise((resolve, reject) => {
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(opts.headers || {})) if (v !== undefined) headers[k] = v;
    const body = opts.body;
    if (body !== undefined && !Object.keys(headers).some((h) => h.toLowerCase() === 'content-length')) {
      headers['Content-Length'] = String(Buffer.byteLength(body, 'utf8'));
    }

    let settled = false;
    const req = http.request(
      {
        host: '127.0.0.1',
        port,
        path: opts.path,
        method: opts.method || 'GET',
        headers,
        setHost: !opts.omitHost,
      },
      (res) => {
        const chunks: Buffer[] = [];
        res.on('data', (c: Buffer) => chunks.push(c));
        res.on('end', () => {
          if (settled) return;
          settled = true;
          const text = Buffer.concat(chunks).toString('utf8');
          resolve({
            status: res.statusCode || 0,
            headers: res.headers,
            text,
            json: () => JSON.parse(text) as Record<string, unknown>,
          });
        });
        res.on('error', (err) => {
          if (!settled) {
            settled = true;
            reject(err);
          }
        });
      }
    );
    req.on('error', (err) => {
      if (!settled) {
        settled = true;
        reject(err);
      }
    });
    if (body !== undefined) req.write(body);
    req.end();
  });
}

interface SessionBundle {
  cookie: string;
  csrf: string;
  origin: string;
}

async function openServer(opts?: { scopes?: string[]; tokenStore?: TokenExchangeStore; exchangeGuard?: ExchangeGuard; maxBodyBytes?: number }) {
  const fake = makeFakeGateService();
  const store = opts?.tokenStore ?? new TokenExchangeStore();
  const handle = await startApprovalWebServer({
    bind: '127.0.0.1',
    port: 0,
    gateService: fake.gateService,
    tokenStore: store,
    taskQuery: async () => [{ id: 't1', title: 'Task one', status: 'running', repo: 'FutuClient1' }],
    exchangeGuard: opts?.exchangeGuard,
    ...(opts?.maxBodyBytes !== undefined ? { maxBodyBytes: opts.maxBodyBytes } : {}),
  });
  handles.push(handle);

  const mintOpts = opts?.scopes ? { scopes: opts.scopes } : undefined;
  const minted = issueTokenExchange(store, mintOpts);
  const exch = await rawHttp(handle.port, {
    method: 'POST',
    path: '/api/v1/session/exchange',
    headers: { Origin: handle.origin, 'Content-Type': 'application/json' },
    body: JSON.stringify({ token: minted.token }),
  });
  if (exch.status !== 200) throw new Error(`bootstrap exchange failed: ${exch.status} ${exch.text}`);
  const setCookie = String(exch.headers['set-cookie'] || '');
  const cookiePair = setCookie.split(';')[0]!;
  const csrf = String(exch.json().csrfToken || '');
  return { handle, store, fake, session: { cookie: cookiePair, csrf, origin: handle.origin }, setCookie, exchangeStatus: exch.status };
}

const handles: ApprovalWebServerHandle[] = [];
const tempDirs: string[] = [];

function makeTmp(prefix = 'wb-web-server-test-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tempDirs.push(d);
  return d;
}

afterEach(async () => {
  while (handles.length) await handles.pop()!.close().catch(() => {});
  const baseTmp = fs.realpathSync(os.tmpdir());
  while (tempDirs.length) {
    const target = path.resolve(tempDirs.pop()!);
    const realTarget = fs.existsSync(target) ? fs.realpathSync(target) : target;
    if (!realTarget.startsWith(baseTmp + path.sep) || !path.basename(realTarget).startsWith('wb-web-server-test-')) {
      throw new Error(`refusing unsafe temp cleanup path: ${realTarget}`);
    }
    fs.rmSync(realTarget, { recursive: true, force: true });
  }
});

function authedHeaders(s: SessionBundle, idem = 'idem-key-000001'): Record<string, string> {
  return {
    Cookie: s.cookie,
    'X-CSRF-Token': s.csrf,
    Origin: s.origin,
    'Content-Type': 'application/json',
    'Idempotency-Key': idem,
  };
}

describe('auth.ts primitives (cookies, tokens, CSRF)', () => {
  it('buildSessionCookie enforces __Host- Secure/Path=/ and exact M2 loopback string', () => {
    expect(buildSessionCookie('abc123')).toBe('wb_session=abc123; HttpOnly; Path=/; SameSite=Strict');
    expect(buildSessionCookie('abc123', { cookieName: 'wb_local_session' })).toBe('wb_local_session=abc123; HttpOnly; Path=/; SameSite=Strict');
    const hostCookie = buildSessionCookie('abc123', { cookieName: '__Host-wb_session', secure: false });
    expect(hostCookie).toBe('__Host-wb_session=abc123; Secure; HttpOnly; Path=/; SameSite=Strict');
    expect(hostCookie).not.toContain('Domain');
    const prodCookie = buildSessionCookie('tok', { cookieName: '__Host-wb_session', secure: true });
    expect(prodCookie).toBe('__Host-wb_session=tok; Secure; HttpOnly; Path=/; SameSite=Strict');
    expect(() => buildSessionCookie('bad; Domain=evil.com')).toThrow();
  });

  it('issueTokenExchange stores only hashes and consumes atomically once; requireCookieAndCsrf supports cookieName and snake_case DB rows', () => {
    const store = new TokenExchangeStore();
    const { token } = issueTokenExchange(store, { scopes: ['task:read'] });
    expect((store as unknown as { sessions: Map<string, unknown> }).sessions.size).toBe(0);

    const first = store.consumeExchangeToken(token)!;
    expect(first).toBeTruthy();
    expect(store.consumeExchangeToken(token)).toBeNull();

    const cookieName = '__Host-wb_session';
    const cookieVal = `${cookieName}=${first.sessionToken}`;
    const ok = requireCookieAndCsrf(
      { method: 'POST', headers: { cookie: cookieVal, 'x-csrf-token': first.csrfToken, origin: 'http://127.0.0.1:1234' } },
      store,
      { cookieName, expectedOrigin: 'http://127.0.0.1:1234' }
    );
    expect(ok).toBeTruthy();

    // Wrong cookieName or wrong CSRF rejected.
    expect(requireCookieAndCsrf({ method: 'POST', headers: { cookie: cookieVal, 'x-csrf-token': first.csrfToken } }, store)).toBeNull();
    expect(
      requireCookieAndCsrf({ method: 'POST', headers: { cookie: cookieVal, 'x-csrf-token': 'wrong' } }, store, { cookieName })
    ).toBeNull();

    // Snake_case store adapter compatibility (for M5 DB-backed session store reuse).
    const expectedCsrfHash = createHash('sha256').update('csrf-snake').digest('hex');
    const snakeStore = {
      getSessionByTokenHash: () => ({
        csrf_secret_hash: expectedCsrfHash,
        principal_id: 'principal-snake',
        expires_at: Date.now() + 60_000,
        scopes: ['task:read'],
      }),
    };
    const okSnake = requireCookieAndCsrf(
      {
        method: 'POST',
        headers: { cookie: `__Host-wb_session=${'s'.repeat(32)}`, 'x-csrf-token': 'csrf-snake', origin: 'https://example.test' },
      },
      snakeStore,
      { cookieName: '__Host-wb_session', expectedOrigin: 'https://example.test' }
    );
    expect(okSnake).not.toBeNull();
  });

  it('ExchangeGuard applies burst + consecutive-failure ban to 127.0.0.1 and exempts only explicit uds-owner channelKind', () => {
    let fakeNow = 1_000_000;
    const guard = new ExchangeGuard({ now: () => fakeNow });

    for (let i = 0; i < 10; i++) guard.recordFailure('127.0.0.1', 'uds-owner');
    expect(guard.checkBefore('127.0.0.1', 'uds-owner').allowed).toBe(true);

    const tcpGuard = new ExchangeGuard({ now: () => fakeNow, capacity: 100, perMinute: 10_000 });
    for (let i = 0; i < 4; i++) tcpGuard.recordFailure('127.0.0.1', 'tcp');
    expect(tcpGuard.isBanned('127.0.0.1')).toBe(false);
    tcpGuard.recordFailure('127.0.0.1', 'tcp');
    expect(tcpGuard.isBanned('127.0.0.1')).toBe(true);
    const blocked = tcpGuard.checkBefore('127.0.0.1', 'tcp');
    expect(blocked.allowed).toBe(false);
    expect(blocked.retryAfterSeconds).toBeGreaterThanOrEqual(1);

    fakeNow += 901_000;
    expect(tcpGuard.isBanned('127.0.0.1')).toBe(false);
  });
});

describe('startApprovalWebServer HTTP integration & security matrix', () => {
  it('refuses non-loopback bind without explicit TLS + token auth, and binds default 127.0.0.1 random port otherwise', async () => {
    const fake = makeFakeGateService();
    await expect(
      startApprovalWebServer({ bind: '0.0.0.0', port: 0, gateService: fake.gateService })
    ).rejects.toThrow(/INSECURE_EXPOSURE_REFUSED/);
    await expect(
      startApprovalWebServer({ bind: '0.0.0.0', port: 0, gateService: fake.gateService, tokenStore: new TokenExchangeStore(), allowNonLoopback: true })
    ).rejects.toThrow(/INSECURE_EXPOSURE_REFUSED/);

    const ok = await startApprovalWebServer({ gateService: fake.gateService });
    handles.push(ok);
    expect(ok.bind).toBe('127.0.0.1');
    expect(ok.port).toBeGreaterThan(0);
    expect(ok.approvalUrl.startsWith(`${ok.origin}/#t=`)).toBe(true);
  });

  it('serves clients/web static files with full security headers, rejects legacy /api/gates and path traversal / symlinks', async () => {
    const { handle } = await openServer();
    const port = handle.port;

    const indexRes = await rawHttp(port, { path: '/' });
    expect(indexRes.status).toBe(200);
    expect(String(indexRes.headers['content-type'])).toContain('text/html');
    expect(indexRes.headers['content-security-policy']).toBe(SECURITY_CSP);
    expect(String(indexRes.headers['content-security-policy'])).toContain("frame-ancestors 'none'");
    expect(indexRes.headers['x-frame-options']).toBe('DENY');
    expect(indexRes.headers['x-content-type-options']).toBe('nosniff');
    expect(indexRes.headers['referrer-policy']).toBe('no-referrer');
    expect(indexRes.headers['cache-control']).toBe('no-store');
    expect(String(indexRes.headers['set-cookie'] || '')).not.toContain('wb_session=');
    const indexFileText = fs.readFileSync(path.join(webClientDir, 'index.html'), 'utf8');
    expect(indexRes.text).toBe(indexFileText);

    const mainJs = await rawHttp(port, { path: '/src/main.js' });
    expect(mainJs.status).toBe(200);
    expect(String(mainJs.headers['content-type'])).toContain('javascript');
    expect(mainJs.text).toBe(fs.readFileSync(path.join(webClientDir, 'src/main.js'), 'utf8'));

    const css = await rawHttp(port, { path: '/styles.css' });
    expect(css.status).toBe(200);

    const legacy = await rawHttp(port, { path: '/api/gates' });
    expect(legacy.status).toBe(404);

    for (const badPath of ['/src/../../package.json', '/package.json', '/src/..%2f..%2fpackage.json', '/..%2f..%2fetc%2fpasswd', '/src/%2e%2e/server.ts']) {
      const r = await rawHttp(port, { path: badPath });
      expect(r.status, `path ${badPath} must be rejected`).toBeGreaterThanOrEqual(400);
      expect(r.text).not.toContain('"name"');
      expect(r.text).not.toContain('root:x:');
    }

    // Symlink escaping staticDir realpath rejected (all fixtures strictly inside one mkdtemp root).
    const tmpRoot = makeTmp('wb-web-server-test-symlink-');
    const tmpStatic = path.join(tmpRoot, 'static');
    fs.mkdirSync(path.join(tmpStatic, 'src'), { recursive: true });
    fs.writeFileSync(path.join(tmpStatic, 'index.html'), '<p>ok</p>');
    const outsideSecret = path.join(tmpRoot, 'secret.txt');
    fs.writeFileSync(outsideSecret, 'SYMLINK_SECRET_CONTENT');
    fs.symlinkSync(outsideSecret, path.join(tmpStatic, 'src', 'leak.js'));

    const srv = http.createServer((req, res) => {
      void serveStaticFile(req, res, tmpStatic, { maxBytes: 64 * 1024 });
    });
    await new Promise<void>((resolve) => srv.listen(0, '127.0.0.1', () => resolve()));
    try {
      const addr = srv.address() as { port: number };
      const linkRes = await rawHttp(addr.port, { path: '/src/leak.js' });
      expect(linkRes.status).toBe(404);
      expect(linkRes.text).not.toContain('SYMLINK_SECRET_CONTENT');

      // Size cap enforcement on serveStaticFile (oversized .css file > maxBytes).
      fs.writeFileSync(path.join(tmpStatic, 'styles.css'), 'x'.repeat(200));
      const srvSmall = http.createServer((req, res) => {
        void serveStaticFile(req, res, tmpStatic, { maxBytes: 128 });
      });
      await new Promise<void>((resolve) => srvSmall.listen(0, '127.0.0.1', () => resolve()));
      try {
        const a2 = srvSmall.address() as { port: number };
        const tooBig = await rawHttp(a2.port, { path: '/styles.css' });
        expect(tooBig.status).toBe(413);
      } finally {
        srvSmall.closeAllConnections();
        await new Promise<void>((resolve) => srvSmall.close(() => resolve()));
      }
    } finally {
      srv.closeAllConnections();
      await new Promise<void>((resolve) => srv.close(() => resolve()));
    }

    const postStatic = await rawHttp(port, { method: 'POST', path: '/index.html' });
    expect(postStatic.status).toBe(405);
  });

  it('enforces Host exact allowlist (DNS rebinding), Origin, CSRF, Content-Type and JSON body limits', async () => {
    const { handle, session, fake } = await openServer();
    const port = handle.port;
    const pathResolve = WEB_API_ROUTES.gateResolve.replace('POST ', '').replace(':id', 'g1');
    for (const badHost of ['evil.example', '127.0.0.1.evil.example', 'localhost.evil.example']) {
      const r = await rawHttp(port, { path: '/api/v1/gates', headers: { Host: badHost } });
      expect([400, 403]).toContain(r.status);
      expect(String(r.headers.connection).toLowerCase()).toBe('close');
    }
    const wrongPortHost = await rawHttp(port, { path: '/api/v1/gates', headers: { Host: '127.0.0.1:1' } });
    expect([400, 403]).toContain(wrongPortHost.status);

    const noHost = await rawHttp(port, { path: '/api/v1/gates', omitHost: true });
    expect(noHost.status).toBe(400);

    // Spoofed forwarding headers must NOT bypass Host check or auth.
    const spoofFwd = await rawHttp(port, {
      path: '/api/v1/gates',
      headers: { Host: 'evil.example', 'X-Forwarded-Host': `127.0.0.1:${port}`, 'X-Forwarded-For': '1.2.3.4' },
    });
    expect([400, 403]).toContain(spoofFwd.status);

    // No cookie -> 401 on known API routes.
    expect((await rawHttp(port, { path: '/api/v1/gates' })).status).toBe(401);
    const noCookieMut = await rawHttp(port, {
      method: 'POST',
      path: pathResolve,
      headers: { Origin: session.origin, 'Content-Type': 'application/json', 'X-CSRF-Token': session.csrf, 'Idempotency-Key': 'no-cookie-key-1' },
      body: JSON.stringify({ choice: 'approve' }),
    });
    expect(noCookieMut.status).toBe(401);

    // Cookie but no/wrong CSRF -> 403.
    const baseHeaders = { Cookie: session.cookie, Origin: session.origin, 'Content-Type': 'application/json', 'Idempotency-Key': 'csrf-test-key-01' };
    expect((await rawHttp(port, { method: 'POST', path: pathResolve, headers: baseHeaders, body: '{"choice":"approve"}' })).status).toBe(403);
    expect(
      (
        await rawHttp(port, {
          method: 'POST',
          path: pathResolve,
          headers: { ...baseHeaders, 'X-CSRF-Token': 'wrong-csrf' },
          body: '{"choice":"approve"}',
        })
      ).status
    ).toBe(403);

    // Origin missing / null / evil -> 403.
    for (const originVal of [undefined, 'null', 'https://evil.example']) {
      const r = await rawHttp(port, {
        method: 'POST',
        path: pathResolve,
        headers: { ...authedHeaders(session), Origin: originVal as string },
        body: '{"choice":"approve"}',
      });
      expect(r.status).toBe(403);
    }
    const secCross = await rawHttp(port, {
      method: 'POST',
      path: pathResolve,
      headers: { ...authedHeaders(session), 'Sec-Fetch-Site': 'cross-site' },
      body: '{"choice":"approve"}',
    });
    expect(secCross.status).toBe(403);

    // text/plain POST -> 415.
    const textPlain = await rawHttp(port, {
      method: 'POST',
      path: pathResolve,
      headers: { ...authedHeaders(session), 'Content-Type': 'text/plain' },
      body: '{"choice":"approve"}',
    });
    expect(textPlain.status).toBe(415);

    // Missing or short Idempotency-Key -> 400.
    const noIdemHeaders = authedHeaders(session);
    delete noIdemHeaders['Idempotency-Key'];
    expect((await rawHttp(port, { method: 'POST', path: pathResolve, headers: noIdemHeaders, body: '{"choice":"approve"}' })).status).toBe(400);
    expect(
      (
        await rawHttp(port, {
          method: 'POST',
          path: pathResolve,
          headers: { ...authedHeaders(session, 'short') },
          body: '{"choice":"approve"}',
        })
      ).status
    ).toBe(400);

    // Extra BOPLA fields rejected (400) and actorPrincipalId never spoofable.
    expect(
      (
        await rawHttp(port, {
          method: 'POST',
          path: pathResolve,
          headers: authedHeaders(session),
          body: JSON.stringify({ choice: 'approve', actorPrincipalId: 'attacker-principal' }),
        })
      ).status
    ).toBe(400);

    // Oversized body (>64KB) -> 413.
    const big = await rawHttp(port, {
      method: 'POST',
      path: pathResolve,
      headers: authedHeaders(session),
      body: JSON.stringify({ choice: 'approve', note: 'x'.repeat(70 * 1024) }),
    });
    expect(big.status).toBe(413);

    // None of the rejected mutation attempts above ever reached the underlying gateService.
    expect(fake.state.resolveCalls.length).toBe(0);

    // Successful valid gate list + approve roundtrip with proper scope and CSRF.
    const listRes = await rawHttp(port, { path: '/api/v1/gates', headers: { Cookie: session.cookie } });
    expect(listRes.status).toBe(200);
    expect(Array.isArray(listRes.json().gates)).toBe(true);
    expect(listRes.text).not.toContain('TOP_SECRET_INTERNAL_FIELD');
    expect(listRes.text).not.toContain('SECOND_SECRET');

    const tasksRes = await rawHttp(port, { path: '/api/v1/tasks', headers: { Cookie: session.cookie } });
    expect(tasksRes.status).toBe(200);
    expect(Array.isArray(tasksRes.json().tasks)).toBe(true);

    const okResolve = await rawHttp(port, {
      method: 'POST',
      path: pathResolve,
      headers: authedHeaders(session, 'happy-idem-0001'),
      body: JSON.stringify({ choice: 'approve' }),
    });
    expect(okResolve.status, okResolve.text).toBe(200);
    expect(okResolve.json().status).toBe('resolved');
  });

  it('exchange + fragment URL flow: #t token never appears in subsequent request URLs/Referer, replay of invite fails 401, mutation idempotent under concurrency', async () => {
    const fake = makeFakeGateService();
    fake.state.simulateLatencyMs = 30;
    const store = new TokenExchangeStore();
    const handle = await startApprovalWebServer({ port: 0, gateService: fake.gateService, tokenStore: store, taskQuery: [] });
    handles.push(handle);

    const seenUrls: string[] = [];
    const seenReferers: Array<string | undefined> = [];
    handle.server.on('request', (req) => {
      seenUrls.push(String(req.url));
      seenReferers.push(req.headers.referer);
    });

    expect(handle.approvalUrl.startsWith(`${handle.origin}/#t=`)).toBe(true);
    const fragmentToken = handle.approvalUrl.split('#t=')[1]!;
    expect(fragmentToken.length).toBeGreaterThan(20);

    // Browser first loads `/` (fragment `#t=` is never sent in HTTP request line).
    const rootRes = await rawHttp(handle.port, { path: '/' });
    expect(rootRes.status).toBe(200);
    expect(rootRes.headers['referrer-policy']).toBe('no-referrer');

    const exch = await rawHttp(handle.port, {
      method: 'POST',
      path: '/api/v1/session/exchange',
      headers: { Origin: handle.origin, 'Content-Type': 'application/json' },
      body: JSON.stringify({ token: fragmentToken }),
    });
    expect(exch.status).toBe(200);
    const cookie = String(exch.headers['set-cookie']).split(';')[0]!;
    expect(exch.headers['set-cookie']).not.toContain('Domain=');
    const csrf = String(exch.json().csrfToken);

    // Replaying the same invite token fails (single-use).
    const replayExch = await rawHttp(handle.port, {
      method: 'POST',
      path: '/api/v1/session/exchange',
      headers: { Origin: handle.origin, 'Content-Type': 'application/json' },
      body: JSON.stringify({ token: fragmentToken }),
    });
    expect(replayExch.status).toBe(401);

    const pathResolve = '/api/v1/gates/g1/resolve';
    const headers = {
      Cookie: cookie,
      'X-CSRF-Token': csrf,
      Origin: handle.origin,
      'Content-Type': 'application/json',
      'Idempotency-Key': 'concurrent-idem-key-0001',
    };

    // 8 concurrent requests sharing the same Idempotency-Key -> all 200 and only ONE underlying resolveGate call.
    const results = await Promise.all(
      Array.from({ length: 8 }, () =>
        rawHttp(handle.port, { method: 'POST', path: pathResolve, headers, body: JSON.stringify({ choice: 'approve' }) })
      )
    );
    expect(results.every((r) => r.status === 200)).toBe(true);
    expect(fake.state.resolveCalls.filter((c) => c.gateId === 'g1').length).toBe(1);
    expect(fake.state.resolveCalls[0]!.actorPrincipalId).toBe('local-owner');
    expect(fake.state.resolveCalls[0]!.idempotencyKey).toMatch(/^[0-9a-f]{64}$/);

    // Later sequential retry with the same Idempotency-Key still hits cached result, not underlying handler.
    const later = await rawHttp(handle.port, {
      method: 'POST',
      path: pathResolve,
      headers,
      body: JSON.stringify({ choice: 'approve' }),
    });
    expect(later.status).toBe(200);
    expect(fake.state.resolveCalls.filter((c) => c.gateId === 'g1').length).toBe(1);

    // Different Idempotency-Key after gate resolved with different choice -> 409 GATE_ALREADY_RESOLVED.
    const conflict = await rawHttp(handle.port, {
      method: 'POST',
      path: pathResolve,
      headers: { ...headers, 'Idempotency-Key': 'different-idem-key-99' },
      body: JSON.stringify({ choice: 'reject' }),
    });
    expect(conflict.status).toBe(409);
    expect((conflict.json().error as { code: string }).code).toBe('GATE_ALREADY_RESOLVED');

    // Fragment token never appears in any HTTP request target or Referer header.
    for (const u of seenUrls) expect(u).not.toContain(fragmentToken);
    for (const r of seenReferers) {
      if (r !== undefined) expect(r).not.toContain(fragmentToken);
    }
  });

  it('enforces scopes from session (read-only scope cannot resolve gates), exchange failure ban on loopback and static source hygiene', async () => {
    const ro = await openServer({ scopes: ['task:read'] });
    expect(
      (
        await rawHttp(ro.handle.port, {
          method: 'POST',
          path: '/api/v1/gates/g1/resolve',
          headers: authedHeaders(ro.session, 'ro-scope-key-001'),
          body: JSON.stringify({ choice: 'approve' }),
        })
      ).status
    ).toBe(403);
    expect((await rawHttp(ro.handle.port, { path: '/api/v1/gates', headers: { Cookie: ro.session.cookie } })).status).toBe(200);

    const noScope = await openServer({ scopes: [] });
    expect((await rawHttp(noScope.handle.port, { path: '/api/v1/gates', headers: { Cookie: noScope.session.cookie } })).status).toBe(403);

    // Loopback 127.0.0.1 is NOT exempt from exchange failure ban (fresh server, untouched burst bucket).
    const banStore = new TokenExchangeStore();
    const banFake = makeFakeGateService();
    const banHandle = await startApprovalWebServer({
      bind: '127.0.0.1',
      port: 0,
      gateService: banFake.gateService,
      tokenStore: banStore,
    });
    handles.push(banHandle);
    for (let i = 0; i < 5; i++) {
      const r = await rawHttp(banHandle.port, {
        method: 'POST',
        path: '/api/v1/session/exchange',
        headers: { Origin: banHandle.origin, 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: `wrong-invalid-token-${i}-xxxxxxxxxxxx` }),
      });
      expect(r.status).toBe(401);
    }
    const mintedAfterBan = issueTokenExchange(banStore);
    const afterBan = await rawHttp(banHandle.port, {
      method: 'POST',
      path: '/api/v1/session/exchange',
      headers: { Origin: banHandle.origin, 'Content-Type': 'application/json' },
      body: JSON.stringify({ token: mintedAfterBan.token }),
    });
    expect(afterBan.status).toBe(429);
    expect(afterBan.headers['retry-after']).toBeTruthy();

    // Default cookie name constant matches M2 default.
    expect(DEFAULT_COOKIE_NAME).toBe('wb_session');

    // Source hygiene: no User-Agent branching, no embedded HTML strings, no hardcoded second route strings.
    const srcFiles = fs.readdirSync(webServerSrcDir).filter((f) => f.endsWith('.ts'));
    expect(srcFiles.length).toBe(3);
    for (const f of srcFiles) {
      const txt = fs.readFileSync(path.join(webServerSrcDir, f), 'utf8');
      expect(/user-agent|mozilla/i.test(txt), `${f} must not reference User-Agent`).toBe(false);
      expect(txt.toLowerCase()).not.toContain('<script');
      expect(txt.toLowerCase()).not.toContain('<html');
      expect(txt.includes("'/api/") || txt.includes('"/api/')).toBe(false);
    }
    const routesTxt = fs.readFileSync(path.join(webServerSrcDir, 'routes.ts'), 'utf8');
    expect(routesTxt).toContain("from '@wb/contracts/control/core'");
    expect(routesTxt).toContain('WEB_API_ROUTES');
  });

  it('static frontend & api.js parity constraints hold via node --test (default discovery and explicit file)', async () => {
    const { spawnSync } = await import('node:child_process');
    const r = spawnSync(process.execPath, ['--test'], {
      cwd: webClientDir,
      encoding: 'utf8',
      timeout: 30_000,
    });
    expect(r.status, `${r.stdout}\n${r.stderr}`).toBe(0);
    const explicit = spawnSync(process.execPath, ['--test', path.join(webClientDir, 'test', 'reducer.test.mjs')], {
      cwd: webClientDir,
      encoding: 'utf8',
      timeout: 30_000,
    });
    expect(explicit.status, `${explicit.stdout}\n${explicit.stderr}`).toBe(0);
  });
});
