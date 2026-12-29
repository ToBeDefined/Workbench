import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import type { ProjectWorkspaceSpec, BoundRepo, RepoIsolationMode, WorkspaceSnapshot } from '@wb/contracts/workspace';
import { runGit } from '../git.js';
import { computeTreeHash } from '../tree.js';
import { canonicalRealpath, isSameOrDescendant } from '../pool/path-guards.js';
import type { WorkspaceSetRepoEntry, WorkspaceSetHandle, WorkspaceSetBaselineSummary } from './worktree-adapter.js';
import { computeCompositeTreeHash } from './composite-tree.js';

export const DEFAULT_MAX_NON_COW_BYTES = 8 * 1024 * 1024 * 1024;

const MODULE_LOAD_MS = Date.now();

export interface GitDirSafetyInfo {
  safe: true;
  gitDir: string;
  kind: 'directory';
}

export class GitDirSafetyError extends Error {
  readonly code = 'GITDIR_POINTER_UNSAFE';
  readonly domainCode = 'INVALID_INPUT';
  readonly reasonCode: string;
  readonly gitDirPath: string;
  readonly pointerTarget?: string;
  readonly pointerKind?: 'worktree' | 'submodule' | 'unknown' | 'symlink' | 'missing';

  constructor(reasonCode: string, message: string, gitDirPath: string, opts: { pointerTarget?: string | undefined; pointerKind?: GitDirSafetyError['pointerKind'] } = {}) {
    super(message);
    this.name = 'GitDirSafetyError';
    this.reasonCode = reasonCode;
    this.gitDirPath = gitDirPath;
    if (opts.pointerTarget !== undefined) this.pointerTarget = opts.pointerTarget;
    if (opts.pointerKind !== undefined) this.pointerKind = opts.pointerKind;
  }
}

export function assertSafeToCloneGitDir(repoDir: string): GitDirSafetyInfo {
  const gitPath = path.join(repoDir, '.git');
  if (!fs.existsSync(gitPath)) {
    // Bare repository directory check (HEAD + objects directory directly inside repoDir).
    if (fs.existsSync(path.join(repoDir, 'HEAD')) && fs.existsSync(path.join(repoDir, 'objects'))) {
      return { safe: true, gitDir: repoDir, kind: 'directory' };
    }
    throw new GitDirSafetyError('git_dir_missing', `No .git directory found at ${repoDir}; refusing unsafe git snapshot clone`, gitPath, { pointerKind: 'missing' });
  }

  const lst = fs.lstatSync(gitPath);
  if (lst.isSymbolicLink()) {
    throw new GitDirSafetyError('gitdir_symlink_unsafe', `.git is a symlink at ${gitPath}; refusing CoW clone that could share external gitdir`, gitPath, { pointerKind: 'symlink' });
  }
  if (lst.isFile()) {
    const content = fs.readFileSync(gitPath, 'utf8');
    const m = /^gitdir:\s*(.+)$/m.exec(content);
    const target = m ? m[1].trim() : undefined;
    const kind: 'worktree' | 'submodule' | 'unknown' = target
      ? (target.includes('/worktrees/') || target.includes('\\worktrees\\') ? 'worktree' : target.includes('/modules/') || target.includes('\\modules\\') ? 'submodule' : 'unknown')
      : 'unknown';
    const msg = kind === 'submodule'
      ? `Repository ${repoDir} has submodule gitdir pointer (${target ?? 'unknown'}); raw CoW copy would share parent .git/modules index. Use worktree clone or rebuild gitdir instead.`
      : kind === 'worktree'
        ? `Repository ${repoDir} is a linked worktree with gitdir pointer file (${target ?? 'unknown'}); raw copy shares external gitdir/index. Rebuild via independent git worktree/clone instead.`
        : `Repository ${repoDir} .git is a gitdir pointer file (${target ?? content.slice(0, 80)}); refusing raw snapshot copy.`;
    throw new GitDirSafetyError('gitdir_pointer_file', msg, gitPath, { pointerTarget: target, pointerKind: kind });
  }
  if (!lst.isDirectory()) {
    throw new GitDirSafetyError('gitdir_not_directory', `.git at ${gitPath} is neither a regular directory nor supported git dir`, gitPath);
  }
  return { safe: true, gitDir: gitPath, kind: 'directory' };
}

export class NonCowLimitExceededError extends Error {
  readonly code = 'REFLINK_NON_COW_LIMIT';
  readonly domainCode = 'INVALID_INPUT';
  readonly reasonCode = 'non_cow_size_limit_exceeded';
  readonly sizeBytes: number;
  readonly maxNonCowBytes: number;

  constructor(sizeBytes: number, maxNonCowBytes: number) {
    super(`Non-CoW filesystem directory copy size ${sizeBytes} bytes exceeds maxNonCowBytes ${maxNonCowBytes}; prefer worktree/directory-pool isolation or explicitly raise maxNonCowBytes`);
    this.name = 'NonCowLimitExceededError';
    this.sizeBytes = sizeBytes;
    this.maxNonCowBytes = maxNonCowBytes;
  }
}

export interface CowCapability {
  supported: boolean;
  kind: 'apfs-clonefile' | 'linux-reflink' | 'non-cow';
  platform: string;
  probeCommand?: string[] | undefined;
  reason?: string | undefined;
}

export interface ArgvResult {
  exitCode: number;
  signal?: NodeJS.Signals | null | undefined;
  stdout: string;
  stderr: string;
}

export type ArgvRunner = (argv: string[], opts?: { timeoutMs?: number | undefined }) => Promise<ArgvResult>;

export function runArgvDefault(argv: string[], opts: { timeoutMs?: number | undefined } = {}): Promise<ArgvResult> {
  return new Promise((resolve, reject) => {
    const timeoutMs = opts.timeoutMs ?? 120_000;
    const child = spawn(argv[0], argv.slice(1), {
      shell: false,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, GIT_TERMINAL_PROMPT: '0' },
    });
    let out = '';
    let err = '';
    let settled = false;
    const cap = 2 * 1024 * 1024;
    child.stdout?.on('data', (d: Buffer) => {
      if (out.length < cap) out += d.toString('utf8').slice(0, cap - out.length);
    });
    child.stderr?.on('data', (d: Buffer) => {
      if (err.length < cap) err += d.toString('utf8').slice(0, cap - err.length);
    });
    const timer = setTimeout(() => {
      if (settled) return;
      try { child.kill('SIGKILL'); } catch { /* already exited */ }
    }, timeoutMs);
    if (typeof timer.unref === 'function') timer.unref();
    child.on('error', (e) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      reject(e);
    });
    child.on('close', (code, signal) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve({ exitCode: code ?? 1, signal: signal ?? null, stdout: out, stderr: err });
    });
  });
}

export function measureDirectoryBytes(rootDir: string, capBytes = Number.POSITIVE_INFINITY): number {
  let total = 0;
  const stack = [rootDir];
  while (stack.length > 0) {
    const cur = stack.pop()!;
    let entries: fs.Dirent[];
    try {
      entries = fs.readdirSync(cur, { withFileTypes: true });
    } catch {
      continue;
    }
    for (const ent of entries) {
      const p = path.join(cur, ent.name);
      if (ent.isSymbolicLink()) continue;
      if (ent.isDirectory()) stack.push(p);
      else if (ent.isFile()) {
        try {
          total += fs.statSync(p).size;
          if (total > capBytes) return total;
        } catch {
          // File disappeared during measurement; ignore.
        }
      }
    }
  }
  return total;
}

export interface DetectCowOptions {
  platform?: NodeJS.Platform | string;
  probeDir?: string | undefined;
  runner?: ArgvRunner | undefined;
  forceNonCow?: boolean | undefined;
  forceCow?: boolean | undefined;
}

export async function detectCowCapability(opts: DetectCowOptions = {}): Promise<CowCapability> {
  const platform = opts.platform ?? process.platform;
  if (opts.forceNonCow) return { supported: false, kind: 'non-cow', platform, reason: 'forced_non_cow' };
  if (opts.forceCow) {
    return { supported: true, kind: platform === 'darwin' ? 'apfs-clonefile' : 'linux-reflink', platform, reason: 'forced_cow' };
  }
  const runner = opts.runner ?? runArgvDefault;

  if (platform === 'darwin' || platform === 'linux') {
    const baseProbe = opts.probeDir ?? os.tmpdir();
    fs.mkdirSync(baseProbe, { recursive: true });
    const probeRoot = fs.mkdtempSync(path.join(baseProbe, 'wb-cow-probe-'));
    const realProbe = fs.realpathSync(probeRoot);
    try {
      const srcFile = path.join(realProbe, 'src.txt');
      fs.writeFileSync(srcFile, 'wb-cow-probe-' + randomUUID(), 'utf8');
      const argv = platform === 'darwin' ? ['cp', '-c', srcFile, path.join(realProbe, 'dst.txt')] : ['cp', '--reflink=always', srcFile, path.join(realProbe, 'dst.txt')];
      const res = await runner(argv, { timeoutMs: 15_000 });
      if (res.exitCode === 0) {
        return { supported: true, kind: platform === 'darwin' ? 'apfs-clonefile' : 'linux-reflink', platform, probeCommand: argv };
      }
      return { supported: false, kind: 'non-cow', platform, probeCommand: argv, reason: (res.stderr || `exit_${res.exitCode}`).slice(0, 300) };
    } catch (err) {
      return { supported: false, kind: 'non-cow', platform, reason: (err as Error).message };
    } finally {
      if (realProbe.startsWith(fs.realpathSync(baseProbe) + path.sep) && path.basename(realProbe).startsWith('wb-cow-probe-')) {
        fs.rmSync(realProbe, { recursive: true, force: true });
      }
    }
  }

  return { supported: false, kind: 'non-cow', platform, reason: 'unsupported_platform_for_cow' };
}

export interface CloneSnapshotResult {
  srcDir: string;
  dstDir: string;
  mode: 'reflink';
  copyStrategy: 'cp-Rc' | 'cp-a-reflink-auto' | 'non-cow-copy';
  cowUsed: boolean;
  sizeBytes: number;
  durationMs: number;
  removedStaleIndexLocks: string[];
  sourceLockPreserved: boolean;
}

export interface ReflinkAdapterOptions {
  maxNonCowBytes?: number | undefined;
  platform?: string | undefined;
  runner?: ArgvRunner | undefined;
  cowCapability?: CowCapability | (() => Promise<CowCapability>) | undefined;
  timeoutMs?: number | undefined;
  now?: (() => number) | undefined;
}

export interface ReflinkCreateOptions {
  spec: ProjectWorkspaceSpec;
  taskId?: string | undefined;
  runnerId?: string | undefined;
  stateDir: string;
  maxNonCowBytes?: number | undefined;
}

export interface ReflinkWorkspaceHandle {
  id: string;
  workspaceSetId: string;
  taskId: string;
  runnerId: string;
  rootDir: string;
  topology: string;
  isolationPolicy: string;
  projectKey: string;
  mode: 'reflink';
  cowUsed: boolean;
  durationMs: number;
  repos: BoundRepo[];
  workspaceSetRepos: WorkspaceSetRepoEntry[];
  baseline: WorkspaceSetBaselineSummary;
  createdAt: number;
  releasedAt: number | null;
  computeSnapshot(): Promise<WorkspaceSnapshot>;
  release(opts?: { removeCopies?: boolean }): Promise<void>;
}

function assertInsideOwnedRoot(child: string, root: string): void {
  const childReal = fs.realpathSync(child);
  const rootReal = fs.realpathSync(root);
  if (!isSameOrDescendant(childReal, rootReal)) {
    throw new Error(`Safety guard: ${child} is not inside owned snapshot root ${root}`);
  }
}

export class ReflinkSnapshotAdapter {
  readonly maxNonCowBytes: number;
  readonly opts: ReflinkAdapterOptions;
  private readonly ownedRoots = new Set<string>();

  constructor(opts: ReflinkAdapterOptions = {}) {
    this.opts = opts;
    this.maxNonCowBytes = opts.maxNonCowBytes ?? DEFAULT_MAX_NON_COW_BYTES;
  }

  private now(): number {
    return this.opts.now ? this.opts.now() : Date.now();
  }

  private runner(): ArgvRunner {
    return this.opts.runner ?? runArgvDefault;
  }

  private platform(): string {
    return this.opts.platform ?? process.platform;
  }

  private async resolveCow(): Promise<CowCapability> {
    const cc = this.opts.cowCapability;
    if (cc) return typeof cc === 'function' ? cc() : cc;
    return detectCowCapability({ platform: this.platform(), runner: this.runner() });
  }

  async cloneSnapshot(srcDir: string, dstDir: string, opts: { maxNonCowBytes?: number | undefined; snapshotRoot?: string | undefined } = {}): Promise<CloneSnapshotResult> {
    if (!fs.existsSync(srcDir) || !fs.statSync(srcDir).isDirectory()) {
      throw new Error(`Source directory does not exist: ${srcDir}`);
    }
    const srcReal = canonicalRealpath(srcDir);
    if (fs.existsSync(dstDir)) {
      throw new Error(`Destination snapshot path already exists (refusing merge into existing dir): ${dstDir}`);
    }

    // Hard red line BEFORE any copy: .git must be a real directory, never a gitdir pointer file or symlink.
    const gitSafety = assertSafeToCloneGitDir(srcDir);
    void gitSafety;

    const srcLockPath = path.join(srcDir, '.git', 'index.lock');
    const srcLockExistedBefore = fs.existsSync(srcLockPath);
    const srcLockMtimeBefore = srcLockExistedBefore ? fs.statSync(srcLockPath).mtimeMs : 0;

    const cow = await this.resolveCow();
    const maxNonCow = opts.maxNonCowBytes ?? this.maxNonCowBytes;
    const preSize = measureDirectoryBytes(srcReal, cow.supported ? Number.POSITIVE_INFINITY : maxNonCow);
    if (!cow.supported && preSize > maxNonCow) {
      throw new NonCowLimitExceededError(preSize, maxNonCow);
    }

    const parentDst = path.dirname(dstDir);
    fs.mkdirSync(parentDst, { recursive: true });

    const platform = this.platform();
    let argv: string[];
    let copyStrategy: CloneSnapshotResult['copyStrategy'];
    if (cow.supported) {
      if (platform === 'darwin' || cow.kind === 'apfs-clonefile') {
        argv = ['cp', '-Rc', srcReal, dstDir];
        copyStrategy = 'cp-Rc';
      } else {
        argv = ['cp', '-a', '--reflink=auto', srcReal, dstDir];
        copyStrategy = 'cp-a-reflink-auto';
      }
    } else {
      argv = platform === 'darwin' ? ['cp', '-Rp', srcReal, dstDir] : ['cp', '-a', srcReal, dstDir];
      copyStrategy = 'non-cow-copy';
    }

    const started = this.now();
    const res = await this.runner()(argv, { timeoutMs: this.opts.timeoutMs ?? 300_000 });
    if (res.exitCode !== 0) {
      throw new Error(`Snapshot copy failed (${copyStrategy}, exit ${res.exitCode}): ${(res.stderr || res.stdout).slice(0, 400)}`);
    }

    const removedStaleIndexLocks: string[] = [];
    if (gitSafety.kind === 'directory' && path.basename(gitSafety.gitDir) === '.git') {
      const dstLock = path.join(dstDir, '.git', 'index.lock');
      if (fs.existsSync(dstLock)) {
        const lst = fs.lstatSync(dstLock);
        const lockReal = fs.realpathSync(dstLock);
        const rootBoundary = opts.snapshotRoot ? fs.realpathSync(opts.snapshotRoot) : fs.realpathSync(path.dirname(dstDir));
        const safeInCopy = isSameOrDescendant(lockReal, rootBoundary) && !isSameOrDescendant(lockReal, srcReal);
        // Only delete copied stale lock inside destination copy that predates this process start; never touch source lock.
        if (lst.isFile() && !lst.isSymbolicLink() && safeInCopy && lst.mtimeMs < MODULE_LOAD_MS) {
          fs.rmSync(dstLock);
          removedStaleIndexLocks.push(dstLock);
        }
      }
    }

    const sourceLockPreserved = !srcLockExistedBefore || (fs.existsSync(srcLockPath) && fs.statSync(srcLockPath).mtimeMs === srcLockMtimeBefore);
    return {
      srcDir: srcReal,
      dstDir: fs.realpathSync(dstDir),
      mode: 'reflink',
      copyStrategy,
      cowUsed: cow.supported,
      sizeBytes: preSize,
      durationMs: Math.max(0, this.now() - started),
      removedStaleIndexLocks,
      sourceLockPreserved,
    };
  }

  async create(opts: ReflinkCreateOptions): Promise<ReflinkWorkspaceHandle> {
    const { spec } = opts;
    const taskId = opts.taskId ?? `task-${Date.now()}`;
    const runnerId = opts.runnerId ?? 'local';
    const stateDir = canonicalRealpath(opts.stateDir);
    const setId = `ws_reflink_${randomUUID().slice(0, 12)}`;
    const rootDir = path.join(stateDir, 'reflink-ws', `${taskId}-${setId}`);

    // Pre-validate EVERY repo gitdir safety and sizes before creating any copy so partial clones never start on pointer gitdirs.
    for (const r of spec.repos) {
      assertSafeToCloneGitDir(r.originalRoot);
    }

    fs.mkdirSync(rootDir, { recursive: true, mode: 0o700 });
    const canonicalRoot = fs.realpathSync(rootDir);
    this.ownedRoots.add(canonicalRoot);

    const maxNonCow = opts.maxNonCowBytes ?? this.maxNonCowBytes;
    const repos: BoundRepo[] = [];
    const workspaceSetRepos: WorkspaceSetRepoEntry[] = [];
    const perRepoBaseline: WorkspaceSetBaselineSummary['perRepo'] = {};
    let anyCow = true;
    let totalDuration = 0;

    try {
      for (const r of spec.repos) {
        const dstDir = path.join(canonicalRoot, r.relPath);
        const c = await this.cloneSnapshot(r.originalRoot, dstDir, { maxNonCowBytes: maxNonCow, snapshotRoot: canonicalRoot });
        if (!c.cowUsed) anyCow = false;
        totalDuration += c.durationMs;

        const headRes = await runGit(['rev-parse', '--verify', 'HEAD'], { cwd: dstDir, allowNonZero: true });
        const baseSha = headRes.exitCode === 0 && headRes.stdout.trim().length >= 4 ? headRes.stdout.trim() : '4b825dc642cb6eb9a060e54bf8d69288fbee4904';
        const treeHash = await computeTreeHash(dstDir);
        const brRes = await runGit(['rev-parse', '--abbrev-ref', 'HEAD'], { cwd: dstDir, allowNonZero: true });
        const br = brRes.exitCode === 0 ? brRes.stdout.trim() : '';

        const bound: BoundRepo = {
          repoId: r.id,
          relPath: r.relPath,
          originalRoot: canonicalRealpath(r.originalRoot),
          isolatedDir: c.dstDir,
          mode: 'reflink' as RepoIsolationMode,
          baseSha,
          baselineTreeHash: treeHash,
          currentTreeHash: treeHash,
          hasChanges: false,
        };
        if (br && br !== 'HEAD') bound.branchName = br;
        repos.push(bound);

        workspaceSetRepos.push({
          id: `${setId}_${r.id}`,
          repoId: r.id,
          relPath: r.relPath,
          originalRoot: bound.originalRoot,
          isolatedDir: c.dstDir,
          mode: 'reflink',
          baseSha,
          branchName: bound.branchName ?? null,
          baselineTreeHash: treeHash,
          currentTreeHash: treeHash,
          hasChanges: false,
        });
        const diffRes = await runGit(['diff', '--binary', 'HEAD'], { cwd: dstDir, allowNonZero: true });
        perRepoBaseline[r.id] = {
          headSha: baseSha,
          patchBytes: diffRes.exitCode === 0 ? diffRes.stdoutBuffer.length : 0,
          trackedPatchApplied: true,
          copiedUntrackedFiles: [],
          skippedFiles: [],
          warnings: [],
        };
      }
    } catch (err) {
      // Clean only copies under canonicalRoot we created in this call.
      this.ownedRoots.delete(canonicalRoot);
      if (canonicalRoot.startsWith(stateDir + path.sep) && path.basename(canonicalRoot).startsWith(`${taskId}-`)) {
        fs.rmSync(canonicalRoot, { recursive: true, force: true });
      }
      throw err;
    }

    const now = this.now();
    const handle: ReflinkWorkspaceHandle = {
      id: setId,
      workspaceSetId: setId,
      taskId,
      runnerId,
      rootDir: canonicalRoot,
      topology: spec.topology,
      isolationPolicy: spec.isolationPolicy,
      projectKey: spec.projectKey,
      mode: 'reflink',
      cowUsed: anyCow,
      durationMs: totalDuration,
      repos,
      workspaceSetRepos,
      baseline: { capturedAt: now, perRepo: perRepoBaseline },
      createdAt: now,
      releasedAt: null,
      computeSnapshot: async () => {
        const perRepo: Record<string, string> = {};
        for (const b of handle.repos) perRepo[b.repoId] = await computeTreeHash(b.isolatedDir);
        const isSingle = handle.topology === 'single-git' || handle.repos.length === 1;
        if (isSingle) {
          const only = handle.repos[0];
          return { kind: 'single', treeHash: only ? perRepo[only.repoId] : '', perRepo };
        }
        return { kind: 'multi', compositeHash: computeCompositeTreeHash(perRepo), perRepo };
      },
      release: async (releaseOpts: { removeCopies?: boolean } = {}) => {
        if (handle.releasedAt !== null) return;
        if (releaseOpts.removeCopies !== false) await this.release(handle);
        handle.releasedAt = this.now();
      },
    };
    return handle;
  }

  async release(handle: ReflinkWorkspaceHandle, opts: { removeCopies?: boolean } = {}): Promise<void> {
    if (handle.releasedAt !== null) return;
    const rootReal = fs.realpathSync(handle.rootDir);
    if (!this.ownedRoots.has(rootReal)) {
      throw new Error(`Refusing to release unowned reflink rootDir: ${handle.rootDir}`);
    }
    for (const b of handle.repos) {
      assertInsideOwnedRoot(b.isolatedDir, rootReal);
    }
    if (opts.removeCopies !== false && fs.existsSync(rootReal)) {
      fs.rmSync(rootReal, { recursive: true, force: true });
    }
    this.ownedRoots.delete(rootReal);
    handle.releasedAt = this.now();
  }

  /** Converts handle into M0-WSM-03 WorkspaceSetHandle shape for shared snapshot tooling. */
  toWorkspaceSetHandle(h: ReflinkWorkspaceHandle): WorkspaceSetHandle {
    return {
      id: h.id,
      workspaceSetId: h.workspaceSetId,
      taskId: h.taskId,
      runnerId: h.runnerId,
      rootDir: h.rootDir,
      topology: h.topology,
      isolationPolicy: h.isolationPolicy,
      projectKey: h.projectKey,
      baseline: h.baseline,
      repos: h.workspaceSetRepos,
      createdAt: h.createdAt,
      releasedAt: h.releasedAt,
    };
  }
}
