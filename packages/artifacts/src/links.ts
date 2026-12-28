import type { DatabaseSync } from 'node:sqlite';
import { ERROR_CODES, makeDomainError } from '@wb/contracts/errors';

export interface OwnerKindSpec {
  readonly table: string;
  readonly pk: string;
}

export const ARTIFACT_OWNER_KINDS: Readonly<Record<string, OwnerKindSpec>> = Object.freeze({
  task: Object.freeze({ table: 'tasks', pk: 'id' }),
  work_unit: Object.freeze({ table: 'work_units', pk: 'id' }),
  event: Object.freeze({ table: 'events', pk: 'event_id' }),
  outbox: Object.freeze({ table: 'outbox', pk: 'id' }),
  job: Object.freeze({ table: 'jobs', pk: 'id' }),
  session_binding: Object.freeze({ table: 'session_bindings', pk: 'id' }),
  pool_backup: Object.freeze({ table: 'pool_backups', pk: 'id' }),
  workspace_set: Object.freeze({ table: 'workspace_sets', pk: 'id' }),
  checkpoint: Object.freeze({ table: 'checkpoints', pk: 'id' }),
});

function assertInTx(tx: DatabaseSync): void {
  if (!(tx as unknown as { isTransaction?: boolean }).isTransaction) {
    throw new Error('artifact link mutation must be called inside a synchronous transaction (tx.isTransaction=false)');
  }
}

export function linkArtifactsInTx(tx: DatabaseSync, sha256List: string[], ownerKind: string, ownerId: string): void {
  assertInTx(tx);
  const spec = ARTIFACT_OWNER_KINDS[ownerKind];
  if (!spec) {
    throw makeDomainError(ERROR_CODES.INVALID_INPUT, `unregistered artifact owner_kind '${ownerKind}'`, { reasonCode: 'invalid_owner_kind' });
  }
  if (!ownerId || typeof ownerId !== 'string') {
    throw makeDomainError(ERROR_CODES.INVALID_INPUT, 'artifact ownerId must be a non-empty string');
  }

  const checkArtifact = tx.prepare('SELECT 1 AS ok FROM artifacts WHERE sha256 = ?');
  const ins = tx.prepare('INSERT OR IGNORE INTO artifact_links (sha256, owner_kind, owner_id) VALUES (?, ?, ?)');
  for (const sha of sha256List) {
    if (!sha || typeof sha !== 'string') throw makeDomainError(ERROR_CODES.INVALID_INPUT, 'invalid artifact sha256 value');
    if (!checkArtifact.get(sha)) {
      throw makeDomainError(ERROR_CODES.INVALID_INPUT, `artifact sha256 not found in artifacts metadata (putStream first): ${sha}`, {
        reasonCode: 'artifact_not_found',
      });
    }
    ins.run(sha, ownerKind, ownerId);
  }
}

export function unlinkOwnerInTx(tx: DatabaseSync, ownerKind: string, ownerId: string): number {
  assertInTx(tx);
  if (!ARTIFACT_OWNER_KINDS[ownerKind]) {
    throw makeDomainError(ERROR_CODES.INVALID_INPUT, `unregistered artifact owner_kind '${ownerKind}'`, { reasonCode: 'invalid_owner_kind' });
  }
  const info = tx.prepare('DELETE FROM artifact_links WHERE owner_kind = ? AND owner_id = ?').run(ownerKind, ownerId);
  return Number(info.changes);
}

export function inShortTransaction<T>(db: DatabaseSync, fn: (tx: DatabaseSync) => T): T {
  if ((db as unknown as { isTransaction?: boolean }).isTransaction) {
    return fn(db);
  }
  db.exec('BEGIN IMMEDIATE;');
  let out: T;
  try {
    out = fn(db);
  } catch (err) {
    try {
      if ((db as unknown as { isTransaction?: boolean }).isTransaction) db.exec('ROLLBACK;');
    } catch {}
    throw err;
  }
  if (out !== null && typeof out === 'object' && typeof (out as { then?: unknown }).then === 'function') {
    try {
      db.exec('ROLLBACK;');
    } catch {}
    throw new Error('inShortTransaction callback must be synchronous (returned Promise)');
  }
  db.exec('COMMIT;');
  return out;
}
