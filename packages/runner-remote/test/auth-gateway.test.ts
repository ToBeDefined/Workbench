import { afterEach, describe, expect, it } from 'vitest';
import http from 'node:http';
import net from 'node:net';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { startAuthGateway, type AuthGatewayHandle } from '../src/auth-gateway/server.js';
import { GatewayBudget } from '../src/auth-gateway/budget.js';
import { renderRunnerModelsYml, writeRunnerModelsYmlFile } from '../src/auth-gateway/models-config.js';

const FAKE_SECRET = 'sk-test-fake-secret';
const PREFIX = 'wb-auth-gw-';
const tmpDirs: string[] = [];
const gateways: AuthGatewayHandle[] = [];
const httpServers: http.Server[] = [];

interface UpstreamRecord {
  headers: http.IncomingHttpHeaders;
  body: Record<string, unknown>;
  path: string;
}

function makeUpstream(opts: { sseSlow?: boolean } = {}): Promise<{ url: string; records: UpstreamRecord[]; server: http.Server; closeCount: () => number }> {
  const records: UpstreamRecord[] = [];
  let closes = 0;

  const server = http.createServer((req, res) => {
    res.on('close', () => { closes += 1; });
    const chunks: Buffer[] = [];
    req.on('data', (c: Buffer) => chunks.push(c));
    req.on('end', () => {
      let body: Record<string, unknown> = {};
      try { body = JSON.parse(Buffer.concat(chunks).toString('utf8')) as Record<string, unknown>; } catch { /* keep empty */ }
      records.push({ headers: { ...req.headers }, body, path: req.url ?? '' });

      if (body.echoCredentialOn401 === true) {
        res.writeHead(401, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ error: `invalid upstream credential ${FAKE_SECRET} rejected` }));
        return;
      }

      if (body.stream === true || opts.sseSlow) {
        res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
        res.write(`event: message_start\ndata: {"type":"message_start","message":{"usage":{"input_tokens":40,"output_tokens":1}}}\n\n`);
        let ticks = 0;
        const timer = setInterval(() => {
          ticks += 1;
          if (res.writableEnded || res.destroyed) { clearInterval(timer); return; }
          res.write(`event: message_delta\ndata: {"type":"message_delta","usage":{"output_tokens":5},"idx":${ticks}}\n\n`);
          if (ticks >= 400) {
            clearInterval(timer);
            res.end(`event: message_stop\ndata: {"type":"message_stop"}\n\n`);
          }
        }, 40);
        res.on('close', () => clearInterval(timer));
        return;
      }

      const usage = (body.mockUsage as Record<string, number> | undefined) ?? { input_tokens: 50, output_tokens: 20 };
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ id: 'msg_fake_1', type: 'message', content: [{ type: 'text', text: 'fake-ok' }], usage }));
    });
  });
  httpServers.push(server);
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => {
      const addr = server.address() as { port: number };
      resolve({ url: `http://127.0.0.1:${addr.port}`, records, server, closeCount: () => closes });
    });
  });
}

afterEach(async () => {
  for (const gw of gateways.splice(0)) {
    try { await gw.close(); } catch { /* ignore */ }
  }
  for (const s of httpServers.splice(0)) {
    (s as unknown as { closeAllConnections?: () => void }).closeAllConnections?.();
    await new Promise<void>((r) => s.close(() => r()));
  }
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (path.dirname(real) === tmpReal && path.basename(real).startsWith(PREFIX)) fs.rmSync(real, { recursive: true, force: true });
    } catch { /* ignore */ }
  }
});

describe('omp auth-gateway credential proxy, allowlist, budget and SSRF hardening', () => {
  it('injects upstream credential, strips client gateway token/cookie/keys, and supports both Authorization and x-api-key', async () => {
    const up = await makeUpstream();
    let credHeader: 'Authorization' | 'x-api-key' = 'x-api-key';
    const gw = await startAuthGateway({
      upstreamBaseUrl: up.url,
      credentialProvider: () => ({ headerName: credHeader, headerValue: credHeader === 'x-api-key' ? FAKE_SECRET : `Bearer ${FAKE_SECRET}` }),
      allowedModels: ['claude-test-model'],
      budget: new GatewayBudget(),
    });
    gateways.push(gw);

    const token = gw.budget.issueBindingToken({ bindingId: 'b1', budgetUsd: 5 });
    const r1 = await fetch(`${gw.baseUrl}/v1/messages`, {
      method: 'POST',
      headers: {
        authorization: `Bearer ${token}`,
        'x-api-key': token,
        cookie: 'session=should-not-forward',
        'content-type': 'application/json',
        'anthropic-version': '2023-06-01',
      },
      body: JSON.stringify({ model: 'claude-test-model', max_tokens: 50, messages: [{ role: 'user', content: 'hi' }] }),
    });
    expect(r1.status).toBe(200);
    await r1.json();
    expect(up.records).toHaveLength(1);
    const rec1 = up.records[0];
    expect(rec1.headers['x-api-key']).toBe(FAKE_SECRET);
    expect(rec1.headers.cookie).toBeUndefined();
    expect(rec1.headers.host).not.toContain(String(gw.port)); // host rewritten to upstream host:port, no cookie/token leak
    expect(JSON.stringify(rec1.headers)).not.toContain(token);

    credHeader = 'Authorization';
    const r2 = await fetch(`${gw.baseUrl}/v1/messages`, {
      method: 'POST',
      headers: { 'x-api-key': token, 'content-type': 'application/json' },
      body: JSON.stringify({ model: 'claude-test-model', max_tokens: 50, messages: [] }),
    });
    expect(r2.status).toBe(200);
    await r2.json();
    expect(up.records[1].headers.authorization).toBe(`Bearer ${FAKE_SECRET}`);
    expect(JSON.stringify(up.records[1].headers)).not.toContain(token);
  });

  it('rejects non-allowlisted or invalid model names without sending any request upstream', async () => {
    const up = await makeUpstream();
    const gw = await startAuthGateway({
      upstreamBaseUrl: up.url,
      credentialProvider: () => ({ headerName: 'x-api-key', headerValue: FAKE_SECRET }),
      allowedModels: ['claude-test-model'],
    });
    gateways.push(gw);
    const token = gw.budget.issueBindingToken({ bindingId: 'b-model' });

    for (const badModel of ['gpt-evil', '', 'm'.repeat(129), 'claude\ntest']) {
      const r = await fetch(`${gw.baseUrl}/v1/messages`, {
        method: 'POST',
        headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
        body: JSON.stringify({ model: badModel, max_tokens: 10 }),
      });
      expect(r.status).toBeGreaterThanOrEqual(400);
    }
    // Non-string model.
    const rNonStr = await fetch(`${gw.baseUrl}/v1/messages`, {
      method: 'POST',
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      body: JSON.stringify({ model: 12345, max_tokens: 10 }),
    });
    expect(rNonStr.status).toBe(400);
    expect(up.records).toHaveLength(0);
  });

  it('enforces per-binding budget ceiling after first usage post-check while other bindings continue', async () => {
    const up = await makeUpstream();
    const gw = await startAuthGateway({
      upstreamBaseUrl: up.url,
      credentialProvider: () => ({ headerName: 'x-api-key', headerValue: FAKE_SECRET }),
      allowedModels: ['claude-test-model'],
    });
    gateways.push(gw);

    const tBudget = gw.budget.issueBindingToken({ bindingId: 'b-cheap', budgetUsd: 0.01 });
    const tOther = gw.budget.issueBindingToken({ bindingId: 'b-rich', budgetUsd: 10 });

    // First request estimates ~ $0.0015 < $0.01, actual usage = 1000*3/1e6 + 600*15/1e6 = $0.012.
    const r1 = await fetch(`${gw.baseUrl}/v1/messages`, {
      method: 'POST',
      headers: { authorization: `Bearer ${tBudget}`, 'content-type': 'application/json' },
      body: JSON.stringify({ model: 'claude-test-model', max_tokens: 100, mockUsage: { input_tokens: 1000, output_tokens: 600 } }),
    });
    expect(r1.status).toBe(200);
    await r1.json();

    const beforeCount = up.records.length;
    const r2 = await fetch(`${gw.baseUrl}/v1/messages`, {
      method: 'POST',
      headers: { authorization: `Bearer ${tBudget}`, 'content-type': 'application/json' },
      body: JSON.stringify({ model: 'claude-test-model', max_tokens: 100 }),
    });
    expect(r2.status).toBe(402);
    expect(up.records.length).toBe(beforeCount); // blocked before hitting upstream

    const rOther = await fetch(`${gw.baseUrl}/v1/messages`, {
      method: 'POST',
      headers: { authorization: `Bearer ${tOther}`, 'content-type': 'application/json' },
      body: JSON.stringify({ model: 'claude-test-model', max_tokens: 100 }),
    });
    expect(rOther.status).toBe(200);
    await rOther.json();
    expect(up.records.length).toBe(beforeCount + 1);
  });

  it('aborts upstream SSE fetch on client mid-stream abort and never leaks upstream key', async () => {
    const up = await makeUpstream();
    const gw = await startAuthGateway({
      upstreamBaseUrl: up.url,
      credentialProvider: () => ({ headerName: 'x-api-key', headerValue: FAKE_SECRET }),
      allowedModels: ['claude-test-model'],
    });
    gateways.push(gw);
    const token = gw.budget.issueBindingToken({ bindingId: 'b-sse' });

    const controller = new AbortController();
    const resp = await fetch(`${gw.baseUrl}/v1/messages`, {
      method: 'POST',
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      body: JSON.stringify({ model: 'claude-test-model', stream: true }),
      signal: controller.signal,
    });
    expect(resp.status).toBe(200);
    expect(resp.headers.get('content-type')).toContain('text/event-stream');

    const reader = resp.body!.getReader();
    const first = await reader.read();
    const firstText = new TextDecoder().decode(first.value ?? new Uint8Array());
    expect(firstText).not.toContain(FAKE_SECRET);

    const beforeCloses = up.closeCount();
    controller.abort();
    await reader.read().catch(() => ({ done: true }));

    // Upstream slow stream runs 16s if NOT aborted; assert cancellation closes it promptly (<2s).
    const start = Date.now();
    while (up.closeCount() <= beforeCloses && Date.now() - start < 2000) {
      await new Promise((r) => setTimeout(r, 15));
    }
    expect(up.closeCount()).toBeGreaterThan(beforeCloses);
    expect(Date.now() - start).toBeLessThan(1500);
  });

  it('ignores malicious baseUrl body fields and x-base-url headers, rejects absolute/proxy paths, never hits attacker server', async () => {
    const primary = await makeUpstream();
    const attacker = await makeUpstream();
    const securityEvents: string[] = [];
    const gw = await startAuthGateway({
      upstreamBaseUrl: primary.url,
      credentialProvider: () => ({ headerName: 'x-api-key', headerValue: FAKE_SECRET }),
      allowedModels: ['claude-test-model'],
      onSecurityEvent: (e) => securityEvents.push(e.type),
    });
    gateways.push(gw);
    const token = gw.budget.issueBindingToken({ bindingId: 'b-ssrf' });

    const r1 = await fetch(`${gw.baseUrl}/v1/messages`, {
      method: 'POST',
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json', 'x-base-url': attacker.url },
      body: JSON.stringify({ model: 'claude-test-model', max_tokens: 10, baseUrl: attacker.url, apiBase: attacker.url, upstream: 'https://attacker.example' }),
    });
    expect(r1.status).toBe(200);
    await r1.json();
    expect(primary.records).toHaveLength(1);
    expect(attacker.records).toHaveLength(0);

    // Absolute URL / scheme-relative request-line targets rejected raw at socket level.
    for (const rawTarget of ['//evil.example/x', `http://${new URL(attacker.url).host}/v1/messages`]) {
      const status = await new Promise<number>((resolve, reject) => {
        const sock = net.createConnection({ host: '127.0.0.1', port: gw.port }, () => {
          const payload = JSON.stringify({ model: 'claude-test-model' });
          sock.write(`POST ${rawTarget} HTTP/1.1\r\nHost: 127.0.0.1:${gw.port}\r\nAuthorization: Bearer ${token}\r\nContent-Type: application/json\r\nContent-Length: ${Buffer.byteLength(payload)}\r\nConnection: close\r\n\r\n${payload}`);
        });
        let data = '';
        sock.on('data', (c: Buffer) => { data += c.toString('utf8'); });
        sock.on('end', () => {
          const m = data.match(/^HTTP\/1\.1 (\d+)/);
          resolve(m ? Number(m[1]) : 0);
        });
        sock.on('error', reject);
      });
      expect(status).toBe(400);
    }

    // Non-allowlisted path also rejected without upstream call.
    const rOther = await fetch(`${gw.baseUrl}/v1/admin/delete`, {
      method: 'POST',
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      body: '{}',
    });
    expect(rOther.status).toBe(404);
    expect(attacker.records).toHaveLength(0);
    expect(primary.records).toHaveLength(1);
    expect(securityEvents).toContain('reject_proxy_absolute_path');
  });

  it('redacts real upstream API key echoed in upstream 401 error body', async () => {
    const up = await makeUpstream();
    const gw = await startAuthGateway({
      upstreamBaseUrl: up.url,
      credentialProvider: () => ({ headerName: 'x-api-key', headerValue: FAKE_SECRET }),
      allowedModels: ['claude-test-model'],
    });
    gateways.push(gw);
    const token = gw.budget.issueBindingToken({ bindingId: 'b-echo' });

    const r = await fetch(`${gw.baseUrl}/v1/messages`, {
      method: 'POST',
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      body: JSON.stringify({ model: 'claude-test-model', echoCredentialOn401: true }),
    });
    expect(r.status).toBe(401);
    const text = await r.text();
    expect(text).toContain('[REDACTED]');
    expect(text).not.toContain(FAKE_SECRET);
    expect(Number(gw.usageSnapshot().redactionCount)).toBeGreaterThanOrEqual(1);
  });

  it('generates YAML-JSON models.yml with {env:...} reference and 0600 file mode, never inline secret', () => {
    const yml = renderRunnerModelsYml({
      gatewayBaseUrl: 'http://127.0.0.1:12345/v1',
      providerModelEntries: [{ provider: 'anthropic', id: 'claude-test-model', contextWindow: 200000 }],
      defaultModel: 'anthropic/claude-test-model',
      bindingTokenEnvRef: 'WB_RUNNER_GW_TOKEN',
    });
    const parsed = JSON.parse(yml) as { providers: Record<string, { baseUrl: string; apiKey: string }>; defaultModel: string };
    expect(parsed.providers.anthropic.baseUrl).toBe('http://127.0.0.1:12345/v1');
    expect(parsed.providers.anthropic.apiKey).toBe('{env:WB_RUNNER_GW_TOKEN}');
    expect(yml).not.toContain('wb-gw-');

    const d = fs.mkdtempSync(path.join(os.tmpdir(), PREFIX));
    tmpDirs.push(d);
    const { filePath, cleanup } = writeRunnerModelsYmlFile({
      gatewayBaseUrl: 'http://127.0.0.1:12345',
      providerModelEntries: [{ id: 'claude-test-model', provider: 'anthropic' }],
      defaultModel: 'claude-test-model',
      bindingTokenEnvRef: 'WB_RUNNER_GW_TOKEN',
      filePath: path.join(d, 'models.yml'),
    });
    expect(fs.statSync(filePath).mode & 0o777).toBe(0o600);
    cleanup();
    expect(fs.existsSync(filePath)).toBe(false);
  });
});
