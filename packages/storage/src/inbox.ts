import type { DatabaseSync } from 'node:sqlite';
import { prepared, runInTxOrJoin } from './projections.js';

export function consumeInboxInTx(db: DatabaseSync, source: string, externalId: string, now: number): 'inserted' | 'duplicate' {
  const info = prepared(db, 'INSERT OR IGNORE INTO inbox_dedup (source, external_id, received_at) VALUES (?, ?, ?)').run(source, externalId, now);
  return Number(info.changes) === 1 ? 'inserted' : 'duplicate';
}

export function consumeInbox(db: DatabaseSync, source: string, externalId: string, now = Date.now()): 'inserted' | 'duplicate' {
  return runInTxOrJoin(db, () => consumeInboxInTx(db, source, externalId, now));
}

export function hasInboxKey(db: DatabaseSync, source: string, externalId: string): boolean {
  const row = prepared(db, 'SELECT 1 AS ok FROM inbox_dedup WHERE source = ? AND external_id = ?').get(source, externalId);
  return Boolean(row);
}
