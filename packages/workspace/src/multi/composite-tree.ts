import crypto from 'node:crypto';
import type { WorkbenchDb } from '@wb/storage/db';
import { inTransaction } from '@wb/storage/tx';
import { WorkspaceSnapshotSchema, formatCompositeInput, type WorkspaceSnapshot } from '@wb/contracts/workspace';
import { computeTreeHash } from '../tree.js';
import type { GitLimiter } from '../limiter.js';
import type { WorkspaceSetHandle } from './worktree-adapter.js';

export function computeCompositeTreeHash(perRepo: Record<string, string>): string {
  return crypto.createHash('sha256').update(formatCompositeInput(perRepo), 'utf8').digest('hex');
}

export interface ComputeWorkspaceSnapshotOptions {
  db?: WorkbenchDb;
  limiter?: GitLimiter;
  now?: () => number;
}

/**
 * Computes fresh per-repo treeHash for every isolated repo in a workspace set (using temporary GIT_INDEX_FILE
 * so neither original nor worktree real .git/index is modified) and compositeHash = sha256(formatCompositeInput(perRepo))
 * in multi mode (order-independent), or the single repo's treeHash in single mode.
 */
export async function computeWorkspaceSnapshot(
  ws: WorkspaceSetHandle,
  options: ComputeWorkspaceSnapshotOptions = {},
): Promise<WorkspaceSnapshot> {
  const perRepo: Record<string, string> = {};
  const perRepoList: Array<{ repoId: string; treeHash: string; baselineTreeHash: string }> = [];

  for (const repo of ws.repos) {
    const treeHash = await computeTreeHash(repo.isolatedDir, {
      priority: 'normal',
      ...(options.limiter ? { limiter: options.limiter } : {}),
    });
    perRepo[repo.repoId] = treeHash;
    perRepoList.push({ repoId: repo.repoId, treeHash, baselineTreeHash: repo.baselineTreeHash });
  }

  const isSingle = ws.topology === 'single-git' || ws.repos.length === 1;
  const snapshot: WorkspaceSnapshot = isSingle
    ? { kind: 'single', treeHash: perRepo[ws.repos[0]!.repoId] ?? '', perRepo }
    : { kind: 'multi', compositeHash: computeCompositeTreeHash(perRepo), perRepo };

  const parsed = WorkspaceSnapshotSchema.parse(snapshot);

  const db = options.db;
  if (db) {
    const now = options.now ? options.now() : Date.now();
    inTransaction(db, () => {
      for (const item of perRepoList) {
        db.prepare('UPDATE workspace_set_repos SET current_tree_hash = ?, has_changes = ?, updated_at = ? WHERE workspace_set_id = ? AND repo_id = ?')
          .run(item.treeHash, item.treeHash !== item.baselineTreeHash ? 1 : 0, now, ws.id, item.repoId);
      }
      db.prepare('UPDATE workspace_sets SET updated_at = ? WHERE id = ?').run(now, ws.id);
    });
  }

  return parsed;
}
