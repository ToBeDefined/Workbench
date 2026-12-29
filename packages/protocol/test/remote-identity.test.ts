import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { generateDeviceKeyPair, fingerprintOfPublicKey, publicKeyToSpkiDer } from '../src/identity.js';
import { loadOrCreateDeviceKey, deviceKeyPaths } from '../src/key-store.js';
import {
  CHALLENGE_ROLES,
  INVITE_INVALID_OR_EXPIRED,
  MAX_CHALLENGE_TTL_MS,
  MAX_INVITE_TTL_MS,
  PairingInviteCodec,
  consumeInvite,
  createChallenge,
  createChallengeNonceStore,
  createPairingInvite,
  recordInviteFailure,
  signChallenge,
  verifyChallenge,
} from '../src/challenge.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const tempDirs: string[] = [];
const openDbs: DatabaseSync[] = [];

afterEach(() => {
  while (openDbs.length) {
    const db = openDbs.pop()!;
    try { db.close(); } catch { /* ignore */ }
  }
  while (tempDirs.length) {
    const d = tempDirs.pop()!;
    if (d.startsWith(os.tmpdir()) && path.basename(d).startsWith('wb-sec01-')) {
      fs.rmSync(d, { recursive: true, force: true });
    }
  }
});

function makeTempDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-sec01-'));
  tempDirs.push(d);
  return d;
}

function mode(p: string): number {
  return fs.statSync(p).mode & 0o777;
}

function openRemoteDb(dbPath?: string): DatabaseSync {
  const dir = dbPath ? path.dirname(dbPath) : makeTempDir();
  const file = dbPath ?? path.join(dir, 'remote.db');
  const db = new DatabaseSync(file);
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec('PRAGMA busy_timeout = 1000;');
  const migSql = fs.readFileSync(path.resolve(here, '../../storage/migrations/005_remote.sql'), 'utf8');
  db.exec(migSql);
  openDbs.push(db);
  return db;
}

function insertCreator(db: DatabaseSync, id: string, accountId: string, scopes: string[]): void {
  db.prepare(
    "INSERT INTO principals (id, account_id, kind, display_name, scopes_json, created_at) VALUES (?, ?, 'human', ?, ?, ?)"
  ).run(id, accountId, id, JSON.stringify(scopes), Date.now());
}

function errShape(fn: () => unknown): { code: unknown; reasonCode: unknown; message: string } {
  try {
    fn();
    throw new Error('expected throw');
  } catch (e) {
    const err = e as { code?: unknown; reasonCode?: unknown; message: string };
    return { code: err.code, reasonCode: err.reasonCode, message: err.message };
  }
}

describe('M5-SEC-01 Ed25519 identity & challenge-response', () => {
  it('generates per-host keypairs with 32-hex-char sha256(SPKI) fingerprint and domain-separated single-use signatures', () => {
    const a = generateDeviceKeyPair();
    const b = generateDeviceKeyPair();
    expect(a.fingerprint).not.toBe(b.fingerprint);
    expect(a.fingerprint).toMatch(/^[0-9a-f]{32}$/);
    const der = Buffer.from(a.publicKeySpki, 'base64');
    expect(crypto.createHash('sha256').update(der).digest('hex').slice(0, 32)).toBe(a.fingerprint);
    expect(JSON.stringify(a)).not.toContain('PRIVATE KEY');
    expect(Object.keys(a).sort()).toEqual(['fingerprint', 'publicKeySpki']);

    const now = 1_700_000_000_000;
    const store = createChallengeNonceStore();
    const ch = createChallenge({ audience: 'workbench-control', principalId: 'p1', now, store });
    expect(ch.exp - now).toBeLessThanOrEqual(MAX_CHALLENGE_TTL_MS);
    expect(Buffer.from(ch.nonce, 'base64url').length).toBe(32);

    const sig = signChallenge(a.privateKey, ch, 'control-device');
    const base = { publicKeySpki: a.publicKeySpki, challenge: ch, role: 'control-device', signature: sig, now: now + 100, store, expectedFingerprint: a.fingerprint };
    expect(verifyChallenge({ ...base, role: 'runner' })).toBe(false);
    expect(verifyChallenge({ ...base, expectedAudience: 'runner:r1' })).toBe(false);
    expect(verifyChallenge({ ...base, expectedAudience: 'workbench-control', role: 'runner', expectedRole: 'control-device' })).toBe(false);
    expect(verifyChallenge({ ...base, expectedAudience: 'workbench-control' })).toBe(true);
    expect(verifyChallenge({ ...base, expectedAudience: 'workbench-control' })).toBe(false);

    const ch2 = createChallenge({ audience: 'workbench-control', now, store });
    const sig2 = signChallenge(a.privateKey, ch2, 'runner');
    expect(verifyChallenge({ ...base, challenge: ch2, role: 'runner', signature: sig2, expectedAudience: 'runner:r2' })).toBe(false);
    expect(verifyChallenge({ ...base, challenge: ch2, role: 'runner', signature: sig2, expectedAudience: 'runner:r1' })).toBe(false);
    expect(verifyChallenge({ ...base, challenge: ch2, role: 'runner', signature: sig2, expectedAudience: 'workbench-control' })).toBe(true);

    const ch3 = createChallenge({ audience: 'workbench-control', ttlMs: 999_999, now, store });
    expect(ch3.exp - now).toBe(MAX_CHALLENGE_TTL_MS);
    const sig3 = signChallenge(a.privateKey, ch3, 'human-browser');
    expect(verifyChallenge({ ...base, challenge: ch3, role: 'human-browser', signature: sig3, now: ch3.exp + 1 })).toBe(false);

    expect(CHALLENGE_ROLES).toEqual(['control-device', 'runner', 'human-browser']);
  });

  it('stores private key 0600 / dir 0700 atomically, reloads matching pair, tightens loose perms and rejects mismatch', () => {
    const dir = makeTempDir();
    const warnings: string[] = [];
    const k1 = loadOrCreateDeviceKey(path.join(dir, 'keys'), 'host-a', { onWarn: (m) => warnings.push(m) });
    const { privateKeyPath, publicKeyPath } = deviceKeyPaths(path.join(dir, 'keys'), 'host-a');
    expect(mode(path.join(dir, 'keys'))).toBe(0o700);
    expect(mode(privateKeyPath)).toBe(0o600);
    expect(mode(publicKeyPath)).toBe(0o644);
    expect(fingerprintOfPublicKey(k1.privateKey)).toBe(k1.fingerprint);
    expect(JSON.stringify(k1)).not.toContain('BEGIN PRIVATE KEY');

    const k1Again = loadOrCreateDeviceKey(path.join(dir, 'keys'), 'host-a');
    expect(k1Again.publicKeySpki).toBe(k1.publicKeySpki);
    expect(k1Again.fingerprint).toBe(k1.fingerprint);
    expect(k1Again.privateKeyPath).toBe(privateKeyPath);

    fs.chmodSync(privateKeyPath, 0o644);
    fs.chmodSync(path.join(dir, 'keys'), 0o755);
    loadOrCreateDeviceKey(path.join(dir, 'keys'), 'host-a', { onWarn: (m) => warnings.push(m) });
    expect(mode(privateKeyPath)).toBe(0o600);
    expect(mode(path.join(dir, 'keys'))).toBe(0o700);
    expect(warnings.length).toBeGreaterThanOrEqual(2);

    const other = generateDeviceKeyPair();
    fs.writeFileSync(publicKeyPath, crypto.createPublicKey({ key: Buffer.from(other.publicKeySpki, 'base64'), format: 'der', type: 'spki' }).export({ type: 'spki', format: 'pem' }));
    expect(() => loadOrCreateDeviceKey(path.join(dir, 'keys'), 'host-a')).toThrow(/mismatch/i);

    expect(() => loadOrCreateDeviceKey(dir, '../escape')).toThrow();
    expect(publicKeyToSpkiDer(k1.publicKey).equals(Buffer.from(k1.publicKeySpki, 'base64'))).toBe(true);
  });
});

describe('M5-SEC-01 pairing invites: 32B, TTL<=10m, <=4 active, attempts<=5, atomic single-use, uniform error', () => {
  it('enforces creation subset, active<=4 and atomic consumption across two connections (20 attempts -> 1 success)', () => {
    const dir = makeTempDir();
    const db1 = openRemoteDb(path.join(dir, 'shared.db'));
    const db2 = openRemoteDb(path.join(dir, 'shared.db'));
    const codec = new PairingInviteCodec();
    insertCreator(db1, 'owner-1', 'acct-1', ['gate:read', 'task:read', 'evidence:read']);

    const t0 = 1_700_000_000_000;
    const inv = codec.createInvite(db1, { createdBy: 'owner-1', accountId: 'acct-1', requestedScopes: ['task:read'], now: t0 });
    expect(Buffer.from(inv.token, 'base64url').length).toBe(32);
    expect(inv.expiresAt - t0).toBe(MAX_INVITE_TTL_MS);
    expect(inv.maxAttempts).toBe(5);
    expect(inv.fragment.startsWith('#t=')).toBe(true);

    const row = db1.prepare('SELECT * FROM pairing_invites WHERE token_hash = ?').get(inv.tokenHash) as Record<string, unknown>;
    expect(row.token_hash).toBe(crypto.createHash('sha256').update(inv.token).digest('hex'));
    for (const v of Object.values(row)) {
      expect(String(v)).not.toContain(inv.token);
    }

    expect(() =>
      codec.createInvite(db1, { createdBy: 'owner-1', accountId: 'acct-1', requestedScopes: ['admin:pair'], now: t0 })
    ).toThrow(expect.objectContaining({ reasonCode: 'FORBIDDEN_SCOPE_ESCALATION' }));

    for (let i = 0; i < 3; i++) {
      codec.createInvite(db1, { createdBy: 'owner-1', accountId: 'acct-1', now: t0, ttlMs: 60_000 });
    }
    expect(codec.countActiveInvites(db1, 'owner-1', t0)).toBe(4);
    expect(() => codec.createInvite(db1, { createdBy: 'owner-1', accountId: 'acct-1', now: t0 })).toThrow(/revoke|limit/i);

    expect(codec.revokeInvite(db1, { tokenHash: inv.tokenHash }, t0)).toBe(true);
    expect(codec.countActiveInvites(db1, 'owner-1', t0)).toBe(3);
    const shortLived = codec.createInvite(db1, { createdBy: 'owner-1', accountId: 'acct-1', now: t0, ttlMs: 1000 });
    expect(codec.countActiveInvites(db1, 'owner-1', t0)).toBe(4);
    expect(shortLived.expiresAt - t0).toBe(1000);
    expect(() => consumeInvite(db1, shortLived.token, t0 + 1001)).toThrow(INVITE_INVALID_OR_EXPIRED);
    expect(() => consumeInvite(db2, inv.token, t0 + 1)).toThrow(INVITE_INVALID_OR_EXPIRED);
  });

  it('exactly 1 of 20 consume attempts across two connections succeeds and all failures are identical INVITE_INVALID_OR_EXPIRED', () => {
    const dir = makeTempDir();
    const db1 = openRemoteDb(path.join(dir, 'c.db'));
    const db2 = openRemoteDb(path.join(dir, 'c.db'));
    insertCreator(db1, 'creator', 'acct', ['gate:read', 'task:read']);
    const now = 1_700_000_000_000;
    const inv = createPairingInvite(db1, { createdBy: 'creator', accountId: 'acct', requestedScopes: ['gate:read'], now });

    let successes = 0;
    const failures: Array<{ code: unknown; reasonCode: unknown; message: string }> = [];
    for (let i = 0; i < 20; i++) {
      const conn = i % 2 === 0 ? db1 : db2;
      try {
        const res = consumeInvite(conn, inv.token, now + i + 1, `user-${i}`);
        expect(res.defaultScopes).toEqual(['gate:read']);
        successes++;
      } catch (e) {
        failures.push(errShape(() => { throw e; }));
      }
    }
    expect(successes).toBe(1);
    expect(failures).toHaveLength(19);
    for (const f of failures) {
      expect(f).toEqual({ code: INVITE_INVALID_OR_EXPIRED, reasonCode: INVITE_INVALID_OR_EXPIRED, message: INVITE_INVALID_OR_EXPIRED });
    }
  });

  it('max_attempts=5 locks out after failed attempts; unknown token shape matches all other failures', () => {
    const db = openRemoteDb();
    insertCreator(db, 'c1', 'acct', ['gate:read']);
    const now = 1_700_000_000_000;
    const inv = createPairingInvite(db, { createdBy: 'c1', accountId: 'acct', requestedScopes: ['gate:read'], now });

    for (let i = 0; i < 4; i++) {
      expect(recordInviteFailure(db, inv.token)).toBe(1);
    }
    const row4 = db.prepare('SELECT attempt_count FROM pairing_invites WHERE token_hash = ?').get(inv.tokenHash) as { attempt_count: number };
    expect(row4.attempt_count).toBe(4);
    expect(recordInviteFailure(db, inv.token)).toBe(1);
    expect(recordInviteFailure(db, inv.token)).toBe(0);

    const unknownShape = errShape(() => consumeInvite(db, 'nonexistent-token-xyz', now));
    const lockedShape = errShape(() => consumeInvite(db, inv.token, now));
    expect(lockedShape).toEqual(unknownShape);
    expect(lockedShape.code).toBe(INVITE_INVALID_OR_EXPIRED);

    const expired = createPairingInvite(db, { createdBy: 'c1', accountId: 'acct', now, ttlMs: 1000 });
    const expiredShape = errShape(() => consumeInvite(db, expired.token, now + 1001));
    expect(expiredShape).toEqual(unknownShape);

    const revoked = createPairingInvite(db, { createdBy: 'c1', accountId: 'acct', now });
    expect(new PairingInviteCodec().revokeInvite(db, { token: revoked.token }, now)).toBe(true);
    expect(errShape(() => consumeInvite(db, revoked.token, now))).toEqual(unknownShape);
  });

  it('creator revocation or scope reduction invalidates outstanding invites without consuming used_at', () => {
    const db = openRemoteDb();
    insertCreator(db, 'c2', 'acct2', ['gate:read', 'task:read']);
    const now = 1_700_000_000_000;
    const inv = createPairingInvite(db, { createdBy: 'c2', accountId: 'acct2', requestedScopes: ['task:read'], now });

    db.prepare('UPDATE principals SET scopes_json = ? WHERE id = ?').run(JSON.stringify(['gate:read']), 'c2');
    expect(errShape(() => consumeInvite(db, inv.token, now + 1))).toEqual(errShape(() => consumeInvite(db, 'missing', now + 1)));
    const afterFail = db.prepare('SELECT used_at, attempt_count FROM pairing_invites WHERE token_hash = ?').get(inv.tokenHash) as { used_at: number | null; attempt_count: number };
    expect(afterFail.used_at).toBeNull();
    expect(afterFail.attempt_count).toBe(1);

    db.prepare('UPDATE principals SET scopes_json = ? WHERE id = ?').run(JSON.stringify(['gate:read', 'task:read']), 'c2');
    expect(consumeInvite(db, inv.token, now + 2).accountId).toBe('acct2');

    const inv2 = createPairingInvite(db, { createdBy: 'c2', accountId: 'acct2', now });
    db.prepare('UPDATE principals SET revoked_at = ? WHERE id = ?').run(now + 3, 'c2');
    expect(errShape(() => consumeInvite(db, inv2.token, now + 4))).toEqual(errShape(() => consumeInvite(db, 'missing', now + 4)));
  });
});
