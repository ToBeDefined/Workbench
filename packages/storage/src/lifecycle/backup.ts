import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { DatabaseSync } from 'node:sqlite';
import type { DatabaseSync as DatabaseSyncType } from 'node:sqlite';
import { LifecycleError } from './retention.js';

const BACKUP_GC_LEASE_RESOURCE_KEY = 'cas-backup-gc';

export interface GcLeaseCoordinatorLike {
  acquire(
    requests: Array<{ resourceKey: string; kind: 'custom' }>,
    ctx: { ownerTaskId: string; runnerId: string; meta?: Record<string, unknown> },
    opts?: { waitMs?: number },
  ): Promise<Array<{ release(): Promise<void> | void }>>;
}

export interface SnapshotArtifactEntry {
  sha256: string;
  relPath: string;
  bytes: number;
  stagingRelPath: string;
}

export interface ArtifactsManifest {
  version: 1;
  artifactCount: number;
  totalBytes: number;
  sortedShaListSha256: string;
  verifyMode: 'all' | 'size' | 'sample';
  files: SnapshotArtifactEntry[];
}

export interface SnapshotManifest {
  version: 1;
  snapshotId: string;
  dirName: string;
  snapshotDir: string;
  createdAt: number;
  dbFileName: 'workbench.db';
  dbSha256: string;
  workbenchDbSha256: string;
  integrityCheck: 'ok';
  foreignKeyViolations: number;
  schemaMigrations: Array<{ version: number; name: string; minReaderVersion: number }>;
  maxMigrationVersion: number;
  maxMinReaderVersion: number;
  artifactCount: number;
  totalArtifactBytes: number;
  artifactsManifestFileName: 'artifacts-manifest.json';
  artifactsManifestSha256: string;
  sortedShaListSha256: string;
  verifyMode: 'all' | 'size' | 'sample';
  gcFence: 'lease' | 'process-local';
  casDirName: 'cas';
}

// Process-local mutual exclusion chain across snapshots in this process (fallback when no leaseCoordinator given).
let processLocalFenceChain: Promise<unknown> = Promise.resolve();

function withProcessLocalMutex<T>(fn: () => Promise<T>): Promise<T> {
  const next = processLocalFenceChain.catch(() => {}).then(fn);
  processLocalFenceChain = next.catch(() => {});
  return next;
}

export function sha256FileBytes(filePath: string): string {
  const h = crypto.createHash('sha256');
  const fd = fs.openSync(filePath, 'r');
  try {
    const buf = Buffer.allocUnsafe(4 * 1024 * 1024);
    for (;;) {
      const n = fs.readSync(fd, buf, 0, buf.length, null);
      if (n <= 0) break;
      h.update(buf.subarray(0, n));
    }
  } finally {
    fs.closeSync(fd);
  }
  return h.digest('hex');
}

function copyCasFile(src: string, dst: string): void {
  fs.mkdirSync(path.dirname(dst), { recursive: true, mode: 0o700 });
  // Prefer APFS clonefile (`cp -c`) on macOS; fallback to plain file copy on failure/non-APFS.
  let copied = false;
  if (process.platform === 'darwin') {
    const r = spawnSync('cp', ['-c', src, dst], { stdio: ['ignore', 'pipe', 'pipe'], timeout: 30_000 });
    copied = r.status === 0 && fs.existsSync(dst);
  }
  if (!copied) fs.copyFileSync(src, dst);
  try { fs.chmodSync(dst, 0o600); } catch {}
}

function assertChildRelPath(rel: string): void {
  if (!rel || path.isAbsolute(rel) || rel.includes('\0')) throw new LifecycleError('INVALID_INPUT', `invalid relative CAS path: ${rel}`);
  const parts = rel.split(/[\\/]/);
  if (parts.some((p) => !p || p === '.' || p === '..')) throw new LifecycleError('INVALID_INPUT', `unsafe CAS rel_path: ${rel}`);
}

function safeRemoveStagingDir(stagingDir: string, outDirReal: string): void {
  try {
    if (!fs.existsSync(stagingDir)) return;
    const base = path.basename(stagingDir);
    const parent = path.dirname(stagingDir);
    if (parent !== outDirReal || !base.startsWith('.staging-')) return;
    fs.rmSync(stagingDir, { recursive: true, force: true });
  } catch {}
}

export async function createConsistentSnapshot(input: {
  dbPath?: string;
  db?: DatabaseSyncType;
  stateDir: string;
  artifactsDir: string;
  outDir?: string;
  now?: number | (() => number);
  keepGenerations?: number;
  leaseCoordinator?: GcLeaseCoordinatorLike;
  verifyMode?: 'all' | 'size' | 'sample';
}): Promise<SnapshotManifest> {
  const dbPath = input.dbPath ?? (input.db ? String((input.db.prepare('PRAGMA database_list').all().find((r) => (r as { name?: string }).name === 'main') as { file?: string } | undefined)?.file ?? '') : '');
  if (!dbPath || !fs.existsSync(dbPath)) throw new LifecycleError('INVALID_INPUT', `source dbPath does not exist: ${dbPath}`);
  const outDir = input.outDir ?? path.join(input.stateDir, 'snapshots');
  const now = typeof input.now === 'function' ? input.now() : (input.now ?? Date.now());
  const keepGenerations = Math.max(1, Math.floor(input.keepGenerations ?? 3));
  const verifyMode = input.verifyMode ?? 'all';

  const runBody = async (): Promise<{ stagingDir: string; snapshotDirName: string; stagingDirName: string; gcFence: 'lease' | 'process-local'; artifactsManifestSha256: string; artifactsManifest: ArtifactsManifest; dbSha256: string; migrations: Array<{ version: number; name: string; minReaderVersion: number }>; maxMigrationVersion: number; maxMinReaderVersion: number }> => {
    fs.mkdirSync(outDir, { recursive: true, mode: 0o700 });
    const outDirReal = fs.realpathSync.native(outDir);
    const snapshotDirName = `snap-${now}-${crypto.randomBytes(4).toString('hex')}`;
    const stagingDirName = `.staging-${snapshotDirName}`;
    const stagingDir = path.join(outDirReal, stagingDirName);
    fs.mkdirSync(stagingDir, { recursive: false, mode: 0o700 });

    try {
      const stagingDbPath = path.join(stagingDir, 'workbench.db');
      const srcConn = new DatabaseSync(dbPath);
      try {
        srcConn.exec('PRAGMA busy_timeout = 15000;');
        srcConn.exec('PRAGMA wal_checkpoint(PASSIVE);');
        // Consistent SQLite snapshot via VACUUM INTO with parameter binding (never raw copy of live db+wal).
        srcConn.prepare('VACUUM INTO ?').run(stagingDbPath);
      } finally {
        srcConn.close();
      }

      // Convert snapshot DB copy to self-contained DELETE journal mode so readOnly opens never create WAL sidecars
      // and never change main DB file bytes (hash stays stable across multiple restores of the same snapshot).
      const modeConn = new DatabaseSync(stagingDbPath);
      try {
        modeConn.exec('PRAGMA journal_mode = DELETE;');
      } finally {
        modeConn.close();
      }

      const checkConn = new DatabaseSync(stagingDbPath, { readOnly: true });
      let integrity = '';
      let fkRows: unknown[] = [];
      let artifactsRows: Array<{ sha256: string; rel_path: string; bytes: number }> = [];
      let migrations: Array<{ version: number; name: string; minReaderVersion: number }> = [];
      try {
        integrity = String((checkConn.prepare('PRAGMA integrity_check').get() as { integrity_check?: string })?.integrity_check ?? '');
        fkRows = checkConn.prepare('PRAGMA foreign_key_check').all();
        artifactsRows = checkConn.prepare('SELECT sha256, rel_path, bytes FROM artifacts ORDER BY sha256 ASC').all() as unknown as Array<{ sha256: string; rel_path: string; bytes: number }>;
        migrations = (checkConn.prepare('SELECT version, name, min_reader_version FROM schema_migrations ORDER BY version ASC').all() as unknown as Array<{ version: number; name: string; min_reader_version: number }>)
          .map((r) => ({ version: Number(r.version), name: String(r.name), minReaderVersion: Number(r.min_reader_version ?? 1) }));
      } finally {
        checkConn.close();
      }

      if (integrity !== 'ok' || fkRows.length > 0) {
        throw new LifecycleError('INTERNAL_ERROR', `snapshot DB integrity/FK check failed (integrity=${integrity}, fkViolations=${fkRows.length})`);
      }

      const stagingCasDir = path.join(stagingDir, 'cas');
      fs.mkdirSync(stagingCasDir, { recursive: true, mode: 0o700 });
      const files: SnapshotArtifactEntry[] = [];
      let totalBytes = 0;

      for (let i = 0; i < artifactsRows.length; i++) {
        const row = artifactsRows[i]!;
        assertChildRelPath(row.rel_path);
        const srcFile = path.resolve(input.artifactsDir, row.rel_path);
        const relToArt = path.relative(path.resolve(input.artifactsDir), srcFile);
        if (relToArt.startsWith('..' + path.sep) || path.isAbsolute(relToArt)) {
          throw new LifecycleError('INVALID_INPUT', `artifact rel_path escapes artifactsDir: ${row.rel_path}`);
        }
        if (!fs.existsSync(srcFile)) {
          throw new LifecycleError('INFRA_ERROR', `CAS object listed in DB is missing on disk during snapshot: ${row.sha256} (${srcFile})`);
        }
        const dstFile = path.join(stagingCasDir, row.rel_path);
        copyCasFile(srcFile, dstFile);
        totalBytes += Number(row.bytes);
        files.push({ sha256: row.sha256, relPath: row.rel_path, bytes: Number(row.bytes), stagingRelPath: `cas/${row.rel_path}` });
      }

      // Hash verification AFTER all copies complete (detects any torn copy)
      for (let i = 0; i < files.length; i++) {
        const f = files[i]!;
        const dstAbs = path.join(stagingDir, f.stagingRelPath);
        const st = fs.statSync(dstAbs);
        if (st.size !== f.bytes) throw new LifecycleError('INTERNAL_ERROR', `CAS copy size mismatch for ${f.sha256}: ${st.size} != ${f.bytes}`);
        const doHash = verifyMode === 'all' || (verifyMode === 'sample' && i % 10 === 0);
        if (doHash) {
          const actualSha = sha256FileBytes(dstAbs);
          if (actualSha !== f.sha256) throw new LifecycleError('INTERNAL_ERROR', `CAS sha256 mismatch for ${f.sha256}: got ${actualSha}`);
        }
      }

      const sortedShas = files.map((f) => f.sha256).sort();
      const sortedShaListSha256 = crypto.createHash('sha256').update(sortedShas.join('\n'), 'utf8').digest('hex');
      const artifactsManifest: ArtifactsManifest = {
        version: 1,
        artifactCount: files.length,
        totalBytes,
        sortedShaListSha256,
        verifyMode,
        files,
      };
      const amJson = JSON.stringify(artifactsManifest, null, 2);
      fs.writeFileSync(path.join(stagingDir, 'artifacts-manifest.json'), amJson, { mode: 0o600 });
      const artifactsManifestSha256 = crypto.createHash('sha256').update(amJson, 'utf8').digest('hex');
      const dbSha256 = sha256FileBytes(stagingDbPath);
      const maxMigrationVersion = migrations.reduce((m, x) => Math.max(m, x.version), 0);
      const maxMinReaderVersion = migrations.reduce((m, x) => Math.max(m, x.minReaderVersion), 1);

      return {
        stagingDir,
        snapshotDirName,
        stagingDirName,
        gcFence: input.leaseCoordinator ? 'lease' : 'process-local',
        artifactsManifestSha256,
        artifactsManifest,
        dbSha256,
        migrations,
        maxMigrationVersion,
        maxMinReaderVersion,
      };
    } catch (err) {
      safeRemoveStagingDir(stagingDir, fs.realpathSync.native(outDir));
      throw err;
    }
  };

  // Acquire GC fence (real lease via leaseCoordinator, or process-local mutex fallback)
  let gcLeaseHandles: Array<{ release(): Promise<void> | void }> = [];
  let gcFenceKind: 'lease' | 'process-local' = input.leaseCoordinator ? 'lease' : 'process-local';

  const bodyWithOptionalLease = async () => {
    if (input.leaseCoordinator) {
      // Ensure fence task row exists so LeaseCoordinator FK on owner_task_id succeeds.
      const fenceTaskId = 'lifecycle-gc-backup-fence';
      const wdb = input.db ?? new DatabaseSync(dbPath);
      const ownsWdb = !input.db;
      try {
        wdb.prepare(
          `INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at)
           VALUES (?, 'GC backup fence', 'Snapshot GC pause lease owner', 'running', 'A2', '{}', '{}', ?, ?)`,
        ).run(fenceTaskId, Date.now(), Date.now());
      } finally {
        if (ownsWdb) wdb.close();
      }
      gcLeaseHandles = await input.leaseCoordinator.acquire(
        [{ resourceKey: BACKUP_GC_LEASE_RESOURCE_KEY, kind: 'custom' }],
        { ownerTaskId: fenceTaskId, runnerId: 'lifecycle-snapshot', meta: { purpose: 'consistent_snapshot' } },
        { waitMs: 10_000 },
      );
    }
    try {
      return await runBody();
    } finally {
      // Release GC lease after CAS copy & verification complete, before publishing snapshot directory
      for (const h of gcLeaseHandles.reverse()) {
        try { await h.release(); } catch {}
      }
      gcLeaseHandles = [];
    }
  };

  const built = input.leaseCoordinator ? await bodyWithOptionalLease() : await withProcessLocalMutex(bodyWithOptionalLease);

  const outDirReal = fs.realpathSync.native(outDir);
  // Publish staging atomically into outDir/snap-...
  const finalSnapDir = path.join(outDirReal, built.snapshotDirName);
  const manifest: SnapshotManifest = {
    version: 1,
    snapshotId: built.snapshotDirName,
    dirName: built.snapshotDirName,
    snapshotDir: finalSnapDir,
    createdAt: now,
    dbFileName: 'workbench.db',
    dbSha256: built.dbSha256,
    workbenchDbSha256: built.dbSha256,
    integrityCheck: 'ok',
    foreignKeyViolations: 0,
    schemaMigrations: built.migrations,
    maxMigrationVersion: built.maxMigrationVersion,
    maxMinReaderVersion: built.maxMinReaderVersion,
    artifactCount: built.artifactsManifest.artifactCount,
    totalArtifactBytes: built.artifactsManifest.totalBytes,
    artifactsManifestFileName: 'artifacts-manifest.json',
    artifactsManifestSha256: built.artifactsManifestSha256,
    sortedShaListSha256: built.artifactsManifest.sortedShaListSha256,
    verifyMode: built.artifactsManifest.verifyMode,
    gcFence: gcFenceKind,
    casDirName: 'cas',
  };
  const snapJson = JSON.stringify(manifest, null, 2);
  fs.writeFileSync(path.join(built.stagingDir, 'snapshot.json'), snapJson, { mode: 0o600 });
  fs.renameSync(built.stagingDir, finalSnapDir);

  // Atomic latest.json update
  const latestTmp = path.join(outDirReal, `latest.json.${process.pid}.tmp`);
  fs.writeFileSync(latestTmp, JSON.stringify({ snapshotId: manifest.snapshotId, dirName: manifest.dirName, createdAt: manifest.createdAt }, null, 2), { mode: 0o600 });
  fs.renameSync(latestTmp, path.join(outDirReal, 'latest.json'));

  // Rotation: keep only snap-* dirs within outDirReal; never touch non-snap-* or latest-pointed dir or just-published dir.
  const latestJson = JSON.parse(fs.readFileSync(path.join(outDirReal, 'latest.json'), 'utf8')) as { dirName: string };
  const entries = fs.readdirSync(outDirReal, { withFileTypes: true })
    .filter((e) => e.isDirectory() && !e.isSymbolicLink() && e.name.startsWith('snap-'))
    .map((e) => e.name)
    .filter((n) => n !== manifest.dirName && n !== latestJson.dirName);

  const allSnapDirs = fs.readdirSync(outDirReal, { withFileTypes: true })
    .filter((e) => e.isDirectory() && !e.isSymbolicLink() && e.name.startsWith('snap-'))
    .map((e) => e.name);

  if (allSnapDirs.length > keepGenerations) {
    const sortedOldFirst = entries
      .map((name) => {
        const full = path.join(outDirReal, name);
        let mtime = 0;
        try { mtime = fs.statSync(full).mtimeMs; } catch {}
        return { name, mtime };
      })
      .sort((a, b) => (a.mtime - b.mtime || a.name.localeCompare(b.name)));
    let toRemove = allSnapDirs.length - keepGenerations;
    for (const item of sortedOldFirst) {
      if (toRemove <= 0) break;
      const full = path.join(outDirReal, item.name);
      try {
        const real = fs.realpathSync.native(full);
        if (path.dirname(real) !== outDirReal || !path.basename(real).startsWith('snap-')) continue;
        fs.rmSync(real, { recursive: true, force: true });
        toRemove -= 1;
      } catch {}
    }
  }

  return manifest;
}
