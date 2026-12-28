import fs from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { tightenPrivatePermissions } from './db.js';

export type WalCheckpointMode = 'PASSIVE' | 'FULL' | 'RESTART' | 'TRUNCATE';

export interface WalCheckpointResult {
  busy: number;
  log: number;
  checkpointed: number;
}

export function checkpointNow(db: DatabaseSync, mode: WalCheckpointMode = 'PASSIVE'): WalCheckpointResult {
  const rows = db.prepare(`PRAGMA wal_checkpoint(${mode});`).all() as Array<{ busy: number; log: number; checkpointed: number }>;
  const r = rows[0] ?? { busy: 0, log: 0, checkpointed: 0 };
  return { busy: r.busy, log: r.log, checkpointed: r.checkpointed };
}

export function incrementalFtsMerge(db: DatabaseSync, pages = 64): void {
  const safePages = Math.max(1, Math.min(4096, Math.floor(pages)));
  db.prepare("INSERT INTO events_fts(events_fts, rank) VALUES('merge', ?)").run(safePages);
}

export function openCheckpointConnection(dbPath: string, busyTimeoutMs = 100): DatabaseSync {
  const db = new DatabaseSync(dbPath);
  db.exec(`PRAGMA busy_timeout = ${busyTimeoutMs};`);
  db.exec('PRAGMA synchronous = NORMAL;');
  tightenPrivatePermissions(dbPath);
  return db;
}

export function getWalSizeBytes(dbPath: string): number {
  const wal = `${dbPath}-wal`;
  try {
    return fs.statSync(wal).size;
  } catch {
    return 0;
  }
}

export function runStandaloneWalCheckpoint(dbPath: string, mode: WalCheckpointMode = 'PASSIVE'): WalCheckpointResult & { ftsMergePages: number } {
  const db = openCheckpointConnection(dbPath, 100);
  try {
    const res = checkpointNow(db, mode);
    if (mode !== 'TRUNCATE') {
      try {
        incrementalFtsMerge(db, 64);
      } catch {
        // FTS merge optional if events_fts table not present yet
      }
    }
    return { ...res, ftsMergePages: mode !== 'TRUNCATE' ? 64 : 0 };
  } finally {
    db.close();
  }
}
