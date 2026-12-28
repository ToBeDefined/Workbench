import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { randomUUID, createHash } from 'node:crypto';
import type { ArtifactStore } from '@wb/artifacts/cas';

export interface GitRunResult {
  exitCode: number;
  stdout: string;
  stderr: string;
}

export interface WorkspaceManagerCoherencePort {
  createWorktree?(args: { sourceWorktree: string; treeHash: string; branch?: string; targetWorktree?: string }): Promise<{ path: string; branch?: string }>;
  syncWorktree?(args: { targetWorktree: string; treeHash: string; checkpointSha?: string }): Promise<void>;
}

export interface VerifyOrAlignWorkspaceInput {
  sourceWorktree: string;
  targetWorktree?: string;
  expectedTreeHash: string;
  mode: 'in_place' | 'clone_worktree' | 'bundle_sync';
  align?: boolean;
  checkpointSha?: string;
  branch?: string;
  throwOnMismatch?: boolean;
  computeTreeHash?: (worktreePath: string) => Promise<string>;
  workspacePort?: WorkspaceManagerCoherencePort;
  artifactStore?: Pick<ArtifactStore, 'putStream' | 'readSlice'>;
}

export interface VerifyOrAlignWorkspaceResult {
  treeHash: string;
  diffSummaryArtifactId: string;
  matches: boolean;
  status: 'aligned' | 'mismatch_reported' | 'aligned_after_sync';
  diffSummary: string;
  sourceTreeHash: string;
  targetWorktree: string;
}

export class WorkspaceCoherenceError extends Error {
  readonly code: 'WORKSPACE_STATE_MISMATCH' | 'INVALID_INPUT' | 'GIT_ERROR';
  readonly details: Record<string, unknown>;
  constructor(code: WorkspaceCoherenceError['code'], message: string, details: Record<string, unknown> = {}) {
    super(message);
    this.name = 'WorkspaceCoherenceError';
    this.code = code;
    this.details = details;
  }
}

function runGit(cwd: string, args: string[], opts: { env?: Record<string, string>; stdin?: string; timeoutMs?: number } = {}): Promise<GitRunResult> {
  return new Promise((resolve, reject) => {
    const child = spawn('git', args, {
      cwd,
      env: { ...process.env, ...opts.env },
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    let settled = false;
    const timer = setTimeout(() => {
      if (!settled) {
        child.kill('SIGKILL');
        settled = true;
        reject(new WorkspaceCoherenceError('GIT_ERROR', `git ${args[0] ?? ''} timed out after ${opts.timeoutMs ?? 30_000}ms`));
      }
    }, opts.timeoutMs ?? 30_000);
    timer.unref?.();

    child.stdout.on('data', (d: Buffer) => { stdout += d.toString('utf8'); });
    child.stderr.on('data', (d: Buffer) => { stderr += d.toString('utf8'); });
    child.on('error', (err) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      reject(new WorkspaceCoherenceError('GIT_ERROR', `failed to spawn git: ${err.message}`));
    });
    child.on('close', (code) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve({ exitCode: code ?? 1, stdout, stderr });
    });
    if (opts.stdin !== undefined) child.stdin.end(opts.stdin, 'utf8');
    else child.stdin.end();
  });
}

/**
 * Computes worktree content tree hash (git tree OID over HEAD + staged/unstaged/untracked non-ignored files),
 * using an isolated temporary GIT_INDEX_FILE outside .git so the real index and mtimes are untouched.
 * Compatible with @wb/workspace computeTreeHash.
 */
export async function computeWorktreeTreeHashForContext(worktreePath: string): Promise<string> {
  const abs = path.resolve(worktreePath);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-ctx-index-'));
  const tmpIndex = path.join(tmpDir, 'index');
  try {
    fs.chmodSync(tmpDir, 0o700);
    const env = { GIT_INDEX_FILE: tmpIndex };
    const readHead = await runGit(abs, ['read-tree', 'HEAD'], { env });
    if (readHead.exitCode !== 0) {
      await runGit(abs, ['read-tree', '--empty'], { env });
    }
    const add = await runGit(abs, ['add', '-A', '--', '.'], { env });
    if (add.exitCode !== 0) {
      throw new WorkspaceCoherenceError('GIT_ERROR', `git add for tree hash failed: ${add.stderr.slice(0, 300)}`);
    }
    const wt = await runGit(abs, ['write-tree'], { env });
    const tree = wt.stdout.trim();
    if (wt.exitCode !== 0 || !/^[0-9a-f]{40}$/i.test(tree)) {
      throw new WorkspaceCoherenceError('GIT_ERROR', `git write-tree failed: ${wt.stderr || tree}`);
    }
    return tree;
  } finally {
    if (path.basename(tmpDir).startsWith('wb-ctx-index-') && path.dirname(tmpDir) === path.resolve(os.tmpdir())) {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  }
}

function sha256Hex(s: string): string {
  return createHash('sha256').update(Buffer.from(s, 'utf8')).digest('hex');
}

async function persistSummaryArtifact(summary: string, store?: Pick<ArtifactStore, 'putStream'>): Promise<string> {
  if (!store) return sha256Hex(summary);
  const put = await store.putStream(summary, { mimeType: 'text/plain' });
  return put.sha256;
}

async function diffSummaryBetweenTrees(repoCwd: string, fromTree: string, toTree: string): Promise<string> {
  const stat = await runGit(repoCwd, ['diff', '--stat', '--no-renames', fromTree, toTree]);
  const names = await runGit(repoCwd, ['diff', '--name-status', '--no-renames', fromTree, toTree]);
  if (stat.exitCode !== 0) {
    const status = await runGit(repoCwd, ['status', '--short', '--untracked-files=normal']);
    return `(diff unavailable between trees; git status --short):\n${status.stdout.slice(0, 4000)}`;
  }
  const lines = names.stdout.split('\n').filter(Boolean).slice(0, 50);
  return `${stat.stdout.trim() || '(no stat diff)'}\nchanged files (${lines.length}):\n${lines.join('\n')}`.slice(0, 8_192);
}

async function ensureGitRepo(dir: string): Promise<void> {
  fs.mkdirSync(dir, { recursive: true });
  const chk = await runGit(dir, ['rev-parse', '--git-dir']);
  if (chk.exitCode !== 0) {
    const init = await runGit(dir, ['init', '-q']);
    if (init.exitCode !== 0) throw new WorkspaceCoherenceError('GIT_ERROR', `git init failed in ${dir}: ${init.stderr}`);
  }
}

function collectRelativeFiles(rootDir: string): Set<string> {
  const out = new Set<string>();
  const walk = (rel: string) => {
    const abs = rel ? path.join(rootDir, rel) : rootDir;
    for (const ent of fs.readdirSync(abs, { withFileTypes: true })) {
      if (ent.name === '.git') continue;
      const r = rel ? `${rel}/${ent.name}` : ent.name;
      if (ent.isDirectory()) walk(r);
      else out.add(r);
    }
  };
  walk('');
  return out;
}

function pruneEmptyDirs(dir: string, isRoot = true): void {
  if (!fs.existsSync(dir)) return;
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    if (!ent.isDirectory() || ent.name === '.git') continue;
    pruneEmptyDirs(path.join(dir, ent.name), false);
  }
  if (!isRoot && fs.existsSync(dir) && fs.readdirSync(dir).length === 0) {
    try { fs.rmdirSync(dir); } catch {}
  }
}

/**
 * Materializes exact git tree content into target working tree while preserving ignored files/caches
 * (node_modules, DerivedData, .build etc.) and removing non-ignored files not present in the tree.
 */
async function materializeTreeIntoWorkingTree(repoCwd: string, treeHash: string, targetDir: string): Promise<void> {
  await ensureGitRepo(targetDir);
  const catTree = await runGit(repoCwd, ['cat-file', '-e', `${treeHash}^{tree}`]);
  if (catTree.exitCode !== 0) {
    throw new WorkspaceCoherenceError('GIT_ERROR', `expected tree ${treeHash} not found in git object store of ${repoCwd}`);
  }
  const gitDirRes = await runGit(targetDir, ['rev-parse', '--absolute-git-dir']);
  if (gitDirRes.exitCode !== 0) throw new WorkspaceCoherenceError('GIT_ERROR', `cannot resolve git dir for ${targetDir}`);
  const gitDir = gitDirRes.stdout.trim();

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-ctx-stage-'));
  const tmpIndex = path.join(tmpDir, 'index');
  const stagingDir = path.join(tmpDir, 'staging');
  fs.mkdirSync(stagingDir, { recursive: true });
  try {
    const env = { GIT_DIR: gitDir, GIT_INDEX_FILE: tmpIndex, GIT_WORK_TREE: stagingDir };
    const rt = await runGit(targetDir, ['read-tree', treeHash], { env });
    if (rt.exitCode !== 0) throw new WorkspaceCoherenceError('GIT_ERROR', `git read-tree into temp index failed: ${rt.stderr}`);
    const ci = await runGit(targetDir, ['checkout-index', '--all', '--force'], { env });
    if (ci.exitCode !== 0) throw new WorkspaceCoherenceError('GIT_ERROR', `git checkout-index failed: ${ci.stderr}`);

    const keep = collectRelativeFiles(stagingDir);
    // Remove non-ignored files present on disk/index of target but absent from authoritative tree
    const ls = await runGit(targetDir, ['ls-files', '--cached', '--others', '--exclude-standard', '-z']);
    const targetPaths = ls.stdout.split('\0').filter((s) => s.length > 0);
    for (const rel of targetPaths) {
      const normRel = rel.split(path.sep).join('/');
      if (!keep.has(normRel)) {
        const absFile = path.resolve(targetDir, rel);
        if (absFile.startsWith(path.resolve(targetDir) + path.sep)) {
          try { fs.rmSync(absFile, { force: true }); } catch {}
        }
      }
    }

    fs.cpSync(stagingDir, targetDir, { recursive: true, force: true });
    pruneEmptyDirs(targetDir, true);
  } finally {
    if (path.basename(tmpDir).startsWith('wb-ctx-stage-') && path.dirname(tmpDir) === path.resolve(os.tmpdir())) {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  }
}

async function transferTreeViaBundle(sourceRepo: string, targetRepo: string, treeHash: string): Promise<void> {
  await ensureGitRepo(sourceRepo);
  await ensureGitRepo(targetRepo);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-ctx-bundle-'));
  const bundlePath = path.join(tmpDir, 'transfer.bundle');
  const tmpRef = `refs/workbench/tmp-bundle-${randomUUID()}`;
  try {
    const head = await runGit(sourceRepo, ['rev-parse', '--verify', 'HEAD']);
    const commitArgs = ['commit-tree', treeHash];
    if (head.exitCode === 0 && /^[0-9a-f]{40}$/i.test(head.stdout.trim())) commitArgs.push('-p', head.stdout.trim());
    const ct = await runGit(sourceRepo, commitArgs, {
      stdin: 'workbench context bundle_sync snapshot\n',
      env: {
        GIT_AUTHOR_NAME: 'Workbench Context',
        GIT_AUTHOR_EMAIL: 'context@workbench.local',
        GIT_COMMITTER_NAME: 'Workbench Context',
        GIT_COMMITTER_EMAIL: 'context@workbench.local',
      },
    });
    const commitSha = ct.stdout.trim();
    if (ct.exitCode !== 0 || !/^[0-9a-f]{40}$/.test(commitSha)) {
      throw new WorkspaceCoherenceError('GIT_ERROR', `git commit-tree failed for bundle sync: ${ct.stderr}`);
    }
    const ur = await runGit(sourceRepo, ['update-ref', tmpRef, commitSha]);
    if (ur.exitCode !== 0) throw new WorkspaceCoherenceError('GIT_ERROR', `update-ref failed: ${ur.stderr}`);
    try {
      const b = await runGit(sourceRepo, ['bundle', 'create', bundlePath, tmpRef]);
      if (b.exitCode !== 0) throw new WorkspaceCoherenceError('GIT_ERROR', `git bundle create failed: ${b.stderr}`);
    } finally {
      await runGit(sourceRepo, ['update-ref', '-d', tmpRef]);
    }
    const f = await runGit(targetRepo, ['fetch', '-q', bundlePath, tmpRef]);
    if (f.exitCode !== 0) throw new WorkspaceCoherenceError('GIT_ERROR', `git fetch from bundle failed: ${f.stderr}`);
  } finally {
    if (path.basename(tmpDir).startsWith('wb-ctx-bundle-') && path.dirname(tmpDir) === path.resolve(os.tmpdir())) {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  }
}

export async function verifyOrAlignWorkspace(input: VerifyOrAlignWorkspaceInput): Promise<VerifyOrAlignWorkspaceResult> {
  const computeHash = input.computeTreeHash ?? computeWorktreeTreeHashForContext;
  const sourceReal = path.resolve(input.sourceWorktree);
  const sourceTreeHash = await computeHash(sourceReal);
  const expected = input.expectedTreeHash;

  if (input.mode === 'in_place') {
    const targetPath = input.targetWorktree ? path.resolve(input.targetWorktree) : sourceReal;
    let actual = await computeHash(targetPath);
    let matches = actual === expected;
    let status: VerifyOrAlignWorkspaceResult['status'] = matches ? 'aligned' : 'mismatch_reported';
    let diffSummary = matches ? '' : await diffSummaryBetweenTrees(targetPath, expected, actual);

    if (!matches && input.align) {
      if (input.workspacePort?.syncWorktree) {
        await input.workspacePort.syncWorktree({ targetWorktree: targetPath, treeHash: expected, ...(input.checkpointSha ? { checkpointSha: input.checkpointSha } : {}) });
      } else {
        const hasTree = await runGit(targetPath, ['cat-file', '-e', `${expected}^{tree}`]);
        if (hasTree.exitCode !== 0) {
          await transferTreeViaBundle(sourceReal, targetPath, expected);
        }
        await materializeTreeIntoWorkingTree(targetPath, expected, targetPath);
      }
      actual = await computeHash(targetPath);
      matches = actual === expected;
      if (!matches) {
        throw new WorkspaceCoherenceError('WORKSPACE_STATE_MISMATCH', `after alignment target treeHash ${actual} != expected ${expected}`, {
          expectedTreeHash: expected,
          actualTreeHash: actual,
          targetWorktree: targetPath,
        });
      }
      status = 'aligned_after_sync';
      diffSummary = '';
    }

    const diffSummaryArtifactId = await persistSummaryArtifact(diffSummary || `aligned treeHash=${actual}`, input.artifactStore);
    if (!matches && input.throwOnMismatch) {
      throw new WorkspaceCoherenceError('WORKSPACE_STATE_MISMATCH', `target worktree treeHash ${actual} != expected ${expected} (diff artifact ${diffSummaryArtifactId})`, {
        expectedTreeHash: expected,
        actualTreeHash: actual,
        sourceTreeHash,
        diffSummaryArtifactId,
        diffSummary,
      });
    }
    return { treeHash: actual, diffSummaryArtifactId, matches, status, diffSummary, sourceTreeHash, targetWorktree: targetPath };
  }

  // clone_worktree / bundle_sync
  let targetPath: string;
  if (input.targetWorktree) {
    targetPath = path.resolve(input.targetWorktree);
  } else if (input.workspacePort?.createWorktree) {
    const created = await input.workspacePort.createWorktree({
      sourceWorktree: sourceReal,
      treeHash: expected,
      ...(input.branch !== undefined ? { branch: input.branch } : {}),
    });
    targetPath = path.resolve(created.path);
  } else {
    throw new WorkspaceCoherenceError('INVALID_INPUT', `targetWorktree is required for mode ${input.mode} unless workspacePort.createWorktree is provided`);
  }

  await ensureGitRepo(targetPath);

  if (input.mode === 'bundle_sync') {
    await transferTreeViaBundle(sourceReal, targetPath, expected);
  } else {
    // clone_worktree on same machine: ensure tree objects exist in target object DB (fetch via bundle if not shared)
    const hasTree = await runGit(targetPath, ['cat-file', '-e', `${expected}^{tree}`]);
    if (hasTree.exitCode !== 0) {
      await transferTreeViaBundle(sourceReal, targetPath, expected);
    }
  }

  const beforeActual = await computeHash(targetPath);
  let diffSummary = beforeActual === expected ? '' : await diffSummaryBetweenTrees(sourceReal, expected, beforeActual);

  if (input.workspacePort?.syncWorktree) {
    await input.workspacePort.syncWorktree({ targetWorktree: targetPath, treeHash: expected, ...(input.checkpointSha ? { checkpointSha: input.checkpointSha } : {}) });
  } else {
    await materializeTreeIntoWorkingTree(targetPath, expected, targetPath);
  }

  const finalTree = await computeHash(targetPath);
  if (finalTree !== expected) {
    const failDiff = diffSummary || (await diffSummaryBetweenTrees(targetPath, expected, finalTree));
    const diffSummaryArtifactId = await persistSummaryArtifact(failDiff, input.artifactStore);
    throw new WorkspaceCoherenceError('WORKSPACE_STATE_MISMATCH', `post-sync treeHash ${finalTree} != expected ${expected} (diff artifact ${diffSummaryArtifactId})`, {
      expectedTreeHash: expected,
      actualTreeHash: finalTree,
      diffSummaryArtifactId,
      diffSummary: failDiff,
      targetWorktree: targetPath,
    });
  }

  diffSummary = '';
  const diffSummaryArtifactId = await persistSummaryArtifact(`aligned mode=${input.mode} treeHash=${finalTree} target=${targetPath}`, input.artifactStore);
  return {
    treeHash: finalTree,
    diffSummaryArtifactId,
    matches: true,
    status: 'aligned_after_sync',
    diffSummary,
    sourceTreeHash,
    targetWorktree: targetPath,
  };
}

export const computeTreeHashForContext = computeWorktreeTreeHashForContext;
