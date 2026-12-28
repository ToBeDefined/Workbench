import crypto from 'node:crypto';
import type { WorkbenchDb } from '@wb/storage/db';
import { inTransaction } from '@wb/storage/tx';
import { runGit } from './git.js';
import type { GitLimiter } from './limiter.js';
import { computeWorktreeTree } from './tree.js';
import { makeWorkspaceError } from './leases.js';

export const ZERO_GIT_OID = '0000000000000000000000000000000000000000';
export const CHECKPOINT_REF_PREFIX = 'refs/workbench/checkpoints/';

export interface CreateCheckpointOptions {
  db: WorkbenchDb;
  worktreeId: string;
  taskId?: string;
  message?: string;
  now?: () => number;
  limiter?: GitLimiter;
  maxCasRetries?: number;
}

export interface CheckpointRecord {
  id: string;
  checkpointId: string;
  worktreeId: string;
  treeHash: string;
  treeOid: string;
  commitOid: string;
  refName: string;
  parentId: string | null;
  createdAt: number;
  fileCount: number;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function checkpointRefName(taskId: string): string {
  const ref = `${CHECKPOINT_REF_PREFIX}${taskId}`;
  if (!ref.startsWith(CHECKPOINT_REF_PREFIX) || ref.includes('..') || [' ', '\t', '\n', '~', '^', ':', '?', '*', '\\', '['].some((ch) => ref.includes(ch))) {
    throw makeWorkspaceError('INVALID_INPUT', 'invalid_checkpoint_ref_task_id', `taskId cannot form a safe checkpoint ref: ${taskId}`);
  }
  return ref;
}

async function readRefSha(cwd: string, refName: string, limiter?: GitLimiter): Promise<string> {
  const r = await runGit(['rev-parse', '--verify', '--quiet', refName], {
    cwd,
    allowNonZero: true,
    priority: 'high',
    ...(limiter ? { limiter } : {}),
  });
  if (r.exitCode !== 0) return ZERO_GIT_OID;
  const sha = r.stdout.trim();
  return /^[0-9a-f]{40}$/.test(sha) ? sha : ZERO_GIT_OID;
}

/**
 * Creates a content-addressed checkpoint commit from the worktree treeHash and CAS-advances the SINGLE
 * per-task chain-head ref `refs/workbench/checkpoints/<taskId>` via `git update-ref <ref> <new> <expectedOld>`
 * (all-zero old OID for the first checkpoint). History is linked via git commit parent chain, never by
 * creating per-checkpoint refs. CAS conflicts re-read the latest head and retry without blind overwrite.
 */
export async function createCheckpoint(opts: CreateCheckpointOptions): Promise<CheckpointRecord> {
  const row = opts.db.prepare('SELECT * FROM worktrees WHERE id = ?').get(opts.worktreeId) as
    | { id: string; root_path: string; owner_task_id: string | null; branch: string }
    | undefined;
  if (!row) throw makeWorkspaceError('NOT_FOUND', 'worktree_not_found', `worktrees row ${opts.worktreeId} not found`);
  const taskId = opts.taskId ?? row.owner_task_id;
  if (!taskId) throw makeWorkspaceError('INVALID_INPUT', 'checkpoint_task_id_required', 'taskId required to compute checkpoint ref');
  const refName = checkpointRefName(taskId);
  const worktreePath = row.root_path;
  const limiter = opts.limiter;
  const nowFn = opts.now ?? (() => Date.now());
  const maxRetries = opts.maxCasRetries ?? 8;

  const tree = await computeWorktreeTree(worktreePath, {
    priority: 'high',
    ...(limiter ? { limiter } : {}),
  });

  let lastStderr = '';
  for (let attempt = 0; attempt < maxRetries; attempt++) {
    const expectedOld = await readRefSha(worktreePath, refName, limiter);
    const ckptId = 'ckpt_' + crypto.randomUUID();
    const parentSha = expectedOld !== ZERO_GIT_OID ? expectedOld : undefined;
    const msg = (opts.message || `Workbench checkpoint ${ckptId}`) + `\n\nCheckpoint-Id: ${ckptId}\n`;

    const commitArgs = ['commit-tree', tree.treeHash];
    if (parentSha) commitArgs.push('-p', parentSha);
    const commitRes = await runGit(commitArgs, {
      cwd: worktreePath,
      stdin: msg,
      priority: 'high',
      env: {
        GIT_AUTHOR_NAME: 'Workbench Checkpoint',
        GIT_AUTHOR_EMAIL: 'checkpoint@workbench.local',
        GIT_COMMITTER_NAME: 'Workbench Checkpoint',
        GIT_COMMITTER_EMAIL: 'checkpoint@workbench.local',
      },
      ...(limiter ? { limiter } : {}),
    });
    const newCommit = commitRes.stdout.trim();
    if (!/^[0-9a-f]{40}$/.test(newCommit)) {
      throw makeWorkspaceError('INTERNAL_ERROR', 'commit_tree_invalid_sha', `git commit-tree returned invalid sha: ${commitRes.stdout}`);
    }

    // CAS atomic ref update: fails cleanly if another writer advanced the ref since we read expectedOld.
    const cas = await runGit(['update-ref', refName, newCommit, expectedOld], {
      cwd: worktreePath,
      allowNonZero: true,
      priority: 'high',
      ...(limiter ? { limiter } : {}),
    });
    if (cas.exitCode === 0) {
      const now = nowFn();
      const createdAt = now;
      let parentId: string | null = null;
      inTransaction(opts.db, () => {
        if (parentSha) {
          const pRow = opts.db.prepare('SELECT id FROM checkpoints WHERE worktree_id = ? AND commit_oid = ? ORDER BY created_at DESC, rowid DESC LIMIT 1')
            .get(opts.worktreeId, parentSha) as { id: string } | undefined;
          if (pRow) parentId = pRow.id;
        }
        if (!parentId) {
          const latest = opts.db.prepare('SELECT id FROM checkpoints WHERE worktree_id = ? ORDER BY created_at DESC, rowid DESC LIMIT 1')
            .get(opts.worktreeId) as { id: string } | undefined;
          parentId = latest?.id ?? null;
        }
        opts.db.prepare('INSERT INTO checkpoints (id, worktree_id, tree_oid, commit_oid, ref_name, parent_id, meta_json, created_at) VALUES (?,?,?,?,?,?,?,?)')
          .run(ckptId, opts.worktreeId, tree.treeHash, newCommit, refName, parentId, JSON.stringify({ fileCount: tree.fileCount, branch: row.branch }), createdAt);
      });

      return {
        id: ckptId,
        checkpointId: ckptId,
        worktreeId: opts.worktreeId,
        treeHash: tree.treeHash,
        treeOid: tree.treeHash,
        commitOid: newCommit,
        refName,
        parentId,
        createdAt,
        fileCount: tree.fileCount,
      };
    }

    lastStderr = cas.stderr;
    await sleep(5 + attempt * 7);
  }

  throw makeWorkspaceError('WORKTREE_BUSY', 'checkpoint_cas_contention', `Checkpoint ref CAS failed after ${maxRetries} retries on ${refName}: ${lastStderr}`);
}

export async function getCheckpointHeadSha(worktreePath: string, taskId: string, limiter?: GitLimiter): Promise<string | null> {
  const sha = await readRefSha(worktreePath, checkpointRefName(taskId), limiter);
  return sha === ZERO_GIT_OID ? null : sha;
}

export function listCheckpoints(db: WorkbenchDb, worktreeId: string): Array<{ id: string; treeOid: string; commitOid: string | null; parentId: string | null; refName: string | null; createdAt: number }> {
  const rows = db.prepare('SELECT id, tree_oid, commit_oid, parent_id, ref_name, created_at FROM checkpoints WHERE worktree_id = ? ORDER BY created_at ASC, rowid ASC')
    .all(worktreeId) as Array<{ id: string; tree_oid: string; commit_oid: string | null; parent_id: string | null; ref_name: string | null; created_at: number }>;
  return rows.map((r) => ({ id: r.id, treeOid: r.tree_oid, commitOid: r.commit_oid, parentId: r.parent_id, refName: r.ref_name, createdAt: r.created_at }));
}

/** Deletes ONLY a task's checkpoint chain-head ref (refs/workbench/checkpoints/...); refuses all other refs. */
export async function deleteCheckpointChainRef(repoRoot: string, taskId: string, limiter?: GitLimiter): Promise<void> {
  const ref = checkpointRefName(taskId);
  if (!ref.startsWith(CHECKPOINT_REF_PREFIX)) {
    throw makeWorkspaceError('POLICY_DENIED', 'ref_outside_checkpoint_namespace', `Refusing to delete ref outside ${CHECKPOINT_REF_PREFIX}: ${ref}`);
  }
  await runGit(['update-ref', '-d', ref], {
    cwd: repoRoot,
    allowNonZero: true,
    priority: 'normal',
    ...(limiter ? { limiter } : {}),
  });
}
