import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { POOL_REASON_CODES } from '@wb/contracts/pool';
import type { PoolCleanupPolicy, PoolSlotBaseline } from '@wb/contracts/pool';
import { canonicalRealpath, isSameOrDescendant } from './path-guards.js';
import {
  assertGitCommonInsideSlot,
  isSafeRepoRelPath,
  runGitBuffer,
  runGitText,
  type BackupManifest,
} from './slot-snapshot-backup.js';

export interface RestoreSlotOptions {
  cleanupPolicy?: PoolCleanupPolicy;
  taskId?: string;
  /** Baseline untracked relative paths per repoRelPath ('.' for root); defaults to backup.baselineUntracked. */
  baselineUntracked?: Record<string, string[]>;
  /** When true, unsafe/quarantine outcomes return { ok:false, quarantineRequired:true, reasonCode } instead of throwing. */
  returnQuarantineResult?: boolean;
  onQuarantine?: (reasonCode: string, details: Record<string, unknown>) => void;
}

export interface RestoreSlotResult {
  ok: boolean;
  quarantineRequired?: boolean;
  reasonCode?: string;
  restoredRepos?: string[];
  deletedUntrackedCount?: number;
  keepRefs?: string[];
  detail?: string;
}

export class SlotRestoreQuarantineError extends Error {
  readonly code: string;
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly details: Record<string, unknown>;

  constructor(reasonCode: string, message: string, domainCode = 'INFRA_ERROR', details: Record<string, unknown> = {}) {
    super(message);
    this.name = 'SlotRestoreQuarantineError';
    this.code = domainCode;
    this.domainCode = domainCode;
    this.reasonCode = reasonCode;
    this.details = details;
  }
}

function failQuarantine(opts: RestoreSlotOptions, reasonCode: string, message: string, domainCode = 'INFRA_ERROR', details: Record<string, unknown> = {}): RestoreSlotResult {
  if (opts.onQuarantine) {
    try { opts.onQuarantine(reasonCode, { message, ...details }); } catch {}
  }
  if (opts.returnQuarantineResult) {
    return { ok: false, quarantineRequired: true, reasonCode, detail: message };
  }
  throw new SlotRestoreQuarantineError(reasonCode, message, domainCode, { reasonCode, ...details });
}

function pathExistsNoFollow(p: string): boolean {
  try { fs.lstatSync(p); return true; } catch { return false; }
}

function assertSafeParentInsideSlot(fullPath: string, slotReal: string): boolean {
  try {
    const parentReal = fs.realpathSync.native(path.dirname(fullPath));
    return isSameOrDescendant(parentReal, slotReal) && parentReal !== path.join(slotReal, '.git');
  } catch {
    return false;
  }
}

export async function restoreSlotToBaseline(
  slotDir: string,
  baseline: PoolSlotBaseline,
  backup: BackupManifest,
  opts: RestoreSlotOptions = {},
): Promise<RestoreSlotResult> {
  const policy = opts.cleanupPolicy ?? 'bundle-and-restore';
  const slotReal = canonicalRealpath(slotDir);
  if (policy === 'retain') {
    return { ok: true, restoredRepos: [], deletedUntrackedCount: 0 };
  }

  const baselineUntrackedMap = opts.baselineUntracked ?? backup.baselineUntracked ?? {};

  // ① Guard skipped/unarchived NEW untracked files BEFORE touching any file: quarantine & preserve scene.
  for (const br of backup.repos) {
    if (!br.skippedUnarchived || br.skippedUnarchived.length === 0) continue;
    const baselineSet = new Set(baselineUntrackedMap[br.relPath] ?? []);
    const newUnbacked = br.skippedUnarchived.filter((rel) => !baselineSet.has(rel));
    if (newUnbacked.length > 0) {
      return failQuarantine(
        opts,
        POOL_REASON_CODES.UNARCHIVED_UNTRACKED,
        `Refusing slot restore: ${newUnbacked.length} newly added untracked file(s) were not archived to CAS; files left untouched for manual handling`,
        'INFRA_ERROR',
        { repoRelPath: br.relPath, skippedUnarchived: newUnbacked },
      );
    }
  }

  const baselineReposByRel = new Map(baseline.repos.map((r) => [r.relPath, r]));
  const restoredRepos: string[] = [];
  const keepRefs: string[] = [];
  let deletedUntrackedCount = 0;

  for (const repoMeta of backup.repos) {
    const repoDir = path.join(slotReal, repoMeta.relPath === '.' ? '' : repoMeta.relPath);
    let repoReal: string;
    try { repoReal = canonicalRealpath(repoDir); } catch {
      return failQuarantine(opts, 'slot_repo_missing', `repo path missing inside slot: ${repoDir}`);
    }
    if (!isSameOrDescendant(repoReal, slotReal)) {
      return failQuarantine(opts, 'slot_repo_outside', `repo path escapes slot: ${repoReal}`);
    }

    try {
      assertGitCommonInsideSlot(repoReal, slotReal);
    } catch (err) {
      return failQuarantine(opts, POOL_REASON_CODES.GITDIR_OUTSIDE_SLOT, err instanceof Error ? err.message : String(err), 'INFRA_ERROR');
    }

    const baselineRepo = baselineReposByRel.get(repoMeta.relPath);
    if (!baselineRepo) {
      return failQuarantine(opts, 'baseline_repo_missing', `no baseline entry for repo ${repoMeta.relPath}`);
    }

    const gitDirRaw = runGitText(repoReal, ['rev-parse', '--git-dir']);
    const gitDirReal = canonicalRealpath(path.isAbsolute(gitDirRaw) ? gitDirRaw : path.resolve(repoReal, gitDirRaw));
    const indexLockPath = path.join(gitDirReal, 'index.lock');
    if (fs.existsSync(indexLockPath)) {
      return failQuarantine(opts, 'index_lock_held', `.git/index.lock exists in ${repoReal}; refusing to touch index while lock held`);
    }

    // Create keep ref (only additive ref creation; never deletes or overwrites unrelated refs).
    const taskIdForRef = (opts.taskId ?? backup.taskId ?? 'unknown').replace(/[^A-Za-z0-9_.-]/g, '_');
    const repoIdForRef = repoMeta.repoId.replace(/[^A-Za-z0-9_.-]/g, '_');
    const keepRefName = `refs/workbench/pool-keep/${taskIdForRef}/${repoIdForRef}`;
    const currentHead = runGitText(repoReal, ['rev-parse', '--verify', 'HEAD'], { allowNonZero: true });
    if (currentHead && currentHead !== 'unborn') {
      const keepR = runGitBuffer(repoReal, ['update-ref', keepRefName, currentHead], { allowNonZero: true });
      if (keepR.exitCode === 0 && (policy === 'keep-branch' || currentHead !== baselineRepo.headSha)) {
        keepRefs.push(`${repoMeta.relPath}:${keepRefName}`);
      }
    }

    const baselineTree = baselineRepo.treeHash;
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-restore-idx-'));
    const tmpIndex = path.join(tmpDir, 'index');
    try {
      fs.chmodSync(tmpDir, 0o700);
      const tmpEnv = { GIT_INDEX_FILE: tmpIndex };
      // read-tree ONLY to temp index (formal .git/index untouched until verification passes).
      runGitBuffer(repoReal, ['read-tree', baselineTree], { env: tmpEnv });

      const lsStage = runGitBuffer(repoReal, ['ls-files', '-s', '-z'], { env: tmpEnv }).stdout.toString('utf8');
      const baselineBlobPaths = new Set<string>();
      for (const rec of lsStage.split('\0')) {
        if (!rec) continue;
        const tab = rec.indexOf('\t');
        if (tab < 0) continue;
        const p = rec.slice(tab + 1);
        if (isSafeRepoRelPath(p)) baselineBlobPaths.add(p);
      }

      // Diff against baselineTree using a temporary COPY of the real .git/index so staged-new files are seen
      // without ever touching the real .git/index during path discovery.
      const tmpDiffIndex = path.join(tmpDir, 'diff-index-copy');
      if (fs.existsSync(path.join(gitDirReal, 'index'))) {
        fs.copyFileSync(path.join(gitDirReal, 'index'), tmpDiffIndex);
      }
      const diffEnv = { GIT_INDEX_FILE: tmpDiffIndex };
      const diffSet = new Set<string>(runGitBuffer(repoReal, ['diff', '--name-only', '-z', baselineTree], { env: diffEnv, allowNonZero: true }).stdout.toString('utf8').split('\0').filter((p) => p && isSafeRepoRelPath(p)));
      const cachedSet = runGitBuffer(repoReal, ['diff', '--cached', '--name-only', '-z', baselineTree], { env: diffEnv, allowNonZero: true }).stdout.toString('utf8').split('\0').filter((p) => p && isSafeRepoRelPath(p));
      for (const p of cachedSet) diffSet.add(p);
      const pathsToRestore = [...diffSet].filter((p) => isSafeRepoRelPath(p)).sort();

      const toCheckoutFromBaseline: string[] = [];
      for (const rel of pathsToRestore) {
        if (!isSafeRepoRelPath(rel) || rel.startsWith('.ftc/')) continue;
        const full = path.join(repoReal, rel);
        if (!assertSafeParentInsideSlot(full, slotReal) && !pathExistsNoFollow(full)) {
          // Parent may not exist yet (new dir in baseline) -> verify its nearest existing ancestor is inside slot.
          let anc = path.dirname(full);
          while (anc.startsWith(slotReal) && !fs.existsSync(anc)) anc = path.dirname(anc);
          if (!isSameOrDescendant(canonicalRealpath(anc), slotReal)) {
            return failQuarantine(opts, 'restore_path_escape', `restore target escapes slot: ${full}`);
          }
        }
        if (baselineBlobPaths.has(rel)) {
          toCheckoutFromBaseline.push(rel);
        } else {
          // Path not in baseline tree -> remove only this exact added tracked path after safe lstat (no symlink follow, no dirs).
          if (pathExistsNoFollow(full)) {
            const st = fs.lstatSync(full);
            if (!st.isFile() && !st.isSymbolicLink()) {
              return failQuarantine(opts, 'unsafe_non_file_removal', `refusing to remove non-regular path during tracked restore: ${full}`);
            }
            if (!assertSafeParentInsideSlot(full, slotReal)) {
              return failQuarantine(opts, 'restore_path_escape', `parent realpath outside slot for: ${full}`);
            }
            fs.unlinkSync(full);
          }
        }
      }

      if (toCheckoutFromBaseline.length > 0) {
        // Pre-unlink symlinks on exact target paths so checkout-index never writes through a symlink target.
        for (const rel of toCheckoutFromBaseline) {
          const full = path.join(repoReal, rel);
          if (pathExistsNoFollow(full)) {
            const st = fs.lstatSync(full);
            if (st.isSymbolicLink()) {
              if (!assertSafeParentInsideSlot(full, slotReal)) {
                return failQuarantine(opts, 'restore_path_escape', `symlink parent escapes slot: ${full}`);
              }
              fs.unlinkSync(full);
            }
          }
        }
        const inputBuf = Buffer.from(toCheckoutFromBaseline.map((p) => p + '\0').join(''), 'utf8');
        runGitBuffer(repoReal, ['checkout-index', '-f', '-z', '--stdin'], { env: tmpEnv, input: inputBuf });
      }

      // Align HEAD branch ref to baseline headSha via compare-and-swap update-ref (never rewrites worktree files).
      const curHeadNow = runGitText(repoReal, ['rev-parse', '--verify', 'HEAD'], { allowNonZero: true });
      if (curHeadNow && curHeadNow !== baselineRepo.headSha && baselineRepo.headSha !== 'unborn') {
        const symRef = runGitText(repoReal, ['symbolic-ref', '--quiet', 'HEAD'], { allowNonZero: true });
        if (symRef.startsWith('refs/heads/')) {
          const ur = runGitBuffer(repoReal, ['update-ref', symRef, baselineRepo.headSha, curHeadNow], { allowNonZero: true });
          if (ur.exitCode !== 0) {
            return failQuarantine(opts, 'head_ref_changed_concurrently', `CAS update-ref failed for ${symRef}: ${ur.stderr.slice(0, 200)}`);
          }
        } else {
          runGitBuffer(repoReal, ['update-ref', '--no-deref', 'HEAD', baselineRepo.headSha], { allowNonZero: false });
        }
      }

      // Refresh temp index stat cache and verify worktree matches baseline tree before touching formal index.
      runGitBuffer(repoReal, ['update-index', '--refresh'], { env: tmpEnv, allowNonZero: true });
      const verifyDiff = runGitBuffer(repoReal, ['diff-index', '--quiet', baselineTree, '--'], { env: tmpEnv, allowNonZero: true });
      if (verifyDiff.exitCode !== 0) {
        return failQuarantine(opts, 'restore_verify_mismatch', `worktree still differs from baseline tree after restore in ${repoMeta.relPath}`);
      }

      // Re-check index.lock right before formal git read-tree (native git atomic index replacement).
      if (fs.existsSync(indexLockPath)) {
        return failQuarantine(opts, 'index_lock_held', `.git/index.lock appeared before formal index update in ${repoReal}`);
      }
      runGitBuffer(repoReal, ['read-tree', baselineTree]);

      // ③ Remove ONLY backed-up (archived=true with sha256) NEW untracked files, preserving baseline untracked & caches.
      const baselineUntrackedSet = new Set(baselineUntrackedMap[repoMeta.relPath] ?? []);
      const parentDirsToClean = new Set<string>();
      for (const u of repoMeta.untracked) {
        if (u.archived !== true || !u.sha256 || !isSafeRepoRelPath(u.relPath)) continue;
        if (baselineUntrackedSet.has(u.relPath)) continue; // pre-existing baseline untracked: keep
        const top = u.relPath.split('/')[0]!;
        if (top === '.git' || top === '.ftc') continue;
        const full = path.join(repoReal, u.relPath);
        if (!pathExistsNoFollow(full)) continue;
        const st = fs.lstatSync(full);
        if (!st.isFile() || st.isSymbolicLink()) continue;
        if (!assertSafeParentInsideSlot(full, slotReal)) continue;
        try {
          fs.unlinkSync(full);
          deletedUntrackedCount += 1;
          parentDirsToClean.add(path.dirname(full));
        } catch {
          // If unlink fails leave file and let health gate decide -> quarantine later, never force delete
        }
      }
      // Non-recursive rmdir only for directories that became empty (never removes non-empty Pods/build caches).
      const sortedDirs = [...parentDirsToClean].sort((a, b) => b.length - a.length);
      for (const d of sortedDirs) {
        if (d === slotReal || d === repoReal || !isSameOrDescendant(d, slotReal)) continue;
        const relToSlot = path.relative(slotReal, d).split(path.sep)[0] ?? '';
        if (relToSlot === '.git' || relToSlot === '.ftc') continue;
        try { fs.rmdirSync(d); } catch { /* ENOTEMPTY / ENOENT ignored */ }
      }

      restoredRepos.push(repoMeta.relPath);
    } finally {
      if (path.basename(tmpDir).startsWith('wb-restore-idx-') && path.dirname(tmpDir) === path.resolve(os.tmpdir())) {
        fs.rmSync(tmpDir, { recursive: true, force: true });
      }
    }
  }

  return {
    ok: true,
    restoredRepos,
    deletedUntrackedCount,
    keepRefs,
  };
}
