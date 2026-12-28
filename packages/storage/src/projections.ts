import type { DatabaseSync, StatementSync } from 'node:sqlite';
import { parseJson, stringifyJson } from './json.js';
import { inTransaction } from './tx.js';
import { makeDomainError, ERROR_CODES } from '@wb/contracts/errors';

const stmtCache = new WeakMap<DatabaseSync, Map<string, StatementSync>>();

export function prepared(db: DatabaseSync, sql: string): StatementSync {
  let m = stmtCache.get(db);
  if (!m) {
    m = new Map();
    stmtCache.set(db, m);
  }
  let stmt = m.get(sql);
  if (!stmt) {
    stmt = db.prepare(sql);
    m.set(sql, stmt);
  }
  return stmt;
}

export function runInTxOrJoin<T>(db: DatabaseSync, fn: () => T): T {
  if ((db as unknown as { isTransaction?: boolean }).isTransaction) return fn();
  return inTransaction(db, fn);
}

export function upsertThreadHeadInTx(db: DatabaseSync, input: { threadId: string; epoch: string; seq: number; now: number }): void {
  ensureThreadRowInTx(db, input.threadId, input.now);
  prepared(
    db,
    `INSERT INTO thread_heads (thread_id, epoch, last_seq, context_boundary_seq, updated_at)
     VALUES (?, ?, ?, 0, ?)
     ON CONFLICT(thread_id) DO UPDATE SET
       epoch = excluded.epoch,
       last_seq = MAX(thread_heads.last_seq, excluded.last_seq),
       updated_at = excluded.updated_at`
  ).run(input.threadId, input.epoch, input.seq, input.now);
}

export function getProjectionCursor(db: DatabaseSync, name: string): number {
  const row = db.prepare('SELECT value_json FROM meta WHERE key = ?').get(`projection.cursor.${name}`) as { value_json: string } | undefined;
  if (!row) return 0;
  const parsed = parseJson<{ seq: number }>(row.value_json);
  return typeof parsed.seq === 'number' ? parsed.seq : 0;
}

export function advanceProjectionCursorInTx(db: DatabaseSync, name: string, seq: number, now: number): void {
  const key = `projection.cursor.${name}`;
  const current = getProjectionCursor(db, name);
  const next = Math.max(current, seq);
  prepared(
    db,
    `INSERT INTO meta (key, value_json) VALUES (?, ?)
     ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json`
  ).run(key, stringifyJson({ seq: next, updatedAt: now }));
}

export function ensureThreadRowInTx(db: DatabaseSync, threadId: string, now: number): void {
  prepared(db, 'INSERT OR IGNORE INTO threads (id, task_id, created_at, updated_at) VALUES (?, NULL, ?, ?)').run(threadId, now, now);
}

export function linkArtifactsInTxDefault(tx: DatabaseSync, shaList: string[], ownerKind: string, ownerId: string): void {
  const hosts: Record<string, { table: string; pk: string } | undefined> = {
    task: { table: 'tasks', pk: 'id' },
    work_unit: { table: 'work_units', pk: 'id' },
    event: { table: 'events', pk: 'event_id' },
    outbox: { table: 'outbox', pk: 'id' },
    job: { table: 'jobs', pk: 'id' },
    session_binding: { table: 'session_bindings', pk: 'id' },
    pool_backup: { table: 'pool_backups', pk: 'id' },
    workspace_set: { table: 'workspace_sets', pk: 'id' },
    checkpoint: { table: 'checkpoints', pk: 'id' },
  };
  const host = hosts[ownerKind];
  if (!host) {
    throw makeDomainError(ERROR_CODES.INVALID_INPUT, `unregistered artifact owner_kind '${ownerKind}'`, { reasonCode: 'invalid_owner_kind' });
  }
  if (!ownerId) throw makeDomainError(ERROR_CODES.INVALID_INPUT, 'artifact owner_id must be non-empty');
  const hostExists = tx.prepare(`SELECT 1 AS ok FROM ${host.table} WHERE ${host.pk} = ? LIMIT 1`).get(ownerId);
  if (!hostExists) {
    throw makeDomainError(ERROR_CODES.INVALID_INPUT, `artifact owner host row not found: ${ownerKind}(${ownerId})`, { reasonCode: 'owner_not_found' });
  }
  const checkArtifact = prepared(tx, 'SELECT 1 AS ok FROM artifacts WHERE sha256 = ?');
  const ins = prepared(tx, 'INSERT OR IGNORE INTO artifact_links (sha256, owner_kind, owner_id) VALUES (?, ?, ?)');
  for (const sha of shaList) {
    if (!checkArtifact.get(sha)) {
      throw makeDomainError(ERROR_CODES.INVALID_INPUT, `artifact sha256 not found in artifacts metadata: ${sha}`, { reasonCode: 'artifact_missing' });
    }
    ins.run(sha, ownerKind, ownerId);
  }
}
