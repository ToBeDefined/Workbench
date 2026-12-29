import { afterEach, describe, expect, it } from 'vitest';
import { DatabaseSync } from 'node:sqlite';
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import * as jose from 'jose';
import { createDpopVerifier, extractSingleDpopHeader, DPOP_QUERY_PLAN_SQL, DpopError } from '../src/dpop.js';
import { createStepUpService, STEP_UP_WINDOW_MS } from '../src/step-up.js';

const dbs: DatabaseSync[] = [];
afterEach(() => {
  while (dbs.length > 0) {
    try { dbs.pop()!.close(); } catch { /* ignore */ }
  }
});

function makeDb(): DatabaseSync {
  const db = new DatabaseSync(':memory:');
  db.exec(fs.readFileSync(path.resolve(process.cwd(), 'packages/storage/migrations/005_remote.sql'), 'utf8'));
  dbs.push(db);
  return db;
}

function b64urlJson(obj: unknown): string {
  return Buffer.from(JSON.stringify(obj), 'utf8').toString('base64url');
}

async function makeEs256Signer() {
  const kp = await jose.generateKeyPair('ES256', { extractable: true });
  const pubJwk = await jose.exportJWK(kp.publicKey);
  return {
    kp,
    pubJwk,
    sign(claims: Record<string, unknown>, headerOverrides?: Record<string, unknown>, signerKey?: jose.KeyLike | Uint8Array) {
      const jwk = (headerOverrides && 'jwk' in headerOverrides ? headerOverrides.jwk : pubJwk) as jose.JWK;
      const baseHeader: Record<string, unknown> = { alg: 'ES256', typ: 'dpop+jwt', jwk, ...headerOverrides };
      return new jose.SignJWT(claims).setProtectedHeader(baseHeader as jose.JWTHeaderParameters).sign(signerKey ?? kp.privateKey);
    },
  };
}

function defaultClaims(pubOverrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    jti: crypto.randomUUID(),
    htm: 'POST',
    htu: 'https://wb.example.com/v1/messages',
    iat: Math.floor(Date.now() / 1000),
    ...pubOverrides,
  };
}

async function expectDpopCode(p: Promise<unknown>, code: string): Promise<void> {
  let caught: unknown;
  let threw = false;
  try {
    await p;
  } catch (err) {
    threw = true;
    caught = err;
  }
  if (!threw) throw new Error(`expected DpopError '${code}' but promise resolved`);
  expect(caught).toBeInstanceOf(DpopError);
  expect((caught as DpopError).code).toBe(code);
}

describe('DPoP RFC 9449 section 4.3 twelve MUST checks', () => {
  it('passes a valid ES256 and valid EdDSA proof', async () => {
    const db = makeDb();
    const verifier = createDpopVerifier({ db, expectedOrigins: ['https://wb.example.com'] });
    const es = await makeEs256Signer();
    const c1 = defaultClaims();
    const p1 = await es.sign(c1);
    const r1 = await verifier.verifyProof({ proofJwt: p1, htm: 'POST', htu: 'https://wb.example.com/v1/messages' });
    expect(r1.jti).toBe(c1.jti);

    const edKp = await jose.generateKeyPair('EdDSA', { extractable: true });
    const edJwk = await jose.exportJWK(edKp.publicKey);
    const c2 = defaultClaims();
    const p2 = await new jose.SignJWT(c2).setProtectedHeader({ alg: 'EdDSA', typ: 'dpop+jwt', jwk: edJwk }).sign(edKp.privateKey);
    const r2 = await verifier.verifyProof({ proofJwt: p2, htm: 'POST', htu: 'https://wb.example.com/v1/messages' });
    expect(r2.jti).toBe(c2.jti);
  });

  it('1. rejects multi-value / array / comma-joined DPoP headers with header_count', async () => {
    const es = await makeEs256Signer();
    const p1 = await es.sign(defaultClaims());
    const p2 = await es.sign(defaultClaims());

    expect(() => extractSingleDpopHeader({ DPoP: [p1, p2] })).toThrowError(/exactly|multi|comma/i);
    for (const h of [{ DPoP: [p1, p2] }, { dpop: `${p1}, ${p2}` }, { DPoP: p1, dpop: p2 }, {}]) {
      try {
        extractSingleDpopHeader(h as Record<string, string | string[]>);
        expect.unreachable();
      } catch (err) {
        expect((err as DpopError).code).toBe('header_count');
      }
    }
    const db = makeDb();
    const v = createDpopVerifier({ db, expectedOrigins: ['https://wb.example.com'] });
    await expectDpopCode(v.verifyProof({ proofJwt: [p1, p2], htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'header_count');
  });

  it('2-5. rejects non dpop+jwt typ, JWE/malformed compact, alg none/HS256 confusion and key-type mismatch, and private jwk members', async () => {
    const db = makeDb();
    const v = createDpopVerifier({ db, expectedOrigins: ['https://wb.example.com'] });
    const es = await makeEs256Signer();
    const c = defaultClaims();

    // typ != dpop+jwt
    const badTyp = await es.sign(c, { typ: 'jwt' });
    await expectDpopCode(v.verifyProof({ proofJwt: badTyp, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'typ');

    // typ missing entirely
    const noTypJwt = await new jose.SignJWT(c).setProtectedHeader({ alg: 'ES256', jwk: es.pubJwk }).sign(es.kp.privateKey);
    await expectDpopCode(v.verifyProof({ proofJwt: noTypJwt, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'typ');

    // JWE / non-3-part compact
    await expectDpopCode(v.verifyProof({ proofJwt: 'aaa.bbbb', htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'malformed');

    // alg = none
    const noneProof = `${b64urlJson({ typ: 'dpop+jwt', alg: 'none', jwk: es.pubJwk })}.${b64urlJson(c)}.`;
    await expectDpopCode(v.verifyProof({ proofJwt: noneProof, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'alg');

    // alg = HS256 confusion signed with public key bytes as HMAC secret
    const hsSecret = Buffer.from(JSON.stringify(es.pubJwk));
    const hsProof = await new jose.SignJWT(c).setProtectedHeader({ alg: 'HS256', typ: 'dpop+jwt', jwk: es.pubJwk } as jose.JWTHeaderParameters).sign(hsSecret);
    await expectDpopCode(v.verifyProof({ proofJwt: hsProof, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'alg');

    // Key type mismatch: alg ES256 but OKP Ed25519 jwk
    const edKp = await jose.generateKeyPair('EdDSA', { extractable: true });
    const edJwk = await jose.exportJWK(edKp.publicKey);
    const mismatchAlgProof = await new jose.SignJWT(c).setProtectedHeader({ alg: 'ES256', typ: 'dpop+jwt', jwk: edJwk }).sign(es.kp.privateKey);
    await expectDpopCode(v.verifyProof({ proofJwt: mismatchAlgProof, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'alg');

    // Private jwk parameter `d` present
    const jwkWithD = { ...es.pubJwk, d: 'c2VjcmV0' };
    const privJwkProof = await es.sign(c, { jwk: jwkWithD });
    await expectDpopCode(v.verifyProof({ proofJwt: privJwkProof, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'jwk_private');
  });

  it('6. rejects tampered signature', async () => {
    const db = makeDb();
    const v = createDpopVerifier({ db, expectedOrigins: ['https://wb.example.com'] });
    const es = await makeEs256Signer();
    const proof = await es.sign(defaultClaims());
    const parts = proof.split('.');
    const sigBuf = Buffer.from(parts[2], 'base64url');
    sigBuf[0] ^= 0xff;
    const tampered = `${parts[0]}.${parts[1]}.${sigBuf.toString('base64url')}`;
    await expectDpopCode(v.verifyProof({ proofJwt: tampered, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'signature');
  });

  it('8-9. enforces htm match and htu normalization, port/scheme host mismatch and expectedOrigins allowlist (ignores Host header)', async () => {
    const db = makeDb();
    const v = createDpopVerifier({ db, expectedOrigins: ['https://wb.example.com'] });
    const es = await makeEs256Signer();

    // htm mismatch
    const wrongHtm = await es.sign(defaultClaims({ htm: 'GET' }));
    await expectDpopCode(v.verifyProof({ proofJwt: wrongHtm, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'htm');

    // htu with extra query + fragment vs clean request htu -> PASS after canonicalization
    const htuQueryFrag = await es.sign(defaultClaims({ htu: 'https://wb.example.com/v1/messages?foo=bar&x=1#section' }));
    const ok = await v.verifyProof({ proofJwt: htuQueryFrag, htm: 'POST', htu: 'https://wb.example.com/v1/messages' });
    expect(ok.jti).toBeTruthy();

    // Wrong path / scheme / host / port vs fixed request target rejected.
    for (const badHtu of [
      'https://wb.example.com/v1/other',
      'http://wb.example.com/v1/messages',
      'https://evil.example.com/v1/messages',
      'https://wb.example.com:8443/v1/messages',
    ]) {
      const pr = await es.sign(defaultClaims({ htu: badHtu }));
      await expectDpopCode(v.verifyProof({ proofJwt: pr, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'htu');
    }

    // Origin outside expectedOrigins rejected even when input htu and proof htu agree (spoofed Host cannot change expected origin).
    for (const disallowedOriginHtu of [
      'http://wb.example.com/v1/messages',
      'https://evil.example.com/v1/messages',
      'https://wb.example.com:8443/v1/messages',
    ]) {
      const pr = await es.sign(defaultClaims({ htu: disallowedOriginHtu }));
      await expectDpopCode(v.verifyProof({ proofJwt: pr, htm: 'POST', htu: disallowedOriginHtu }), 'htu');
    }
  });

  it('10. enforces nonceProvider single-use validation when configured', async () => {
    const db = makeDb();
    const nonces = new Set<string>();
    const verifier = createDpopVerifier({
      db,
      expectedOrigins: ['https://wb.example.com'],
      nonceProvider: {
        issue() { const n = crypto.randomBytes(16).toString('base64url'); nonces.add(n); return n; },
        consume(nonce) { if (!nonce || !nonces.has(nonce)) return false; nonces.delete(nonce); return true; },
      },
    });
    const es = await makeEs256Signer();

    // Missing nonce rejected.
    const noNonce = await es.sign(defaultClaims());
    await expectDpopCode(verifier.verifyProof({ proofJwt: noNonce, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'nonce');

    // Wrong nonce rejected.
    const wrongNonce = await es.sign(defaultClaims({ nonce: 'wrong-nonce' }));
    await expectDpopCode(verifier.verifyProof({ proofJwt: wrongNonce, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'nonce');

    // Valid nonce passes once; replaying same nonce with fresh jti fails.
    const n = (verifier as unknown as never, 'unused');
    void n;
    const issuedNonce = crypto.randomBytes(16).toString('base64url');
    nonces.add(issuedNonce);
    const good = await es.sign(defaultClaims({ nonce: issuedNonce }));
    await verifier.verifyProof({ proofJwt: good, htm: 'POST', htu: 'https://wb.example.com/v1/messages' });

    const replayNonce = await es.sign(defaultClaims({ nonce: issuedNonce }));
    await expectDpopCode(verifier.verifyProof({ proofJwt: replayNonce, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'nonce');
  });

  it('11. enforces iat window (-60s past, +30s future by default)', async () => {
    const db = makeDb();
    const v = createDpopVerifier({ db, expectedOrigins: ['https://wb.example.com'] });
    const es = await makeEs256Signer();
    const nowSec = Math.floor(Date.now() / 1000);

    const future = await es.sign(defaultClaims({ iat: nowSec + 31 }));
    await expectDpopCode(v.verifyProof({ proofJwt: future, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'iat');

    const tooOld = await es.sign(defaultClaims({ iat: nowSec - 61 }));
    await expectDpopCode(v.verifyProof({ proofJwt: tooOld, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'iat');

    const withinWindow = await es.sign(defaultClaims({ iat: nowSec - 10 }));
    await v.verifyProof({ proofJwt: withinWindow, htm: 'POST', htu: 'https://wb.example.com/v1/messages' });
  });

  it('12. enforces ath access-token binding and expectedJkt cnf_jkt binding', async () => {
    const db = makeDb();
    const v = createDpopVerifier({ db, expectedOrigins: ['https://wb.example.com'] });
    const es = await makeEs256Signer();
    const accessToken = 'access-token-secret-123';
    const ath = crypto.createHash('sha256').update(accessToken).digest('base64url');

    // Missing ath when accessToken provided -> reject.
    const noAth = await es.sign(defaultClaims());
    await expectDpopCode(v.verifyProof({ proofJwt: noAth, htm: 'POST', htu: 'https://wb.example.com/v1/messages', accessToken }), 'ath');

    // Wrong ath -> reject.
    const wrongAth = await es.sign(defaultClaims({ ath: crypto.createHash('sha256').update('other-token').digest('base64url') }));
    await expectDpopCode(v.verifyProof({ proofJwt: wrongAth, htm: 'POST', htu: 'https://wb.example.com/v1/messages', accessToken }), 'ath');

    // Correct ath + wrong expectedJkt -> reject.
    const goodAth = await es.sign(defaultClaims({ ath }));
    await expectDpopCode(v.verifyProof({ proofJwt: goodAth, htm: 'POST', htu: 'https://wb.example.com/v1/messages', accessToken, expectedJkt: 'wrong-jkt' }), 'jkt');

    const jkt = await jose.calculateJwkThumbprint(es.pubJwk, 'sha256');
    const ok = await v.verifyProof({ proofJwt: goodAth, htm: 'POST', htu: 'https://wb.example.com/v1/messages', accessToken, expectedJkt: jkt });
    expect(ok.jkt).toBe(jkt);
  });
});

describe('DPoP replay atomicity (verify-then-record) and bounded purge', () => {
  it('records replay_key after verify, rejects second use, never pre-burns jti on bad signature, scopes by jkt', async () => {
    const db = makeDb();
    const v = createDpopVerifier({ db, expectedOrigins: ['https://wb.example.com'] });
    const es = await makeEs256Signer();

    const valid = await es.sign(defaultClaims({ jti: 'replay-check-1' }));
    await v.verifyProof({ proofJwt: valid, htm: 'POST', htu: 'https://wb.example.com/v1/messages' });
    expect(Number((db.prepare('SELECT COUNT(*) AS c FROM dpop_replay_proofs').get() as { c: number }).c)).toBe(1);

    await expectDpopCode(v.verifyProof({ proofJwt: valid, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'replay');
    try {
      await v.verifyProof({ proofJwt: valid, htm: 'POST', htu: 'https://wb.example.com/v1/messages' });
    } catch (err) {
      expect((err as Error).message).toContain('DPOP_REPLAY');
    }

    // Pre-burn attack: attacker forges signature-invalid proof with victim's future jti -> rejected & NOT inserted.
    const attackerKp = await jose.generateKeyPair('ES256', { extractable: true });
    const forged = await new jose.SignJWT(defaultClaims({ jti: 'victim-future-jti' }))
      .setProtectedHeader({ alg: 'ES256', typ: 'dpop+jwt', jwk: es.pubJwk })
      .sign(attackerKp.privateKey); // wrong private key for victim's jwk -> invalid signature!
    await expectDpopCode(v.verifyProof({ proofJwt: forged, htm: 'POST', htu: 'https://wb.example.com/v1/messages' }), 'signature');
    const countBeforeVictim = Number((db.prepare('SELECT COUNT(*) AS c FROM dpop_replay_proofs').get() as { c: number }).c);
    expect(countBeforeVictim).toBe(1); // still 1: forged proof did NOT write to table!

    // Victim's legitimate proof with that SAME jti still succeeds.
    const victimLegit = await es.sign(defaultClaims({ jti: 'victim-future-jti' }));
    const ok = await v.verifyProof({ proofJwt: victimLegit, htm: 'POST', htu: 'https://wb.example.com/v1/messages' });
    expect(ok.jti).toBe('victim-future-jti');

    // Different jkt with same jti does NOT collide.
    const es2 = await makeEs256Signer();
    const sameJtiOtherKey = await es2.sign(defaultClaims({ jti: 'victim-future-jti' }));
    await v.verifyProof({ proofJwt: sameJtiOtherKey, htm: 'POST', htu: 'https://wb.example.com/v1/messages' });
  });

  it('purgeExpiredAuthRows deletes expired rows only and uses index SEARCH (no full SCAN on dpop_replay_proofs)', () => {
    const db = makeDb();
    const now = Date.now();
    const insert = db.prepare('INSERT INTO dpop_replay_proofs (replay_key, expires_at) VALUES (?, ?)');
    for (let i = 0; i < 10; i += 1) insert.run(`expired-${i}`, now - 1000 - i);
    for (let i = 0; i < 5; i += 1) insert.run(`fresh-${i}`, now + 60_000);

    const planRows = db.prepare(`EXPLAIN QUERY PLAN ${DPOP_QUERY_PLAN_SQL}`).all(now - 500) as Array<{ detail?: string }>;
    const planText = planRows.map((r) => r.detail ?? '').join(' | ');
    expect(planText).not.toContain('SCAN dpop_replay_proofs');

    const v = createDpopVerifier({ db, expectedOrigins: ['https://wb.example.com'] });
    const deleted = v.purgeExpiredAuthRows(now);
    expect(deleted).toBe(10);
    const remaining = db.prepare('SELECT replay_key FROM dpop_replay_proofs ORDER BY replay_key').all() as Array<{ replay_key: string }>;
    expect(remaining).toHaveLength(5);
    expect(remaining.every((r) => r.replay_key.startsWith('fresh-'))).toBe(true);
  });
});

describe('Step-up HMAC tokens and recency window', () => {
  it('binds sessionId+principalId+actionKey, enforces HMAC integrity and 5min expiry window', () => {
    let now = 1_000_000;
    const secret = Buffer.from('fixed-test-secret-32-bytes-long!!!');
    const svc = createStepUpService({ secretProvider: () => secret, now: () => now });
    const token = svc.issueStepUpToken({ sessionId: 's1', principalId: 'p1', actionKey: 'gate.resolve:g1' });

    expect(svc.verifyStepUpToken({ token, sessionId: 's1', principalId: 'p1', actionKey: 'gate.resolve:g1' })).toBe(true);

    // Cross-purpose (different actionKey) rejected.
    expect(svc.verifyStepUpToken({ token, sessionId: 's1', principalId: 'p1', actionKey: 'admin.grant' })).toBe(false);
    // Cross-session搬运 rejected.
    expect(svc.verifyStepUpToken({ token, sessionId: 's2', principalId: 'p1', actionKey: 'gate.resolve:g1' })).toBe(false);
    // Wrong principal rejected.
    expect(svc.verifyStepUpToken({ token, sessionId: 's1', principalId: 'p2', actionKey: 'gate.resolve:g1' })).toBe(false);

    // Tamper payload one character -> HMAC mismatch.
    const [p0, p1] = token.split('.');
    const tamperedChar = p0[0] === 'A' ? 'B' : 'A';
    const tampered = `${tamperedChar}${p0.slice(1)}.${p1}`;
    expect(svc.verifyStepUpToken({ token: tampered, sessionId: 's1', principalId: 'p1', actionKey: 'gate.resolve:g1' })).toBe(false);

    // Advance clock beyond 5min by 1ms -> expired.
    now += STEP_UP_WINDOW_MS + 1;
    expect(svc.verifyStepUpToken({ token, sessionId: 's1', principalId: 'p1', actionKey: 'gate.resolve:g1', now })).toBe(false);
  });

  it('assertRecentStepUp accepts within 5min and rejects older or null last_step_up_at', () => {
    const now = 10_000_000;
    const svc = createStepUpService({ now: () => now });
    expect(() => svc.assertRecentStepUp({ last_step_up_at: now - 4 * 60_000 }, now)).not.toThrow();
    expect(() => svc.assertRecentStepUp({ last_step_up_at: now - STEP_UP_WINDOW_MS - 1 }, now)).toThrowError(/step-up/i);
    expect(() => svc.assertRecentStepUp({ last_step_up_at: null }, now)).toThrowError(/step-up/i);
  });
});
