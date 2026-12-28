import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';
import type { DatabaseSync } from 'node:sqlite';
import type { Clock } from '@wb/contracts/clock';
import { inTransaction } from './tx.js';
import { tightenPrivatePermissions } from './db.js';

export const STORAGE_READER_VERSION = 1;

const BOOTSTRAP_LEDGER_SQL = `CREATE TABLE IF NOT EXISTS schema_migrations (
  version INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  checksum TEXT NOT NULL,
  applied_at INTEGER NOT NULL,
  min_reader_version INTEGER NOT NULL DEFAULT 1
);`;

export interface MigrationSource {
  version: number;
  name: string;
  sql: string;
  minReaderVersion?: number;
}

export interface RunMigrationsOptions {
  migrationsDir?: string;
  migrations?: MigrationSource[];
  upToVersion?: number;
  readerVersion?: number;
  now?: Clock | (() => number);
}

export interface MigrationResult {
  appliedVersions: number[];
  skippedVersions: number[];
  totalApplied: number;
}

export class MigrationError extends Error {
  readonly reasonCode: string;
  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'MigrationError';
    this.reasonCode = reasonCode;
  }
}

export function sha256Hex(text: string): string {
  return crypto.createHash('sha256').update(text, 'utf8').digest('hex');
}

export function defaultMigrationsDir(): string {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const candidates = [path.resolve(here, '../migrations'), path.resolve(here, '../../migrations')];
  for (const c of candidates) {
    if (fs.existsSync(c) && fs.readdirSync(c).some((f) => f.endsWith('.sql'))) return c;
  }
  return candidates[0];
}

function parseMinReaderVersionFromSql(sql: string): number {
  const m = sql.match(/--\s*min_reader_version:\s*(\d+)/i);
  return m ? Number(m[1]) : 1;
}

function loadFromDir(dir: string): MigrationSource[] {
  if (!fs.existsSync(dir)) throw new MigrationError('MIGRATIONS_DIR_MISSING', `Migrations dir does not exist: ${dir}`);
  const out: MigrationSource[] = [];
  for (const f of fs.readdirSync(dir).sort()) {
    if (!f.endsWith('.sql')) continue;
    const m = f.match(/^(\d+)_[^/]+\.sql$/);
    if (!m) continue;
    const version = Number(m[1]);
    const sql = fs.readFileSync(path.join(dir, f), 'utf8');
    out.push({ version, name: f, sql, minReaderVersion: parseMinReaderVersionFromSql(sql) });
  }
  return out.sort((a, b) => a.version - b.version || a.name.localeCompare(b.name));
}

function quickCheckOrThrow(db: DatabaseSync, phase: string): void {
  const row = db.prepare('PRAGMA quick_check;').get() as { quick_check?: string } | undefined;
  if (!row || row.quick_check !== 'ok') {
    throw new MigrationError('DB_QUICK_CHECK_FAILED', `PRAGMA quick_check failed ${phase}: ${JSON.stringify(row)}`);
  }
}

function resolveNow(now?: Clock | (() => number)): number {
  if (!now) return Date.now();
  return typeof now === 'function' ? now() : now.now();
}

export function runMigrations(db: DatabaseSync, dirOrOptions?: string | RunMigrationsOptions): MigrationResult {
  const opts: RunMigrationsOptions = typeof dirOrOptions === 'string' ? { migrationsDir: dirOrOptions } : dirOrOptions ?? {};
  const readerVersion = opts.readerVersion ?? STORAGE_READER_VERSION;

  db.exec('PRAGMA foreign_keys = ON;');
  db.exec(BOOTSTRAP_LEDGER_SQL);
  quickCheckOrThrow(db, 'before migrations');

  const rawSources = opts.migrations
    ? [...opts.migrations].map((m) => ({ ...m, minReaderVersion: m.minReaderVersion ?? parseMinReaderVersionFromSql(m.sql) })).sort((a, b) => a.version - b.version || a.name.localeCompare(b.name))
    : loadFromDir(opts.migrationsDir ?? defaultMigrationsDir());
  const sources = opts.upToVersion !== undefined ? rawSources.filter((s) => s.version <= opts.upToVersion!) : rawSources;

  const seenVersions = new Set<number>();
  for (const s of sources) {
    if (seenVersions.has(s.version)) throw new MigrationError('DUPLICATE_MIGRATION_VERSION', `Duplicate migration version ${s.version} (${s.name})`);
    seenVersions.add(s.version);
  }

  interface AppliedRow {
    version: number;
    name: string;
    checksum: string;
    min_reader_version: number;
  }
  const appliedRows = db.prepare('SELECT version, name, checksum, min_reader_version FROM schema_migrations').all() as unknown as AppliedRow[];
  const appliedByVersion = new Map(appliedRows.map((r) => [r.version, r]));

  const appliedVersions: number[] = [];
  const skippedVersions: number[] = [];

  for (const s of sources) {
    const minReader = s.minReaderVersion ?? 1;
    if (minReader > readerVersion) {
      throw new MigrationError(
        'MIN_READER_VERSION_EXCEEDED',
        `Migration ${s.name} requires min_reader_version=${minReader} > current readerVersion=${readerVersion}`
      );
    }
    const checksum = sha256Hex(s.sql);
    const existing = appliedByVersion.get(s.version);
    if (existing) {
      if (existing.min_reader_version > readerVersion) {
        throw new MigrationError(
          'MIN_READER_VERSION_EXCEEDED',
          `Already applied migration v${s.version} requires min_reader_version=${existing.min_reader_version} > ${readerVersion}`
        );
      }
      if (existing.checksum !== checksum) {
        throw new MigrationError(
          'MIGRATION_CHECKSUM_MISMATCH',
          `Migration v${s.version} (${s.name}) checksum mismatch: expected applied ${existing.checksum}, got file ${checksum}`
        );
      }
      skippedVersions.push(s.version);
      continue;
    }

    inTransaction(db, () => {
      db.exec(s.sql);
      db.prepare(
        'INSERT INTO schema_migrations (version, name, checksum, applied_at, min_reader_version) VALUES (?, ?, ?, ?, ?)'
      ).run(s.version, s.name, checksum, resolveNow(opts.now), minReader);
    });
    quickCheckOrThrow(db, `after migration v${s.version}`);
    appliedVersions.push(s.version);
  }

  quickCheckOrThrow(db, 'final migrations check');
  tightenPrivatePermissions(dbLocation(db));
  const countRow = db.prepare('SELECT count(*) AS c FROM schema_migrations').get() as { c: number };
  return { appliedVersions, skippedVersions, totalApplied: countRow.c };
}

function dbLocation(db: DatabaseSync): string {
  const rows = db.prepare('PRAGMA database_list;').all() as Array<{ name: string; file: string }>;
  const main = rows.find((r) => r.name === 'main');
  return main?.file || ':memory:';
}
