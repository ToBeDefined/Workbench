import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import type { WorkbenchDb } from '@wb/storage/db';
import { inTransaction } from '@wb/storage/tx';
import { runGit, resolveCommitSha, GitCommandError } from './git.js';
import type { GitLimiter } from './limiter.js';
import { makeWorkspaceError } from './leases.js';

export interface CreateWorktreeOptions {
  repoRoot: string;
  taskId: string;
  branchSlug: string;
  baseRef: string;
  runnerId: string;
  stateDir: string;
  db: WorkbenchDb;
  projectId?: string;
  now?: () => number;
  limiter?: GitLimiter;
}

export interface WorktreeHandle {
  id: string;
  worktreeId: string;
  taskId: string;
  repoRoot: string;
  rootPath: string;
  worktreePath: string;
  path: string;
  branch: string;
  baseSha: string;
  baseRef: string;
  status: string;
  fencingGeneration: number;
  runnerId: string;
  projectId: string;
  createdAt: number;
  updatedAt: number;
  existed: boolean;
}

export function assertValidBranchSlug(slug: string): void {
  if (typeof slug !== 'string' || slug.length === 0 || slug.length > 48) {
    throw makeWorkspaceError('INVALID_INPUT', 'invalid_branch_slug', `branchSlug must be 1..48 chars, got ${JSON.stringify(slug)}`);
  }
  if (!/^[A-Za-z0-9][A-Za-z0-9_-]*$/.test(slug) || slug.includes('..')) {
    throw makeWorkspaceError('INVALID_INPUT', 'invalid_branch_slug', `branchSlug contains illegal characters (whitelist [A-Za-z0-9_-], must start alphanumeric): ${slug}`);
  }
}

function assertSafeTaskSegment(taskId: string): void {
  if (typeof taskId !== 'string' || !/^[A-Za-z0-9._-]{1,128}$/.test(taskId) || taskId.includes('..')) {
    throw makeWorkspaceError('INVALID_INPUT', 'invalid_task_id_for_worktree', `taskId contains characters unsafe for path/ref segment: ${taskId}`);
  }
}

function isInsideDir(child: string, parent: string): boolean {
  const rel = path.relative(path.resolve(parent), path.resolve(child));
  return rel.length > 0 && rel !== '..' && !rel.startsWith('..' + path.sep) && !path.isAbsolute(rel);
}

export function computeWorktreeId(repoRoot: string, taskId: string): string {
  return 'wt_' + crypto.createHash('sha256').update(path.resolve(repoRoot) + '\0' + taskId).digest('hex').slice(0, 24);
}

function shortTaskHash(taskId: string): string {
  return crypto.createHash('sha256').update(taskId).digest('hex').slice(0, 8);
}

function readWorktreeRow(db: WorkbenchDb, id: string): Record<string, unknown> | undefined {
  return db.prepare('SELECT * FROM worktrees WHERE id = ?').get(id) as Record<string, unknown> | undefined;
}

function rowToHandle(row: Record<string, unknown>, repoRoot: string, existed: boolean): WorktreeHandle {
  const rootPath = String(row.root_path);
  return {
    id: String(row.id),
    worktreeId: String(row.id),
    taskId: String(row.owner_task_id || ''),
    repoRoot,
    rootPath,
    worktreePath: rootPath,
    path: rootPath,
    branch: String(row.branch),
    baseSha: String(row.base_sha),
    baseRef: String(row.base_sha),
    status: String(row.status),
    fencingGeneration: Number(row.fencing_generation),
    runnerId: String(row.runner_id),
    projectId: String(row.project_id),
    createdAt: Number(row.created_at),
    updatedAt: Number(row.updated_at),
    existed,
  };
}

function safeRemoveOwnWorktreeDir(worktreePath: string, stateDir: string): void {
  const resolved = path.resolve(worktreePath);
  const resolvedState = path.resolve(stateDir);
  // Only ever recursively remove directories that live inside stateDir AND have our exact wt_<hex24> basename.
  if (!isInsideDir(resolved, resolvedState) || !/^wt_[0-9a-f]{24}$/.test(path.basename(resolved))) {
    throw makeWorkspaceError('POLICY_DENIED', 'worktree_path_outside_state', `Refusing to remove non-owned worktree path: ${resolved}`);
  }
  if (fs.existsSync(resolved)) {
    fs.rmSync(resolved, { recursive: true, force: true });
  }
}

export async function createWorktree(opts: CreateWorktreeOptions): Promise<WorktreeHandle> {
  assertValidBranchSlug(opts.branchSlug);
  assertSafeTaskSegment(opts.taskId);
  if (!opts.runnerId) throw makeWorkspaceError('INVALID_INPUT', 'runner_id_required', 'runnerId is required');
  if (!opts.baseRef || opts.baseRef.startsWith('-')) throw makeWorkspaceError('INVALID_INPUT', 'invalid_base_ref', `baseRef invalid: ${opts.baseRef}`);

  const repoRoot = path.resolve(opts.repoRoot);
  const stateDir = path.resolve(opts.stateDir);
  const worktreesRoot = path.join(stateDir, 'worktrees');
  fs.mkdirSync(worktreesRoot, { recursive: true, mode: 0o700 });
  const nowFn = opts.now ?? (() => Date.now());
  const limiter = opts.limiter;
  const gitOpts = limiter ? { limiter } : {};

  const worktreeId = computeWorktreeId(repoRoot, opts.taskId);
  const worktreePath = path.join(worktreesRoot, worktreeId);
  if (!isInsideDir(worktreePath, worktreesRoot)) {
    throw makeWorkspaceError('POLICY_DENIED', 'worktree_path_outside_state', `Computed worktree path escapes stateDir: ${worktreePath}`);
  }
  const branch = `wb/${opts.branchSlug}-${shortTaskHash(opts.taskId)}`;
  const checkRef = await runGit(['check-ref-format', '--branch', branch], { cwd: repoRoot, allowNonZero: true, ...gitOpts });
  if (checkRef.exitCode !== 0) {
    throw makeWorkspaceError('INVALID_INPUT', 'invalid_branch_ref', `git check-ref-format rejected branch name ${branch}`);
  }

  const baseSha = await resolveCommitSha(repoRoot, opts.baseRef, gitOpts);
  const existingRow = readWorktreeRow(opts.db, worktreeId);

  // Idempotent return if worktree is already active/ready and exists on disk as a git worktree.
  if (existingRow && String(existingRow.status) !== 'removed' && fs.existsSync(worktreePath)) {
    const probe = await runGit(['rev-parse', '--git-dir'], { cwd: worktreePath, allowNonZero: true, ...gitOpts });
    if (probe.exitCode === 0) {
      return rowToHandle(existingRow, repoRoot, true);
    }
  }

  // Clean residual artifacts only at our own exact stateDir worktree path.
  await runGit(['worktree', 'remove', '--force', worktreePath], { cwd: repoRoot, allowNonZero: true, timeoutMs: 60_000, ...gitOpts });
  if (fs.existsSync(worktreePath)) safeRemoveOwnWorktreeDir(worktreePath, stateDir);
  await runGit(['worktree', 'prune'], { cwd: repoRoot, allowNonZero: true, ...gitOpts });

  const createdAt = Number(existingRow?.created_at ?? nowFn());
  const projectId = opts.projectId || crypto.createHash('sha256').update(repoRoot).digest('hex').slice(0, 16);

  try {
    await runGit(['worktree', 'add', '-B', branch, worktreePath, baseSha], {
      cwd: repoRoot,
      timeoutMs: 120_000,
      ...gitOpts,
    });

    const now = nowFn();
    inTransaction(opts.db, () => {
      if (existingRow) {
        opts.db.prepare('UPDATE worktrees SET project_id=?, runner_id=?, root_path=?, branch=?, base_sha=?, status=?, owner_task_id=?, fencing_generation=fencing_generation+1, updated_at=? WHERE id=?')
          .run(projectId, opts.runnerId, worktreePath, branch, baseSha, 'active', opts.taskId, now, worktreeId);
      } else {
        opts.db.prepare('INSERT INTO worktrees (id, project_id, runner_id, root_path, branch, base_sha, status, owner_task_id, fencing_generation, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?, ?, ?)')
          .run(worktreeId, projectId, opts.runnerId, worktreePath, branch, baseSha, 'active', opts.taskId, 1, createdAt, now);
      }
    });

    const row = readWorktreeRow(opts.db, worktreeId)!;
    return rowToHandle(row, repoRoot, false);
  } catch (err) {
    // Failure residual cleanup ONLY deletes the exact directory we just attempted to create.
    try {
      await runGit(['worktree', 'remove', '--force', worktreePath], { cwd: repoRoot, allowNonZero: true, ...gitOpts });
    } catch {}
    if (fs.existsSync(worktreePath)) {
      try { safeRemoveOwnWorktreeDir(worktreePath, stateDir); } catch {}
    }
    await runGit(['worktree', 'prune'], { cwd: repoRoot, allowNonZero: true, ...gitOpts });
    try {
      if (!existingRow) {
        inTransaction(opts.db, () => {
          opts.db.prepare('DELETE FROM worktrees WHERE id = ?').run(worktreeId);
        });
      } else {
        inTransaction(opts.db, () => {
          opts.db.prepare("UPDATE worktrees SET status = 'removed', updated_at = ? WHERE id = ?").run(nowFn(), worktreeId);
        });
      }
    } catch {}
    if (err instanceof GitCommandError && (err.stderr.includes('already exists') || err.stderr.includes('already checked out'))) {
      throw makeWorkspaceError('WORKTREE_BUSY', 'worktree_branch_busy', err.message, { stderr: err.stderr.slice(-400) });
    }
    throw err;
  }
}

export interface RemoveWorktreeOptions {
  db: WorkbenchDb;
  worktreeId: string;
  stateDir: string;
  repoRoot?: string;
  now?: () => number;
  deleteBranch?: boolean;
  limiter?: GitLimiter;
}

export async function removeWorktree(opts: RemoveWorktreeOptions): Promise<{ removed: boolean; worktreeId: string }> {
  const row = readWorktreeRow(opts.db, opts.worktreeId);
  if (!row) throw makeWorkspaceError('NOT_FOUND', 'worktree_not_found', `worktree ${opts.worktreeId} not found`);
  const rootPath = path.resolve(String(row.root_path));
  const stateDir = path.resolve(opts.stateDir);

  if (!isInsideDir(rootPath, stateDir) || !/^wt_[0-9a-f]{24}$/.test(path.basename(rootPath))) {
    throw makeWorkspaceError('POLICY_DENIED', 'worktree_path_outside_state', `Refusing worktree remove for path outside stateDir or unexpected layout: ${rootPath}`);
  }

  const now = opts.now ? opts.now() : Date.now();
  const gitOpts = opts.limiter ? { limiter: opts.limiter } : {};

  let mainRepoRoot = opts.repoRoot ? path.resolve(opts.repoRoot) : '';
  if (!mainRepoRoot && fs.existsSync(rootPath)) {
    const dotGit = path.join(rootPath, '.git');
    if (fs.existsSync(dotGit) && fs.statSync(dotGit).isFile()) {
      const content = fs.readFileSync(dotGit, 'utf8');
      const m = /^gitdir:\s*(.+)\s*$/m.exec(content);
      if (m) {
        const gitdirAbs = path.resolve(rootPath, m[1]!.trim());
        // gitdir points at <mainRepo>/.git/worktrees/<name> -> climb to the directory containing .git
        let cur = gitdirAbs;
        for (let i = 0; i < 4; i++) {
          if (path.basename(cur) === '.git') {
            mainRepoRoot = path.dirname(cur);
            break;
          }
          cur = path.dirname(cur);
        }
      }
    }
  }

  if (mainRepoRoot && fs.existsSync(rootPath)) {
    await runGit(['worktree', 'remove', '--force', rootPath], { cwd: mainRepoRoot, allowNonZero: true, timeoutMs: 60_000, ...gitOpts });
  }
  if (fs.existsSync(rootPath)) {
    safeRemoveOwnWorktreeDir(rootPath, stateDir);
  }
  if (mainRepoRoot) {
    await runGit(['worktree', 'prune'], { cwd: mainRepoRoot, allowNonZero: true, ...gitOpts });
  }

  inTransaction(opts.db, () => {
    opts.db.prepare("UPDATE worktrees SET status = 'removed', fencing_generation = fencing_generation + 1, updated_at = ? WHERE id = ?")
      .run(now, opts.worktreeId);
  });

  if (opts.deleteBranch && mainRepoRoot) {
    const branch = String(row.branch);
    if (branch.startsWith('wb/')) {
      await runGit(['branch', '-D', branch], { cwd: mainRepoRoot, allowNonZero: true, ...gitOpts });
    }
  }
  return { removed: true, worktreeId: opts.worktreeId };
}

export function getWorktree(db: WorkbenchDb, worktreeId: string): WorktreeHandle | undefined {
  const row = readWorktreeRow(db, worktreeId);
  if (!row) return undefined;
  return rowToHandle(row, '', false);
}
