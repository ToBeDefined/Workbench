import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { TreeHashResultSchema, type TreeHasher, type TreeHashResult } from './types.js';

const execFileAsync = promisify(execFile);

function gitEnv(tmpIndexPath: string): NodeJS.ProcessEnv {
  return {
    PATH: process.env.PATH || '/usr/bin:/bin',
    HOME: process.env.HOME || os.homedir(),
    LANG: 'C',
    LC_ALL: 'C',
    GIT_TERMINAL_PROMPT: '0',
    GIT_INDEX_FILE: tmpIndexPath,
    GIT_CONFIG_NOSYSTEM: '1',
  };
}

async function runGit(worktree: string, args: string[], env: NodeJS.ProcessEnv): Promise<string> {
  const { stdout } = await execFileAsync('git', ['-c', 'core.hooksPath=/dev/null', '-c', 'protocol.ext.allow=never', ...args], {
    cwd: worktree,
    env,
    timeout: 60_000,
    maxBuffer: 64 * 1024 * 1024,
  });
  return stdout;
}

export async function computeTreeHash(worktree: string): Promise<TreeHashResult> {
  const absWorktree = path.resolve(worktree);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-tree-index-'));
  try {
    fs.chmodSync(tmpDir, 0o700);
    const tmpIndex = path.join(tmpDir, 'index');
    const env = gitEnv(tmpIndex);

    try {
      await runGit(absWorktree, ['read-tree', 'HEAD'], env);
    } catch {
      // Unborn branch with no HEAD yet -> start from empty tree
      await runGit(absWorktree, ['read-tree', '--empty'], env);
    }

    await runGit(absWorktree, ['add', '-A', '--', '.'], env);
    const treeOut = (await runGit(absWorktree, ['write-tree'], env)).trim();
    const lsFilesOut = await runGit(absWorktree, ['ls-files', '--cached', '-z'], env);
    const fileCount = lsFilesOut.length === 0 ? 0 : lsFilesOut.split('\0').filter((x) => x.length > 0).length;

    return TreeHashResultSchema.parse({ treeOid: treeOut, fileCount });
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

export class TsTreeHasher implements TreeHasher {
  computeTreeHash(worktree: string): Promise<TreeHashResult> {
    return computeTreeHash(worktree);
  }
}

export function createTsTreeHasher(): TreeHasher {
  return new TsTreeHasher();
}
