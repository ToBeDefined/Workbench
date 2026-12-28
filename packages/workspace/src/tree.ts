import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { runGit } from './git.js';
import type { GitLimiter } from './limiter.js';

export interface WorktreeTreeResult {
  treeHash: string;
  treeOid: string;
  fileCount: number;
}

export interface ComputeTreeOptions {
  limiter?: GitLimiter;
  priority?: 'high' | 'normal' | 'background';
  timeoutMs?: number;
}

/**
 * Computes a worktree's content-addressed git tree OID including untracked (non-ignored) files and
 * staged/unstaged changes, using an isolated temporary GIT_INDEX_FILE outside .git so the user's real
 * index bytes and mtime never change. Removes temp index dir in finally.
 */
export async function computeWorktreeTree(worktreePath: string, options: ComputeTreeOptions = {}): Promise<WorktreeTreeResult> {
  const absWorktree = path.resolve(worktreePath);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-wsm-index-'));
  const tmpIndex = path.join(tmpDir, 'index');
  try {
    fs.chmodSync(tmpDir, 0o700);
    const env: Record<string, string> = { GIT_INDEX_FILE: tmpIndex };
    const baseOpts = {
      cwd: absWorktree,
      env,
      ...(options.limiter ? { limiter: options.limiter } : {}),
      priority: options.priority ?? ('normal' as const),
      ...(options.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
    };

    const readHead = await runGit(['read-tree', 'HEAD'], { ...baseOpts, allowNonZero: true });
    if (readHead.exitCode !== 0) {
      await runGit(['read-tree', '--empty'], baseOpts);
    }
    await runGit(['add', '-A', '--', '.'], baseOpts);
    const writeOut = await runGit(['write-tree'], baseOpts);
    const treeHash = writeOut.stdout.trim();
    if (!/^[0-9a-f]{40}$/i.test(treeHash)) {
      throw new Error(`git write-tree returned unexpected tree hash: ${treeHash}`);
    }
    const lsOut = await runGit(['ls-files', '--cached', '-z'], baseOpts);
    const fileCount = lsOut.stdout.length === 0 ? 0 : lsOut.stdout.split('\0').filter((s) => s.length > 0).length;
    return { treeHash, treeOid: treeHash, fileCount };
  } finally {
    // Only ever delete the exact mkdtemp directory we created under os.tmpdir() with our prefix.
    if (path.basename(tmpDir).startsWith('wb-wsm-index-') && path.dirname(tmpDir) === path.resolve(os.tmpdir())) {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  }
}

export async function computeTreeHash(worktreePath: string, options: ComputeTreeOptions = {}): Promise<string> {
  const r = await computeWorktreeTree(worktreePath, options);
  return r.treeHash;
}

export const computeWorktreeTreeHash = computeTreeHash;
