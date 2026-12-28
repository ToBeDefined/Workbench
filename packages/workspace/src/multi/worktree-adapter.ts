import fs from 'node:fs';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import type { WorkbenchDb } from '@wb/storage/db';
import { inTransaction } from '@wb/storage/tx';
import { ProjectWorkspaceSpecSchema, type ProjectWorkspaceSpec } from '@wb/contracts/workspace';
import { runGit, resolveCommitSha } from '../git.js';
import { computeWorktreeTree } from '../tree.js';
import { getDefaultGitLimiter, type GitLimiter } from '../limiter.js';
import { makeWorkspaceError } from '../leases.js';
import {
  captureBaselineOverlay,
  applyBaselineOverlay,
  type BaselineOverlayOptions,
  type SkippedBaselineFile,
} from './baseline-overlay.js';

export interface RepoBaselineInfo {
  headSha: string | null;
  patchBytes: number;
  trackedPatchApplied: boolean;
  copiedUntrackedFiles: string[];
  skippedFiles: SkippedBaselineFile[];
  warnings: string[];
}

export interface WorkspaceSetBaselineSummary {
  capturedAt: number;
  perRepo: Record<string, RepoBaselineInfo>;
}

export interface WorkspaceSetRepoEntry {
  id: string;
  repoId: string;
  relPath: string;
  originalRoot: string;
  isolatedDir: string;
  mode: string;
  baseSha: string;
  branchName: string | null;
  baselineTreeHash: string;
  currentTreeHash: string | null;
  hasChanges: boolean;
}

export interface WorkspaceSetHandle {
  id: string;
  workspaceSetId: string;
  taskId: string;
  runnerId: string;
  rootDir: string;
  topology: string;
  isolationPolicy: string;
  projectKey: string;
  baseline: WorkspaceSetBaselineSummary;
  repos: WorkspaceSetRepoEntry[];
  createdAt: number;
  releasedAt: number | null;
}

export interface CreateMultiWorktreeOptions {
  spec: ProjectWorkspaceSpec;
  taskId: string;
  runnerId: string;
  baseRefs?: Record<string, string>;
  stateDir: string;
  db: WorkbenchDb;
  now?: () => number;
  limiter?: GitLimiter;
  maxConcurrentWorktrees?: number;
  baselineOverlay?: BaselineOverlayOptions;
}

export interface ReleaseMultiWorktreeOptions {
  db: WorkbenchDb;
  workspaceSetId: string;
  stateDir: string;
  removeWorktrees?: boolean;
  now?: () => number;
  limiter?: GitLimiter;
}

function isInsideDir(child: string, parent: string): boolean {
  const rel = path.relative(path.resolve(parent), path.resolve(child));
  return rel.length > 0 && rel !== '..' && !rel.startsWith('..' + path.sep) && !path.isAbsolute(rel);
}

function safeSegment(s: string): string {
  return s.replace(/[^A-Za-z0-9._-]/g, '_').slice(0, 64) || 'task';
}

async function mapPool<T, R>(items: readonly T[], concurrency: number, worker: (item: T, index: number) => Promise<R>): Promise<R[]> {
  const results: R[] = [];
  const workers: Promise<void>[] = [];
  let nextIdx = 0;
  let firstError: unknown;
  let hasError = false;

  const workerLoop = async () => {
    for (;;) {
      if (hasError) return;
      const i = nextIdx++;
      if (i >= items.length) return;
      try {
        results[i] = await worker(items[i]!, i);
      } catch (err) {
        if (!hasError) {
          hasError = true;
          firstError = err;
        }
        return;
      }
    }
  };

  for (let w = 0; w < Math.max(1, Math.min(concurrency, items.length)); w++) workers.push(workerLoop());
  await Promise.allSettled(workers);
  if (hasError) throw firstError;
  return results;
}

function emptyBaselineSummary(): WorkspaceSetBaselineSummary {
  return { capturedAt: 0, perRepo: {} };
}

export function loadWorkspaceSetHandle(db: WorkbenchDb, workspaceSetId: string): WorkspaceSetHandle {
  const setRow = db.prepare('SELECT * FROM workspace_sets WHERE id = ?').get(workspaceSetId) as
    | { id: string; task_id: string; runner_id: string; root_dir: string; topology: string; isolation_policy: string; project_key: string; baseline_json: string; created_at: number; released_at: number | null }
    | undefined;
  if (!setRow) throw makeWorkspaceError('NOT_FOUND', 'workspace_set_not_found', `workspace_sets row ${workspaceSetId} not found`);
  const repoRows = db.prepare('SELECT * FROM workspace_set_repos WHERE workspace_set_id = ? ORDER BY rel_path ASC').all(workspaceSetId) as Array<{
    id: string; repo_id: string; rel_path: string; original_root: string; isolated_dir: string; mode: string;
    base_sha: string; branch_name: string | null; baseline_tree_hash: string; current_tree_hash: string | null; has_changes: number;
  }>;

  let baseline: WorkspaceSetBaselineSummary = emptyBaselineSummary();
  try {
    baseline = JSON.parse(setRow.baseline_json) as WorkspaceSetBaselineSummary;
  } catch {
    baseline = emptyBaselineSummary();
  }

  return {
    id: setRow.id,
    workspaceSetId: setRow.id,
    taskId: setRow.task_id,
    runnerId: setRow.runner_id,
    rootDir: setRow.root_dir,
    topology: setRow.topology,
    isolationPolicy: setRow.isolation_policy,
    projectKey: setRow.project_key,
    baseline,
    repos: repoRows.map((r) => ({
      id: r.id,
      repoId: r.repo_id,
      relPath: r.rel_path,
      originalRoot: r.original_root,
      isolatedDir: r.isolated_dir,
      mode: r.mode,
      baseSha: r.base_sha,
      branchName: r.branch_name,
      baselineTreeHash: r.baseline_tree_hash,
      currentTreeHash: r.current_tree_hash,
      hasChanges: r.has_changes === 1,
    })),
    createdAt: setRow.created_at,
    releasedAt: setRow.released_at,
  };
}

export async function createMultiWorktreeSet(input: CreateMultiWorktreeOptions): Promise<WorkspaceSetHandle> {
  const spec = ProjectWorkspaceSpecSchema.parse(input.spec);
  if (!input.taskId || !input.runnerId) {
    throw makeWorkspaceError('INVALID_INPUT', 'workspace_set_identity_required', 'taskId and runnerId are required');
  }
  const stateDir = path.resolve(input.stateDir);
  const limiter = input.limiter ?? getDefaultGitLimiter();
  const nowFn = input.now ?? (() => Date.now());
  const wsSetId = `ws_${randomUUID()}`;
  const wsRoot = path.join(stateDir, 'ws', `${safeSegment(input.taskId)}-${wsSetId}`);

  if (fs.existsSync(wsRoot)) {
    throw makeWorkspaceError('WORKTREE_BUSY', 'workspace_root_already_exists', `Computed fresh workspace root already exists: ${wsRoot}`);
  }

  const reposSorted = [...spec.repos].sort((a, b) => (a.relPath < b.relPath ? -1 : a.relPath > b.relPath ? 1 : 0));
  const maxConcurrency = Math.max(1, Math.min(8, input.maxConcurrentWorktrees ?? 3));

  interface CreatedItem {
    repoId: string;
    relPath: string;
    originalRoot: string;
    isolatedDir: string;
    baseSha: string;
    baselineTreeHash: string;
    baselineSummary: RepoBaselineInfo;
  }

  try {
    fs.mkdirSync(wsRoot, { recursive: true, mode: 0o700 });

    const created = await mapPool(reposSorted, maxConcurrency, async (repo): Promise<CreatedItem> => {
      const originalRoot = path.resolve(repo.originalRoot);
      const isolatedDir = path.resolve(wsRoot, repo.relPath);
      if (!isInsideDir(isolatedDir, wsRoot)) {
        throw makeWorkspaceError('POLICY_DENIED', 'isolated_dir_escape', `relPath escapes workspace root: ${repo.relPath}`);
      }
      if (!fs.existsSync(originalRoot)) {
        throw makeWorkspaceError('INVALID_INPUT', 'original_repo_missing', `Original repo path missing: ${originalRoot}`);
      }
      const gitCheck = await runGit(['rev-parse', '--git-common-dir'], { cwd: originalRoot, allowNonZero: true, limiter });
      if (gitCheck.exitCode !== 0) {
        throw makeWorkspaceError('INVALID_INPUT', 'original_root_not_git', `Original repo path is not a git repository: ${originalRoot}`);
      }

      const baseRefName = input.baseRefs?.[repo.id] ?? 'HEAD';
      const baseSha = await resolveCommitSha(originalRoot, baseRefName, { limiter });

      await runGit(['worktree', 'add', '--detach', isolatedDir, baseSha], {
        cwd: originalRoot,
        timeoutMs: 120_000,
        limiter,
        priority: 'high',
      });

      let baselineSummary: RepoBaselineInfo = {
        headSha: baseSha,
        patchBytes: 0,
        trackedPatchApplied: false,
        copiedUntrackedFiles: [],
        skippedFiles: [],
        warnings: [],
      };
      if (spec.includeBaselineChanges) {
        const captured = await captureBaselineOverlay(originalRoot, {
          ...(input.baselineOverlay),
          limiter,
        });
        const applied = await applyBaselineOverlay(isolatedDir, captured, { limiter });
        baselineSummary = {
          headSha: captured.headSha,
          patchBytes: applied.patchBytes,
          trackedPatchApplied: applied.trackedPatchApplied,
          copiedUntrackedFiles: applied.copiedUntrackedFiles,
          skippedFiles: applied.skippedFiles,
          warnings: applied.warnings,
        };
      }

      const tree = await computeWorktreeTree(isolatedDir, { limiter, priority: 'normal' });
      return {
        repoId: repo.id,
        relPath: repo.relPath,
        originalRoot,
        isolatedDir,
        baseSha,
        baselineTreeHash: tree.treeHash,
        baselineSummary,
      };
    });

    created.sort((a, b) => (a.relPath < b.relPath ? -1 : a.relPath > b.relPath ? 1 : 0));
    const now = nowFn();
    const baselinePayload: WorkspaceSetBaselineSummary = {
      capturedAt: now,
      perRepo: Object.fromEntries(created.map((c) => [c.repoId, c.baselineSummary])),
    };

    inTransaction(input.db, () => {
      input.db.prepare(`INSERT INTO workspace_sets
        (id, task_id, runner_id, root_dir, topology, isolation_policy, project_key, state, baseline_json, created_at, updated_at, released_at)
        VALUES (?,?,?,?,?,?,?,?,?,?,?,NULL)`)
        .run(wsSetId, input.taskId, input.runnerId, wsRoot, spec.topology, spec.isolationPolicy, spec.projectKey, 'active', JSON.stringify(baselinePayload), now, now);

      for (const item of created) {
        input.db.prepare(`INSERT INTO workspace_set_repos
          (id, workspace_set_id, repo_id, rel_path, original_root, isolated_dir, mode, base_sha, branch_name, baseline_tree_hash, current_tree_hash, has_changes, created_at, updated_at)
          VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)`)
          .run(
            'wsr_' + randomUUID(),
            wsSetId,
            item.repoId,
            item.relPath,
            item.originalRoot,
            item.isolatedDir,
            'worktree',
            item.baseSha,
            null, // detached HEAD initially — never occupies a user branch name
            item.baselineTreeHash,
            item.baselineTreeHash,
            0,
            now,
            now,
          );
      }
    });

    return loadWorkspaceSetHandle(input.db, wsSetId);
  } catch (err) {
    // Cleanup ONLY our own freshly created workspace set directories and any registered worktrees pointing inside them.
    for (const repo of reposSorted) {
      const isolatedDir = path.resolve(wsRoot, repo.relPath);
      if (isInsideDir(isolatedDir, wsRoot) && fs.existsSync(isolatedDir)) {
        try {
          await runGit(['worktree', 'remove', '--force', isolatedDir], {
            cwd: path.resolve(repo.originalRoot),
            allowNonZero: true,
            timeoutMs: 60_000,
            limiter,
          });
        } catch {}
      }
      try {
        if (isInsideDir(isolatedDir, wsRoot)) await runGit(['worktree', 'prune'], { cwd: path.resolve(repo.originalRoot), allowNonZero: true, limiter });
      } catch {}
    }
    try {
      const stateResolved = path.resolve(stateDir);
      const wsParent = path.join(stateResolved, 'ws');
      if (path.dirname(wsRoot) === wsParent && path.basename(wsRoot).startsWith(`${safeSegment(input.taskId)}-ws_`) && fs.existsSync(wsRoot)) {
        fs.rmSync(wsRoot, { recursive: true, force: true });
        try { fs.rmdirSync(wsParent); } catch {}
      }
    } catch {}
    try {
      inTransaction(input.db, () => {
        input.db.prepare('DELETE FROM workspace_set_repos WHERE workspace_set_id = ?').run(wsSetId);
        input.db.prepare('DELETE FROM workspace_sets WHERE id = ?').run(wsSetId);
      });
    } catch {}
    throw err;
  }
}

export async function releaseMultiWorktreeSet(input: ReleaseMultiWorktreeOptions): Promise<{ released: boolean; workspaceSetId: string; removedDirs: string[] }> {
  const setRow = input.db.prepare('SELECT id, root_dir, released_at FROM workspace_sets WHERE id = ?').get(input.workspaceSetId) as
    | { id: string; root_dir: string; released_at: number | null }
    | undefined;
  if (!setRow) throw makeWorkspaceError('NOT_FOUND', 'workspace_set_not_found', `workspace_sets row ${input.workspaceSetId} not found`);

  const stateDir = path.resolve(input.stateDir);
  const wsRoot = path.resolve(setRow.root_dir);
  const repoRows = input.db.prepare('SELECT repo_id, rel_path, original_root, isolated_dir FROM workspace_set_repos WHERE workspace_set_id = ? ORDER BY rel_path ASC')
    .all(input.workspaceSetId) as Array<{ repo_id: string; rel_path: string; original_root: string; isolated_dir: string }>;

  // Validate ALL paths before touching any filesystem state (fail closed, zero partial deletes).
  for (const r of repoRows) {
    const iso = path.resolve(r.isolated_dir);
    const expectedIso = path.resolve(wsRoot, r.rel_path);
    if (
      iso !== expectedIso ||
      !isInsideDir(iso, wsRoot) ||
      !isInsideDir(iso, stateDir) ||
      path.resolve(r.original_root) === iso
    ) {
      throw makeWorkspaceError('POLICY_DENIED', 'workspace_set_isolated_dir_mismatch', `Refusing release: DB isolated_dir ${iso} fails stateDir/layout ownership checks (expected ${expectedIso} under ${wsRoot})`);
    }
  }

  const limiter = input.limiter ?? getDefaultGitLimiter();
  const removedDirs: string[] = [];
  if (input.removeWorktrees !== false) {
    for (const r of repoRows) {
      const iso = path.resolve(r.isolated_dir);
      await runGit(['worktree', 'remove', '--force', iso], {
        cwd: r.original_root,
        allowNonZero: true,
        timeoutMs: 60_000,
        limiter,
      });
      if (fs.existsSync(iso)) {
        // Already verified iso === wsRoot/rel_path and strictly inside stateDir above
        fs.rmSync(iso, { recursive: true, force: true });
      }
      await runGit(['worktree', 'prune'], { cwd: r.original_root, allowNonZero: true, limiter });
      removedDirs.push(iso);
    }

    // Prune empty parent directories strictly inside wsRoot, then wsRoot itself if empty (never recursive outside).
    const dirsToRmdir = [...repoRows]
      .map((r) => path.dirname(path.resolve(r.isolated_dir)))
      .sort((a, b) => b.length - a.length);
    for (const dir of dirsToRmdir) {
      let cur = dir;
      while (isInsideDir(cur, wsRoot)) {
        try { fs.rmdirSync(cur); } catch { break; }
        cur = path.dirname(cur);
      }
    }
    try { fs.rmdirSync(wsRoot); } catch {}
    try { fs.rmdirSync(path.dirname(wsRoot)); } catch {}
  }

  const now = input.now ? input.now() : Date.now();
  inTransaction(input.db, () => {
    input.db.prepare("UPDATE workspace_sets SET state = 'released', released_at = COALESCE(released_at, ?), updated_at = ? WHERE id = ?")
      .run(now, now, input.workspaceSetId);
  });

  return { released: true, workspaceSetId: input.workspaceSetId, removedDirs };
}

export class MultiWorktreeAdapter {
  private readonly defaults: Partial<CreateMultiWorktreeOptions & ReleaseMultiWorktreeOptions>;

  constructor(defaults: Partial<CreateMultiWorktreeOptions & ReleaseMultiWorktreeOptions> = {}) {
    this.defaults = defaults;
  }

  async create(input: CreateMultiWorktreeOptions): Promise<WorkspaceSetHandle> {
    return createMultiWorktreeSet({ ...this.defaults, ...input });
  }

  static async create(input: CreateMultiWorktreeOptions): Promise<WorkspaceSetHandle> {
    return createMultiWorktreeSet(input);
  }

  async release(input: ReleaseMultiWorktreeOptions) {
    return releaseMultiWorktreeSet({ ...this.defaults, ...input });
  }

  static async release(input: ReleaseMultiWorktreeOptions) {
    return releaseMultiWorktreeSet(input);
  }
}
