import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { closeDatabase, openDatabase } from '../src/db.js';
import { defaultMigrationsDir, runMigrations, sha256Hex } from '../src/migrate.js';

const EXPECTED_005_TABLES = [
  'principals',
  'pairing_invites',
  'remote_sessions',
  'ws_tickets',
  'dpop_replay_proofs',
  'webauthn_credentials',
  'remote_resource_owners',
  'remote_object_grants',
  'remote_runners',
  'remote_audit_log',
  'distributed_leases',
] as const;

const tempDirs: string[] = [];
const openDbs: DatabaseSync[] = [];

afterEach(() => {
  while (openDbs.length) {
    const db = openDbs.pop()!;
    try {
      closeDatabase(db);
    } catch {
      try { db.close(); } catch { /* already closed */ }
    }
  }
  while (tempDirs.length) {
    const d = tempDirs.pop()!;
    if (d.startsWith(os.tmpdir()) && path.basename(d).startsWith('wb-mig005-')) {
      fs.rmSync(d, { recursive: true, force: true });
    }
  }
});

function makeDb(): DatabaseSync {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-mig005-'));
  tempDirs.push(dir);
  const db = openDatabase({ path: path.join(dir, 'm.db') });
  openDbs.push(db);
  return db;
}

function planDetails(db: DatabaseSync, sql: string, params: Array<string | number> = []): string {
  return db.prepare('EXPLAIN QUERY PLAN ' + sql).all(...params).map((r) => String((r as { detail: string }).detail)).join(' | ');
}

describe('005_remote.sql migration ledger, idempotency, constraints and plans', () => {
  it('runMigrations applies and skips v5 idempotently with stable checksum and 39 tables after 001+005', () => {
    const dir = defaultMigrationsDir();
    const sql001 = fs.readFileSync(path.join(dir, '001_core.sql'), 'utf8');
    const sql005 = fs.readFileSync(path.join(dir, '005_remote.sql'), 'utf8');
    const sources = [
      { version: 1, name: '001_core.sql', sql: sql001 },
      { version: 5, name: '005_remote.sql', sql: sql005 },
    ];

    const db = makeDb();
    const r1 = runMigrations(db, { migrations: sources });
    expect(r1.appliedVersions).toEqual([1, 5]);
    expect(r1.totalApplied).toBe(2);

    const r2 = runMigrations(db, { migrations: sources });
    expect(r2.appliedVersions).toEqual([]);
    expect(r2.skippedVersions).toEqual([1, 5]);

    const ledger = db.prepare('SELECT version, name, checksum FROM schema_migrations WHERE version = 5').get() as { version: number; name: string; checksum: string };
    expect(ledger.name).toBe('005_remote.sql');
    expect(ledger.checksum).toBe(sha256Hex(sql005));

    db.exec('BEGIN IMMEDIATE;');
    db.exec(sql005);
    db.exec('COMMIT;');
    db.exec('BEGIN IMMEDIATE;');
    db.exec(sql005);
    db.exec('COMMIT;');

    const logicalCount = db.prepare("SELECT count(*) AS c FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'events_fts_%'").get() as { c: number };
    expect(logicalCount.c).toBe(39);

    for (const t of EXPECTED_005_TABLES) {
      const row = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name=?").get(t);
      expect(row, `missing table ${t}`).toBeTruthy();
    }
    expect(db.prepare('PRAGMA foreign_key_check').all()).toEqual([]);
    expect((db.prepare('PRAGMA integrity_check').get() as { integrity_check: string }).integrity_check).toBe('ok');

    const fullDb = makeDb();
    runMigrations(fullDb);
    const fullCount = fullDb.prepare("SELECT count(*) AS c FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'events_fts_%'").get() as { c: number };
    expect(fullCount.c).toBe(52);
  });

  it('NO ACTION FKs prevent physical delete of referenced principals and sessions', () => {
    const db = makeDb();
    runMigrations(db, { upToVersion: 5 });
    const now = 1_700_000_000_000;
    db.prepare('INSERT INTO principals (id, account_id, kind, display_name, created_at) VALUES (?,?,?,?,?)').run('p1', 'a1', 'device', 'dev1', now);
    db.prepare(
      "INSERT INTO remote_sessions (id, principal_id, account_id, token_hash, csrf_secret_hash, auth_method, authz_version, auth_time, expires_at, idle_expires_at, last_seen_at, created_at) VALUES ('s1','p1','a1','th1','cs1','device-challenge',1,?,?,?,?,?)"
    ).run(now, now + 100_000, now + 50_000, now, now);
    db.prepare('INSERT INTO ws_tickets (ticket_hash, principal_id, session_id, expires_at, created_at) VALUES (?,?,?,?,?)').run('tk-1', 'p1', 's1', now + 30_000, now);
    expect(() => db.prepare('DELETE FROM principals WHERE id = ?').run('p1')).toThrow(/FOREIGN KEY/);
    expect(() => db.prepare('DELETE FROM remote_sessions WHERE id = ?').run('s1')).toThrow(/FOREIGN KEY/);
    db.prepare('UPDATE principals SET revoked_at = ? WHERE id = ?').run(now, 'p1');
    expect((db.prepare('SELECT revoked_at FROM principals WHERE id = ?').get('p1') as { revoked_at: number }).revoked_at).toBe(now);
  });

  it('atomic conditional consume SQL single-use for invites and ws_tickets and all hot EXPLAIN plans use SEARCH', () => {
    const db = makeDb();
    runMigrations(db, { upToVersion: 5 });
    const nowMs = 1_700_000_000_000;
    db.prepare('INSERT INTO principals (id, account_id, kind, display_name, created_at) VALUES (?,?,?,?,?)').run('p-a', 'acct-a', 'human', 'audit', nowMs);
    db.prepare('INSERT INTO pairing_invites (token_hash, created_by, account_id, expires_at, created_at) VALUES (?,?,?,?,?)').run('inv-hash', 'p-a', 'acct-a', nowMs + 600_000, nowMs);

    const consume = db.prepare('UPDATE pairing_invites SET used_at = ?, used_by = ? WHERE token_hash = ? AND used_at IS NULL AND revoked_at IS NULL AND expires_at > ? AND attempt_count < max_attempts');
    expect(consume.run(nowMs + 1, 'p-consumer', 'inv-hash', nowMs + 1).changes).toBe(1);
    expect(consume.run(nowMs + 2, 'p-attacker', 'inv-hash', nowMs + 2).changes).toBe(0);

    db.prepare("INSERT INTO remote_sessions (id, principal_id, account_id, token_hash, csrf_secret_hash, auth_method, authz_version, auth_time, expires_at, idle_expires_at, last_seen_at, created_at) VALUES ('s-1','p-a','acct-a','th-1','ch-1','pair-invite',1,?,?,?,?,?)").run(nowMs, nowMs + 100_000, nowMs + 50_000, nowMs, nowMs);
    db.prepare('INSERT INTO ws_tickets (ticket_hash, principal_id, session_id, expires_at, created_at) VALUES (?,?,?,?,?)').run('ws-hash', 'p-a', 's-1', nowMs + 30_000, nowMs);
    const wsConsume = db.prepare('UPDATE ws_tickets SET used_at = ? WHERE ticket_hash = ? AND used_at IS NULL AND expires_at > ?');
    expect(wsConsume.run(nowMs + 1, 'ws-hash', nowMs + 1).changes).toBe(1);
    expect(wsConsume.run(nowMs + 2, 'ws-hash', nowMs + 2).changes).toBe(0);

    const cases: Array<[string, string]> = [
      ['active invite count by creator', 'SELECT count(*) FROM pairing_invites WHERE created_by = ? AND used_at IS NULL AND revoked_at IS NULL AND expires_at > ?'],
      ['expired active sessions', 'SELECT id FROM remote_sessions WHERE revoked_at IS NULL AND expires_at <= ? LIMIT 100'],
      ['idle expired sessions', 'SELECT id FROM remote_sessions WHERE revoked_at IS NULL AND idle_expires_at <= ? LIMIT 100'],
      ['live ws tickets expiry', 'SELECT ticket_hash FROM ws_tickets WHERE used_at IS NULL AND expires_at < ? LIMIT 1000'],
      ['expired dpop replay purge', 'SELECT rowid FROM dpop_replay_proofs WHERE expires_at < ? LIMIT 1000'],
      ['audit risk filter', "SELECT id FROM remote_audit_log WHERE risk_class = ? AND ts >= ? AND outcome != ? ORDER BY ts DESC LIMIT ?"],
      ['owners by account', 'SELECT resource_id FROM remote_resource_owners WHERE owner_account_id = ? AND resource_kind = ?'],
      ['grants by resource', 'SELECT grantee_account_id FROM remote_object_grants WHERE resource_kind = ? AND resource_id = ?'],
    ];
    for (const [label, sql] of cases) {
      const n = sql.split('?').length - 1;
      const plan = planDetails(db, sql, Array(n).fill(nowMs));
      expect(plan, `${label}: ${plan}`).not.toContain('SCAN ');
    }
  });
});
