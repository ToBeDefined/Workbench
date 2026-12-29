import { afterEach, describe, expect, it, vi } from 'vitest';
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { serveStaticFile, sha256Hex } from '@wb/web-server/auth';
import { WEB_API_ROUTES } from '@wb/contracts/control/core';
import { REMOTE_SECURITY_ROUTES } from '@wb/contracts/control/remote';
import {
  startRemoteWebServer,
  assertSecureRemoteExposure,
  type RemoteWebServerHandle,
  type SessionStorePort,
  type InviteStorePort,
  type ResourceAclPort,
  type AuthVerifierPort,
} from '../src/server.js';
import { REMOTE_ROUTE_TABLE, WEB_ROUTE_KEYS, SECURITY_ROUTE_KEYS } from '../src/router.js';

interface InviteRec {
  tokenHash: string;
  consumedAt: number | null;
  expiresAt: number;
  defaultScopes?: string[];
  accountId?: string;
  principalId?: string;
}

class CleanPushStream {
  private subscribers = new Set<Queue>();
  push(item: unknown): void {
    for (const q of this.subscribers) q.items.push(item);
  }
  async subscribe(_input: { accountId: string }): Promise<AsyncIterable<unknown>> {
    const q = new Queue();
    this.subscribers.add(q);
    return {
      async *[Symbol.asyncIterator]() {
        for (;;) {
          if (q.items.length === 0) {
            if (q.closed) return;
            await new Promise<void>((r) => setTimeout(r, 15));
            continue;
          }
          yield q.items.shift();
        }
      },
    };
  }
  closeAll(): void {
    for (const q of this.subscribers) q.closed = true;
    this.subscribers.clear();
  }
}

class Queue {
  items: unknown[] = [];
  closed = false;
}

interface Harness {
  handle: RemoteWebServerHandle;
  sessionStore: SessionStorePort & { byHash: Map<string, Record<string, unknown>>; byId: Map<string, Record<string, unknown>> };
  invites: Map<string, InviteRec>;
  owners: Map<string, string | null>;
  gates: Map<string, Record<string, unknown>>;
  tasks: Array<Record<string, unknown>>;
  evidence: Map<string, unknown>;
  resolveGateSpy: ReturnType<typeof vi.fn>;
  listGatesSpy: ReturnType<typeof vi.fn>;
  verifyDpopSpy: ReturnType<typeof vi.fn>;
  stepUpSpy: ReturnType<typeof vi.fn>;
  audit: Array<Record<string, unknown>>;
  stream: CleanPushStream;
  state: { stepUpReject: boolean; jkt: string };
}

const handles: RemoteWebServerHandle[] = [];

afterEach(async () => {
  while (handles.length > 0) {
    try { await handles.pop()!.close(); } catch { /* ignore */ }
  }
});

async function makeHarness(overrides: Record<string, unknown> = {}): Promise<Harness> {
  const byHash = new Map<string, Record<string, unknown>>();
  const byId = new Map<string, Record<string, unknown>>();
  const sessionStore: SessionStorePort & { byHash: Map<string, Record<string, unknown>>; byId: Map<string, Record<string, unknown>> } = {
    byHash,
    byId,
    createSession(rec) {
      const copy = { ...rec } as Record<string, unknown>;
      byHash.set(rec.tokenHash, copy);
      byId.set(rec.sessionId, copy);
      return rec;
    },
    getSessionByTokenHash(hash) { return byHash.get(hash) ?? null; },
    getSessionById(id) { return byId.get(id) ?? null; },
    revokeSession(id, now) {
      const r = byId.get(id);
      if (r) {
        r.revokedAt = now;
        byHash.set(String(r.tokenHash), r);
      }
    },
    listSessionsByPrincipal(pid) {
      return Array.from(byId.values()).filter((r) => r.principalId === pid);
    },
  };

  const invites = new Map<string, InviteRec>();
  const inviteStore: InviteStorePort = {
    consume({ tokenHash, now }) {
      const rec = invites.get(tokenHash);
      if (!rec || rec.expiresAt <= now || rec.consumedAt !== null) return { ok: false, reason: 'invalid_or_used' };
      rec.consumedAt = now; // synchronous atomic consumption
      return { ok: true, invite: { ...rec } as never };
    },
  };

  const owners = new Map<string, string | null>();
  const resourceAcl: ResourceAclPort = {
    getOwner({ kind, resourceId }) {
      const key = `${kind}:${resourceId}`;
      if (owners.has(key)) return owners.get(key)!;
      return undefined;
    },
    hasGrant({ accountId, kind, resourceId, scopes }) {
      void accountId; void kind; void resourceId; void scopes;
      return false;
    },
  };

  const gates = new Map<string, Record<string, unknown>>();
  const listGatesSpy = vi.fn(async ({ accountId }: { accountId: string }) =>
    Array.from(gates.values()).filter((g) => g.ownerAccountId === accountId || !g.ownerAccountId)
  );
  const resolveGateSpy = vi.fn(async (input: { gateId: string; choice: string }) => {
    const g = gates.get(input.gateId);
    if (!g) throw Object.assign(new Error('not found'), { status: 404, code: 'NOT_FOUND' });
    if (g.status !== 'open') throw Object.assign(new Error('already resolved'), { status: 409, code: 'GATE_ALREADY_RESOLVED' });
    g.status = input.choice === 'reject' ? 'rejected' : 'resolved';
    g.resolvedBy = input.choice;
    return { status: 'resolved', gate: { ...g } };
  });

  const tasks: Array<Record<string, unknown>> = [];
  const evidence = new Map<string, unknown>();
  const stream = new CleanPushStream();
  const audit: Array<Record<string, unknown>> = [];
  const state = { stepUpReject: false, jkt: 'jkt-expected' };

  const verifyDpopSpy = vi.fn(async (input: { proofJwt: string }) => {
    if (input.proofJwt !== 'good-proof') throw new Error('invalid dpop proof');
    return { jkt: state.jkt };
  });
  const stepUpSpy = vi.fn(async () => {
    if (state.stepUpReject) throw new Error('step-up rejected');
  });

  const handle = await startRemoteWebServer({
    bindHost: '127.0.0.1',
    port: 0,
    ...(overrides as never),
    sessionStore,
    inviteStore,
    resourceAcl: overrides.resourceAcl ? overrides.resourceAcl as ResourceAclPort : resourceAcl,
    principalStore: {
      getPrincipal(pid) { return { principalId: pid, accountId: 'acc-owner', authzVersion: 1, revokedAt: null }; },
    },
    gateService: {
      listGates: listGatesSpy as never,
      getGate: (id: string) => gates.get(id) ?? null,
      getGateRisk: (id: string) => String(gates.get(id)?.riskClass ?? 'low'),
      resolveGate: resolveGateSpy as never,
    },
    taskQuery: {
      listTasks: ({ accountId }: { accountId: string }) => tasks.filter((t) => t.ownerAccountId === accountId),
    },
    taskSubmit: {
      submitTask: (input: Record<string, unknown>) => {
        const task = { id: `task-${tasks.length + 1}`, status: 'queued', ...input };
        tasks.push(task);
        return task;
      },
    },
    evidenceQuery: {
      listEvidence: ({ taskId }: { taskId: string }) => evidence.get(taskId) ?? null,
    },
    eventStream: {
      subscribe: (input) => stream.subscribe(input),
    },
    authVerifierPort: {
      verifyDpop: verifyDpopSpy as unknown as AuthVerifierPort['verifyDpop'],
      assertStepUp: stepUpSpy as unknown as AuthVerifierPort['assertStepUp'],
    },
    auditLogger: (entry) => { audit.push(entry); },
    ...(overrides.publicOrigin ? {} : { allowInsecureLoopbackCookie: false }),
  });
  handles.push(handle);
  return { handle, sessionStore, invites, owners, gates, tasks, evidence, resolveGateSpy, listGatesSpy, verifyDpopSpy, stepUpSpy, audit, stream, state };
}

interface HttpResult {
  status: number;
  headers: http.IncomingHttpHeaders;
  text: string;
  json: Record<string, unknown> | null;
}

function rawHttp(port: number, opts: { method?: string; path: string; headers?: Record<string, string>; body?: unknown; origin?: string }): Promise<HttpResult> {
  return new Promise((resolve, reject) => {
    const bodyStr = opts.body === undefined ? undefined : (typeof opts.body === 'string' ? opts.body : JSON.stringify(opts.body));
    const headers: Record<string, string> = {
      Host: `127.0.0.1:${port}`,
      ...(bodyStr !== undefined ? { 'Content-Type': 'application/json', 'Content-Length': String(Buffer.byteLength(bodyStr)) } : {}),
      ...(opts.origin ? { Origin: opts.origin } : {}),
      ...opts.headers,
    };
    const req = http.request({
      host: '127.0.0.1',
      port,
      method: opts.method ?? 'GET',
      path: opts.path,
      headers,
    }, (res) => {
      let text = '';
      res.setEncoding('utf8');
      res.on('data', (c) => { text += c; });
      res.on('end', () => {
        let json: Record<string, unknown> | null = null;
        try { json = JSON.parse(text); } catch { /* non-json */ }
        resolve({ status: res.statusCode ?? 0, headers: res.headers, text, json });
      });
    });
    req.on('error', reject);
    if (bodyStr !== undefined) req.write(bodyStr);
    req.end();
  });
}

function addInvite(h: Harness, token: string, extra?: Partial<InviteRec>): void {
  h.invites.set(sha256Hex(token), {
    tokenHash: sha256Hex(token),
    consumedAt: null,
    expiresAt: Date.now() + 60_000,
    ...extra,
  });
}

async function exchange(h: Harness, token: string, extraBody?: Record<string, unknown>): Promise<{
  status: number;
  cookie: string;
  csrf: string;
  principalId: string;
  accountId: string;
  scopes: string[];
  setCookie: string;
  res: HttpResult;
}> {
  const res = await rawHttp(h.handle.port, {
    method: 'POST',
    path: '/api/v1/session/exchange',
    body: { token, ...extraBody },
    origin: h.handle.publicOrigin,
  });
  const setCookie = String(res.headers['set-cookie']?.[0] ?? '');
  const cookie = setCookie.split(';')[0] ?? '';
  const j = (res.json ?? {}) as Record<string, unknown>;
  return {
    status: res.status,
    cookie,
    csrf: String(j.csrfToken ?? ''),
    principalId: String(j.principalId ?? ''),
    accountId: String(j.accountId ?? ''),
    scopes: (j.scopes as string[]) ?? [],
    setCookie,
    res,
  };
}

function authHeaders(h: Harness, s: { cookie: string; csrf: string }, extra?: Record<string, string>): Record<string, string> {
  return {
    Cookie: s.cookie,
    'X-CSRF-Token': s.csrf,
    'Idempotency-Key': `idem-${Math.random().toString(36).slice(2, 14)}`,
    ...extra,
  };
}

describe('web-remote security and functional integration', () => {
  it('pairing exchange issues __Host-wb_session, default read-only scopes, enforces scopes and atomic single-use invite', async () => {
    const h = await makeHarness({ publicOrigin: 'https://wb.example.test', trustedProxyCidrs: ['127.0.0.0/8'] });
    h.gates.set('g1', { id: 'g1', title: 'low gate', status: 'open', riskClass: 'low', ownerAccountId: 'account-local-owner' });

    addInvite(h, 'clean-invite-1');
    // Extra BOPLA fields rejected 400.
    const badBody = await rawHttp(h.handle.port, {
      method: 'POST', path: '/api/v1/session/exchange', body: { token: 'clean-invite-1', scopes: ['admin:pair'] }, origin: h.handle.publicOrigin,
    });
    expect(badBody.status).toBe(400);

    const s1 = await exchange(h, 'clean-invite-1');
    expect(s1.status).toBe(200);
    expect(s1.setCookie.startsWith('__Host-wb_session=')).toBe(true);
    expect(s1.setCookie).toContain('Secure');
    expect(s1.setCookie).toContain('HttpOnly');
    expect(s1.setCookie).toContain('Path=/');
    expect(s1.setCookie).toContain('SameSite=Strict');
    expect(s1.setCookie).not.toContain('Domain');
    expect(s1.scopes.slice().sort()).toEqual(['evidence:read', 'gate:read', 'task:read']);

    // Default read-only scopes cannot resolve gate -> 403.
    const denied = await rawHttp(h.handle.port, {
      method: 'POST',
      path: '/api/v1/gates/g1/resolve',
      headers: authHeaders(h, s1),
      body: { choice: 'approve' },
      origin: h.handle.publicOrigin,
    });
    expect(denied.status).toBe(403);

    // Invite explicitly granting gate:resolve -> low risk gate resolve succeeds (2nd server to isolate exchange bucket if needed).
    const h2 = await makeHarness();
    h2.gates.set('g1', { id: 'g1', title: 'low gate', status: 'open', riskClass: 'low', ownerAccountId: 'account-local-owner' });
    addInvite(h2, 'resolve-invite', { defaultScopes: ['gate:read', 'gate:resolve', 'task:read', 'evidence:read'] });
    const s2 = await exchange(h2, 'resolve-invite');
    expect(s2.status).toBe(200);
    expect(s2.setCookie.startsWith('wb_local_session=')).toBe(false); // default secure cookie unless loopback insecure opted in
    const okRes = await rawHttp(h2.handle.port, {
      method: 'POST', path: '/api/v1/gates/g1/resolve', headers: authHeaders(h2, s2), body: { choice: 'approve' }, origin: h2.handle.publicOrigin,
    });
    expect(okRes.status).toBe(200);
    expect(h2.resolveGateSpy).toHaveBeenCalledTimes(1);
    expect((h2.resolveGateSpy.mock.calls[0][0] as { actorPrincipalId: string }).actorPrincipalId).toBe(s2.principalId);

    // Concurrent 20 exchanges of the SAME invite: exactly ONE 200 success.
    const h3 = await makeHarness({ rateLimiter: undefined });
    addInvite(h3, 'once-only-invite');
    const results = await Promise.all(Array.from({ length: 20 }, () => exchange(h3, 'once-only-invite')));
    expect(results.filter((r) => r.status === 200)).toHaveLength(1);
  });

  it('blocks DNS rebinding Host spoofing, bad Origin, missing CSRF, text/plain and ignores forwarded headers & User-Agent trust', async () => {
    const h = await makeHarness();
    h.gates.set('g1', { id: 'g1', title: 'low', status: 'open', riskClass: 'low', ownerAccountId: 'account-local-owner' });
    addInvite(h, 'inv-host');
    const s = await exchange(h, 'inv-host', undefined);
    // Re-exchange with default scopes -> need resolve scope; directly grant scopes in session record for security chain checks.
    const rec = Array.from(h.sessionStore.byId.values()).find((r) => r.principalId === s.principalId)!;
    rec.scopes = ['gate:read', 'gate:resolve'];

    const beforeListCalls = h.listGatesSpy.mock.calls.length;
    for (const badHost of ['evil.com', 'localhost.evil.com']) {
      const r = await rawHttp(h.handle.port, { method: 'GET', path: '/api/v1/gates', headers: { Host: badHost, Cookie: s.cookie } });
      expect([400, 403]).toContain(r.status);
    }
    expect(h.listGatesSpy.mock.calls.length).toBe(beforeListCalls); // never reached handler

    for (const badOrigin of ['https://evil.example', 'null']) {
      const r = await rawHttp(h.handle.port, {
        method: 'POST', path: '/api/v1/gates/g1/resolve', headers: { ...authHeaders(h, s), Origin: badOrigin }, body: { choice: 'approve' },
      });
      expect(r.status).toBe(403);
    }

    const noCsrf = await rawHttp(h.handle.port, {
      method: 'POST', path: '/api/v1/gates/g1/resolve', headers: { Cookie: s.cookie, 'Idempotency-Key': 'idem-no-csrf-123' }, body: { choice: 'approve' }, origin: h.handle.publicOrigin,
    });
    expect(noCsrf.status).toBe(403);

    const plain = await rawHttp(h.handle.port, {
      method: 'POST',
      path: '/api/v1/gates/g1/resolve',
      headers: { Cookie: s.cookie, 'X-CSRF-Token': s.csrf, 'Idempotency-Key': 'idem-plain-123', 'Content-Type': 'text/plain' },
      body: JSON.stringify({ choice: 'approve' }),
      origin: h.handle.publicOrigin,
    });
    expect(plain.status).toBe(415);

    // Spoofed X-Forwarded-For / Tailscale headers ignored: normal request still succeeds and uses socket peer IP.
    const ok = await rawHttp(h.handle.port, {
      method: 'POST',
      path: '/api/v1/gates/g1/resolve',
      headers: { ...authHeaders(h, s), 'X-Forwarded-For': '6.6.6.6', 'Tailscale-User-Login': 'attacker' },
      body: { choice: 'approve' },
      origin: h.handle.publicOrigin,
    });
    expect(ok.status).toBe(200);

    // Source static assertion: no User-Agent trust branches in the 4 src files.
    const srcDir = path.resolve(process.cwd(), 'packages/web-remote/src');
    for (const f of ['server.ts', 'router.ts', 'session.ts', 'handlers.ts']) {
      const code = fs.readFileSync(path.join(srcDir, f), 'utf8');
      expect(/user-agent/i.test(code)).toBe(false);
      expect(code).not.toContain('SEC-03');
      expect(!/from\s+['"]\.\/(dpop|webauthn|step-up|ssrf-guard)['"]/.test(code)).toBe(true);
    }
  });

  it('enforces fail-closed exposure checks and tailscale serve still demands session auth', async () => {
    let err1: unknown;
    try { assertSecureRemoteExposure({ bindHost: '127.0.0.1', authMode: 'none' }); } catch (e) { err1 = e; }
    expect((err1 as { code?: string }).code).toBe('INSECURE_EXPOSURE_REFUSED');

    let err2: unknown;
    try { assertSecureRemoteExposure({ bindHost: '127.0.0.1', authMode: 'session', tailscaleMode: 'funnel' }); } catch (e) { err2 = e; }
    expect((err2 as { code?: string }).code).toBe('FUNNEL_FORBIDDEN');

    let err3: unknown;
    try { assertSecureRemoteExposure({ bindHost: '0.0.0.0', publicOrigin: 'http://192.168.1.50:8080', authMode: 'session' }); } catch (e) { err3 = e; }
    expect((err3 as { code?: string }).code).toBe('INSECURE_EXPOSURE_REFUSED');

    const h = await makeHarness({ tailscaleMode: 'serve', publicOrigin: 'https://wb.example.ts.net', trustedProxyCidrs: ['127.0.0.0/8'], allowInsecureLoopbackCookie: false });
    const r = await rawHttp(h.handle.port, { method: 'GET', path: '/api/v1/gates', headers: { Host: 'wb.example.ts.net' } });
    expect(r.status).toBe(401);
  });

  it('enforces DPoP sender constraint (no cookie fallback) and high-risk gate step-up', async () => {
    const h = await makeHarness();
    h.gates.set('g-low', { id: 'g-low', title: 'low', status: 'open', riskClass: 'low', ownerAccountId: 'account-local-owner' });
    h.gates.set('g-high', { id: 'g-high', title: 'high', status: 'open', riskClass: 'high', ownerAccountId: 'account-local-owner' });
    addInvite(h, 'inv-dpop', { defaultScopes: ['gate:read', 'gate:resolve', 'gate:resolve:high'] });
    const s = await exchange(h, 'inv-dpop');
    const rec = Array.from(h.sessionStore.byId.values()).find((r) => r.principalId === s.principalId)!;

    // Bind cnfJkt on session.
    rec.cnfJkt = 'jkt-expected';
    rec.cnf_jkt = 'jkt-expected';

    const noProof = await rawHttp(h.handle.port, { method: 'GET', path: '/api/v1/gates', headers: { Cookie: s.cookie } });
    expect(noProof.status).toBe(401);

    const badProof = await rawHttp(h.handle.port, { method: 'GET', path: '/api/v1/gates', headers: { Cookie: s.cookie, DPoP: 'attacker-proof' } });
    expect(badProof.status).toBe(401);

    const goodProof = await rawHttp(h.handle.port, { method: 'GET', path: '/api/v1/gates', headers: { Cookie: s.cookie, DPoP: 'good-proof' } });
    expect(goodProof.status).toBe(200);

    // High risk gate with all scopes but step-up denied -> 403.
    h.state.stepUpReject = true;
    const highDenied = await rawHttp(h.handle.port, {
      method: 'POST', path: '/api/v1/gates/g-high/resolve', headers: authHeaders(h, s, { DPoP: 'good-proof' }), body: { choice: 'approve' }, origin: h.handle.publicOrigin,
    });
    expect(highDenied.status).toBe(403);

    h.state.stepUpReject = false;
    const highOk = await rawHttp(h.handle.port, {
      method: 'POST', path: '/api/v1/gates/g-high/resolve', headers: authHeaders(h, s, { DPoP: 'good-proof' }), body: { choice: 'approve' }, origin: h.handle.publicOrigin,
    });
    expect(highOk.status).toBe(200);
    expect(h.stepUpSpy).toHaveBeenCalledWith(expect.objectContaining({ actionKey: 'gate.resolve:g-high', resourceRisk: 'high' }));

    // Without gate:resolve:high scope -> 403.
    rec.scopes = ['gate:read', 'gate:resolve'];
    const noHighScope = await rawHttp(h.handle.port, {
      method: 'POST', path: '/api/v1/gates/g-high/resolve', headers: authHeaders(h, s, { DPoP: 'good-proof' }), body: { choice: 'approve' }, origin: h.handle.publicOrigin,
    });
    expect(noHighScope.status).toBe(403);
  });

  it('enforces BOLA 404 anti-enumeration, account sharing, unowned no-claim, BOPLA strict and DTO allowlist', async () => {
    const h = await makeHarness();
    const aclGrantsCalled = vi.fn(() => false);
    void aclGrantsCalled;

    // Account A resources.
    h.gates.set('g-a', { id: 'g-a', title: 'A gate', status: 'open', riskClass: 'low', ownerAccountId: 'acc-A' });
    h.owners.set('gate:g-a', 'acc-A');
    h.owners.set('task:t-a', 'acc-A');
    h.tasks.push({ id: 't-a', goal: 'A task', status: 'running', ownerAccountId: 'acc-A', cwd: '/Users/alice/secret/path' });
    h.evidence.set('t-a', [{ id: 'ev1', kind: 'log', summary: 'ok' }, { id: 'ev2', kind: 'x', path: '/Users/alice/internal.log' }]);
    h.owners.set('evidence:ev-other', 'acc-A');

    // Unowned gate explicitly mapped to null owner.
    h.gates.set('g-unowned', { id: 'g-unowned', title: 'unowned', status: 'open', riskClass: 'low' });
    h.owners.set('gate:g-unowned', null);

    // Create account A session (both devices same accountId acc-A).
    addInvite(h, 'inv-acc-a1', { accountId: 'acc-A', defaultScopes: ['gate:read', 'gate:resolve', 'task:read', 'evidence:read', 'task:submit'] });
    const aDev1 = await exchange(h, 'inv-acc-a1');
    const hB = await makeHarness();
    // Share same stores/gates between h and hB by directly creating B session in h with different accountId.
    addInvite(h, 'inv-acc-b', { accountId: 'acc-B', defaultScopes: ['gate:read', 'gate:resolve', 'task:read', 'evidence:read', 'task:submit'] });
    void hB;
    const sB = await exchange(h, 'inv-acc-b');

    addInvite(h, 'inv-acc-a2', { accountId: 'acc-A', principalId: 'prn-a-device2', defaultScopes: ['gate:read', 'task:read', 'evidence:read'] });
    const aDev2 = await exchange(h, 'inv-acc-a2');

    // Cross-account gate resolve returns 404 identical to nonexistent gate id.
    const crossGate = await rawHttp(h.handle.port, {
      method: 'POST', path: '/api/v1/gates/g-a/resolve', headers: authHeaders(h, sB), body: { choice: 'approve' }, origin: h.handle.publicOrigin,
    });
    const missingGate = await rawHttp(h.handle.port, {
      method: 'POST', path: '/api/v1/gates/g-does-not-exist-xyz/resolve', headers: authHeaders(h, sB), body: { choice: 'approve' }, origin: h.handle.publicOrigin,
    });
    expect(crossGate.status).toBe(404);
    expect(missingGate.status).toBe(404);
    expect(crossGate.text).toBe(missingGate.text);

    // Same account different principal CAN access and see gate.
    const sameAccountList = await rawHttp(h.handle.port, { method: 'GET', path: '/api/v1/gates', headers: { Cookie: aDev2.cookie } });
    expect(sameAccountList.status).toBe(200);
    expect(JSON.stringify(sameAccountList.json)).toContain('g-a');

    // B list must not include A's gate/task rows, and DTO must not contain internal absolute path.
    const bList = await rawHttp(h.handle.port, { method: 'GET', path: '/api/v1/gates', headers: { Cookie: sB.cookie } });
    expect(JSON.stringify(bList.json)).not.toContain('g-a');
    const bTasks = await rawHttp(h.handle.port, { method: 'GET', path: '/api/v1/tasks', headers: { Cookie: aDev1.cookie } });
    expect(JSON.stringify(bTasks.json)).not.toContain('/Users/alice/secret/path');
    expect(JSON.stringify(bTasks.json)).toContain('t-a');

    // Cross-account evidence vs nonexistent task evidence: identical 404 body.
    const crossEv = await rawHttp(h.handle.port, { method: 'GET', path: '/api/v1/tasks/t-a/evidence', headers: { Cookie: sB.cookie } });
    const missingEv = await rawHttp(h.handle.port, { method: 'GET', path: '/api/v1/tasks/t-nonexistent-999/evidence', headers: { Cookie: sB.cookie } });
    expect(crossEv.status).toBe(404);
    expect(missingEv.status).toBe(404);
    expect(crossEv.text).toBe(missingEv.text);

    // Unowned resource remote request returns 404 and does not claim.
    const unowned = await rawHttp(h.handle.port, {
      method: 'POST', path: '/api/v1/gates/g-unowned/resolve', headers: authHeaders(h, aDev1), body: { choice: 'approve' }, origin: h.handle.publicOrigin,
    });
    expect(unowned.status).toBe(404);

    // BOLA deny audit written.
    expect(h.audit.some((a) => a.outcome === 'deny' && (a.riskClass === 'medium' || a.risk_class === 'medium'))).toBe(true);

    // BOPLA strict rejection of actorPrincipalId / accountId / scopes in bodies -> 400.
    for (const extra of [{ actorPrincipalId: 'x' }, { accountId: 'acc-B' }, { scopes: ['admin:pair'] }]) {
      const r = await rawHttp(h.handle.port, {
        method: 'POST', path: '/api/v1/tasks', headers: authHeaders(h, aDev1), body: { goal: 'hello', ...extra }, origin: h.handle.publicOrigin,
      });
      expect(r.status).toBe(400);
    }
  });

  it('enforces exchange burst 429 at 6th, idempotency replay once, session revoke SSE close <=5s, traversal block and CSP parity', async () => {
    const h = await makeHarness();

    // Exchange 6th burst -> 429 (first 5 are 401 invalid invites).
    for (let i = 1; i <= 6; i += 1) {
      const r = await rawHttp(h.handle.port, {
        method: 'POST', path: '/api/v1/session/exchange', body: { token: `bad-token-${i}` }, origin: h.handle.publicOrigin,
      });
      if (i < 6) expect(r.status).toBe(401);
      else expect(r.status).toBe(429);
    }

    // Fresh harness for idempotency + SSE + static (avoid exchange bucket consumption).
    const h2 = await makeHarness();
    h2.gates.set('g-idem', { id: 'g-idem', title: 'idem', status: 'open', riskClass: 'low', ownerAccountId: 'account-local-owner' });
    addInvite(h2, 'inv-idem', { defaultScopes: ['gate:read', 'gate:resolve', 'task:read', 'evidence:read'] });
    const s = await exchange(h2, 'inv-idem');

    const fixedIdem = 'fixed-idempotency-key-001';
    const r1 = await rawHttp(h2.handle.port, {
      method: 'POST', path: '/api/v1/gates/g-idem/resolve', headers: { ...authHeaders(h2, s), 'Idempotency-Key': fixedIdem }, body: { choice: 'approve' }, origin: h2.handle.publicOrigin,
    });
    const r2 = await rawHttp(h2.handle.port, {
      method: 'POST', path: '/api/v1/gates/g-idem/resolve', headers: { ...authHeaders(h2, s), 'Idempotency-Key': fixedIdem }, body: { choice: 'approve' }, origin: h2.handle.publicOrigin,
    });
    expect(r1.status).toBe(200);
    expect(r2.status).toBe(200);
    expect(h2.resolveGateSpy).toHaveBeenCalledTimes(1); // underlying resolveGate executed ONCE

    // SSE stream establish, then revoke session -> stream closes in <=5s and new requests 401 immediately.
    const sessionId = String(Array.from(h2.sessionStore.byId.values())[0].sessionId);
    const sseClosed = new Promise<number>((resolve, reject) => {
      const req = http.request({
        host: '127.0.0.1', port: h2.handle.port, method: 'GET', path: '/api/v1/events',
        headers: { Cookie: s.cookie, Host: `127.0.0.1:${h2.handle.port}` },
      }, (res) => {
        expect(res.headers['content-type']).toContain('text/event-stream');
        res.on('data', () => undefined);
        res.on('end', () => resolve(Date.now()));
        res.on('close', () => resolve(Date.now()));
      });
      req.on('error', () => resolve(Date.now()));
      req.end();
      setTimeout(() => { req.destroy(); reject(new Error('SSE did not close within timeout')); }, 4500);
    });

    await new Promise((r) => setTimeout(r, 200));
    const tRevoke = Date.now();
    await h2.handle.revokeSession(sessionId);
    const tClosed = await sseClosed;
    expect(tClosed - tRevoke).toBeLessThan(5000);

    const afterRevoke = await rawHttp(h2.handle.port, { method: 'GET', path: '/api/v1/gates', headers: { Cookie: s.cookie } });
    expect(afterRevoke.status).toBe(401);

    // Path traversal blocked.
    const trav = await rawHttp(h2.handle.port, { path: '/..%2f..%2fetc%2fpasswd' });
    expect([400, 404]).toContain(trav.status);
    expect(trav.text).not.toContain('root:');

    // Static hosting security headers & identical file hash with M2 serveStaticFile.
    const staticIndex = await rawHttp(h2.handle.port, { path: '/' });
    expect(staticIndex.status).toBe(200);
    const csp = String(staticIndex.headers['content-security-policy'] ?? '');
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp).toContain("script-src 'self'");
    expect(staticIndex.headers['x-frame-options']).toBe('DENY');

    const m2Hash = await new Promise<string>((resolve, reject) => {
      const srv = http.createServer((req, res) => {
        void serveStaticFile(req, res, path.resolve(process.cwd(), 'clients/web'));
      });
      srv.listen(0, '127.0.0.1', async () => {
        try {
          const p = (srv.address() as { port: number }).port;
          const r = await rawHttp(p, { path: '/' });
          await new Promise<void>((resDone) => srv.close(() => resDone()));
          resolve(cryptoHash(r.text));
        } catch (e) { srv.close(); reject(e); }
      });
    });
    expect(cryptoHash(staticIndex.text)).toBe(m2Hash);
  });

  it('mounts exactly the union of 7 WEB_API_ROUTES and 7 REMOTE_SECURITY_ROUTES keys without overlap', () => {
    const webKeys = Object.keys(WEB_API_ROUTES);
    const secKeys = Object.keys(REMOTE_SECURITY_ROUTES);
    expect(webKeys).toHaveLength(7);
    expect(secKeys).toHaveLength(7);
    expect(WEB_ROUTE_KEYS).toEqual(webKeys.slice().sort());
    expect(SECURITY_ROUTE_KEYS).toEqual(secKeys.slice().sort());
    const overlap = webKeys.filter((k) => secKeys.includes(k));
    expect(overlap).toEqual([]);
    const mountedKeys = REMOTE_ROUTE_TABLE.map((r) => r.key).sort();
    expect(mountedKeys).toEqual([...webKeys, ...secKeys].sort());
  });
});

function cryptoHash(text: string): string {
  return sha256Hex(text);
}
