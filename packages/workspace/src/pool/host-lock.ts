import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

/**
 * Cross-process host lock layer using per-resource-key SQLite lock databases under hostLockDir.
 * - Each acquisition opens DEDICATED DatabaseSync connections (never shared across simultaneous holders,
 *   so two concurrent callers in the same process also block each other via OS file locks).
 * - PRAGMA busy_timeout = 0 and non-blocking `BEGIN IMMEDIATE`: on SQLITE_BUSY (errcode=5) rolls back and
 *   closes already-acquired handles immediately (no event-loop sleep/spin).
 * - Lock database files are NEVER removed or modified with business tables; OS releases file locks on close or SIGKILL.
 */

export const DEFAULT_HOST_LOCK_DIR = path.join(os.homedir(), '.workbench', 'host-locks');

// Common NFS / SMB network filesystem magic numbers (statfs f_type)
const NETWORK_FS_TYPES = new Set([0x6969, 0x517b, 0x2ff101, 0x6969 >>> 0]);

export interface HostLockSet {
  readonly resourceKeys: string[];
  readonly lockFiles: string[];
  release(): void;
}

export type TryAcquireHostLocksResult =
  | { ok: true; locks: HostLockSet }
  | { ok: false; busy: true; reasonCode: 'host_lock_busy'; busyKey: string };

const liveConnections = new Set<DatabaseSync>();

export function liveHostLockConnectionCount(): number {
  return liveConnections.size;
}

/** Rolls back and closes every open host-lock connection owned by this process (graceful shutdown / cleanup). */
export function closeAllHostLockConnections(): void {
  for (const db of liveConnections) {
    try { if (db.isTransaction) db.exec('ROLLBACK;'); } catch {}
    try { db.close(); } catch {}
  }
  liveConnections.clear();
}

export function hostLockFilePath(hostLockDir: string, resourceKey: string): string {
  const hash = crypto.createHash('sha256').update(resourceKey, 'utf8').digest('hex');
  return path.join(path.resolve(hostLockDir), `${hash}.sqlite`);
}

function assertLocalFilesystem(dir: string): void {
  if (typeof fs.statfsSync !== 'function') return;
  let st;
  try {
    st = fs.statfsSync(dir);
  } catch {
    return; // statfs unsupported/unavailable for dir: do not block local usage
  }
  const t = Number((st as unknown as { type?: number }).type ?? 0) >>> 0;
  if (NETWORK_FS_TYPES.has(t)) {
    const err = new Error(`Refusing host lock directory on network filesystem (type=0x${t.toString(16)}): ${dir}`);
    (err as Error & { code?: string; domainCode?: string; reasonCode?: string }).code = 'POLICY_DENIED';
    (err as Error & { domainCode?: string }).domainCode = 'POLICY_DENIED';
    (err as Error & { reasonCode?: string }).reasonCode = 'network_filesystem_lock_dir';
    throw err;
  }
}

export function ensureHostLockDir(hostLockDir?: string): string {
  const dir = path.resolve(hostLockDir ?? DEFAULT_HOST_LOCK_DIR);
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  try { fs.chmodSync(dir, 0o700); } catch {}
  assertLocalFilesystem(dir);
  return dir;
}

export function isSqliteBusyError(err: unknown): boolean {
  if (!err || typeof err !== 'object') return false;
  const e = err as { errcode?: number; errstr?: string; code?: string; message?: string };
  if (e.errcode === 5 || e.errcode === 6) return true; // SQLITE_BUSY (5) or SQLITE_LOCKED (6)
  return e.code === 'ERR_SQLITE_ERROR' && /database is locked|database table is locked|SQLITE_BUSY/i.test(e.message || '');
}

export interface TryAcquireOptions {
  hostLockDir?: string;
}

/**
 * Non-blocking, sorted-order acquisition of host SQLite file locks for `keys`.
 * Opens one dedicated DatabaseSync per key; rolls back and closes all acquired handles on any busy key.
 */
export function tryAcquireHostLocks(keys: readonly string[], options: TryAcquireOptions = {}): TryAcquireHostLocksResult {
  const dir = ensureHostLockDir(options.hostLockDir);
  const uniqueSorted = [...new Set(keys)].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const acquired: Array<{ key: string; file: string; db: DatabaseSync }> = [];

  const rollbackAll = () => {
    for (let i = acquired.length - 1; i >= 0; i--) {
      const item = acquired[i]!;
      try { if (item.db.isTransaction) item.db.exec('ROLLBACK;'); } catch {}
      try { item.db.close(); } catch {}
      liveConnections.delete(item.db);
    }
    acquired.length = 0;
  };

  try {
    for (const key of uniqueSorted) {
      const file = hostLockFilePath(dir, key);
      const db = new DatabaseSync(file);
      try {
        db.exec('PRAGMA busy_timeout = 0;');
        db.exec('BEGIN IMMEDIATE;');
      } catch (err) {
        try { if (db.isTransaction) db.exec('ROLLBACK;'); } catch {}
        try { db.close(); } catch {}
        liveConnections.delete(db);
        if (isSqliteBusyError(err)) {
          rollbackAll();
          return { ok: false, busy: true, reasonCode: 'host_lock_busy', busyKey: key };
        }
        throw err;
      }
      liveConnections.add(db);
      acquired.push({ key, file, db });
    }
  } catch (err) {
    rollbackAll();
    throw err;
  }

  let released = false;
  const handlesInOrder = [...acquired];
  return {
    ok: true,
    locks: {
      resourceKeys: uniqueSorted,
      lockFiles: handlesInOrder.map((h) => h.file),
      release() {
        if (released) return;
        released = true;
        // Release in reverse acquisition order
        for (let i = handlesInOrder.length - 1; i >= 0; i--) {
          const item = handlesInOrder[i]!;
          try { if (item.db.isTransaction) item.db.exec('COMMIT;'); } catch {
            try { if (item.db.isTransaction) item.db.exec('ROLLBACK;'); } catch {}
          }
          try { item.db.close(); } catch {}
          liveConnections.delete(item.db);
        }
      },
    },
  };
}
