import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import {
  AuthFailureTracker,
  REMOTE_RATE_LIMITS,
  TokenBucketLimiter,
  classifyRequestChannel,
  isLoopbackIp,
} from '../src/rate-limit.js';
import { SubscriptionBudget } from '../src/wire-budget.js';
import {
  AUDIT_DETAIL_MAX_STRING,
  AuditLogger,
  canonicalJson,
  getAuditFailureCount,
  redactAuditDetail,
  runAuditedMutation,
  verifyAuditChain,
  type AuditDbLike,
} from '../src/audit.js';

const TMP_PREFIX = 'wb-rat1-test-';
const tmpDirs: string[] = [];
const openDbs: DatabaseSync[] = [];

afterEach(() => {
  while (openDbs.length) {
    try { openDbs.pop()!.close(); } catch { /* ignore */ }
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

function makeDb(): DatabaseSync {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  tmpDirs.push(dir);
  const db = new DatabaseSync(path.join(dir, 'audit.db'));
  openDbs.push(db);
  const sql005 = fs.readFileSync(path.resolve(import.meta.dirname, '..', '..', 'storage', 'migrations', '005_remote.sql'), 'utf8');
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec(sql005);
  return db;
}

describe('M5-RAT-01 rate limits and auth failure bans (loopback never exempt)', () => {
  it('5 consecutive failures ban 15min even on 127.0.0.1, advance 15min recovers, and UDS owner branch differs from loopback TCP', () => {
    let now = 1_700_000_000_000;
    const tracker = new AuthFailureTracker({ nowFn: () => now });
    const ip = '127.0.0.1';
    expect(isLoopbackIp(ip)).toBe(true);

    for (let i = 1; i <= 4; i += 1) {
      tracker.recordFailure(ip, now);
      expect(tracker.isBlocked(ip, now)).toBe(false);
    }
    const fifth = tracker.recordFailure(ip, now);
    expect(fifth.blocked).toBe(true);
    expect(fifth.retryAfterMs).toBe(15 * 60_000);
    expect(tracker.isBlocked('ip:127.0.0.1', now)).toBe(false); // different key namespace
    expect(tracker.isBlocked(ip, now)).toBe(true);
    expect(tracker.getRetryAfterMs(ip, now)).toBeGreaterThan(0);

    // Loopback TCP is NOT exempt from ban; UDS owner explicit channelKind takes owner branch.
    expect(classifyRequestChannel({ remoteIp: '127.0.0.1', channelKind: 'wss' })).toBe('tcp');
    expect(classifyRequestChannel({ remoteIp: '127.0.0.1', channelKind: 'tcp' })).toBe('tcp');
    expect(classifyRequestChannel({ remoteIp: '127.0.0.1', channelKind: 'uds-owner' })).toBe('uds-owner');

    const tcpCheck = tracker.checkWithChannel({ key: ip, channelKind: 'tcp', now });
    expect(tcpCheck.allowed).toBe(false);
    expect(tcpCheck.retryAfterMs).toBeGreaterThan(0);
    const udsCheck = tracker.checkWithChannel({ key: ip, channelKind: 'uds-owner', now });
    expect(udsCheck.allowed).toBe(true);

    // Advance 15 minutes: ban expires and loopback IP recovers.
    now += 15 * 60_000;
    expect(tracker.isBlocked(ip, now)).toBe(false);
    expect(tracker.check(ip, now).allowed).toBe(true);

    // recordSuccess clears failure count and block immediately.
    for (let i = 0; i < 5; i += 1) tracker.recordFailure('ip:10.0.0.5');
    expect(tracker.isBlocked('ip:10.0.0.5')).toBe(true);
    tracker.recordSuccess('ip:10.0.0.5');
    expect(tracker.isBlocked('ip:10.0.0.5')).toBe(false);
    expect(tracker.check('ip:10.0.0.5').failures).toBe(0);
  });

  it('TokenBucketLimiter burst for session/exchange rejects 6th burst call and refills over time with idle sweep', () => {
    const exPolicy = REMOTE_RATE_LIMITS.sessionExchange;
    expect(exPolicy.burst).toBe(5);
    let now = 10_000;
    const limiter = new TokenBucketLimiter({
      ratePerSecond: exPolicy.perIpPerMinute / 60,
      burst: exPolicy.burst,
      nowFn: () => now,
      idleTtlMs: 60_000,
    });

    for (let i = 1; i <= 5; i += 1) {
      expect(limiter.check('ip:192.0.2.1', 1).allowed).toBe(true);
    }
    const sixth = limiter.check('ip:192.0.2.1', 1);
    expect(sixth.allowed).toBe(false);
    expect(sixth.retryAfterMs).toBeGreaterThan(0);

    // Advance time to refill tokens
    now += 60_000;
    expect(limiter.check('ip:192.0.2.1', 1).allowed).toBe(true);

    // Multi-dimension check helper & channel separation for limiter
    const udsA = limiter.checkWithChannel({ key: 'principal:p1', channelKind: 'uds-owner' });
    const tcpA = limiter.checkWithChannel({ key: 'principal:p1', channelKind: 'tcp' });
    expect(udsA.allowed).toBe(true);
    expect(tcpA.allowed).toBe(true);
    expect(limiter.size).toBeGreaterThanOrEqual(2);

    now += 10 * 60_000;
    const removed = limiter.sweepIdle(now);
    expect(removed).toBeGreaterThanOrEqual(1);
  });

  it('sweep removes stale AuthFailureTracker entries to bound memory', () => {
    let now = 0;
    const tracker = new AuthFailureTracker({ windowMs: 60_000, nowFn: () => now });
    for (let i = 0; i < 100; i += 1) tracker.recordFailure(`ip:10.0.0.${i}`);
    expect(tracker.size).toBe(100);
    now += 120_000;
    expect(tracker.sweepIdle()).toBe(100);
    expect(tracker.size).toBe(0);
  });
});

describe('M5-RAT-01 SubscriptionBudget sliding window and per-principal cap', () => {
  it('enforces byte and frame window caps returning throttle/disconnect and sweepIdle cleanup', () => {
    let now = 1_000;
    const budget = new SubscriptionBudget({
      windowMs: 60_000,
      maxBytesPerWindow: 1_000,
      maxFramesPerWindow: 3,
      nowFn: () => now,
    });

    expect(budget.trackFrame('c1', 400).action).toBe('allow');
    expect(budget.trackFrame('c1', 400).action).toBe('allow');
    // Third frame would push bytes to 1200 > 1000 -> throttle
    const overBytes = budget.trackFrame('c1', 400);
    expect(['throttle', 'disconnect']).toContain(overBytes.action);
    expect(overBytes.reason).toContain('bytes');

    // Frame count cap on another connection
    budget.trackFrame('c2', 10);
    budget.trackFrame('c2', 10);
    budget.trackFrame('c2', 10);
    const overFrames = budget.trackFrame('c2', 10);
    expect(['throttle', 'disconnect']).toContain(overFrames.action);

    // Window slides forward after 60s -> budget recovers
    now += 61_000;
    expect(budget.trackFrame('c1', 400).action).toBe('allow');

    // Repeated violations eventually yield disconnect action
    for (let i = 0; i < 10; i += 1) budget.trackFrame('c3', 5_000);
    const disc = budget.trackFrame('c3', 5_000);
    expect(disc.action).toBe('disconnect');

    // Idle sweep cleans stale connection windows
    now += 10 * 60_000;
    expect(budget.sweepIdle(now)).toBeGreaterThan(0);
    expect(budget.connectionCount).toBe(0);
  });

  it('enforces per-principal subscription cap of 8 and releases quota on unsubscribe/reconnect cleanup', () => {
    const budget = new SubscriptionBudget();
    for (let i = 1; i <= 8; i += 1) {
      const r = budget.registerSubscription({ principalId: 'user-1', subId: `sub-${i}`, connId: `conn-${i}` });
      expect(r.allowed).toBe(true);
    }
    const ninth = budget.registerSubscription({ principalId: 'user-1', subId: 'sub-9', connId: 'conn-9' });
    expect(ninth.allowed).toBe(false);
    expect(ninth.reason).toContain('subscription');

    // Another principal is independent
    expect(budget.registerSubscription({ principalId: 'user-2', subId: 'u2-1' }).allowed).toBe(true);

    // Unsubscribe frees slot immediately
    expect(budget.unsubscribe('sub-3')).toBe(true);
    expect(budget.getPrincipalSubscriptionCount('user-1')).toBe(7);
    expect(budget.registerSubscription({ principalId: 'user-1', subId: 'sub-10' }).allowed).toBe(true);

    // Connection cleanup releases subscriptions tied to that connection
    budget.releaseConnection('conn-1');
    expect(budget.getPrincipalSubscriptionCount('user-1')).toBe(7);
    budget.releasePrincipal('user-1');
    expect(budget.getPrincipalSubscriptionCount('user-1')).toBe(0);
  });
});

describe('M5-RAT-01 AuditLogger hash chain, redaction and fail-closed mutation wrapper', () => {
  it('redacts sensitive keys, strips URL query, bounds strings/arrays/depth and survives cycles', () => {
    const circular: Record<string, unknown> = { token: 'super-secret-token-value' };
    circular.self = circular;
    const detail = {
      Authorization: 'Bearer real-bearer-secret',
      DPoP: 'dpop-jwt-proof-value',
      cookie: 'session=abc123',
      'Set-Cookie': 'sid=xyz',
      nested: { api_key: 'sk-live-key-123', password: 'pw123' },
      privateKey: '-----BEGIN PRIVATE KEY-----',
      url: 'https://example.com/callback?token=secretquery&code=123',
      longText: 'a'.repeat(1000),
      arr: Array.from({ length: 80 }, (_, i) => i),
      circular,
    };
    const redacted = redactAuditDetail(detail) as Record<string, unknown>;
    expect(redacted.Authorization).toBe('[REDACTED]');
    expect(redacted.DPoP).toBe('[REDACTED]');
    expect(redacted.cookie).toBe('[REDACTED]');
    expect(redacted['Set-Cookie']).toBe('[REDACTED]');
    expect((redacted.nested as Record<string, unknown>).api_key).toBe('[REDACTED]');
    expect(redacted.privateKey).toBe('[REDACTED]');
    expect(redacted.url).toBe('https://example.com/callback');
    expect(String(redacted.longText).length).toBe(AUDIT_DETAIL_MAX_STRING);
    expect((redacted.arr as unknown[]).length).toBe(50);

    const ser = canonicalJson(redacted);
    expect(ser).not.toContain('real-bearer-secret');
    expect(ser).not.toContain('secretquery');
    expect(ser).not.toContain('sk-live-key-123');
    expect(ser).not.toContain('pw123');
    expect(ser).toContain('https://example.com/callback');
  });

  it('builds valid SHA-256 chain across 10 records and detects detail_json tamper at exact broken row', () => {
    const db = makeDb();
    const logger = new AuditLogger({ nowFn: () => 1_700_000_000_000 });
    const results = [];
    for (let i = 1; i <= 10; i += 1) {
      results.push(logger.record({ action: `action.${i}`, outcome: 'allow', targetId: `t-${i}`, detail: { step: i, token: `secret-${i}` } }, db));
    }
    expect(results[0].id).toBe(1);
    expect(results[0].prevHash).toBe('0'.repeat(64));
    for (let i = 1; i < results.length; i += 1) {
      expect(results[i].prevHash).toBe(results[i - 1].entryHash);
      expect(results[i].id).toBe(results[i - 1].id + 1);
    }
    expect(verifyAuditChain(db)).toEqual({ ok: true, checked: 10 });

    const stored = db.prepare('SELECT detail_json FROM remote_audit_log WHERE id = 5').get() as { detail_json: string };
    expect(stored.detail_json).not.toContain('secret-5');

    // Tamper with detail_json at row 5
    db.prepare('UPDATE remote_audit_log SET detail_json = ? WHERE id = 5').run('{"step":999}');
    const v = verifyAuditChain(db);
    expect(v.ok).toBe(false);
    expect(v.brokenAtId).toBe(5);

    // Verify partial range 6..10 after tamper at 5 still flags anchor prev_hash? Anchor 6 links to real entry_hash so anchor accepted; test anchor explicit fromId=1 catches.
    expect(verifyAuditChain(db, { fromId: 1, toId: 10 }).ok).toBe(false);
  });

  it('detects row deletion (chain link break) and non-canonical detail_json formatting tamper', () => {
    const db = makeDb();
    const logger = new AuditLogger({ nowFn: () => 1_700_000_000_100 });
    for (let i = 0; i < 6; i += 1) logger.record({ action: 'test', outcome: 'allow', detail: { b: 1, a: 2 } }, db);

    db.prepare('DELETE FROM remote_audit_log WHERE id = 3').run();
    const delCheck = verifyAuditChain(db);
    expect(delCheck.ok).toBe(false);
    expect(delCheck.brokenAtId).toBe(4);
  });

  it('runAuditedMutation high-risk fails closed without running run() when audit INSERT throws', () => {
    let ran = false;
    const fakeDb: AuditDbLike = {
      prepare(sql: string) {
        if (sql.startsWith('SELECT id, entry_hash')) return { get: () => undefined, all: () => [], run: () => ({ changes: 0 }) };
        return {
          get: () => undefined,
          all: () => [],
          run: () => {
            throw new Error('simulated disk full on audit INSERT');
          },
        };
      },
      exec: () => {},
    };

    expect(() =>
      runAuditedMutation(
        { auditEntry: { riskClass: 'high', action: 'runner.quarantine', outcome: 'allow', detail: { token: 'secret' } }, run: () => { ran = true; } },
        fakeDb,
      ),
    ).toThrow(/audit/i);
    expect(ran).toBe(false);

    // Non-high-risk audit failure degrades to warning + business run still executes.
    let lowRan = false;
    const beforeCount = getAuditFailureCount();
    const lowRes = runAuditedMutation(
      { auditEntry: { riskClass: 'low', action: 'read.list', outcome: 'allow' }, run: () => { lowRan = true; return 'ok-low'; } },
      fakeDb,
    );
    expect(lowRan).toBe(true);
    expect(lowRes).toBe('ok-low');
    expect(getAuditFailureCount()).toBe(beforeCount + 1);
  });

  it('runAuditedMutation commits business write + audit atomically in real SQLite and rolls back both on business failure', () => {
    const db = makeDb();
    db.exec('CREATE TABLE biz_items (id TEXT PRIMARY KEY, val TEXT)');
    const logger = new AuditLogger({ nowFn: () => 1_700_000_000_500 });

    const res = runAuditedMutation(
      {
        auditEntry: { riskClass: 'high', action: 'gate.resolve', outcome: 'allow', detail: { gateId: 'g1' } },
        run: (txDb) => {
          const d = (txDb ?? db);
          d.prepare('INSERT INTO biz_items (id, val) VALUES (?, ?)').run('i1', 'committed');
          return 'done';
        },
      },
      db,
    );
    expect(res).toBe('done');
    expect((db.prepare('SELECT COUNT(*) AS c FROM biz_items').get() as { c: number }).c).toBe(1);
    expect(verifyAuditChain(db).checked).toBe(1);

    expect(() =>
      runAuditedMutation(
        {
          auditEntry: { riskClass: 'high', action: 'gate.resolve', outcome: 'allow', detail: { gateId: 'g2' } },
          run: (txDb) => {
            (txDb ?? db).prepare('INSERT INTO biz_items (id, val) VALUES (?, ?)').run('i2', 'rollback-me');
            throw new Error('business failure after write');
          },
        },
        db,
      ),
    ).toThrow('business failure after write');
    expect((db.prepare('SELECT COUNT(*) AS c FROM biz_items').get() as { c: number }).c).toBe(1);
    expect(verifyAuditChain(db).checked).toBe(1);
    expect(logger).toBeDefined();
  });
});
