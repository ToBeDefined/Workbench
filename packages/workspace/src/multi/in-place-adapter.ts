import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import type { ProjectWorkspaceSpec, BoundRepo } from '@wb/contracts/workspace';
import type { WorkbenchDb } from '@wb/storage/db';
import type { LeaseCoordinator, LeaseHandle } from '../pool/lease-coordinator.js';
import { canonicalRealpath } from '../pool/path-guards.js';
import { runGit } from '../git.js';
import { computeTreeHash } from '../tree.js';

export class InPlacePolicyError extends Error {
  readonly code = 'INVALID_INPUT';
  readonly domainCode = 'INVALID_INPUT';
  readonly reasonCode: string;
  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'InPlacePolicyError';
    this.reasonCode = reasonCode;
  }
}

export class InPlaceBusyError extends Error {
  readonly code = 'WORKTREE_BUSY';
  readonly domainCode = 'WORKTREE_BUSY';
  readonly reasonCode: string;
  readonly details?: Record<string, unknown>;
  constructor(reasonCode: string, message: string, details?: Record<string, unknown>) {
    super(message);
    this.name = 'InPlaceBusyError';
    this.reasonCode = reasonCode;
    if (details !== undefined) this.details = details;
  }
}

export interface CasBlobRef {
  sha256: string;
  bytes: number;
  path: string;
  kind: string;
}

export interface RepoInPlaceBackup {
  repoId: string;
  repoDir: string;
  headSha: string;
  branch: string | null;
  diffPatch: CasBlobRef;
  manifest: CasBlobRef;
  bundle: CasBlobRef | null;
  backupRef: string | null;
  untrackedCount: number;
}

export interface InPlaceCreateOptions {
  spec?: ProjectWorkspaceSpec | undefined;
  projectRoot?: string | undefined;
  isolationPolicy?: string | undefined;
  taskId: string;
  runnerId: string;
  waitMs?: number | undefined;
  retryIntervalMs?: number | undefined;
  stateDir?: string | undefined;
}

export interface InPlaceLockedAdapterOptions {
  leaseCoordinator: LeaseCoordinator;
  db?: WorkbenchDb | undefined;
  stateDir: string;
  now?: (() => number) | undefined;
  isPidAlive?: ((pid: number) => boolean) | undefined;
  hasLiveProcesses?: ((info: { taskId: string; runnerId: string; leaseId: string }) => Promise<boolean> | boolean) | undefined;
}

export interface InPlaceWorkspaceHandle {
  id: string;
  mode: 'in-place';
  isolationPolicy: 'in-place-locked';
  projectKey: string;
  topology: string;
  projectRoot: string;
  rootDir: string;
  canonicalPath: string;
  taskId: string;
  runnerId: string;
  repos: BoundRepo[];
  backups: RepoInPlaceBackup[];
  leaseHandle: LeaseHandle;
  leaseHandles: LeaseHandle[];
  leaseId: string;
  resourceKey: string;
  fencingToken: number;
  createdAt: number;
  releasedAt: number | null;
  release(opts?: { forceIgnoreProcesses?: boolean }): Promise<void>;
}

function putCasObject(stateDir: string, bytes: Buffer, kind: string, ext: string): CasBlobRef {
  const sha256 = crypto.createHash('sha256').update(bytes).digest('hex');
  const dir = path.join(stateDir, 'cas', sha256.slice(0, 2));
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const filePath = path.join(dir, `${sha256}${ext}`);
  if (!fs.existsSync(filePath)) {
    const tmp = `${filePath}.tmp-${process.pid}-${Date.now()}`;
    fs.writeFileSync(tmp, bytes, { mode: 0o600 });
    fs.renameSync(tmp, filePath);
  }
  return { sha256, bytes: bytes.length, path: filePath, kind };
}

function sanitizeRefSegment(s: string): string {
  const clean = s.replace(/[^A-Za-z0-9._-]/g, '-').replace(/^[-.]+|[-.]+$/g, '');
  return clean || 'task';
}

function defaultPidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return (err as NodeJS.ErrnoException).code === 'EPERM';
  }
}

export class InPlaceLockedAdapter {
  readonly opts: InPlaceLockedAdapterOptions;
  private readonly leaseCoordinator: LeaseCoordinator;
  private readonly liveHandles = new Map<string, InPlaceWorkspaceHandle>();
  private refSeq = 0;

  constructor(options: InPlaceLockedAdapterOptions);
  constructor(leaseCoordinator: LeaseCoordinator, options: Omit<InPlaceLockedAdapterOptions, 'leaseCoordinator'>);
  constructor(
    first: InPlaceLockedAdapterOptions | LeaseCoordinator,
    second?: Omit<InPlaceLockedAdapterOptions, 'leaseCoordinator'>,
  ) {
    if (second !== undefined) {
      this.opts = { ...second, leaseCoordinator: first as LeaseCoordinator };
    } else {
      this.opts = first as InPlaceLockedAdapterOptions;
    }
    this.leaseCoordinator = this.opts.leaseCoordinator;
  }

  private now(): number {
    return this.opts.now ? this.opts.now() : Date.now();
  }

  async create(opts: InPlaceCreateOptions): Promise<InPlaceWorkspaceHandle> {
    return this.acquire(opts);
  }

  async acquire(opts: InPlaceCreateOptions): Promise<InPlaceWorkspaceHandle> {
    const policy = opts.isolationPolicy ?? opts.spec?.isolationPolicy;
    if (policy !== 'in-place-locked') {
      throw new InPlacePolicyError(
        'in_place_requires_explicit_policy',
        `InPlaceLockedAdapter requires explicit isolationPolicy === 'in-place-locked' (got ${String(policy ?? 'undefined')}); refusing implicit in-place execution`,
      );
    }
    if (!opts.taskId || !opts.runnerId) {
      throw new InPlacePolicyError('missing_owner_identity', 'In-place acquire requires non-empty taskId and runnerId');
    }

    const rawRoot = opts.projectRoot ?? opts.spec?.workspaceRoot;
    if (!rawRoot) throw new InPlacePolicyError('missing_project_root', 'projectRoot or spec.workspaceRoot is required');
    const canonicalPath = canonicalRealpath(rawRoot);

    // Specified repos must exist; default single repo is projectRoot itself.
    const reposSpec = opts.spec?.repos && opts.spec.repos.length > 0
      ? opts.spec.repos
      : [{ id: path.basename(canonicalPath) || 'repo', relPath: path.basename(canonicalPath) || 'repo', originalRoot: canonicalPath, defaultBranch: 'main' }];

    const stateDir = canonicalRealpath(opts.stateDir ?? this.opts.stateDir);

    // 1. Acquire exclusive in-place lease sharing ancestor-overlap mutex with pool slots and project-root leases.
    let leaseHandles: LeaseHandle[];
    try {
      leaseHandles = await this.leaseCoordinator.acquire(
        [{ resourceKey: `in-place:${canonicalPath}`, kind: 'in-place', canonicalPath }],
        {
          ownerTaskId: opts.taskId,
          runnerId: opts.runnerId,
          meta: { mode: 'in-place', projectRoot: canonicalPath },
        },
        { waitMs: Math.max(0, opts.waitMs ?? 0), retryIntervalMs: Math.max(1, opts.retryIntervalMs ?? 25) },
      );
    } catch (err) {
      const e = err as { code?: string; domainCode?: string; reasonCode?: string; message?: string };
      if (e.code === 'WORKTREE_BUSY' || e.domainCode === 'WORKTREE_BUSY') {
        throw new InPlaceBusyError(e.reasonCode ?? 'path_overlap', e.message ?? 'In-place lease is busy (path overlap or already held)', { canonicalPath });
      }
      throw err;
    }

    const leaseHandle = leaseHandles[0];
    try {
      // 2. Take non-destructive CAS + additive backup ref backups for every repo before returning binding.
      const backups: RepoInPlaceBackup[] = [];
      const repos: BoundRepo[] = [];

      for (const r of reposSpec) {
        const repoDir = canonicalRealpath(r.originalRoot);
        const headRes = await runGit(['rev-parse', '--verify', 'HEAD'], { cwd: repoDir, allowNonZero: true });
        const headSha = headRes.exitCode === 0 ? headRes.stdout.trim() : '';
        const brRes = await runGit(['rev-parse', '--abbrev-ref', 'HEAD'], { cwd: repoDir, allowNonZero: true });
        const branch = brRes.exitCode === 0 && brRes.stdout.trim() !== 'HEAD' ? brRes.stdout.trim() : null;

        const diffRes = await runGit(['diff', '--binary', 'HEAD'], { cwd: repoDir, allowNonZero: true });
        const diffBytes = diffRes.exitCode === 0 ? diffRes.stdoutBuffer : Buffer.alloc(0);
        const diffPatch = putCasObject(stateDir, diffBytes, 'in-place-diff-patch', '.patch');

        const untrackedRes = await runGit(['ls-files', '--others', '--exclude-standard', '-z'], { cwd: repoDir, allowNonZero: true });
        const untrackedFiles = untrackedRes.exitCode === 0
          ? untrackedRes.stdout.split('\0').filter((s) => s.length > 0).slice(0, 20_000)
          : [];

        // git bundle of HEAD and local branches into CAS (no working tree changes, HEAD stays put).
        const tmpBundleDir = fs.mkdtempSync(path.join(stateDir, 'wb-inplace-bundle-'));
        const realBundleDir = fs.realpathSync(tmpBundleDir);
        let bundle: CasBlobRef | null = null;
        try {
          const bundleFile = path.join(realBundleDir, 'backup.bundle');
          if (headSha) {
            const bRes = await runGit(['bundle', 'create', bundleFile, 'HEAD', '--branches'], { cwd: repoDir, allowNonZero: true, timeoutMs: 120_000 });
            if (bRes.exitCode === 0 && fs.existsSync(bundleFile) && fs.statSync(bundleFile).size > 0) {
              bundle = putCasObject(stateDir, fs.readFileSync(bundleFile), 'in-place-git-bundle', '.bundle');
            }
          }
        } finally {
          const parentReal = fs.realpathSync(stateDir);
          if (realBundleDir.startsWith(parentReal + path.sep) && path.basename(realBundleDir).startsWith('wb-inplace-bundle-')) {
            fs.rmSync(realBundleDir, { recursive: true, force: true });
          }
        }

        // Additive backup ref only (never moves HEAD or current branch).
        let backupRef: string | null = null;
        if (/^[0-9a-f]{40}$/i.test(headSha)) {
          const ts = this.now();
          const seq = ++this.refSeq;
          const candidate = `refs/workbench/backup/${sanitizeRefSegment(opts.taskId)}/${ts}-${seq}`;
          const upd = await runGit(['update-ref', candidate, headSha], { cwd: repoDir, allowNonZero: true });
          if (upd.exitCode === 0) backupRef = candidate;
        }

        const manifestBody = Buffer.from(JSON.stringify({
          taskId: opts.taskId,
          runnerId: opts.runnerId,
          leaseId: leaseHandle.id,
          fencingToken: leaseHandle.fencingToken,
          repoId: r.id,
          repoDir,
          headSha,
          branch,
          diffPatchSha256: diffPatch.sha256,
          bundleSha256: bundle?.sha256 ?? null,
          untrackedFiles,
          createdAt: this.now(),
        }, null, 2), 'utf8');
        const manifest = putCasObject(stateDir, manifestBody, 'in-place-manifest', '.json');

        backups.push({
          repoId: r.id,
          repoDir,
          headSha,
          branch,
          diffPatch,
          manifest,
          bundle,
          backupRef,
          untrackedCount: untrackedFiles.length,
        });

        const treeHash = await computeTreeHash(repoDir);
        const bound: BoundRepo = {
          repoId: r.id,
          relPath: r.relPath,
          originalRoot: repoDir,
          isolatedDir: repoDir, // In-place: isolatedDir IS the original repo path, guarded by exclusive lease.
          mode: 'in-place',
          baseSha: headSha || treeHash,
          baselineTreeHash: treeHash,
          currentTreeHash: treeHash,
          hasChanges: diffBytes.length > 0 || untrackedFiles.length > 0,
        };
        if (branch) bound.branchName = branch;
        repos.push(bound);
      }

      const now = this.now();
      const handle: InPlaceWorkspaceHandle = {
        id: `inplace_${crypto.randomUUID().slice(0, 12)}`,
        mode: 'in-place',
        isolationPolicy: 'in-place-locked',
        projectKey: opts.spec?.projectKey ?? path.basename(canonicalPath),
        topology: opts.spec?.topology ?? (repos.length > 1 ? 'multi-git' : 'single-git'),
        projectRoot: canonicalPath,
        rootDir: canonicalPath,
        canonicalPath,
        taskId: opts.taskId,
        runnerId: opts.runnerId,
        repos,
        backups,
        leaseHandle,
        leaseHandles,
        leaseId: leaseHandle.id,
        resourceKey: leaseHandle.resourceKey,
        fencingToken: leaseHandle.fencingToken,
        createdAt: now,
        releasedAt: null,
        release: async (releaseOpts: { forceIgnoreProcesses?: boolean } = {}) => {
          await this.release(handle, releaseOpts);
        },
      };
      this.liveHandles.set(handle.id, handle);
      return handle;
    } catch (err) {
      // Roll back lease acquisition if post-acquire backup/binding failed so lock never leaks.
      await this.leaseCoordinator.releaseMany(leaseHandles).catch(() => undefined);
      throw err;
    }
  }

  async release(handle: InPlaceWorkspaceHandle, opts: { forceIgnoreProcesses?: boolean } = {}): Promise<void> {
    if (handle.releasedAt !== null) return;

    // Verify fencing token still matches DB before releasing.
    await handle.leaseHandle.assertValid();

    if (opts.forceIgnoreProcesses !== true) {
      const alive = await this.checkLiveProcesses(handle);
      if (alive.length > 0) {
        throw new InPlaceBusyError(
          'in_place_processes_still_running',
          `Refusing to release in-place lease ${handle.leaseId}: ${alive.length} live process(es) still running (${alive.map((p) => p.pid).join(', ')})`,
          { pids: alive.map((p) => p.pid) },
        );
      }
    }

    await this.leaseCoordinator.releaseMany(handle.leaseHandles);
    handle.releasedAt = this.now();
    this.liveHandles.delete(handle.id);
  }

  private async checkLiveProcesses(handle: InPlaceWorkspaceHandle): Promise<Array<{ pid: number }>> {
    if (this.opts.hasLiveProcesses) {
      const busy = await this.opts.hasLiveProcesses({ taskId: handle.taskId, runnerId: handle.runnerId, leaseId: handle.leaseId });
      return busy ? [{ pid: -1 }] : [];
    }
    const db = this.opts.db;
    if (!db) return [];
    const rows = db.prepare(
      'SELECT pid, status FROM managed_processes WHERE owner_task_id = ? AND ended_at IS NULL',
    ).all(handle.taskId) as Array<{ pid: number; status: string }>;
    const isAlive = this.opts.isPidAlive ?? defaultPidAlive;
    const out: Array<{ pid: number }> = [];
    for (const r of rows) {
      const terminal = ['exited', 'completed', 'failed', 'killed', 'stopped', 'cancelled', 'succeeded'].includes(String(r.status));
      if (!terminal && isAlive(Number(r.pid))) out.push({ pid: Number(r.pid) });
    }
    return out;
  }
}
