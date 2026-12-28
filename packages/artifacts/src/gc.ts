import fs from 'node:fs';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { ARTIFACT_OWNER_KINDS, inShortTransaction } from './links.js';

export const DEFAULT_GC_GRACE_MS = 900_000; // 15 minutes
export const BACKUP_GC_LEASE_RESOURCE_KEY = 'cas-backup-gc';

export const CANDIDATE_SELECT_SQL =
  'SELECT a.sha256, a.rel_path FROM artifacts a WHERE a.created_at < ? AND (a.keep_until IS NULL OR a.keep_until < ?) AND NOT EXISTS (SELECT 1 FROM artifact_links l WHERE l.sha256 = a.sha256) LIMIT ?';

export interface ArtifactStoreHooksLike {
  beforeDeleteArtifact?: (candidate: { sha256: string; relPath: string; trashPath: string }) => void;
}

export interface GcContext {
  db: DatabaseSync;
  casRoot: string;
  nowFn: () => number;
  hooks?: ArtifactStoreHooksLike | undefined;
}

export interface GarbageCollectOptions {
  graceMs?: number;
  now?: number;
  dryRun?: boolean;
  maxItemsPerRun?: number;
}

export interface GarbageCollectResult {
  dryRun: boolean;
  deleted: number;
  restored: number;
  orphanLinksRemoved: number;
  candidates: number;
  danglingMetaRemoved?: number;
  deferred?: 'backup_in_progress';
}

export interface RecoverTrashResult {
  restored: number;
  purged: number;
}

function safeCasAbs(casRoot: string, relPath: string): string {
  const abs = path.resolve(casRoot, relPath);
  const rel = path.relative(casRoot, abs);
  if (rel.startsWith('..') || path.isAbsolute(rel)) {
    throw new Error(`artifact rel_path escapes CAS root: ${relPath}`);
  }
  return abs;
}

export function recoverGcTrashSync(ctx: GcContext): RecoverTrashResult {
  const trashDir = path.join(ctx.casRoot, '.gc-trash');
  fs.mkdirSync(trashDir, { recursive: true, mode: 0o700 });
  let restored = 0;
  let purged = 0;

  for (const name of fs.readdirSync(trashDir)) {
    if (path.basename(name) !== name || name.startsWith('.')) continue;
    const trashPath = path.join(trashDir, name);
    const st = fs.lstatSync(trashPath);
    if (!st.isFile()) continue;

    const row = ctx.db.prepare('SELECT rel_path FROM artifacts WHERE sha256 = ?').get(name) as { rel_path: string } | undefined;
    if (row) {
      const targetAbs = safeCasAbs(ctx.casRoot, row.rel_path);
      fs.mkdirSync(path.dirname(targetAbs), { recursive: true, mode: 0o700 });
      if (fs.existsSync(targetAbs)) {
        // Canonical file already restored/present; trash copy of same content is redundant
        fs.unlinkSync(trashPath);
      } else {
        fs.renameSync(trashPath, targetAbs);
        try {
          fs.chmodSync(targetAbs, 0o600);
        } catch {}
      }
      restored++;
    } else {
      // DB metadata already committed deletion; unlink residue in trash
      fs.unlinkSync(trashPath);
      purged++;
    }
  }

  return { restored, purged };
}

export async function recoverGcTrashWithContext(ctx: GcContext): Promise<RecoverTrashResult> {
  return recoverGcTrashSync(ctx);
}

function hasActiveBackupLease(db: DatabaseSync): boolean {
  const row = db
    .prepare("SELECT id FROM resource_leases WHERE resource_key = ? AND released_at IS NULL AND state IN ('held', 'releasing') LIMIT 1")
    .get(BACKUP_GC_LEASE_RESOURCE_KEY);
  return Boolean(row);
}

function isTablePresent(db: DatabaseSync, table: string): boolean {
  return Boolean(db.prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name = ?").get(table));
}

export async function collectGarbageWithContext(ctx: GcContext, opts: GarbageCollectOptions = {}): Promise<GarbageCollectResult> {
  const now = opts.now ?? ctx.nowFn();
  const graceMs = opts.graceMs ?? DEFAULT_GC_GRACE_MS;
  const dryRun = opts.dryRun ?? false;
  const maxItemsPerRun = Math.max(1, Math.min(10_000, opts.maxItemsPerRun ?? 500));
  const { db, casRoot } = ctx;

  if (!dryRun) {
    recoverGcTrashSync(ctx);
  }

  // Step 1: mutual exclusion with consistency backup via resource_leases unique active row
  if (hasActiveBackupLease(db)) {
    return { dryRun, deferred: 'backup_in_progress', deleted: 0, restored: 0, orphanLinksRemoved: 0, candidates: 0 };
  }

  let ownLeaseId: string | null = null;
  if (!dryRun) {
    try {
      inShortTransaction(db, (tx) => {
        const maxTok = (tx.prepare('SELECT COALESCE(MAX(fencing_token), 0) AS m FROM resource_leases WHERE resource_key = ?').get(BACKUP_GC_LEASE_RESOURCE_KEY) as { m: number }).m;
        const id = `lease-gc-${now}-${Math.random().toString(36).slice(2, 8)}`;
        tx.prepare(
          "INSERT INTO resource_leases (id, resource_key, kind, runner_id, fencing_token, state, meta_json, acquired_at, heartbeat_at) VALUES (?, ?, 'custom', 'artifact-gc', ?, 'held', '{}', ?, ?)"
        ).run(id, BACKUP_GC_LEASE_RESOURCE_KEY, maxTok + 1, now, now);
        ownLeaseId = id;
      });
    } catch {
      // Concurrent GC or backup won the unique lease insert race
      return { dryRun, deferred: 'backup_in_progress', deleted: 0, restored: 0, orphanLinksRemoved: 0, candidates: 0 };
    }
  }

  let orphanLinksRemoved = 0;
  let deleted = 0;
  let restored = 0;
  let danglingMetaRemoved = 0;

  try {
    // Step 2: reconcile orphan links for the 9 registered owner kinds only (skip unknown kinds & missing tables)
    for (const [ownerKind, spec] of Object.entries(ARTIFACT_OWNER_KINDS)) {
      if (!isTablePresent(db, spec.table)) continue;
      const orphanCount = db
        .prepare(`SELECT count(*) AS c FROM artifact_links l WHERE l.owner_kind = ? AND NOT EXISTS (SELECT 1 FROM ${spec.table} h WHERE h.${spec.pk} = l.owner_id)`)
        .get(ownerKind) as { c: number };

      if (dryRun) {
        orphanLinksRemoved += orphanCount.c;
        continue;
      }

      let budget = maxItemsPerRun;
      while (budget > 0) {
        const batch = Math.min(1000, budget);
        const changes = inShortTransaction(db, (tx) => {
          const r = tx.prepare(
            `DELETE FROM artifact_links WHERE rowid IN (SELECT l.rowid FROM artifact_links l WHERE l.owner_kind = ? AND NOT EXISTS (SELECT 1 FROM ${spec.table} h WHERE h.${spec.pk} = l.owner_id) LIMIT ?)`
          ).run(ownerKind, batch);
          return Number(r.changes);
        });
        orphanLinksRemoved += changes;
        budget -= changes > 0 ? changes : 1;
        if (changes === 0) break;
      }
    }

    // Step 3: candidate query purely via artifact_links index (never scans JSON payload text)
    const candidates = db.prepare(CANDIDATE_SELECT_SQL).all(now - graceMs, now, maxItemsPerRun) as Array<{ sha256: string; rel_path: string }>;

    if (dryRun) {
      return { dryRun: true, deleted: 0, restored: 0, orphanLinksRemoved, candidates: candidates.length };
    }

    for (const cand of candidates) {
      const sha = cand.sha256;
      const origAbs = safeCasAbs(casRoot, cand.rel_path);
      const trashDir = path.join(casRoot, '.gc-trash');
      const trashAbs = path.join(trashDir, sha);
      fs.mkdirSync(trashDir, { recursive: true, mode: 0o700 });

      if (!fs.existsSync(origAbs)) {
        // Metadata row without file on disk and 0 links -> clean dangling metadata row
        const cleaned = inShortTransaction(db, (tx) => {
          const info = tx.prepare('DELETE FROM artifacts WHERE sha256 = ?').run(sha);
          return Number(info.changes);
        });
        danglingMetaRemoved += cleaned;
        continue;
      }

      if (fs.existsSync(trashAbs)) {
        // Same content-addressed sha256 in trash already; remove stale duplicate trash copy safely
        fs.unlinkSync(trashAbs);
      }

      // Move file atomically into quarantine trash BEFORE starting the DB delete transaction
      fs.renameSync(origAbs, trashAbs);

      // Optional fault/race injection hook runs strictly outside any open DB transaction
      try {
        ctx.hooks?.beforeDeleteArtifact?.({ sha256: sha, relPath: cand.rel_path, trashPath: trashAbs });
      } catch {
        // Hook threw: restore file so no side effect left half-moved
        fs.mkdirSync(path.dirname(origAbs), { recursive: true, mode: 0o700 });
        if (fs.existsSync(trashAbs)) fs.renameSync(trashAbs, origAbs);
        restored++;
        continue;
      }

      // Now open short DELETE transaction: FK NO ACTION on artifact_links is last-line defense
      let committed = false;
      try {
        inShortTransaction(db, (tx) => {
          tx.prepare('DELETE FROM artifacts WHERE sha256 = ?').run(sha);
        });
        committed = true;
      } catch {
        committed = false;
      }

      if (!committed) {
        // Rollback completed: restore file from trash back to canonical rel_path
        fs.mkdirSync(path.dirname(origAbs), { recursive: true, mode: 0o700 });
        if (fs.existsSync(trashAbs) && !fs.existsSync(origAbs)) {
          fs.renameSync(trashAbs, origAbs);
        }
        restored++;
      } else {
        // COMMIT has succeeded -> safe to physically unlink trash file now
        try {
          fs.unlinkSync(trashAbs);
          deleted++;
        } catch {
          // Unlink failed post-commit: leave in .gc-trash for next recoverGcTrash to purge
          deleted++;
        }
      }
    }

    return { dryRun: false, deleted, restored, orphanLinksRemoved, candidates: candidates.length, danglingMetaRemoved };
  } finally {
    if (ownLeaseId) {
      try {
        inShortTransaction(db, (tx) => {
          tx.prepare("UPDATE resource_leases SET state = 'released', released_at = ? WHERE id = ? AND state = 'held'").run(now, ownLeaseId);
        });
      } catch {}
    }
  }
}

export function createGarbageCollector(ctx: GcContext) {
  return {
    collectGarbage: (opts?: GarbageCollectOptions) => collectGarbageWithContext(ctx, opts),
    recoverGcTrash: () => recoverGcTrashWithContext(ctx),
  };
}
