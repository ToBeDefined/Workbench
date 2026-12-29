import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import type { DatabaseSync } from 'node:sqlite';
import { openDatabase, closeDatabase, DEFAULT_BUSY_TIMEOUT_MS } from '../src/db.js';
import { runMigrations, MigrationError, defaultMigrationsDir } from '../src/migrate.js';
import { inTransaction, isInTransaction } from '../src/tx.js';
import { stringifyJson, parseJson } from '../src/json.js';
import { createManualClock } from '@wb/contracts/clock';

const tempDirs: string[] = [];
const openDbs: DatabaseSync[] = [];

function makeTempDir(): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-storage-test-'));
  tempDirs.push(dir);
  return dir;
}

function openTracked(p: string, opts?: Parameters<typeof openDatabase>[0] extends infer T ? T extends string ? never : Partial<Omit<T, 'path'>> : never): DatabaseSync {
  const db = openDatabase(typeof opts === 'object' && opts !== null ? { ...opts, path: p } : { path: p });
  openDbs.push(db);
  return db;
}

afterEach(() => {
  while (openDbs.length > 0) {
    const db = openDbs.pop()!;
    try {
      closeDatabase(db);
    } catch {
      // ignore double close
    }
  }
  while (tempDirs.length > 0) {
    const d = tempDirs.pop()!;
    if (d.startsWith(os.tmpdir()) && path.basename(d).startsWith('wb-storage-test-')) {
      fs.rmSync(d, { recursive: true, force: true });
    }
  }
});

function modeOf(p: string): number {
  return fs.statSync(p).mode & 0o777;
}

function insertPoolFixture(db: DatabaseSync) {
  const now = 1_700_000_000_000;
  db.prepare(
    'INSERT INTO directory_pools (id, project_key, runner_id, name, parent_dir, ownership, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?)'
  ).run('dp_1', 'proj_a', 'runner_local', 'pool1', path.dirname(path.join(os.tmpdir(), 'futu-pool')), 'dedicated', now, now);
  db.prepare(
    'INSERT INTO pool_slots (id, pool_id, runner_id, canonical_path, display_name, ownership, state, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)'
  ).run('slot_1', 'dp_1', 'runner_local', path.join(os.tmpdir(), `slot-${now}`), 'slot1', 'dedicated', 'available', now, now);
}

describe('openDatabase & migrations', () => {
  it('repeated open & runMigrations is idempotent, sets PRAGMAs and 0700/0600 permissions', () => {
    const dir = makeTempDir();
    const dbPath = path.join(dir, 'sub', 'work.db');
    const clock = createManualClock(1_700_000_000_000);

    const db1 = openTracked(dbPath, { now: clock });
    const r1 = runMigrations(db1, { now: clock, upToVersion: 1 });
    expect(r1.appliedVersions).toEqual([1]);
    expect(r1.totalApplied).toBe(1);
    expect(db1.prepare('PRAGMA busy_timeout;').get()).toMatchObject({ timeout: DEFAULT_BUSY_TIMEOUT_MS });
    expect(db1.prepare('PRAGMA busy_timeout;').get()).toEqual({ timeout: 100 });
    expect(db1.prepare('PRAGMA foreign_keys;').get()).toEqual({ foreign_keys: 1 });
    expect(db1.prepare('PRAGMA journal_mode;').get()).toMatchObject({ journal_mode: 'wal' });
    expect(modeOf(dbPath)).toBe(0o600);
    if (fs.existsSync(`${dbPath}-wal`)) expect(modeOf(`${dbPath}-wal`)).toBe(0o600);
    expect(modeOf(path.dirname(dbPath))).toBe(0o700);

    db1.close();
    openDbs.splice(openDbs.indexOf(db1), 1);

    const db2 = openTracked(dbPath);
    const r2 = runMigrations(db2, { upToVersion: 1 });
    expect(r2.appliedVersions).toEqual([]);
    expect(r2.skippedVersions).toEqual([1]);
    expect(r2.totalApplied).toBe(1);

    // Pre-authored 005_remote.sql in migrations dir applies cleanly after 001 without FK gaps (and 002-004 later hole-fill).
    const fullRun = runMigrations(db2);
    expect(fullRun.appliedVersions).toEqual([2, 3, 4, 5, 6]);
    expect(fullRun.totalApplied).toBe(6);
    expect((db2.prepare("SELECT count(*) AS c FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'events_fts_%'").get() as { c: number }).c).toBe(52);

    const indexRows = db2.prepare("SELECT name FROM sqlite_master WHERE type='index' AND name IN ('session_bindings_task_updated', 'worktrees_owner_updated') ORDER BY name").all() as Array<{ name: string }>;
    expect(indexRows.map((r) => r.name)).toEqual(['session_bindings_task_updated', 'worktrees_owner_updated']);
    const hotPlans: Array<[string, Array<string | number>]> = [
      ['SELECT id FROM session_bindings WHERE task_id = ? ORDER BY updated_at DESC LIMIT ?', ['x', 10]],
      ["SELECT id FROM worktrees WHERE owner_task_id = ? AND status != 'removed' ORDER BY updated_at DESC LIMIT 1", ['x']],
    ];
    for (const [q, params] of hotPlans) {
      const details = db2.prepare('EXPLAIN QUERY PLAN ' + q).all(...params).map((r) => String((r as { detail: string }).detail)).join(' | ');
      expect(details).toContain('SEARCH');
      expect(details).not.toContain('SCAN ');
    }

    const fullDbPath = path.join(dir, 'full.db');
    const fullDb = openTracked(fullDbPath, { durabilityMode: 'full' });
    expect(fullDb.prepare('PRAGMA synchronous;').get()).toEqual({ synchronous: 2 });
  });

  it('tampered checksum of applied migration throws without executing and preserves DB', () => {
    const dir = makeTempDir();
    const migDir = path.join(dir, 'migs');
    fs.mkdirSync(migDir);
    fs.copyFileSync(path.join(defaultMigrationsDir(), '001_core.sql'), path.join(migDir, '001_core.sql'));

    const db = openTracked(path.join(dir, 'w.db'));
    runMigrations(db, migDir);
    db.prepare("INSERT INTO meta (key, value_json) VALUES ('k1', '\"v1\"')").run();

    fs.appendFileSync(path.join(migDir, '001_core.sql'), '\n-- tampered file\n');
    let caught: unknown;
    try {
      runMigrations(db, migDir);
    } catch (e) {
      caught = e;
    }
    expect(caught).toBeInstanceOf(MigrationError);
    expect((caught as MigrationError).reasonCode).toBe('MIGRATION_CHECKSUM_MISMATCH');
    expect((db.prepare("SELECT value_json FROM meta WHERE key='k1'").get() as { value_json: string }).value_json).toBe('"v1"');
  });

  it('fills lower unapplied version after higher version was already applied (no MAX watermark skip)', () => {
    const dir = makeTempDir();
    const migDir = path.join(dir, 'migs');
    fs.mkdirSync(migDir);
    fs.writeFileSync(path.join(migDir, '001_a.sql'), 'CREATE TABLE t_one (x TEXT);');
    fs.writeFileSync(path.join(migDir, '005_e.sql'), 'CREATE TABLE t_five (x TEXT);');

    const db = openTracked(path.join(dir, 'gap.db'));
    const r1 = runMigrations(db, migDir);
    expect(r1.appliedVersions).toEqual([1, 5]);

    fs.writeFileSync(path.join(migDir, '003_c.sql'), 'CREATE TABLE t_three (x TEXT);');
    const r2 = runMigrations(db, migDir);
    expect(r2.appliedVersions).toEqual([3]);
    expect(r2.skippedVersions).toEqual([1, 5]);
    const tables = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name LIKE 't_%' ORDER BY name").all() as Array<{ name: string }>;
    expect(tables.map((t) => t.name)).toEqual(['t_five', 't_one', 't_three']);
  });

  it('rejects min_reader_version above reader and rolls back failed migration leaving DB clean & reopenable', () => {
    const dir = makeTempDir();
    const dbPath = path.join(dir, 'rollback.db');
    const migDir = path.join(dir, 'migs');
    fs.mkdirSync(migDir);

    const db = openTracked(dbPath);
    runMigrations(db, { migrations: [{ version: 1, name: '001_base.sql', sql: 'CREATE TABLE base_data (id TEXT PRIMARY KEY, v TEXT);' }] });
    db.prepare("INSERT INTO base_data (id, v) VALUES ('r1', 'keep-me')").run();

    const badSql = 'CREATE TABLE half_created (id TEXT);\nTHIS IS INVALID SQL SYNTAX;\n';
    expect(() => runMigrations(db, { migrations: [{ version: 2, name: '002_bad.sql', sql: badSql }] })).toThrow();
    expect(db.prepare("SELECT count(*) AS c FROM sqlite_master WHERE name='half_created'").get()).toEqual({ c: 0 });
    expect(db.prepare("SELECT v FROM base_data WHERE id='r1'").get()).toEqual({ v: 'keep-me' });

    expect(() =>
      runMigrations(db, {
        migrations: [{ version: 3, name: '003_future.sql', sql: '-- min_reader_version: 9\nCREATE TABLE t_future (id TEXT);', minReaderVersion: 9 }],
        readerVersion: 1,
      })
    ).toThrow(MigrationError);
    expect(db.prepare('SELECT count(*) AS c FROM schema_migrations WHERE version=3').get()).toEqual({ c: 0 });

    db.close();
    openDbs.splice(openDbs.indexOf(db), 1);
    const reopened = openTracked(dbPath);
    runMigrations(reopened, { migrations: [{ version: 2, name: '002_fixed.sql', sql: 'CREATE TABLE fixed_table (id TEXT);' }] });
    expect(reopened.prepare("SELECT v FROM base_data WHERE id='r1'").get()).toEqual({ v: 'keep-me' });
  });
});

describe('inTransaction & JSON helpers', () => {
  it('rejects Promise-returning callbacks, rolls back their writes, and rejects nested transactions', async () => {
    const db = openTracked(':memory:');
    runMigrations(db);
    expect(isInTransaction(db)).toBe(false);

    expect(() => inTransaction(db, () => Promise.resolve(42))).toThrow(/synchronous|Promise/);
    expect(isInTransaction(db)).toBe(false);

    expect(() =>
      inTransaction(db, () => {
        db.prepare("INSERT INTO meta (key, value_json) VALUES ('nested_test', '1')").run();
        return inTransaction(db, () => 1);
      })
    ).toThrow(/Nested/);
    expect(db.prepare("SELECT count(*) AS c FROM meta WHERE key='nested_test'").get()).toEqual({ c: 0 });

    expect(() =>
      inTransaction(db, () => {
        db.prepare("INSERT INTO meta (key, value_json) VALUES ('async_leak', '\"1\"')").run();
        return (async () => 'later')();
      })
    ).toThrow(/synchronous|Promise/);
    expect(db.prepare("SELECT count(*) AS c FROM meta WHERE key='async_leak'").get()).toEqual({ c: 0 });

    const val = inTransaction(db, () => {
      db.prepare("INSERT INTO meta (key, value_json) VALUES ('ok_key', ?)").run(stringifyJson({ a: [1, 2, 3] }));
      return 'committed';
    });
    expect(val).toBe('committed');
    expect(parseJson<{ a: number[] }>((db.prepare("SELECT value_json FROM meta WHERE key='ok_key'").get() as { value_json: string }).value_json)).toEqual({ a: [1, 2, 3] });
    expect(() => stringifyJson(undefined)).toThrow();
  });

  it('schema invariants: 28 logical tables, pool_backups CHECK, FTS trigger and FK SET NULL', () => {
    const db = openTracked(':memory:');
    runMigrations(db, { upToVersion: 1 });

    const logicalTables = db
      .prepare("SELECT count(*) AS c FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'events_fts_%'")
      .get() as { c: number };
    expect(logicalTables.c).toBe(28);

    insertPoolFixture(db);
    expect(() =>
      db.prepare(
        "INSERT INTO pool_backups (id, pool_slot_id, backup_kind, tier, manifest_json, keep_until, created_at) VALUES ('b_bad', 'slot_1', 'manual', 'pinned', '{}', 999999, 1)"
      ).run()
    ).toThrow(/CHECK constraint failed/);
    expect(() =>
      db.prepare(
        "INSERT INTO pool_backups (id, pool_slot_id, backup_kind, tier, manifest_json, keep_until, created_at) VALUES ('b_bad2', 'slot_1', 'bad_kind', 'rolling', '{}', 999999, 1)"
      ).run()
    ).toThrow(/CHECK constraint failed/);
    db.prepare(
      "INSERT INTO pool_backups (id, pool_slot_id, backup_kind, tier, manifest_json, keep_until, created_at) VALUES ('b_ok', 'slot_1', 'manual', 'pinned', '{}', NULL, 1)"
    ).run();
    db.prepare("DELETE FROM pool_backups WHERE id='b_ok'").run();

    // FTS trigger sync: explicit rowid = events.seq
    db.prepare("INSERT INTO events (seq, event_id, epoch, type, schema_version, occurred_at, payload_json) VALUES (123, 'ev_fts_1', 'ep1', 'task_created', 1, 1000, '{}')").run();
    db.prepare("INSERT INTO events_fts (rowid, event_id, thread_id, body) VALUES (123, 'ev_fts_1', NULL, 'searchable uniqtokenword')").run();
    expect((db.prepare("SELECT count(*) AS c FROM events_fts WHERE events_fts MATCH 'uniqtokenword'").get() as { c: number }).c).toBe(1);
    db.prepare('DELETE FROM events WHERE seq = 123').run();
    expect((db.prepare("SELECT count(*) AS c FROM events_fts WHERE events_fts MATCH 'uniqtokenword'").get() as { c: number }).c).toBe(0);

    // FK SET NULL on workspace_sets / pool_slots for session_bindings
    db.prepare(
      "INSERT INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES ('task_s1', 't', 'o', 'running', 'A2', '{}', '{}', 1, 1)"
    ).run();
    db.prepare("INSERT INTO threads (id, task_id, created_at, updated_at) VALUES ('thr_s1', 'task_s1', 1, 1)").run();
    db.prepare(
      "INSERT INTO workspace_sets (id, task_id, runner_id, root_dir, topology, isolation_policy, project_key, state, baseline_json, created_at, updated_at) VALUES ('ws_s1', 'task_s1', 'runner_local', '/tmp/ws-s1', 'single-git', 'worktree', 'proj_a', 'active', '{}', 1, 1)"
    ).run();
    db.prepare(
      "INSERT INTO session_bindings (id, thread_id, task_id, driver_kind, driver_instance_id, runner_id, status, workspace_set_id, pool_slot_id, capabilities_json, config_json, created_at, updated_at) VALUES ('bind_s1', 'thr_s1', 'task_s1', 'omp-rpc', 'inst1', 'runner_local', 'active', 'ws_s1', 'slot_1', '{}', '{}', 1, 1)"
    ).run();

    db.prepare("DELETE FROM pool_slots WHERE id='slot_1'").run();
    db.prepare("DELETE FROM workspace_sets WHERE id='ws_s1'").run();

    const binding = db.prepare("SELECT workspace_set_id, pool_slot_id FROM session_bindings WHERE id='bind_s1'").get() as { workspace_set_id: string | null; pool_slot_id: string | null };
    expect(binding).toEqual({ workspace_set_id: null, pool_slot_id: null });
  });

  it('busy_timeout=100 fails fast with SQLITE_BUSY (<500ms) when second connection holds write lock', () => {
    const dir = makeTempDir();
    const dbPath = path.join(dir, 'busy.db');
    const writer = openTracked(dbPath);
    runMigrations(writer);
    const contender = openTracked(dbPath);

    writer.exec('BEGIN IMMEDIATE;');
    try {
      const t0 = performance.now();
      let threw = false;
      try {
        inTransaction(contender, () => {
          contender.prepare("INSERT INTO meta (key, value_json) VALUES ('x', '\"1\"')").run();
        });
      } catch (e) {
        threw = true;
        const msg = e instanceof Error ? `${e.name} ${e.message}` : String(e);
        expect(msg.toLowerCase()).toMatch(/lock|busy/);
      }
      const elapsed = performance.now() - t0;
      expect(threw).toBe(true);
      expect(elapsed).toBeLessThan(500);
    } finally {
      writer.exec('ROLLBACK;');
    }
  });
});
