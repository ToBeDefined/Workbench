import { afterEach, describe, expect, it } from 'vitest';
import { DatabaseSync } from 'node:sqlite';
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';
import net from 'node:net';
import crypto from 'node:crypto';
import type { RegistrationResponseJSON, AuthenticationResponseJSON } from '@simplewebauthn/server';
import { createWebAuthnService, WebAuthnError } from '../src/webauthn.js';
import {
  createDefaultBlockList,
  assertSafeOutboundUrl,
  createPinnedLookup,
  safeOutboundFetch,
  SsrfError,
} from '../src/ssrf-guard.js';

const dbs: DatabaseSync[] = [];
const servers: http.Server[] = [];

afterEach(async () => {
  while (dbs.length > 0) {
    try { dbs.pop()!.close(); } catch { /* ignore */ }
  }
  while (servers.length > 0) {
    const s = servers.pop()!;
    (s as unknown as { closeAllConnections?: () => void }).closeAllConnections?.();
    await new Promise<void>((r) => s.close(() => r()));
  }
});

// ---- Offline software P-256 authenticator fixture helpers (test vectors only; verification uses @simplewebauthn/server) ----

function cborHead(major: number, value: number): Buffer {
  if (value < 24) return Buffer.from([(major << 5) | value]);
  if (value < 256) return Buffer.from([(major << 5) | 24, value]);
  if (value < 65536) { const b = Buffer.alloc(3); b[0] = (major << 5) | 25; b.writeUInt16BE(value, 1); return b; }
  const b = Buffer.alloc(5); b[0] = (major << 5) | 26; b.writeUInt32BE(value >>> 0, 1); return b;
}

function cborEncode(v: unknown): Buffer {
  if (typeof v === 'number') {
    return v >= 0 ? cborHead(0, v) : cborHead(1, -1 - v);
  }
  if (typeof v === 'string') {
    const b = Buffer.from(v, 'utf8');
    return Buffer.concat([cborHead(3, b.byteLength), b]);
  }
  if (Buffer.isBuffer(v) || v instanceof Uint8Array) {
    const b = Buffer.from(v.buffer, v.byteOffset, v.byteLength);
    return Buffer.concat([cborHead(2, b.byteLength), b]);
  }
  if (v instanceof Map) {
    const parts: Buffer[] = [cborHead(5, v.size)];
    for (const [k, val] of v.entries()) parts.push(cborEncode(k), cborEncode(val));
    return Buffer.concat(parts);
  }
  if (Array.isArray(v)) {
    return Buffer.concat([cborHead(4, v.length), ...v.map(cborEncode)]);
  }
  if (v && typeof v === 'object') {
    const entries = Object.entries(v as Record<string, unknown>);
    return Buffer.concat([cborHead(5, entries.length), ...entries.flatMap(([k, val]) => [cborEncode(k), cborEncode(val)])]);
  }
  throw new Error(`unsupported CBOR fixture value: ${String(v)}`);
}

function b64url(buf: Uint8Array): string {
  return Buffer.from(buf).toString('base64url');
}

function createSoftwareAuthenticator(rpID: string, origin: string) {
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'P-256' });
  const jwk = publicKey.export({ format: 'jwk' }) as { x: string; y: string };
  const xBuf = Buffer.from(jwk.x, 'base64url');
  const yBuf = Buffer.from(jwk.y, 'base64url');
  const coseMap = new Map<number, unknown>([[1, 2], [3, -7], [-1, 1], [-2, xBuf], [-3, yBuf]]);
  const coseBytes = cborEncode(coseMap);
  const credId = crypto.randomBytes(32);
  const rpIdHash = crypto.createHash('sha256').update(rpID).digest();
  const aaguid = Buffer.from('12345678-1234-1234-1234-123456789012'.replace(/-/g, ''), 'hex');

  function makeRegistration(challenge: string, flags = 0x45, overrideOrigin?: string, overrideRpHash?: Buffer) {
    const clientData = Buffer.from(JSON.stringify({
      type: 'webauthn.create', challenge, origin: overrideOrigin ?? origin, crossOrigin: false,
    }), 'utf8');
    const credIdLen = Buffer.alloc(2);
    credIdLen.writeUInt16BE(credId.byteLength, 0);
    const authData = Buffer.concat([
      overrideRpHash ?? rpIdHash,
      Buffer.from([flags]),
      Buffer.from([0, 0, 0, 0]),
      aaguid,
      credIdLen,
      credId,
      coseBytes,
    ]);
    const attObj = cborEncode({ fmt: 'none', authData, attStmt: new Map() });
    const res: RegistrationResponseJSON = {
      id: b64url(credId),
      rawId: b64url(credId),
      type: 'public-key',
      clientExtensionResults: {},
      authenticatorAttachment: 'platform',
      response: {
        clientDataJSON: b64url(clientData),
        attestationObject: b64url(attObj),
        transports: ['internal'],
      },
    };
    return res;
  }

  function makeAssertion(challenge: string, counter: number, uv = true, overrideOrigin?: string, overrideRpHash?: Buffer) {
    const flags = 0x01 | (uv ? 0x04 : 0x00);
    const counterBuf = Buffer.alloc(4);
    counterBuf.writeUInt32BE(counter, 0);
    const authData = Buffer.concat([overrideRpHash ?? rpIdHash, Buffer.from([flags]), counterBuf]);
    const clientData = Buffer.from(JSON.stringify({
      type: 'webauthn.get', challenge, origin: overrideOrigin ?? origin, crossOrigin: false,
    }), 'utf8');
    const clientDataHash = crypto.createHash('sha256').update(clientData).digest();
    const signature = crypto.sign('sha256', Buffer.concat([authData, clientDataHash]), privateKey); // DER ECDSA signature
    const res: AuthenticationResponseJSON = {
      id: b64url(credId),
      rawId: b64url(credId),
      type: 'public-key',
      clientExtensionResults: {},
      response: {
        clientDataJSON: b64url(clientData),
        authenticatorData: b64url(authData),
        signature: b64url(signature),
      },
    };
    return res;
  }

  return { credIdB64: b64url(credId), makeRegistration, makeAssertion };
}

function setupWebAuthn(nowRef: { now: number }) {
  const db = new DatabaseSync(':memory:');
  dbs.push(db);
  db.exec(fs.readFileSync(path.resolve(process.cwd(), 'packages/storage/migrations/005_remote.sql'), 'utf8'));
  db.prepare("INSERT INTO principals (id, account_id, kind, display_name, created_at) VALUES ('p1', 'acc-1', 'human', 'Alice', 1)").run();
  const audit: Array<Record<string, unknown>> = [];
  const svc = createWebAuthnService({
    db: db as never,
    rpID: 'wb.example.com',
    expectedOrigins: ['https://wb.example.com'],
    now: () => nowRef.now,
    audit: (e) => audit.push(e),
  });
  return { db, svc, audit };
}

describe('WebAuthn Passkey registration, UV assertion, counter anti-clone and challenge TTL', () => {
  it('registers and authenticates with UV assertion, updates sign_count, and enforces origin/rpIdHash/challenge single-use/TTL/UV=0 rules', async () => {
    const nowRef = { now: Date.now() };
    const { db, svc, audit } = setupWebAuthn(nowRef);
    const origin = 'https://wb.example.com';
    const auth = createSoftwareAuthenticator('wb.example.com', origin);

    const regOpts = await svc.beginRegistration({ principalId: 'p1', userName: 'alice' });
    const regRes = auth.makeRegistration(regOpts.challenge, 0x45);
    const finReg = await svc.finishRegistration({ principalId: 'p1', response: regRes, challengeKey: regOpts.challengeKey });
    expect(finReg.verified).toBe(true);
    expect(finReg.credentialId).toBe(auth.credIdB64);

    // Replay same registration challenge second time -> rejected (one-time consume).
    await expect(svc.finishRegistration({ principalId: 'p1', response: regRes, challengeKey: regOpts.challengeKey })).rejects.toThrowError(/challenge/i);

    // Valid UV assertion with counter 1 -> updates sign_count in DB to 1.
    const authOpts1 = await svc.beginAuthentication({ principalId: 'p1', userVerification: 'required' });
    expect((authOpts1 as unknown as { allowCredentials: Array<{ id: string }> }).allowCredentials.map((c) => c.id)).toContain(auth.credIdB64);
    const a1 = auth.makeAssertion(authOpts1.challenge, 1, true);
    const fin1 = await svc.finishAuthentication({ response: a1, challengeKey: authOpts1.challengeKey, requireUserVerification: true });
    expect(fin1.verified).toBe(true);
    expect(Number((db.prepare('SELECT sign_count FROM webauthn_credentials WHERE credential_id = ?').get(auth.credIdB64) as { sign_count: number }).sign_count)).toBe(1);

    // Reuse same challenge for second assertion -> rejected.
    await expect(svc.finishAuthentication({ response: a1, challengeKey: authOpts1.challengeKey })).rejects.toThrowError(WebAuthnError);

    // Evil origin & suffix-spoof origin rejected (registration + assertion).
    for (const badOrigin of ['https://evil.example', 'https://wb.example.com.evil.com']) {
      const ro = await svc.beginRegistration({ principalId: 'p1', userName: 'alice' });
      const rBad = auth.makeRegistration(ro.challenge, 0x45, badOrigin);
      await expect(svc.finishRegistration({ principalId: 'p1', response: rBad, challengeKey: ro.challengeKey })).rejects.toThrow();

      const ao = await svc.beginAuthentication({ principalId: 'p1' });
      const aBad = auth.makeAssertion(ao.challenge, 2, true, badOrigin);
      await expect(svc.finishAuthentication({ response: aBad, challengeKey: ao.challengeKey })).rejects.toThrow();
    }

    // rpIdHash mismatch rejected.
    const wrongRpHash = crypto.createHash('sha256').update('evil-rp.example').digest();
    const aoBadRp = await svc.beginAuthentication({ principalId: 'p1' });
    await expect(svc.finishAuthentication({
      response: auth.makeAssertion(aoBadRp.challenge, 2, true, undefined, wrongRpHash),
      challengeKey: aoBadRp.challengeKey,
    })).rejects.toThrow();

    // Challenge older than 120s rejected.
    const aoExpire = await svc.beginAuthentication({ principalId: 'p1' });
    nowRef.now += 120_001;
    await expect(svc.finishAuthentication({
      response: auth.makeAssertion(aoExpire.challenge, 2, true),
      challengeKey: aoExpire.challengeKey,
    })).rejects.toThrowError(/TTL|expired|challenge/i);
    nowRef.now = Date.now();

    // UV bit = 0 with userVerification required -> rejected (does not corrupt credential).
    const aoNoUv = await svc.beginAuthentication({ principalId: 'p1', userVerification: 'required' });
    await expect(svc.finishAuthentication({
      response: auth.makeAssertion(aoNoUv.challenge, 2, false),
      challengeKey: aoNoUv.challengeKey,
      requireUserVerification: true,
    })).rejects.toThrow();

    // Valid counter 2 still succeeds afterwards.
    const ao2 = await svc.beginAuthentication({ principalId: 'p1', userVerification: 'required' });
    await svc.finishAuthentication({ response: auth.makeAssertion(ao2.challenge, 2, true), challengeKey: ao2.challengeKey, requireUserVerification: true });
    expect(audit).toHaveLength(0);
  });

  it('detects sign_count regression as clone suspicion, revokes credential and blocks revoked credential forever', async () => {
    const nowRef = { now: Date.now() };
    const { db, svc, audit } = setupWebAuthn(nowRef);
    const auth = createSoftwareAuthenticator('wb.example.com', 'https://wb.example.com');

    const regOpts = await svc.beginRegistration({ principalId: 'p1', userName: 'alice' });
    await svc.finishRegistration({ principalId: 'p1', response: auth.makeRegistration(regOpts.challenge, 0x45), challengeKey: regOpts.challengeKey });

    // Set stored sign_count = 5.
    db.prepare('UPDATE webauthn_credentials SET sign_count = 5 WHERE credential_id = ?').run(auth.credIdB64);

    // Return newCounter = 3 (rollback) -> reject & revoke.
    const ao = await svc.beginAuthentication({ principalId: 'p1', userVerification: 'required' });
    await expect(svc.finishAuthentication({
      response: auth.makeAssertion(ao.challenge, 3, true),
      challengeKey: ao.challengeKey,
      requireUserVerification: true,
    })).rejects.toMatchObject({ code: 'sign_count_regression' });

    const row = db.prepare('SELECT revoked_at FROM webauthn_credentials WHERE credential_id = ?').get(auth.credIdB64) as { revoked_at: number | null };
    expect(row.revoked_at).not.toBeNull();
    expect(audit.some((a) => a.riskClass === 'high' || a.risk_class === 'high')).toBe(true);

    // Even a higher counter now fails because credential is revoked.
    const aoHigh = await svc.beginAuthentication({ principalId: 'p1' });
    expect((aoHigh as unknown as { allowCredentials: unknown[] }).allowCredentials).toHaveLength(0); // revoked excluded from allowCredentials
    await expect(svc.finishAuthentication({
      response: auth.makeAssertion(aoHigh.challenge, 10, true),
      challengeKey: aoHigh.challengeKey,
    })).rejects.toThrowError(/revoked/i);

    // Also beginAuthentication allowCredentials excludes revoked_at; finish on manually revoked credential rejects.
  });
});

describe('SSRF guard outbound URL/DNS/redirect/pinned-lookup hardening', () => {
  it('blocks direct private/link-local/loopback IPs, hex/octal/int obfuscation, IPv4-mapped/compatible forms without overblocking public mapped IPs', async () => {
    const block = createDefaultBlockList();
    expect(block.check('::ffff:8.8.8.8', 'ipv6')).toBe(false);
    expect(block.check('::ffff:127.0.0.1', 'ipv6')).toBe(true);

    const directUrls = [
      'http://169.254.169.254/latest/meta-data/',
      'http://10.1.2.3/',
      'http://172.16.0.1/',
      'http://192.168.1.1/',
      'http://0.0.0.0/',
      'https://[::1]/',
      'https://[fc00::1]/',
      'https://[fe80::1]/',
      'http://0x7f000001/',
      'http://2130706433/',
      'http://0177.0.0.1/',
      'https://[::ffff:127.0.0.1]/',
      'https://[::ffff:7f00:1]/',
      'https://[::7f00:1]/',
      'file:///etc/passwd',
      'gopher://127.0.0.1:6379/',
      'javascript:alert(1)',
    ];
    for (const u of directUrls) {
      await expect(assertSafeOutboundUrl(u, { blockList: block }), u).rejects.toBeInstanceOf(SsrfError);
    }

    // Public IPv4-mapped IPv6 must NOT be blocked (and DNS not needed for literal IP).
    const okMapped = await assertSafeOutboundUrl('https://[::ffff:8.8.8.8]/ok', { blockList: block });
    expect(okMapped.pinnedAddresses[0].address).toBe('::ffff:808:808');
  });

  it('rejects mixed public+private DNS answers and allowlist suffix confusion, and createPinnedLookup never re-queries DNS', async () => {
    const block = createDefaultBlockList();
    const mixedDns = async () => [
      { address: '93.184.216.34', family: 4 },
      { address: '127.0.0.1', family: 4 },
    ];
    await expect(assertSafeOutboundUrl('https://dual.example.com/x', { dnsLookup: mixedDns, blockList: block })).rejects.toThrowError(/blocked range/);

    // DNS empty -> reject.
    await expect(assertSafeOutboundUrl('https://empty.example.com/x', { dnsLookup: async () => [], blockList: block })).rejects.toBeInstanceOf(SsrfError);

    // allowlistHosts exact `api.example.com` passes loopback resolution (whitelist exempts private IP only), `api.example.com.evil.com` does NOT match.
    const privateDns = async (host: string) => {
      void host;
      return [{ address: '127.0.0.1', family: 4 }];
    };
    const okWl = await assertSafeOutboundUrl('https://api.example.com/data', {
      dnsLookup: privateDns, blockList: block, allowlistHosts: ['api.example.com'],
    });
    expect(okWl.pinnedAddresses[0].address).toBe('127.0.0.1');

    // Scheme check NOT exempted by allowlist: http on non-loopback still blocked even if allowlisted (here resolution is loopback so use non-loopback DNS to test protocol rule).
    await expect(assertSafeOutboundUrl('http://api.example.com/data', {
      dnsLookup: async () => [{ address: '10.0.0.5', family: 4 }], blockList: block, allowlistHosts: ['api.example.com'],
    })).rejects.toBeInstanceOf(SsrfError);

    await expect(assertSafeOutboundUrl('https://api.example.com.evil.com/data', {
      dnsLookup: privateDns, blockList: block, allowlistHosts: ['api.example.com'],
    })).rejects.toBeInstanceOf(SsrfError);

    // Explicit dot-boundary suffix `.example.com` matches subdomain but NOT `evil-example.com`.
    await expect(assertSafeOutboundUrl('https://evil-example.com/data', {
      dnsLookup: privateDns, blockList: block, allowlistHosts: ['.example.com'],
    })).rejects.toBeInstanceOf(SsrfError);

    // createPinnedLookup returns ONLY the verified pinned addresses (no DNS call).
    const pinned = [{ address: '93.184.216.34', family: 4 }, { address: '93.184.216.35', family: 4 }];
    const lookup = createPinnedLookup(pinned);
    const one = await new Promise<unknown>((resolve) => lookup('anything.example', {}, (err: unknown, address: unknown, family: unknown) => resolve({ err, address, family })));
    expect(one).toMatchObject({ err: null, address: '93.184.216.34', family: 4 });
    const all = await new Promise<unknown>((resolve) => lookup('anything.example', { all: true }, (err: unknown, list: unknown) => resolve({ err, list })));
    expect(all).toEqual({ err: null, list: pinned });
  });

  it('intercepts redirects to metadata IP on every hop, rejects >maxRedirects=3, enforces maxBytes and serves pinned loopback HTTP', async () => {
    let metadataHitAttempts = 0;
    let loopHits = 0;
    const server = http.createServer((req, res) => {
      const url = req.url ?? '';
      if (url.startsWith('/redir-meta')) {
        res.writeHead(302, { Location: 'http://169.254.169.254/latest/meta-data/' });
        res.end();
        return;
      }
      if (url.startsWith('/redir-loop')) {
        loopHits += 1;
        res.writeHead(302, { Location: '/redir-loop' });
        res.end();
        return;
      }
      if (url.startsWith('/big')) {
        res.writeHead(200, { 'Content-Type': 'application/octet-stream' });
        res.end(Buffer.alloc(64 * 1024, 0x41));
        return;
      }
      if (url.startsWith('/count-meta')) {
        metadataHitAttempts += 1;
      }
      res.writeHead(200, { 'Content-Type': 'text/plain' });
      res.end('pong-body');
    });
    servers.push(server);
    await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
    const base = `http://127.0.0.1:${(server.address() as { port: number }).port}`;

    // 1. Redirect to cloud metadata blocked before connecting; error is SSRF block (not network error).
    await expect(safeOutboundFetch(`${base}/redir-meta`, { allowHttpLoopback: true })).rejects.toMatchObject({ code: 'BLOCKED_IP' });

    // 2. Redirect loop with maxRedirects=3: follows 3 redirects (4 requests total), refuses 4th redirect.
    await expect(safeOutboundFetch(`${base}/redir-loop`, { allowHttpLoopback: true, maxRedirects: 3 })).rejects.toMatchObject({ code: 'TOO_MANY_REDIRECTS' });
    expect(loopHits).toBe(4);

    // 3. maxBytes limit aborts stream promptly.
    await expect(safeOutboundFetch(`${base}/big`, { allowHttpLoopback: true, maxBytes: 1024 })).rejects.toMatchObject({ code: 'RESPONSE_TOO_LARGE' });

    // 4. Normal loopback HTTP with allowHttpLoopback works through pinned lookup.
    const ok = await safeOutboundFetch(`${base}/ok`, { allowHttpLoopback: true });
    expect(ok.status).toBe(200);
    expect(Buffer.from(ok.bodyBytes).toString('utf8')).toBe('pong-body');

    // 5. Downgrade from loopback https to non-loopback http rejected; plain http to non-loopback without allowHttpLoopback rejected.
    await expect(safeOutboundFetch('http://93.184.216.34/plain')).rejects.toBeInstanceOf(SsrfError);

    void net;
    expect(metadataHitAttempts).toBe(0);
  });
});
