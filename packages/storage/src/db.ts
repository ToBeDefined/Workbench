import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import type { Clock } from '@wb/contracts/clock';

export type WorkbenchDb = DatabaseSync;
export type DurabilityMode = 'normal' | 'full';

export const DEFAULT_BUSY_TIMEOUT_MS = 100;
export const FILE_MODE_PRIVATE = 0o600;
export const DIR_MODE_PRIVATE = 0o700;

export interface OpenDatabaseOptions {
  path: string;
  now?: Clock | (() => number);
  durabilityMode?: DurabilityMode;
  readonly?: boolean;
}

export function tightenPrivatePermissions(dbPath: string): void {
  if (dbPath === ':memory:' || dbPath.startsWith('file::memory:')) return;
  for (const p of [dbPath, `${dbPath}-wal`, `${dbPath}-shm`]) {
    if (fs.existsSync(p)) {
      fs.chmodSync(p, FILE_MODE_PRIVATE);
    }
  }
}

export function openDatabase(options: OpenDatabaseOptions | string): WorkbenchDb {
  const opts: OpenDatabaseOptions = typeof options === 'string' ? { path: options } : options;
  const dbPath = opts.path;
  const isMemory = dbPath === ':memory:' || dbPath.startsWith(':memory:');
  if (!isMemory) {
    const parent = path.dirname(path.resolve(dbPath));
    fs.mkdirSync(parent, { recursive: true, mode: DIR_MODE_PRIVATE });
    try {
      fs.chmodSync(parent, DIR_MODE_PRIVATE);
    } catch {
      // Best effort if directory owned by current user already 0700
    }
  }

  const db = new DatabaseSync(dbPath, {
    open: true,
    readOnly: opts.readonly ?? false,
  });

  try {
    db.exec('PRAGMA foreign_keys = ON;');
    db.exec(`PRAGMA busy_timeout = ${DEFAULT_BUSY_TIMEOUT_MS};`);
    if (!isMemory) {
      const jm = db.prepare('PRAGMA journal_mode = WAL;').get() as { journal_mode?: string } | undefined;
      void jm;
      const syncPragma = opts.durabilityMode === 'full' ? 'FULL' : 'NORMAL';
      db.exec(`PRAGMA synchronous = ${syncPragma};`);
      tightenPrivatePermissions(dbPath);
    }
  } catch (err) {
    db.close();
    throw err;
  }

  return db;
}

export function closeDatabase(db: WorkbenchDb): void {
  try {
    if (db.isTransaction) db.exec('ROLLBACK;');
  } catch {
    // ignore rollback on close
  }
  db.close();
}
