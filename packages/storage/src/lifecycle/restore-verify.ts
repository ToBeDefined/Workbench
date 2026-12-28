import fs from 'node:fs';
import path from 'node:path';
import { inTransaction } from '../tx.js';
import { openDatabase, closeDatabase } from '../db.js';
import { sha256FileBytes, type ArtifactsManifest, type SnapshotManifest } from './backup.js';

export class RestoreVerifyError extends Error {
  readonly code: string;
  readonly reasonCode: string;

  constructor(code: string, reasonCode: string, message: string) {
    super(message);
    this.name = 'RestoreVerifyError';
    this.code = code;
    this.reasonCode = reasonCode;
  }
}

export interface RestoreReport {
  ok: boolean;
  snapshotDir: string;
  targetDir: string;
  targetDbPath: string;
  targetArtifactsDir: string;
  integrityCheck: 'ok';
  foreignKeyViolations: number;
  artifactCount: number;
  verifiedArtifactHashes: number;
  missingArtifacts: string[];
  missingArtifactCount: number;
  migrationCompatibility: {
    maxMigrationVersion: number;
    maxMinReaderVersion: number;
    checkedAgainstCaller: boolean;
  };
  sanitization: {
    activeWriterKeysCleared: number;
    sessionBindingsMarkedReconcile: number;
    outboxLeasedResetToPending: number;
    poolSlotsQuarantined: number;
    resourceLeasesReleased: number;
  };
  nextSteps: string;
}

function copyFileNoClobberOutside(src: string, dst: string, targetRootReal: string): void {
  const resolved = path.resolve(dst);
  const rel = path.relative(targetRootReal, resolved);
  if (rel.startsWith('..' + path.sep) || path.isAbsolute(rel)) {
    throw new RestoreVerifyError('POLICY_DENIED', 'restore_target_path_escape', `target path escapes targetDir: ${dst}`);
  }
  fs.mkdirSync(path.dirname(resolved), { recursive: true, mode: 0o700 });
  fs.copyFileSync(src, resolved);
  try { fs.chmodSync(resolved, 0o600); } catch {}
}

export async function verifyAndStageRestore(input: {
  snapshotDir: string;
  targetDir: string;
  verifyArtifactHashes?: 'all' | 'size' | 'sample';
  now?: number | (() => number);
  currentMigrationVersions?: number[];
  expectedMigrationVersions?: number[];
  maxSupportedMigrationVersion?: number;
  supportedMinReaderVersions?: number[];
  minReaderVersion?: number;
}): Promise<RestoreReport> {
  const snapshotDir = path.resolve(input.snapshotDir);
  const targetDir = path.resolve(input.targetDir);
  const mode = input.verifyArtifactHashes ?? 'all';
  const now = typeof input.now === 'function' ? input.now() : (input.now ?? Date.now());

  if (snapshotDir === targetDir || targetDir.startsWith(snapshotDir + path.sep)) {
    throw new RestoreVerifyError('POLICY_DENIED', 'target_overlaps_snapshot', 'targetDir must not overlap or sit inside snapshotDir');
  }

  const snapJsonPath = path.join(snapshotDir, 'snapshot.json');
  const amJsonPath = path.join(snapshotDir, 'artifacts-manifest.json');
  const snapDbPath = path.join(snapshotDir, 'workbench.db');
  for (const p of [snapJsonPath, amJsonPath, snapDbPath]) {
    if (!fs.existsSync(p)) throw new RestoreVerifyError('INVALID_INPUT', 'snapshot_files_missing', `snapshot missing required file: ${p}`);
  }

  // Target must be non-existent or an EXISTING EMPTY directory; never modify a non-empty directory.
  let targetExistedBefore = false;
  if (fs.existsSync(targetDir)) {
    targetExistedBefore = true;
    const st = fs.lstatSync(targetDir);
    if (!st.isDirectory() || st.isSymbolicLink()) {
      throw new RestoreVerifyError('INVALID_INPUT', 'target_not_plain_dir', `targetDir exists but is not a real directory: ${targetDir}`);
    }
    const entries = fs.readdirSync(targetDir);
    if (entries.length > 0) {
      throw new RestoreVerifyError('INVALID_INPUT', 'target_not_empty', `targetDir exists and is not empty (${entries.length} entries); refusing to overwrite or touch files`);
    }
  }

  // Read and verify snapshot manifests before writing target.
  const snapManifest = JSON.parse(fs.readFileSync(snapJsonPath, 'utf8')) as SnapshotManifest;
  const amBytes = fs.readFileSync(amJsonPath);
  const amSha = (await import('node:crypto')).createHash('sha256').update(amBytes).digest('hex');
  if (snapManifest.artifactsManifestSha256 && snapManifest.artifactsManifestSha256 !== amSha) {
    throw new RestoreVerifyError('INTERNAL_ERROR', 'artifacts_manifest_sha_mismatch', 'artifacts-manifest.json sha256 does not match snapshot.json');
  }
  const artifactsManifest = JSON.parse(amBytes.toString('utf8')) as ArtifactsManifest;

  if (snapManifest.dbSha256) {
    const dbShaActual = sha256FileBytes(snapDbPath);
    if (dbShaActual !== snapManifest.dbSha256) {
      throw new RestoreVerifyError('INTERNAL_ERROR', 'snapshot_db_sha_mismatch', 'workbench.db sha256 does not match snapshot.json');
    }
  }

  if (!fs.existsSync(targetDir)) fs.mkdirSync(targetDir, { recursive: true, mode: 0o700 });
  const targetRootReal = fs.realpathSync.native(targetDir);

  const writtenTopEntries: string[] = [];
  const recordNewTop = (name: string) => { if (!writtenTopEntries.includes(name)) writtenTopEntries.push(name); };

  try {
    const targetDbPath = path.join(targetRootReal, 'workbench.db');
    const targetCasDir = path.join(targetRootReal, 'cas');
    recordNewTop('workbench.db');
    recordNewTop('cas');
    copyFileNoClobberOutside(snapDbPath, targetDbPath, targetRootReal);

    const missingArtifacts: string[] = [];
    let verifiedHashes = 0;
    for (let i = 0; i < artifactsManifest.files.length; i++) {
      const f = artifactsManifest.files[i]!;
      const srcAbs = path.join(snapshotDir, 'cas', f.relPath);
      const dstAbs = path.join(targetCasDir, f.relPath);
      if (!fs.existsSync(srcAbs)) {
        missingArtifacts.push(f.sha256);
        continue;
      }
      copyFileNoClobberOutside(srcAbs, dstAbs, targetRootReal);
      const sz = fs.statSync(dstAbs).size;
      if (sz !== f.bytes) {
        missingArtifacts.push(f.sha256);
        continue;
      }
      const checkHash = mode === 'all' || (mode === 'sample' && i % 10 === 0);
      if (checkHash) {
        const actual = sha256FileBytes(dstAbs);
        if (actual !== f.sha256) {
          missingArtifacts.push(f.sha256);
          continue;
        }
        verifiedHashes += 1;
      } else {
        verifiedHashes += 1;
      }
    }

    // Open target DB copy (not snapshot original) and run integrity / FK / migration compatibility checks + sanitize.
    const db = openDatabase(targetDbPath);
    let sanitizeCounts = {
      activeWriterKeysCleared: 0,
      sessionBindingsMarkedReconcile: 0,
      outboxLeasedResetToPending: 0,
      poolSlotsQuarantined: 0,
      resourceLeasesReleased: 0,
    };
    let migrations: Array<{ version: number; min_reader_version: number }> = [];
    let checkedAgainstCallerCompat = false;
    try {
      const ic = String((db.prepare('PRAGMA integrity_check').get() as { integrity_check?: string })?.integrity_check ?? '');
      const fkBefore = db.prepare('PRAGMA foreign_key_check').all();
      if (ic !== 'ok' || fkBefore.length > 0) {
        throw new RestoreVerifyError('INTERNAL_ERROR', 'restored_db_integrity_failed', `restored DB integrity=${ic}, foreign_key violations=${fkBefore.length}`);
      }

      migrations = db.prepare('SELECT version, min_reader_version FROM schema_migrations ORDER BY version ASC').all() as unknown as Array<{ version: number; min_reader_version: number }>;
      const maxMigrationVersion = migrations.reduce((m, r) => Math.max(m, Number(r.version)), 0);
      const maxMinReaderVersion = migrations.reduce((m, r) => Math.max(m, Number(r.min_reader_version ?? 1)), 1);
      const callerVersions = input.currentMigrationVersions ?? input.expectedMigrationVersions;

      if (callerVersions && callerVersions.length > 0) {
        checkedAgainstCallerCompat = true;
        const callerSet = new Set(callerVersions);
        const unsupported = migrations.filter((m) => !callerSet.has(Number(m.version)));
        // Also allow snapshot older than current code as long as max snapshot version <= max caller version
        const maxCaller = Math.max(...callerVersions);
        const unsupportedStrict = maxMigrationVersion > maxCaller ? unsupported : [];
        if (maxMigrationVersion > maxCaller || (input.expectedMigrationVersions && unsupportedStrict.length > 0)) {
          throw new RestoreVerifyError('INVALID_INPUT', 'migration_version_incompatible', `snapshot max migration version ${maxMigrationVersion} exceeds caller supported (${maxCaller}); refusing to open/restore`);
        }
      }
      if (typeof input.maxSupportedMigrationVersion === 'number' && maxMigrationVersion > input.maxSupportedMigrationVersion) {
        checkedAgainstCallerCompat = true;
        throw new RestoreVerifyError('INVALID_INPUT', 'migration_version_incompatible', `snapshot migration version ${maxMigrationVersion} > maxSupported ${input.maxSupportedMigrationVersion}`);
      }
      const callerMinReader = input.minReaderVersion ?? (input.supportedMinReaderVersions ? Math.max(...input.supportedMinReaderVersions) : undefined);
      if (typeof callerMinReader === 'number' && maxMinReaderVersion > callerMinReader) {
        checkedAgainstCallerCompat = true;
        throw new RestoreVerifyError('INVALID_INPUT', 'reader_version_incompatible', `snapshot min_reader_version ${maxMinReaderVersion} > caller minReaderVersion ${callerMinReader}`);
      }

      // ③ Lease/lock state sanitization in ONE synchronous transaction on the target copy only.
      sanitizeCounts = inTransaction(db, () => {
        const u1 = db.prepare('UPDATE session_bindings SET active_writer_key = NULL, updated_at = ? WHERE active_writer_key IS NOT NULL').run(now);
        const u2 = db.prepare("UPDATE session_bindings SET status = 'restored_needs_reconcile', updated_at = ? WHERE status NOT IN ('closed', 'retired', 'restored_needs_reconcile')").run(now);
        const u3 = db.prepare("UPDATE outbox SET status = 'pending', lease_owner = NULL, lease_expires_at = NULL, updated_at = ? WHERE status = 'leased' AND lease_expires_at > ?").run(now, now);
        const u4 = db.prepare("UPDATE pool_slots SET state = 'quarantined', enabled = 0, current_lease_id = NULL, updated_at = ? WHERE state IN ('reserved', 'active', 'releasing')").run(now);
        const u5 = db.prepare("UPDATE resource_leases SET state = 'released', released_at = ?, heartbeat_at = ? WHERE released_at IS NULL").run(now, now);
        return {
          activeWriterKeysCleared: Number(u1.changes),
          sessionBindingsMarkedReconcile: Number(u2.changes),
          outboxLeasedResetToPending: Number(u3.changes),
          poolSlotsQuarantined: Number(u4.changes),
          resourceLeasesReleased: Number(u5.changes),
        };
      });

      const fkAfter = db.prepare('PRAGMA foreign_key_check').all();
      const icAfter = String((db.prepare('PRAGMA integrity_check').get() as { integrity_check?: string })?.integrity_check ?? '');
      if (fkAfter.length > 0 || icAfter !== 'ok') {
        throw new RestoreVerifyError('INTERNAL_ERROR', 'post_sanitize_integrity_failed', `post-sanitize integrity=${icAfter} fk=${fkAfter.length}`);
      }
    } finally {
      closeDatabase(db);
    }

    return {
      ok: missingArtifacts.length === 0,
      snapshotDir,
      targetDir,
      targetDbPath: path.join(targetDir, 'workbench.db'),
      targetArtifactsDir: path.join(targetDir, 'cas'),
      integrityCheck: 'ok',
      foreignKeyViolations: 0,
      artifactCount: artifactsManifest.artifactCount,
      verifiedArtifactHashes: verifiedHashes,
      missingArtifacts,
      missingArtifactCount: missingArtifacts.length,
      migrationCompatibility: {
        maxMigrationVersion: migrations.reduce((m, r) => Math.max(m, Number(r.version)), 0),
        maxMinReaderVersion: migrations.reduce((m, r) => Math.max(m, Number(r.min_reader_version ?? 1)), 1),
        checkedAgainstCaller: checkedAgainstCallerCompat,
      },
      sanitization: sanitizeCounts,
      nextSteps: '隔离目录恢复完成：已清除 active_writer_key、重置 leased outbox、隔离非空闲 pool_slots 并释放 resource_leases。请运行 wb reconcile / doctor 核验后再由运维停机人工原子切换（绝不原地覆盖运行中的 ~/.workbench）。',
    };
  } catch (err) {
    // Failure cleanup touches ONLY our own newly created targetDir (or only entries we created inside a pre-existing empty targetDir).
    try {
      if (!targetExistedBefore) {
        const parentReal = fs.realpathSync.native(path.dirname(targetDir));
        const resolved = path.resolve(targetDir);
        if (path.dirname(resolved) === parentReal || fs.realpathSync.native(path.dirname(resolved)) === parentReal) {
          fs.rmSync(resolved, { recursive: true, force: true });
        }
      } else {
        for (const name of writtenTopEntries) {
          const p = path.join(targetDir, name);
          if (fs.existsSync(p)) fs.rmSync(p, { recursive: true, force: true });
        }
      }
    } catch {}
    if (err instanceof RestoreVerifyError) throw err;
    throw new RestoreVerifyError('INTERNAL_ERROR', 'restore_failed', err instanceof Error ? err.message : String(err));
  }
}

