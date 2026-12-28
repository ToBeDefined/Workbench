import type { DatabaseSync } from 'node:sqlite';

export function isInTransaction(db: DatabaseSync): boolean {
  return Boolean((db as unknown as { isTransaction?: boolean }).isTransaction);
}

export function inTransaction<T>(db: DatabaseSync, fn: () => T): T {
  if (isInTransaction(db)) {
    throw new Error('Nested inTransaction is forbidden on single-writer connection (isTransaction=true)');
  }
  db.exec('BEGIN IMMEDIATE;');
  let result: T;
  try {
    result = fn();
  } catch (err) {
    try {
      if (isInTransaction(db)) db.exec('ROLLBACK;');
    } catch {
      // preserve original error
    }
    throw err;
  }

  if (result !== null && typeof result === 'object' && typeof (result as { then?: unknown }).then === 'function') {
    try {
      if (isInTransaction(db)) db.exec('ROLLBACK;');
    } catch {
      // ignore rollback failure
    }
    throw new Error('inTransaction callback must be synchronous: returned a Promise (forbidden async await inside DB transaction)');
  }

  db.exec('COMMIT;');
  return result;
}
