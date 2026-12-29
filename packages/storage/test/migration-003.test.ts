import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '../src/db.js';
import { defaultMigrationsDir, runMigrations } from '../src/migrate.js';

const EXPECTED_003_TABLES = [
  'devices',
  'device_leases',
  'verification_evidence',
  'review_findings',
  'workflow_runs',
  'workflow_node_attempts',
  'workflow_timers',
  'workflow_outputs',
] as const;

const tempDirs: string[] = [];
const openDbs: DatabaseSync[] = [];

afterEach(() => {
  while (openDbs.length > 0) {
    const db = openDbs.pop()!;
    try { closeDatabase(db); } catch { try { db.close(); } catch { /* already closed */ } }
  }
  while (tempDirs.length > 0) {
    const d = tempDirs.pop()!;
    const real = fs.existsSync(d) ? fs.realpathSync(d) : d;
    const tmpReal = fs.realpathSync(os.tmpdir());
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-mig003-')) {
      fs.rmSync(real, { recursive: true, force: true });
    }
  }
});

function makeDb(): DatabaseSync {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-mig003-'));
  tempDirs.push(dir);
  const db = openDatabase({ path: path.join(dir, 'm.db') });
  openDbs.push(db);
  return db;
}

function insertTask(db: DatabaseSync, id: string, now = 1_700_000_000_000): void {
  db.prepare(
    'INSERT INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)',
  ).run(id, 't-' + id, 'obj', 'running', 'standard', '{}', '{}', now, now);
}

function insertDevice(db: DatabaseSync, id: string, nativeId: string, now = 1_700_000_000_000): void {
  db.prepare(
    'INSERT INTO devices (id, platform, kind, native_id, name, owned_by_workbench, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?)',
  ).run(id, 'ios', 'simulator', nativeId, 'WB-iOS-' + id, 1, now, now);
}

function insertLease(db: DatabaseSync, leaseId: string, deviceId: string, state = 'active', now = 1_700_000_000_000): void {
  db.prepare(
    'INSERT INTO device_leases (lease_id, device_id, fencing_token, state, owned_by_workbench_snapshot, acquired_at, heartbeat_at, expires_at) VALUES (?,?,?,?,?,?,?,?)',
  ).run(leaseId, deviceId, 1, state, 1, now, now, now + 90_000);
}

describe('003_workflow_verification.sql migration', () => {
  it('applies in numeric order after 002 and before 005/006 with all 8 tables and clean integrity/FK checks', () => {
    const db = makeDb();
    const r = runMigrations(db);
    expect(r.appliedVersions).toEqual([1, 2, 3, 4, 5, 6]);

    for (const t of EXPECTED_003_TABLES) {
      expect(db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name=?").get(t), `missing table ${t}`).toBeTruthy();
    }
    const ledger3 = db.prepare('SELECT version, name, min_reader_version FROM schema_migrations WHERE version=3').get() as { version: number; name: string; min_reader_version: number };
    expect(ledger3.name).toBe('003_workflow_verification.sql');
    expect(ledger3.min_reader_version).toBe(1);

    const r2 = runMigrations(db);
    expect(r2.appliedVersions).toEqual([]);
    expect(db.prepare('PRAGMA foreign_key_check').all()).toEqual([]);
    expect((db.prepare('PRAGMA integrity_check').get() as { integrity_check: string }).integrity_check).toBe('ok');

    const pkCols = (db.prepare("PRAGMA table_info('verification_evidence')").all() as Array<{ name: string; pk: number }>).filter((c) => c.pk > 0);
    expect(pkCols.map((c) => c.name)).toEqual(['id']);
  });

  it('migrates cleanly on top of existing M0/M1 data without loss and enforces task FK rules', () => {
    const db = makeDb();
    const pre = runMigrations(db, { upToVersion: 2 });
    expect(pre.appliedVersions).toEqual([1, 2]);
    const now = 1_700_000_000_000;
    insertTask(db, 't_existing', now);
    db.prepare('INSERT INTO threads (id, task_id, title, created_at, updated_at) VALUES (?,?,?,?,?)').run('th1', 't_existing', 'th', now, now);
    db.prepare('INSERT INTO context_blocks (id, thread_id, kind, version, status, content_json, provenance_json, size_bytes, created_at) VALUES (?,?,?,?,?,?,?,?,?)').run('cb1', 'th1', 'goal', 1, 'active', '{}', '{}', 2, now);

    const post = runMigrations(db);
    expect(post.appliedVersions).toEqual([3, 4, 5, 6]);
    expect((db.prepare("SELECT count(*) AS c FROM tasks WHERE id='t_existing'").get() as { c: number }).c).toBe(1);
    expect((db.prepare("SELECT count(*) AS c FROM context_blocks WHERE id='cb1'").get() as { c: number }).c).toBe(1);

    insertDevice(db, 'd1', 'UDID-1', now);
    db.prepare(
      'INSERT INTO device_leases (lease_id, device_id, fencing_token, state, task_id, acquired_at, heartbeat_at, expires_at) VALUES (?,?,?,?,?,?,?,?)',
    ).run('l1', 'd1', 1, 'active', 't_existing', now, now, now + 1000);
    db.prepare(
      'INSERT INTO review_findings (id, task_id, dedupe_key, title, created_at, updated_at) VALUES (?,?,?,?,?,?)',
    ).run('rf1', 't_existing', 'file:1:bug', 'bug', now, now);

    db.prepare('DELETE FROM tasks WHERE id=?').run('t_existing');
    expect((db.prepare("SELECT task_id FROM device_leases WHERE lease_id='l1'").get() as { task_id: string | null }).task_id).toBeNull();
    expect(db.prepare("SELECT count(*) AS c FROM review_findings WHERE id='rf1'").get()).toEqual({ c: 0 });
    expect(db.prepare('PRAGMA foreign_key_check').all()).toEqual([]);
  });

  it('partial unique index allows at most one active/releasing lease per device and fences sequential re-leases', () => {
    const db = makeDb();
    runMigrations(db);
    const now = 1_700_000_000_000;
    insertDevice(db, 'd1', 'UDID-1', now);
    insertDevice(db, 'd2', 'UDID-2', now);

    insertLease(db, 'l1', 'd1', 'active', now);
    expect(() => insertLease(db, 'l2', 'd1', 'active', now)).toThrow();
    expect(() => insertLease(db, 'l3', 'd1', 'releasing', now)).toThrow();

    insertLease(db, 'l-other-dev', 'd2', 'active', now);

    db.prepare("UPDATE device_leases SET state='releasing' WHERE lease_id='l1'").run();
    expect(() => insertLease(db, 'l4', 'd1', 'active', now)).toThrow();

    db.prepare("UPDATE device_leases SET state='released', released_at=? WHERE lease_id='l1'").run(now + 10);
    insertLease(db, 'l5', 'd1', 'active', now + 20);
    db.prepare("UPDATE device_leases SET state='expired' WHERE lease_id='l5'").run();
    insertLease(db, 'l6', 'd1', 'active', now + 30);

    const activeCount = db.prepare("SELECT count(*) AS c FROM device_leases WHERE device_id='d1' AND state IN ('active','releasing')").get() as { c: number };
    expect(activeCount.c).toBe(1);
    expect((db.prepare("SELECT owned_by_workbench_snapshot FROM device_leases WHERE lease_id='l6'").get() as { owned_by_workbench_snapshot: number }).owned_by_workbench_snapshot).toBe(1);
  });

  it('enforces UNIQUE(task_id, dedupe_key) on review_findings for idempotent upsert and supports blocking counts', () => {
    const db = makeDb();
    runMigrations(db);
    const now = 1_700_000_000_000;
    insertTask(db, 't1', now);
    insertTask(db, 't2', now);

    db.prepare('INSERT INTO review_findings (id, task_id, dedupe_key, severity, blocking, title, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?)')
      .run('f1', 't1', 'dedupe-a', 'P1', 1, 'first', now, now);
    expect(() =>
      db.prepare('INSERT INTO review_findings (id, task_id, dedupe_key, severity, blocking, title, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?)')
        .run('f2', 't1', 'dedupe-a', 'P1', 1, 'dup', now, now),
    ).toThrow();

    db.prepare(
      `INSERT INTO review_findings (id, task_id, dedupe_key, severity, blocking, title, created_at, updated_at)
       VALUES (?,?,?,?,?,?,?,?)
       ON CONFLICT(task_id, dedupe_key) DO UPDATE SET title=excluded.title, updated_at=excluded.updated_at`,
    ).run('f3', 't1', 'dedupe-a', 'P1', 1, 'updated-title', now, now + 5);
    expect(db.prepare("SELECT count(*) AS c FROM review_findings WHERE task_id='t1' AND dedupe_key='dedupe-a'").get()).toEqual({ c: 1 });
    expect((db.prepare("SELECT title FROM review_findings WHERE id='f1'").get() as { title: string }).title).toBe('updated-title');

    db.prepare('INSERT INTO review_findings (id, task_id, dedupe_key, severity, blocking, title, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?)')
      .run('f-other-task', 't2', 'dedupe-a', 'P2', 0, 'other task same key', now, now);

    const blockingCount = db.prepare("SELECT count(*) AS c FROM review_findings WHERE task_id='t1' AND status='open' AND blocking=1").get() as { c: number };
    expect(blockingCount.c).toBe(1);
  });

  it('hot scheduling/evidence/timer queries use index SEARCH (no full table SCAN) and FK checks pass', () => {
    const db = makeDb();
    runMigrations(db);
    const now = 1_700_000_000_000;
    insertTask(db, 't1', now);
    insertDevice(db, 'd1', 'UDID-1', now);
    insertLease(db, 'l1', 'd1', 'active', now);
    db.prepare('INSERT INTO verification_evidence (id, task_id, gate_id, kind, verdict, tree_hash, created_at) VALUES (?,?,?,?,?,?,?)')
      .run('ev1', 't1', 'g-unit', 'unit_test', 'pass', 'treehash1', now);
    db.prepare('INSERT INTO workflow_runs (id, workflow_id, status, created_at, updated_at) VALUES (?,?,?,?,?)')
      .run('wfr1', 'wf-default', 'running', now, now);
    db.prepare('INSERT INTO workflow_node_attempts (id, run_id, node_id, attempt, execution_id, status, started_at, updated_at) VALUES (?,?,?,?,?,?,?,?)')
      .run('att1', 'wfr1', 'n1', 1, 'exec1', 'running', now, now);
    db.prepare('INSERT INTO workflow_timers (id, run_id, fire_at, status, created_at, updated_at) VALUES (?,?,?,?,?,?)')
      .run('tm1', 'wfr1', now + 1000, 'pending', now, now);

    const queries: Array<[string, string, unknown[]]> = [
      ['active lease by device', "SELECT * FROM device_leases WHERE device_id=? AND state IN ('active','releasing')", ['d1']],
      ['expiring active leases', "SELECT * FROM device_leases WHERE state IN ('active','releasing') AND expires_at < ?", [now + 1000]],
      ['evidence by task and tree', 'SELECT * FROM verification_evidence WHERE task_id=? AND tree_hash=? ORDER BY created_at DESC', ['t1', 'treehash1']],
      ['blocking findings count', "SELECT count(*) AS c FROM review_findings WHERE task_id=? AND status='open' AND blocking=1", ['t1']],
      ['due pending timers', "SELECT * FROM workflow_timers WHERE status='pending' AND fire_at <= ? ORDER BY fire_at LIMIT 100", [now + 2000]],
      ['running attempts by run', "SELECT * FROM workflow_node_attempts WHERE run_id=? AND status='running'", ['wfr1']],
    ];
    for (const [label, sql, args] of queries) {
      const plan = db.prepare('EXPLAIN QUERY PLAN ' + sql).all(...args) as Array<{ detail: string }>;
      const details = plan.map((r) => r.detail).join(' | ');
      expect(details, `${label}: ${details}`).not.toMatch(/\bSCAN\b/);
      expect(details, `${label}: ${details}`).toContain('SEARCH');
    }

    expect(db.prepare('PRAGMA foreign_key_check').all()).toEqual([]);
    expect((db.prepare('PRAGMA integrity_check').get() as { integrity_check: string }).integrity_check).toBe('ok');
    expect(defaultMigrationsDir()).toBeTruthy();
  });
});
