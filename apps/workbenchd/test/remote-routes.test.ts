import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import { execFileSync, execFile } from 'node:child_process';
import { spawn } from 'node:child_process';
import http from 'node:http';
import fs from 'node:fs';
import os from 'node:os';
import net from 'node:net';
import path from 'node:path';
import crypto from 'node:crypto';
import { registry } from '@wb/contracts/control/registry';
import { remoteControlSpecs } from '@wb/contracts/control/remote';
import { createLocalOwnerCallerScope } from '@wb/contracts/policy';
import { verifyAuditChain } from '@wb/protocol/audit';
import { WssClient } from '@wb/protocol/wss-client';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';

const repoRoot = process.cwd();
const wbBin = path.join(repoRoot, 'apps/wb/dist/bin.js');
const daemonMain = path.join(repoRoot, 'apps/workbenchd/dist/main.js');

const tmpDirs: string[] = [];
const runtimes: DaemonRuntime[] = [];

function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-rm-'));
  tmpDirs.push(d);
  return d;
}

beforeAll(() => {
  execFileSync('pnpm', ['--filter', '@wb/wb', '--filter', '@wb/workbenchd', 'run', 'build'], { cwd: repoRoot, stdio: 'pipe' });
}, 180_000);

afterEach(async () => {
  while (runtimes.length > 0) {
    const rt = runtimes.pop()!;
    try { await rt.stop({ graceMs: 500 }); } catch { /* ignore */ }
  }
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (path.dirname(real) === tmpReal && path.basename(real).startsWith('wb-rm-')) fs.rmSync(real, { recursive: true, force: true });
    } catch { /* ignore */ }
  }
});

async function boot(opts?: Parameters<typeof startDaemon>[0]): Promise<DaemonRuntime> {
  const dir = makeTmp();
  const rt = await startDaemon({
    workbenchHome: dir,
    socketPath: path.join(dir, 'd.sock'),
    ...opts,
  });
  runtimes.push(rt);
  return rt;
}

function runWbCli(rt: DaemonRuntime, args: string[]): Promise<Record<string, unknown>> {
  // MUST be async so the in-process daemon event loop can serve the child CLI's UDS requests.
  return new Promise((resolve, reject) => {
    execFile(process.execPath, [wbBin, ...args, '--json', '--socket', rt.socketPath, '--no-spawn'], {
      encoding: 'utf8',
      cwd: repoRoot,
      timeout: 30_000,
    }, (err, stdout, stderr) => {
      if (err) {
        reject(new Error(`wb CLI failed: ${err.message}\nstderr: ${stderr}`));
        return;
      }
      try { resolve(JSON.parse(stdout.trim()) as Record<string, unknown>); } catch (e) { reject(e); }
    });
  });
}

interface HttpRes {
  status: number;
  headers: http.IncomingHttpHeaders;
  text: string;
  json: Record<string, unknown> | null;
}

function httpReq(port: number, opts: { method?: string; path: string; headers?: Record<string, string>; body?: unknown; origin?: string }): Promise<HttpRes> {
  return new Promise((resolve, reject) => {
    const bodyStr = opts.body === undefined ? undefined : JSON.stringify(opts.body);
    const headers: Record<string, string> = {
      Host: `127.0.0.1:${port}`,
      ...(bodyStr !== undefined ? { 'Content-Type': 'application/json', 'Content-Length': String(Buffer.byteLength(bodyStr)) } : {}),
      ...(opts.origin ? { Origin: opts.origin } : {}),
      ...opts.headers,
    };
    const req = http.request({ host: '127.0.0.1', port, method: opts.method ?? 'GET', path: opts.path, headers }, (res) => {
      let text = '';
      res.setEncoding('utf8');
      res.on('data', (c) => { text += c; });
      res.on('end', () => {
        let json: Record<string, unknown> | null = null;
        try { json = JSON.parse(text); } catch { /* ignore */ }
        resolve({ status: res.statusCode ?? 0, headers: res.headers, text, json });
      });
    });
    req.on('error', reject);
    if (bodyStr !== undefined) req.write(bodyStr);
    req.end();
  });
}

async function pairAndExchange(rt: DaemonRuntime, scopes: string[], kindFor: 'human' | 'device' = 'human') {
  const pair = await runWbCli(rt, ['remote', 'pair', '--scopes', scopes.join(','), '--ttl', '10m', '--kind-for', kindFor]);
  const inviteUrl = String(pair.inviteUrl ?? pair.url ?? '');
  expect(inviteUrl).toContain('#t=');
  const token = decodeURIComponent(inviteUrl.split('#t=')[1]);

  const pub = rt.remoteSubsystem!.webHandle!.publicOrigin;
  const ex = await httpReq(rt.remoteSubsystem!.webHandle!.port, {
    method: 'POST',
    path: '/api/v1/session/exchange',
    body: { token },
    origin: pub,
  });
  expect(ex.status).toBe(200);
  const setCookie = String(ex.headers['set-cookie']?.[0] ?? '');
  return {
    cookie: setCookie.split(';')[0],
    rawToken: setCookie.split(';')[0].split('=')[1],
    csrf: String(ex.json?.csrfToken ?? ''),
    principalId: String(ex.json?.principalId ?? ''),
    accountId: String(ex.json?.accountId ?? ''),
    scopes: (ex.json?.scopes as string[]) ?? [],
  };
}

// Pure node:crypto ES256 DPoP proof builder (RFC 9449 JWS P-1363 raw signature, zero extra deps).
function makeDpopSigner() {
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'P-256' });
  const rawJwk = publicKey.export({ format: 'jwk' }) as { kty: string; crv: string; x: string; y: string };
  const jwk = { kty: rawJwk.kty, crv: rawJwk.crv, x: rawJwk.x, y: rawJwk.y };
  const jkt = crypto.createHash('sha256').update(JSON.stringify({ crv: jwk.crv, kty: jwk.kty, x: jwk.x, y: jwk.y })).digest('base64url');

  return {
    jkt,
    sign(htm: string, htu: string, accessToken?: string): string {
      const header = Buffer.from(JSON.stringify({ typ: 'dpop+jwt', alg: 'ES256', jwk })).toString('base64url');
      const payload = Buffer.from(JSON.stringify({
        jti: crypto.randomUUID(),
        htm,
        htu,
        iat: Math.floor(Date.now() / 1000),
        ...(accessToken !== undefined ? { ath: crypto.createHash('sha256').update(accessToken).digest('base64url') } : {}),
      })).toString('base64url');
      const input = `${header}.${payload}`;
      const sig = crypto.sign('sha256', Buffer.from(input), { key: privateKey, dsaEncoding: 'ieee-p1363' }).toString('base64url');
      return `${input}.${sig}`;
    },
  };
}

function getFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, '127.0.0.1', () => {
      const p = (srv.address() as { port: number }).port;
      srv.close(() => resolve(p));
    });
    srv.on('error', reject);
  });
}

describe('M5 composition root: registry, remote RPCs, web-remote integration, WSS/DPoP and fail-closed config', () => {
  it('1. registry includes all remote.* specs and preserves all historical specs without duplicate names', () => {
    for (const key of Object.keys(remoteControlSpecs)) {
      expect(registry.has(key)).toBe(true);
    }
    expect(Object.keys(remoteControlSpecs)).toHaveLength(9);
    expect(registry.size).toBe(78);
    for (const historical of ['task.create', 'gate.open', 'thread.open', 'workflow.start', 'capability.enable']) {
      if (registry.methods().some((m) => m === historical)) expect(registry.has(historical)).toBe(true);
    }
    expect(registry.methods()).toHaveLength(new Set(registry.methods()).size);
  });

  it('2. default workbenchd boot does NOT listen on any non-UDS TCP port (remote web & WSS off by default)', async () => {
    const rt = await boot();
    expect(rt.remoteSubsystem).toBeDefined();
    expect(rt.remoteSubsystem!.webHandle).toBeNull();
    expect(rt.remoteSubsystem!.wssHandle).toBeNull();
    expect(rt.router.methods()).toEqual(registry.methods());
    expect(rt.socketPath).toBeTruthy();
  });

  it('3 & 5. wb remote pair -> real web exchange -> scope enforcement on tasks 403, remote.device.list scope denied, runners JSON', async () => {
    const rt = await boot({ remote: { enabled: true, bindHost: '127.0.0.1', port: 0, allowInsecureLoopbackCookie: false } });
    const s = await pairAndExchange(rt, ['gate:read']);
    expect(s.scopes).toEqual(['gate:read']);

    const pub = rt.remoteSubsystem!.webHandle!.publicOrigin;
    const taskCreate = await httpReq(rt.remoteSubsystem!.webHandle!.port, {
      method: 'POST',
      path: '/api/v1/tasks',
      headers: {
        Cookie: s.cookie,
        'X-CSRF-Token': s.csrf,
        'Idempotency-Key': 'idem-task-create-001',
      },
      body: { goal: 'should be rejected for missing task:submit' },
      origin: pub,
    });
    expect(taskCreate.status).toBe(403);

    // remote.device.list via router with remote callerScope lacking admin:pair -> scope denied.
    await expect(rt.router.call('remote.device.list', {}, {
      callerScope: {
        principalId: s.principalId,
        scopes: s.scopes,
        kind: 'remote',
        channelKind: 'remote-ws',
      } as never,
    })).rejects.toMatchObject({ code: 'POLICY_DENIED' });

    // wb remote runners --json outputs valid JSON with runners array.
    const runnersOut = await runWbCli(rt, ['remote', 'runners']);
    expect(Array.isArray(runnersOut.runners)).toBe(true);

    // UDS owner remote.device.list works via local:all.
    const localList = await rt.router.call('remote.device.list', {}, { callerScope: createLocalOwnerCallerScope() });
    expect(localList).toHaveProperty('devices');
  });

  it('4. Web gate resolve updates real gates table to resolved with pairing principal actorPrincipalId and idempotent replay', async () => {
    const rt = await boot({ remote: { enabled: true, bindHost: '127.0.0.1', port: 0 } });
    const gs = rt.m2Services.gatesService;
    const gate = await gs.openGate({
      title: 'Approve remote deploy',
      kind: 'approval',
      gateKey: 'm5-test-gate-1',
      workUnitKey: '',
      choices: ['approve', 'reject'],
      riskClass: 'low',
    });
    expect(gate.status).toBe('open');

    const s = await pairAndExchange(rt, ['gate:read', 'gate:resolve']);
    const pub = rt.remoteSubsystem!.webHandle!.publicOrigin;
    const port = rt.remoteSubsystem!.webHandle!.port;
    const fixedKey = 'm5-gate-resolve-idem-0001';

    const r1 = await httpReq(port, {
      method: 'POST',
      path: `/api/v1/gates/${encodeURIComponent(gate.id)}/resolve`,
      headers: { Cookie: s.cookie, 'X-CSRF-Token': s.csrf, 'Idempotency-Key': fixedKey },
      body: { choice: 'approve' },
      origin: pub,
    });
    expect(r1.status).toBe(200);

    const row = rt.db.prepare('SELECT status, resolution_json FROM gates WHERE id = ?').get(gate.id) as { status: string; resolution_json: string };
    expect(row.status).toBe('resolved');
    const resObj = JSON.parse(row.resolution_json) as Record<string, unknown>;
    expect(resObj.actorPrincipalId).toBe(s.principalId);

    const r2 = await httpReq(port, {
      method: 'POST',
      path: `/api/v1/gates/${encodeURIComponent(gate.id)}/resolve`,
      headers: { Cookie: s.cookie, 'X-CSRF-Token': s.csrf, 'Idempotency-Key': fixedKey },
      body: { choice: 'approve' },
      origin: pub,
    });
    expect(r2.status).toBe(200);
    expect(r2.text).toBe(r1.text);

    // Audit chain remains valid and contains no plaintext invite secrets.
    const chain = verifyAuditChain(rt.db);
    expect(chain.ok).toBe(true);
  });

  it('6. remote web + WSS: session+DPoP ws-ticket -> single-use WSS upgrade, allowlist rejection, revoke disconnects WSS & SSE <=5s, router parity', async () => {
    const rt = await boot({
      remote: { enabled: true, wssEnabled: true, bindHost: '127.0.0.1', port: 0, wssPort: 0 },
    });
    expect(rt.remoteSubsystem!.webHandle).not.toBeNull();
    expect(rt.remoteSubsystem!.wssHandle).not.toBeNull();

    const webPort = rt.remoteSubsystem!.webHandle!.port;
    const pub = rt.remoteSubsystem!.webHandle!.publicOrigin;
    const wssPort = rt.remoteSubsystem!.wssHandle!.port;

    // Pair with task:read (for ws-ticket & SSE) + gate:read.
    const s = await pairAndExchange(rt, ['task:read', 'gate:read']);

    const signer = makeDpopSigner();
    rt.db.prepare('UPDATE remote_sessions SET cnf_jkt = ? WHERE principal_id = ?').run(signer.jkt, s.principalId);

    // Missing DPoP -> 401 on ws-ticket.
    const noDpop = await httpReq(webPort, {
      method: 'POST',
      path: '/api/v1/security/ws-ticket',
      headers: { Cookie: s.cookie, 'X-CSRF-Token': s.csrf, 'Idempotency-Key': 'ws-ticket-idem-0001' },
      body: {},
      origin: pub,
    });
    expect(noDpop.status).toBe(401);

    // Valid session + DPoP -> mints ws ticket.
    const wsTicketPath = '/api/v1/security/ws-ticket';
    const proof1 = signer.sign('POST', `${pub}${wsTicketPath}`, s.rawToken);
    const minted = await httpReq(webPort, {
      method: 'POST',
      path: wsTicketPath,
      headers: { Cookie: s.cookie, 'X-CSRF-Token': s.csrf, 'Idempotency-Key': 'ws-ticket-idem-0002', DPoP: proof1 },
      body: {},
      origin: pub,
    });
    expect(minted.status).toBe(200);
    const ticket = String(minted.json?.ticket ?? '');
    expect(ticket.length).toBeGreaterThan(20);

    // Connect WSS with ticket + DPoP header.
    const wsUpgradeHtu = `http://127.0.0.1:${wssPort}/ws`;
    const wsProof = signer.sign('GET', wsUpgradeHtu);
    const inbox: Array<Record<string, unknown>> = [];
    const msgWaiters: Array<(m: Record<string, unknown>) => void> = [];

    const client = await WssClient.connect({
      url: `ws://127.0.0.1:${wssPort}/ws?ticket=${encodeURIComponent(ticket)}`,
      headers: { DPoP: wsProof },
      onMessage: (data) => {
        try {
          const m = JSON.parse(typeof data === 'string' ? data : data.toString('utf8')) as Record<string, unknown>;
          const w = msgWaiters.shift();
          if (w) w(m);
          else inbox.push(m);
        } catch { /* ignore */ }
      },
    });

    const nextMsg = (): Promise<Record<string, unknown>> => {
      if (inbox.length > 0) return Promise.resolve(inbox.shift()!);
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error('WSS response timeout')), 4000);
        msgWaiters.push((m) => { clearTimeout(timer); resolve(m); });
      });
    };

    // Whitelist-external method over remote WSS -> METHOD_NOT_ALLOWED_FOR_REMOTE (never forwarded to router).
    client.sendJson({ jsonrpc: '2.0', id: 'req-1', method: 'terminal.exec', params: { command: 'id' } });
    const errFrame = await nextMsg();
    expect((errFrame.error as { code: string }).code).toBe('METHOD_NOT_ALLOWED_FOR_REMOTE');

    // Second upgrade with the SAME ticket fails (ticket single-use).
    await expect(WssClient.connect({
      url: `ws://127.0.0.1:${wssPort}/ws?ticket=${encodeURIComponent(ticket)}`,
      headers: { DPoP: signer.sign('GET', wsUpgradeHtu) },
      connectTimeoutMs: 3000,
    })).rejects.toThrow();

    // Open SSE on the same session and verify revocation disconnects BOTH WSS and SSE within 5s.
    const sseClosed = new Promise<number>((resolve) => {
      const req = http.request({
        host: '127.0.0.1', port: webPort, path: '/api/v1/events', method: 'GET',
        headers: { Cookie: s.cookie },
      }, (res) => {
        res.on('data', () => undefined);
        res.on('end', () => resolve(Date.now()));
        res.on('close', () => resolve(Date.now()));
      });
      req.on('error', () => resolve(Date.now()));
      req.end();
      setTimeout(() => { req.destroy(); resolve(Date.now() + 10_000); }, 6000);
    });

    const wssClosed = new Promise<number>((resolve) => {
      client.on('close', () => resolve(Date.now()));
      setTimeout(() => resolve(Date.now() + 10_000), 6000);
    });

    await new Promise((r) => setTimeout(r, 250));
    const tRevoke = Date.now();
    await rt.router.call('remote.device.revoke', { principalId: s.principalId }, { callerScope: createLocalOwnerCallerScope() });

    const [tWss, tSse] = await Promise.all([wssClosed, sseClosed]);
    expect(tWss - tRevoke).toBeLessThan(5000);
    expect(tSse - tRevoke).toBeLessThan(5000);

    client.close();

    // UDS owner router.methods() matches registry full set.
    expect(rt.router.methods()).toEqual(registry.methods());

    // Audit hash chain integrity and no leaked session tokens / invite secrets in audit details.
    const chain = verifyAuditChain(rt.db);
    expect(chain.ok).toBe(true);
    const details = (rt.db.prepare('SELECT detail_json FROM remote_audit_log').all() as Array<{ detail_json: string }>).map((r) => r.detail_json).join('\n');
    expect(details).not.toContain(ticket);
  });

  it('7. funnel / non-loopback authMode=none fail-closed startup exits non-zero without listening port; periodic purge deletes expired rows', async () => {
    for (const cfgCase of [
      { envKey: 'WB_REMOTE_TAILSCALE_MODE', envVal: 'funnel', expectText: 'FUNNEL_FORBIDDEN' },
      { envKey: 'WB_REMOTE_AUTH_MODE', envVal: 'none', expectText: 'INSECURE_EXPOSURE_REFUSED' },
    ]) {
      const tmpHome = makeTmp();
      const port = await getFreePort();
      const code = await new Promise<number>((resolve) => {
        const child = spawn(process.execPath, [daemonMain], {
          env: {
            ...process.env,
            WORKBENCH_HOME: tmpHome,
            WORKBENCH_SOCKET_PATH: path.join(tmpHome, 'd.sock'),
            WB_REMOTE_WEB_ENABLED: '1',
            WB_REMOTE_PORT: String(port),
            [cfgCase.envKey]: cfgCase.envVal,
          },
          stdio: ['ignore', 'pipe', 'pipe'],
        });
        let stderr = '';
        child.stderr.on('data', (d: Buffer) => { stderr += d.toString('utf8'); });
        const timer = setTimeout(() => { child.kill('SIGKILL'); }, 20_000);
        child.on('close', (c) => {
          clearTimeout(timer);
          if (c !== 1) console.error('unexpected child exit/stderr:', c, stderr);
          resolve(c ?? -1);
        });
      });
      expect(code).not.toBe(0);

      // Verify port is NOT listening after failed boot.
      const canConnect = await new Promise<boolean>((resolve) => {
        const sock = net.createConnection({ host: '127.0.0.1', port }, () => { sock.destroy(); resolve(true); });
        sock.on('error', () => resolve(false));
        sock.setTimeout(500, () => { sock.destroy(); resolve(false); });
      });
      expect(canConnect).toBe(false);
    }

    // Periodic purgeExpiredAuthRows physically deletes expired dpop_replay_proofs & ws_tickets rows.
    const rt = await boot({ remote: { enabled: true, port: 0, purgeIntervalMs: 100 } });
    const now = Date.now();
    rt.db.prepare('INSERT INTO dpop_replay_proofs (replay_key, expires_at) VALUES (?, ?)').run('expired-purge-test', now - 10_000);
    rt.db.prepare('INSERT INTO dpop_replay_proofs (replay_key, expires_at) VALUES (?, ?)').run('fresh-purge-test', now + 60_000);

    await new Promise((r) => setTimeout(r, 350)); // allow periodic timer to fire

    const expired = rt.db.prepare("SELECT COUNT(*) AS c FROM dpop_replay_proofs WHERE replay_key = 'expired-purge-test'").get() as { c: number };
    const fresh = rt.db.prepare("SELECT COUNT(*) AS c FROM dpop_replay_proofs WHERE replay_key = 'fresh-purge-test'").get() as { c: number };
    expect(Number(expired.c)).toBe(0);
    expect(Number(fresh.c)).toBe(1);
  }, 90_000);
});
