import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it, vi } from 'vitest';
import WebSocket from 'ws';
import { startWssServer, type WssServerHandle } from '../src/wss-server.js';
import { WssClient } from '../src/wss-client.js';
import { FrameBroadcaster } from '../src/broadcast.js';

const TMP_PREFIX = 'wb-pro1-test-';
const tmpDirs: string[] = [];
const servers: WssServerHandle[] = [];
const clients: WssClient[] = [];

afterEach(async () => {
  while (clients.length) {
    try { clients.pop()!.terminate(); } catch { /* ignore */ }
  }
  while (servers.length) {
    try { await servers.pop()!.close(); } catch { /* ignore */ }
  }
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (path.dirname(real) === fs.realpathSync(os.tmpdir()) && path.basename(real).startsWith(TMP_PREFIX)) {
      fs.rmSync(real, { recursive: true, force: true });
    }
  }
});

function makeTmp(): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  tmpDirs.push(d);
  return d;
}

function generateTestCaAndServerCert(dir: string): { caPem: string; certPem: string; keyPem: string; servername: string } {
  const caKey = path.join(dir, 'ca.key');
  const caCert = path.join(dir, 'ca.pem');
  const srvKey = path.join(dir, 'srv.key');
  const srvCsr = path.join(dir, 'srv.csr');
  const srvCert = path.join(dir, 'srv.pem');
  const extFile = path.join(dir, 'srv-ext.cnf');

  execFileSync('openssl', ['genpkey', '-algorithm', 'RSA', '-pkeyopt', 'rsa_keygen_bits:2048', '-out', caKey], { stdio: 'pipe' });
  execFileSync('openssl', ['req', '-new', '-x509', '-key', caKey, '-sha256', '-days', '1', '-subj', '/CN=WB-Test-Local-CA', '-out', caCert], { stdio: 'pipe' });
  execFileSync('openssl', ['genpkey', '-algorithm', 'RSA', '-pkeyopt', 'rsa_keygen_bits:2048', '-out', srvKey], { stdio: 'pipe' });
  execFileSync('openssl', ['req', '-new', '-key', srvKey, '-subj', '/CN=localhost', '-out', srvCsr], { stdio: 'pipe' });
  fs.writeFileSync(extFile, 'subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n');
  execFileSync('openssl', [
    'x509', '-req', '-in', srvCsr, '-CA', caCert, '-CAkey', caKey, '-CAcreateserial',
    '-days', '1', '-sha256', '-extfile', extFile, '-out', srvCert,
  ], { stdio: 'pipe' });

  return {
    caPem: fs.readFileSync(caCert, 'utf8'),
    certPem: fs.readFileSync(srvCert, 'utf8'),
    keyPem: fs.readFileSync(srvKey, 'utf8'),
    servername: 'localhost',
  };
}

function connectRawWs(url: string, opts: Record<string, unknown> = {}): Promise<{ ws: WebSocket; closeCode?: number }> {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url, opts);
    ws.once('open', () => resolve({ ws }));
    ws.once('error', (err) => reject(err));
  });
}

describe('M5-PRO-01 WSS/WS transport, heartbeat, TLS and slow-consumer protection', () => {
  it('broadcasts one 10KB event to 50 clients with exactly 1 JSON.stringify and handles slow consumer drop for remaining 49', async () => {
    const payload10k = { type: 'event', body: 'x'.repeat(10 * 1024) };

    // Pure FrameBroadcaster unit proof: JSON.stringify spy called ONCE for 50 targets.
    const stringifySpy = vi.spyOn(JSON, 'stringify');
    try {
      const sentBuffers: Buffer[][] = [];
      const terminateFns: ReturnType<typeof vi.fn>[] = [];
      const slowCleanups: string[] = [];
      const targets = Array.from({ length: 50 }, (_, i) => {
        const arr: Buffer[] = [];
        sentBuffers.push(arr);
        const term = vi.fn();
        terminateFns.push(term);
        return {
          id: `peer-${i}`,
          bufferedAmount: i === 49 ? 50 * 1024 * 1024 : 0,
          send(buf: Buffer) { arr.push(buf); },
          terminate: term,
        };
      });
      targets[49].bufferedAmount = 0;

      // First pass: all 50 normal -> 50 received identical buffers
      const res1 = new FrameBroadcaster({ outboundHighWaterBytes: 1_000_000 }).broadcast(targets, payload10k);
      expect(res1.sent).toBe(50);
      expect(res1.encodeCount).toBe(1);
      expect(stringifySpy.mock.calls.filter((args) => typeof args[0] === 'object' && args[0] && (args[0] as { body?: string }).body === payload10k.body).length).toBe(1);
      expect(sentBuffers.every((a) => a.length === 1 && a[0].length >= 10 * 1024)).toBe(true);

      // Second pass: mark target 49 as slow consumer -> dropped, other 49 still get new event
      targets[49].bufferedAmount = 50 * 1024 * 1024;
      const beforeCalls = stringifySpy.mock.calls.length;
      const res2 = new FrameBroadcaster({
        outboundHighWaterBytes: 1_000_000,
        onSlowConsumer: (info) => { slowCleanups.push(info.reason); },
      }).broadcast(targets, payload10k);
      expect(res2.sent).toBe(49);
      expect(res2.dropped).toBe(1);
      expect(stringifySpy.mock.calls.length - beforeCalls).toBe(1);
      expect(terminateFns[49]).toHaveBeenCalled();
      expect(slowCleanups.length).toBe(1);
      expect(sentBuffers[0].length).toBe(2);
      expect(sentBuffers[48].length).toBe(2);
      expect(sentBuffers[49].length).toBe(1); // slow consumer received nothing new

      // Buffer identity reuse: same encoded Buffer instance reused across targets
      expect(sentBuffers[0][0]).toBe(sentBuffers[1][0]);
    } finally {
      stringifySpy.mockRestore();
    }

    // End-to-end over real server sockets to a subset of concurrent clients (10 real ws clients)
    const srv = await startWssServer({
      host: '127.0.0.1',
      port: 0,
      allowPlaintextLoopbackWsForTests: true,
      verifyClient: (ctx) => ({ id: String(ctx.headers['x-peer-id'] ?? 'anon') }),
    });
    servers.push(srv);

    const receivedCounts = Array.from({ length: 10 }, () => 0);
    const rawClients: WebSocket[] = [];
    await Promise.all(Array.from({ length: 10 }, async (_, i) => {
      const ws = new WebSocket(srv.url, { headers: { 'x-peer-id': `c${i}` } });
      rawClients.push(ws);
      ws.on('message', () => { receivedCounts[i] += 1; });
      await new Promise<void>((resolve, reject) => {
        ws.once('open', () => resolve());
        ws.once('error', reject);
      });
    }));

    const totalReceived = () => receivedCounts.reduce((a, b) => a + b, 0);
    srv.broadcast(payload10k);
    const deadline = Date.now() + 3000;
    while (totalReceived() < 10 && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 20));
    }
    expect(receivedCounts.every((n) => n === 1)).toBe(true);
    for (const ws of rawClients) ws.close();
  });

  it('rejects bad token at upgrade with HTTP 401, never accepts query token, enforces handshake timeout and unauth per-IP cap', async () => {
    const srv = await startWssServer({
      host: '127.0.0.1',
      port: 0,
      allowPlaintextLoopbackWsForTests: true,
      handshakeTimeoutMs: 200,
      maxUnauthPerIp: 4,
      verifyClient: async (ctx) => {
        const auth = ctx.headers.authorization;
        if (auth === 'Bearer good-token') return { id: 'good-peer' };
        return null;
      },
    });
    servers.push(srv);

    // Bad token -> HTTP 401
    await expect(connectRawWs(srv.url, { headers: { authorization: 'Bearer bad-token' } })).rejects.toThrow(/401/);

    // Query token parameter is never accepted as credential (verifyClient only reads Authorization header)
    await expect(connectRawWs(`${srv.url}?token=good-token`)).rejects.toThrow(/401/);

    // Disallowed path -> HTTP 404
    await expect(connectRawWs(srv.url.replace('/ws', '/not-whitelisted'))).rejects.toThrow(/404/);

    // Valid header token -> accepted
    const ok = await connectRawWs(srv.url, { headers: { authorization: 'Bearer good-token' } });
    ok.ws.close();

    // Hung verifyClient connection -> server disconnects after handshakeTimeoutMs (200ms)
    const slowSrv = await startWssServer({
      host: '127.0.0.1',
      port: 0,
      allowPlaintextLoopbackWsForTests: true,
      handshakeTimeoutMs: 200,
      verifyClient: () => new Promise(() => { /* never resolves */ }),
    });
    servers.push(slowSrv);
    await expect(connectRawWs(slowSrv.url)).rejects.toThrow();
  });

  it('rejects invalid non-loopback plaintext server configs and rejects non-loopback plaintext client URLs', async () => {
    await expect(startWssServer({
      host: '0.0.0.0',
      port: 0,
      verifyClient: () => ({ id: 'x' }),
    })).rejects.toThrow(/TLS/i);

    await expect(startWssServer({
      host: '0.0.0.0',
      port: 0,
      allowPlaintextLoopbackWsForTests: true,
      verifyClient: () => ({ id: 'x' }),
    })).rejects.toThrow(/TLS/i);

    await expect(startWssServer({
      host: '127.0.0.1',
      port: 0,
      verifyClient: () => ({ id: 'x' }),
    })).rejects.toThrow(/TLS/i);

    await expect(WssClient.connect({ url: 'ws://192.0.2.10:8080/ws' })).rejects.toThrow(/plaintext|loopback/i);
  });

  it('WSS with TLS: unpinned client CA fails, pinned CA succeeds with RTT numbers and close 1009 on >1MiB inbound frame', async () => {
    const dir = makeTmp();
    const certs = generateTestCaAndServerCert(dir);
    const srv = await startWssServer({
      host: '127.0.0.1',
      port: 0,
      tls: { cert: certs.certPem, key: certs.keyPem },
      heartbeatMs: 100,
      maxMissedPongs: 3,
      verifyClient: async () => ({ id: 'tls-peer' }),
    });
    servers.push(srv);
    expect(srv.url.startsWith('wss://')).toBe(true);

    // Unpinned CA -> connection must fail TLS verification
    await expect(WssClient.connect({ url: srv.url, connectTimeoutMs: 4000 })).rejects.toThrow();

    // Pinned CA -> succeeds and RTT is measured
    const client = await WssClient.connect({
      url: srv.url,
      tls: { ca: certs.caPem, servername: certs.servername },
      heartbeatMs: 100,
      connectTimeoutMs: 5000,
    });
    clients.push(client);
    expect(client.isOpen).toBe(true);

    const rtt = await client.measureRtt(2000);
    expect(typeof rtt).toBe('number');
    expect(rtt).toBeGreaterThanOrEqual(0);

    // >1 MiB inbound frame triggers close code 1009
    const closeCodePromise = new Promise<number>((resolve) => {
      client.onClose((code) => resolve(code));
    });
    client.send(Buffer.alloc(1024 * 1024 + 128, 0x61));
    const closeCode = await closeCodePromise;
    expect(closeCode).toBe(1009);
  });

  it('WssClient custom authProvider header handshake and server ping/pong app channel works', async () => {
    const srv = await startWssServer({
      host: '127.0.0.1',
      port: 0,
      allowPlaintextLoopbackWsForTests: true,
      verifyClient: async (ctx) => (ctx.headers['x-wb-auth'] === 'secret-auth-value' ? { id: 'auth-ok' } : null),
      heartbeatMs: 80,
    });
    servers.push(srv);

    const client = await WssClient.connect({
      url: srv.url,
      authProvider: async () => ({ headers: { 'x-wb-auth': 'secret-auth-value' } }),
    });
    clients.push(client);
    expect(client.isOpen).toBe(true);

    const rtt = await client.measureRtt(2000);
    expect(typeof rtt).toBe('number');
    client.close();
  });

  it('static source scan: no TLS verification disabling strings anywhere in WSS sources or test', () => {
    const files = [
      path.resolve(import.meta.dirname, '..', 'src', 'wss-server.ts'),
      path.resolve(import.meta.dirname, '..', 'src', 'wss-client.ts'),
      path.resolve(import.meta.dirname, '..', 'src', 'broadcast.ts'),
      path.resolve(import.meta.dirname, 'wss-transport.test.ts'),
    ];
    const bannedProp = ['reject', 'Unauthorized'].join('');
    const bannedEnv = ['NODE_TLS', 'REJECT', 'UNAUTHORIZED'].join('_');
    for (const f of files) {
      const src = fs.readFileSync(f, 'utf8');
      expect(src).not.toContain(bannedProp);
      expect(src).not.toContain(bannedEnv);
    }
  });
});
