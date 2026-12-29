import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import type { ProjectWorkspaceSpec, BoundRepo, WorkspaceSnapshot } from '@wb/contracts/workspace';
import type { DeviceLease, DeviceRequirement } from '@wb/contracts/devices';
import type { PoolSlot } from '@wb/contracts/pool';
import { runGit } from '../git.js';
import { computeTreeHash } from '../tree.js';
import { scanGitRepos } from '../multi/repo-inventory.js';
import { computeCompositeTreeHash } from '../multi/composite-tree.js';
import { canonicalRealpath, isSameOrDescendant } from './path-guards.js';
import type { LeaseCoordinator, LeaseHandle } from './lease-coordinator.js';
import type { FtcAuth } from './ftc-adapter.js';
import type { DirectoryPoolBroker } from './directory-pool-broker.js';

export class FtcWorktreeError extends Error {
  readonly code: string;
  readonly reasonCode: string;
  constructor(code: string, reasonCode: string, message: string) {
    super(message);
    this.name = 'FtcWorktreeError';
    this.code = code;
    this.reasonCode = reasonCode;
  }
}

export interface FtcAdapterLike {
  prepareBaseline(slotDir: string, specInput: Record<string, unknown>, auth?: FtcAuth): Promise<Record<string, unknown>>;
  createRequirement(slotDir: string, specOrBranch: Record<string, unknown> | string, authOrModules?: FtcAuth | readonly string[]): Promise<Record<string, unknown>>;
}

export interface PoolControlServiceLike {
  list(input?: any): Promise<any> | any;
  import(input: any): Promise<any> | any;
  admit(input: any): Promise<any> | any;
  disable(input: any): Promise<any> | any;
  drain(input: any): Promise<any> | any;
  undrain?(input: any): Promise<any> | any;
  quarantine?(input: any): Promise<any> | any;
  reconcile(input: any): Promise<any> | any;
  inspect(input: any): Promise<any> | any;
}

export interface FtcWorktreeCreateInput {
  spec: ProjectWorkspaceSpec & {
    branch?: string | undefined;
    createNewBranch?: boolean | undefined;
    fullScopeModules?: string[] | undefined;
    bootstrap?: Record<string, unknown> | undefined;
  };
  taskId: string;
  runnerId: string;
  baseRef?: string | undefined;
  branch?: string | undefined;
  createNewBranch?: boolean | undefined;
  fullScopeModules?: string[] | undefined;
  auth?: FtcAuth | undefined;
  ftcAdapter: FtcAdapterLike;
  leaseCoordinator: LeaseCoordinator;
  db: DatabaseSync;
  stateDir: string;
  backupBeforeRelease?: ((dir: string, taskId: string) => Promise<unknown>) | undefined;
}

export interface FtcWorktreeRepoEntry {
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

interface HandleReleaseCtx {
  db: DatabaseSync;
  leaseCoordinator: LeaseCoordinator;
  stateDir: string;
  sourceRepo: string;
  ftcAdapter?: FtcAdapterLike | undefined;
  backupBeforeRelease?: ((dir: string, taskId: string) => Promise<unknown>) | undefined;
}

export interface FtcWorktreeHandle {
  id: string;
  workspaceSetId: string;
  taskId: string;
  runnerId: string;
  rootDir: string;
  dstDir: string;
  canonicalPath: string;
  topology: string;
  isolationPolicy: 'ftc-worktree';
  projectKey: string;
  baseSha: string;
  snapshot: WorkspaceSnapshot;
  treeHash: string;
  repos: FtcWorktreeRepoEntry[];
  boundRepos: BoundRepo[];
  createdAt: number;
  releasedAt: number | null;
  computeSnapshot(): Promise<WorkspaceSnapshot>;
  release(opts?: { skipBackup?: boolean }): Promise<{ ok: boolean; removed: boolean; alreadyReleased?: boolean }>;
}

function ensureTaskRow(db: DatabaseSync | undefined, taskId: string): void {
  if (!db || !taskId) return;
  try {
    const now = Date.now();
    db.prepare('INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)')
      .run(taskId, taskId, 'pool/worktree lease owner', 'running', 'A2', '{}', '{}', now, now);
  } catch { /* task table optional in minimal unit DBs */ }
}

function sanitizeSegment(s: string): string {
  const c = s.replace(/[^A-Za-z0-9._-]/g, '-').replace(/^[-.]+|[-.]+$/g, '');
  return c || 'task';
}

function shortGit(cwd: string, args: string[]): string {
  return execFileSync('git', args, {
    cwd,
    encoding: 'utf8',
    timeout: 30_000,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, GIT_TERMINAL_PROMPT: '0', GIT_PAGER: 'cat', LC_ALL: 'C' },
  }).trim();
}

async function computeFtcWorktreeSnapshot(dst: string, sourceRepo: string, shellRepoId: string): Promise<{ snapshot: WorkspaceSnapshot; entries: FtcWorktreeRepoEntry[] }> {
  const scanned = (await scanGitRepos(dst)).filter((r) => path.resolve(r.originalRoot) !== path.resolve(dst) && r.relPath !== '.');
  const entries: FtcWorktreeRepoEntry[] = [];
  const perRepo: Record<string, string> = {};

  const addRepo = async (repoId: string, relPath: string, originalRoot: string, absDir: string) => {
    const head = shortGit(absDir, ['rev-parse', '--verify', 'HEAD']);
    const branch = shortGit(absDir, ['rev-parse', '--abbrev-ref', 'HEAD']);
    const treeHash = await computeTreeHash(absDir);
    perRepo[repoId] = treeHash;
    const dirtyOut = shortGit(absDir, ['status', '--porcelain', '--untracked-files=no']);
    entries.push({
      repoId,
      relPath,
      originalRoot,
      isolatedDir: fs.realpathSync(absDir),
      mode: 'worktree',
      baseSha: head,
      branchName: branch && branch !== 'HEAD' ? branch : null,
      baselineTreeHash: treeHash,
      currentTreeHash: treeHash,
      hasChanges: dirtyOut.length > 0,
    });
  };

  await addRepo(shellRepoId, 'shell-root', sourceRepo, dst);
  for (const r of scanned) {
    await addRepo(r.id, r.relPath, r.originalRoot, r.originalRoot);
  }

  const isSingle = entries.length <= 1;
  const snapshot: WorkspaceSnapshot = isSingle
    ? { kind: 'single', treeHash: perRepo[shellRepoId] ?? Object.values(perRepo)[0] ?? '', perRepo }
    : { kind: 'multi', compositeHash: computeCompositeTreeHash(perRepo), perRepo };

  return { snapshot, entries };
}

const handleCtxMap = new WeakMap<FtcWorktreeHandle, HandleReleaseCtx>();

export class FtcWorktreeProvider {
  private readonly defaults: Partial<FtcWorktreeCreateInput>;

  constructor(defaults: Partial<FtcWorktreeCreateInput> = {}) {
    this.defaults = defaults;
  }

  async create(rawInput: FtcWorktreeCreateInput): Promise<FtcWorktreeHandle> {
    const input = { ...this.defaults, ...rawInput } as FtcWorktreeCreateInput;
    const { spec, taskId, runnerId, ftcAdapter, leaseCoordinator, db, stateDir } = input;
    if (!taskId || !runnerId) throw new FtcWorktreeError('INVALID_INPUT', 'missing_owner', 'FtcWorktreeProvider.create requires taskId and runnerId');
    if (!spec || !Array.isArray(spec.repos) || spec.repos.length === 0) {
      throw new FtcWorktreeError('INVALID_INPUT', 'missing_spec_repos', 'FtcWorktreeProvider requires spec.repos');
    }

    const markerRepo = spec.repos.find((r) => fs.existsSync(path.join(r.originalRoot, '.futuclient-root')));
    const sourceRepo = canonicalRealpath(
      markerRepo?.originalRoot
        ?? (fs.existsSync(path.join(spec.workspaceRoot, '.futuclient-root')) ? spec.workspaceRoot : spec.repos[0].originalRoot),
    );
    const shellRepoId = markerRepo?.id ?? spec.repos[0]?.id ?? 'shell';
    const baseRef = input.baseRef ?? 'HEAD';
    const baseSha = (await runGit(['rev-parse', '--verify', baseRef], { cwd: sourceRepo })).stdout.trim();

    ensureTaskRow(db, taskId);
    const stateDirAbs = path.resolve(stateDir);
    const taskRoot = path.join(stateDirAbs, 'tasks', sanitizeSegment(taskId));
    const dst = path.join(taskRoot, 'ws');
    fs.mkdirSync(taskRoot, { recursive: true, mode: 0o700 });
    if (fs.existsSync(dst)) {
      throw new FtcWorktreeError('ALREADY_EXISTS', 'destination_exists', `Ftc worktree destination already exists: ${dst}`);
    }

    const commonDirRaw = (await runGit(['rev-parse', '--git-common-dir'], { cwd: sourceRepo })).stdout.trim();
    const commonDirAbs = path.isAbsolute(commonDirRaw) ? commonDirRaw : path.resolve(sourceRepo, commonDirRaw);
    const commonDirReal = canonicalRealpath(commonDirAbs);

    // Short git-common-meta lease around worktree add metadata write only; released immediately after checkout.
    let metaHandles: LeaseHandle[] = [];
    try {
      metaHandles = await leaseCoordinator.acquire(
        [{ resourceKey: `git-common-meta:${commonDirReal}`, kind: 'git-common-meta' }],
        { ownerTaskId: taskId, runnerId },
        { waitMs: 10_000 },
      );
      await runGit(['worktree', 'add', '--detach', dst, baseSha], { cwd: sourceRepo, timeoutMs: 180_000 });
    } catch (err) {
      throw new FtcWorktreeError('WORKTREE_CREATE_FAILED', 'git_worktree_add_failed', `git worktree add failed: ${(err as Error).message}`);
    } finally {
      if (metaHandles.length > 0) {
        try { await leaseCoordinator.releaseMany(metaHandles); } catch { /* best effort */ }
      }
    }

    let worktreeCreated = true;
    const cleanupWorktreeOnFailure = async () => {
      if (!worktreeCreated) return;
      try {
        await runGit(['worktree', 'remove', '--force', dst], { cwd: sourceRepo, timeoutMs: 60_000 });
        worktreeCreated = false;
      } catch { /* keep for forensics if remove fails */ }
    };

    try {
      const markerPath = path.join(dst, '.futuclient-root');
      if (!fs.existsSync(markerPath) || !fs.statSync(markerPath).isFile()) {
        throw new FtcWorktreeError('INVALID_INPUT', 'futuclient_root_missing', `Expected regular .futuclient-root marker file in shell worktree ${dst}`);
      }

      const auth: FtcAuth = input.auth ?? {};
      const wantNewBranch = Boolean(input.createNewBranch ?? spec.createNewBranch);
      const branch = input.branch ?? spec.branch;
      let ftcResult: Record<string, unknown>;

      if (wantNewBranch) {
        const localOnly = Boolean(auth.localOnly || auth.remoteWrites === 'local-only');
        const allowed = localOnly || auth.remoteWrites === 'task-authorized' || auth.allowRemoteBranchCreate === true || (auth as Record<string, unknown>).allowCreate === true;
        if (!allowed) {
          throw new FtcWorktreeError('POLICY_DENIED', 'create_branch_auth_required', 'New requirement branch creation via ftc create requires explicit auth permission (local-only or task-authorized)');
        }
        const mods = input.fullScopeModules ?? spec.fullScopeModules ?? [];
        const specArg: Record<string, unknown> = {
          branch: branch ?? `wb/${sanitizeSegment(taskId)}`,
          fullScopeModules: [...mods],
          fullScope: true,
          purpose: 'new-requirement',
        };
        ftcResult = await ftcAdapter.createRequirement(dst, specArg, { ...auth, localOnly });
      } else {
        const specArg: Record<string, unknown> = { kind: 'ftc', scope: 'registered' };
        if (branch) specArg.entryBranch = branch;
        if (spec.bootstrap && typeof spec.bootstrap === 'object') {
          for (const [k, v] of Object.entries(spec.bootstrap)) {
            if (v !== undefined && specArg[k] === undefined && k !== 'kind') specArg[k] = v;
          }
        }
        ftcResult = await ftcAdapter.prepareBaseline(dst, specArg, { ...auth, taskId } as FtcAuth);
      }

      const { snapshot, entries } = await computeFtcWorktreeSnapshot(dst, sourceRepo, shellRepoId);
      const compositeOrTree = snapshot.kind === 'multi' ? snapshot.compositeHash : snapshot.treeHash;
      const wsId = `ws_ftc_${crypto.randomUUID().slice(0, 12)}`;
      const now = Date.now();

      db.exec('BEGIN IMMEDIATE;');
      try {
        db.prepare('UPDATE workspace_sets SET state = ?, released_at = ?, updated_at = ? WHERE task_id = ? AND runner_id = ? AND released_at IS NULL')
          .run('superseded', now, now, taskId, runnerId);
        db.prepare(
          'INSERT INTO workspace_sets (id, task_id, runner_id, root_dir, topology, isolation_policy, project_key, state, baseline_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)',
        ).run(wsId, taskId, runnerId, dst, spec.topology, 'ftc-worktree', spec.projectKey, 'active', JSON.stringify({ capturedAt: now, snapshot }), now, now);
        for (const e of entries) {
          db.prepare(
            'INSERT INTO workspace_set_repos (id, workspace_set_id, repo_id, rel_path, original_root, isolated_dir, mode, base_sha, branch_name, baseline_tree_hash, current_tree_hash, has_changes, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)',
          ).run(
            `${wsId}_${e.repoId}`,
            wsId,
            e.repoId,
            e.relPath,
            e.originalRoot,
            e.isolatedDir,
            e.mode,
            e.baseSha,
            e.branchName,
            e.baselineTreeHash,
            e.currentTreeHash,
            e.hasChanges ? 1 : 0,
            now,
            now,
          );
        }
        db.exec('COMMIT;');
      } catch (e) {
        try { db.exec('ROLLBACK;'); } catch { /* ignore */ }
        throw e;
      }

      const handle: FtcWorktreeHandle = {
        id: wsId,
        workspaceSetId: wsId,
        taskId,
        runnerId,
        rootDir: dst,
        dstDir: dst,
        canonicalPath: dst,
        topology: spec.topology,
        isolationPolicy: 'ftc-worktree',
        projectKey: spec.projectKey,
        baseSha,
        snapshot,
        treeHash: compositeOrTree,
        repos: entries,
        boundRepos: entries.map((e) => ({
          repoId: e.repoId,
          relPath: e.relPath,
          originalRoot: e.originalRoot,
          isolatedDir: e.isolatedDir,
          mode: 'worktree' as const,
          baseSha: e.baseSha,
          baselineTreeHash: e.baselineTreeHash,
          hasChanges: e.hasChanges,
          ...(e.branchName ? { branchName: e.branchName } : {}),
        })),
        createdAt: now,
        releasedAt: null,
        async computeSnapshot() {
          const s = await computeFtcWorktreeSnapshot(dst, sourceRepo, shellRepoId);
          handle.snapshot = s.snapshot;
          handle.treeHash = s.snapshot.kind === 'multi' ? s.snapshot.compositeHash : s.snapshot.treeHash;
          return s.snapshot;
        },
        release: async (releaseOpts: { skipBackup?: boolean } = {}) => this.release(handle, releaseOpts),
      };

      handleCtxMap.set(handle, {
        db,
        leaseCoordinator,
        stateDir: stateDirAbs,
        sourceRepo,
        ftcAdapter,
        backupBeforeRelease: input.backupBeforeRelease,
      });
      void ftcResult;
      return handle;
    } catch (err) {
      if (worktreeCreated) await cleanupWorktreeOnFailure();
      throw err;
    }
  }

  async release(
    handleOrId: FtcWorktreeHandle | string,
    opts: { skipBackup?: boolean } = {},
  ): Promise<{ ok: boolean; removed: boolean; alreadyReleased?: boolean }> {
    const handle = typeof handleOrId === 'string' ? undefined : handleOrId;
    const wsId = typeof handleOrId === 'string' ? handleOrId : handleOrId.workspaceSetId;
    const ctx = handle ? handleCtxMap.get(handle) : undefined;
    if (!ctx) throw new FtcWorktreeError('INVALID_INPUT', 'missing_release_context', 'Release requires a handle created by this provider process (ctx recorded in WeakMap)');

    const row = ctx.db.prepare('SELECT * FROM workspace_sets WHERE id = ?').get(wsId) as { id: string; task_id: string; runner_id: string; root_dir: string; released_at: number | null } | undefined;
    if (!row) throw new FtcWorktreeError('NOT_FOUND', 'workspace_set_not_found', `workspace_sets record ${wsId} not found`);
    if (row.released_at !== null) {
      if (handle) handle.releasedAt = row.released_at;
      return { ok: true, removed: false, alreadyReleased: true };
    }

    const isolatedDir = row.root_dir;
    const taskRootReal = canonicalRealpath(path.join(ctx.stateDir, 'tasks', sanitizeSegment(row.task_id)));
    const isolatedReal = fs.existsSync(isolatedDir) ? canonicalRealpath(isolatedDir) : path.resolve(isolatedDir);
    if (!isSameOrDescendant(isolatedReal, taskRootReal) || isolatedReal === taskRootReal) {
      throw new FtcWorktreeError('POLICY_DENIED', 'unsafe_release_path', `Refusing to remove non-task directory: ${isolatedDir}`);
    }

    if (opts.skipBackup !== true && fs.existsSync(isolatedDir)) {
      try {
        if (ctx.backupBeforeRelease) {
          await ctx.backupBeforeRelease(isolatedDir, row.task_id);
        } else {
          const ad = ctx.ftcAdapter as unknown as { backupSlotForFtc?: (dir: string, task: string) => Promise<unknown> } | undefined;
          if (ad && typeof ad.backupSlotForFtc === 'function') {
            await ad.backupSlotForFtc(isolatedDir, row.task_id);
          }
        }
      } catch (err) {
        throw new FtcWorktreeError('BACKUP_FAILED', 'release_backup_failed', `Refusing worktree removal because pre-release backup failed: ${(err as Error).message}`);
      }
    }

    let commonDirReal = '';
    try {
      const raw = (await runGit(['rev-parse', '--git-common-dir'], { cwd: ctx.sourceRepo })).stdout.trim();
      commonDirReal = canonicalRealpath(path.isAbsolute(raw) ? raw : path.resolve(ctx.sourceRepo, raw));
    } catch { /* fallback below */ }

    const handles = await ctx.leaseCoordinator.acquire(
      [{ resourceKey: `git-common-meta:${commonDirReal || ctx.sourceRepo}`, kind: 'git-common-meta' }],
      { ownerTaskId: row.task_id, runnerId: row.runner_id },
      { waitMs: 10_000 },
    );
    try {
      if (fs.existsSync(isolatedDir)) {
        await runGit(['worktree', 'remove', '--force', isolatedDir], { cwd: ctx.sourceRepo, timeoutMs: 120_000 });
      }
    } finally {
      try { await ctx.leaseCoordinator.releaseMany(handles); } catch { /* ignore */ }
    }

    const now = Date.now();
    ctx.db.prepare('UPDATE workspace_sets SET state = ?, released_at = ?, updated_at = ? WHERE id = ?').run('released', now, now, wsId);
    if (handle) handle.releasedAt = now;
    return { ok: true, removed: true };
  }
}

export function createFtcWorktreeProvider(defaults: Partial<FtcWorktreeCreateInput> = {}): FtcWorktreeProvider {
  return new FtcWorktreeProvider(defaults);
}

// ---------------------------------------------------------------------------
// withPooledVerificationResources: build-permit semaphore -> device lease -> reverse release
// ---------------------------------------------------------------------------

export interface PooledVerificationResourceOptions {
  leaseCoordinator: LeaseCoordinator;
  deviceBroker?: { acquire(input: any): Promise<DeviceLease>; release(leaseId: string, opts?: any): Promise<any> } | undefined;
  stateDir?: string | undefined;
  machineHeavyBuildSlots?: number | undefined;
  taskId: string;
  runnerId: string;
  deviceRequirement?: DeviceRequirement | Record<string, unknown> | undefined;
  deviceTtlMs?: number | undefined;
  slotId?: string | undefined;
  derivedDataRoot?: string | undefined;
  maxWaitMs?: number | undefined;
  acquireOrderLog?: string[] | undefined;
  run?: ((ctx: PooledVerificationResources) => Promise<unknown> | unknown) | undefined;
}

export interface PooledVerificationResources {
  permitLease: LeaseHandle;
  permitSlotIndex: number;
  deviceLease?: DeviceLease | undefined;
  derivedDataPath: string;
}

export async function withPooledVerificationResources<T>(
  optsOrArgs: PooledVerificationResourceOptions,
  fn?: (ctx: PooledVerificationResources) => Promise<T> | T,
): Promise<T> {
  const opts = optsOrArgs;
  const run = fn ?? (opts.run as ((ctx: PooledVerificationResources) => Promise<T> | T) | undefined);
  if (typeof run !== 'function') throw new Error('withPooledVerificationResources requires a callback function');

  let slots = opts.machineHeavyBuildSlots;
  if (slots === undefined && opts.stateDir) {
    const cfgPath = path.join(opts.stateDir, 'pool-runtime-config.json');
    if (fs.existsSync(cfgPath)) {
      try {
        const parsed = JSON.parse(fs.readFileSync(cfgPath, 'utf8')) as { machineHeavyBuildSlots?: number };
        if (typeof parsed.machineHeavyBuildSlots === 'number') slots = parsed.machineHeavyBuildSlots;
      } catch { /* ignore optional config parse error */ }
    }
  }
  ensureTaskRow((opts.leaseCoordinator as unknown as { db?: DatabaseSync }).db, opts.taskId);
  const slotCount = Math.max(1, Math.floor(slots ?? 2));
  const maxWaitMs = Math.max(0, opts.maxWaitMs ?? 5_000);
  const deadline = Date.now() + maxWaitMs;

  let permitHandles: LeaseHandle[] | null = null;
  let permitSlotIndex = -1;
  while (!permitHandles) {
    for (let i = 0; i < slotCount; i++) {
      try {
        const h = await opts.leaseCoordinator.acquire(
          [{ resourceKey: `build-permit:heavy:${i}`, kind: 'build-permit' }],
          { ownerTaskId: opts.taskId, runnerId: opts.runnerId },
          { waitMs: 0 },
        );
        permitHandles = h;
        permitSlotIndex = i;
        opts.acquireOrderLog?.push(`acquire:permit:${i}`);
        break;
      } catch (err) {
        const e = err as { code?: string; domainCode?: string };
        if (e.code !== 'WORKTREE_BUSY' && e.domainCode !== 'WORKTREE_BUSY') throw err;
      }
    }
    if (permitHandles) break;
    if (Date.now() >= deadline) {
      const busy = new Error(`build-permit exhausted after ${maxWaitMs}ms (slots=${slotCount})`) as Error & { code: string; reasonCode: string };
      busy.code = 'WORKTREE_BUSY';
      busy.reasonCode = 'build_permit_exhausted';
      throw busy;
    }
    await new Promise((r) => setTimeout(r, 15));
  }

  const permitLease = permitHandles[0];
  let deviceLease: DeviceLease | undefined;

  try {
    if (opts.deviceBroker) {
      deviceLease = await opts.deviceBroker.acquire({
        requirement: opts.deviceRequirement ?? { platform: 'ios' },
        owner: { taskId: opts.taskId, runnerId: opts.runnerId },
        ttlMs: opts.deviceTtlMs ?? 60_000,
      });
      opts.acquireOrderLog?.push('acquire:device');
    }
    const slotLabel = opts.slotId ?? (deviceLease?.deviceId ?? opts.taskId);
    const derivedDataRoot = opts.derivedDataRoot ?? path.join(os.homedir(), '.workbench', 'derived-data');
    const derivedDataPath = path.join(derivedDataRoot, slotLabel);
    fs.mkdirSync(derivedDataPath, { recursive: true });

    return await run({ permitLease, permitSlotIndex, deviceLease, derivedDataPath });
  } finally {
    try {
      if (deviceLease && opts.deviceBroker) {
        try {
          await opts.deviceBroker.release(deviceLease.leaseId, { fencingToken: deviceLease.fencingToken, finalState: 'clean' });
          opts.acquireOrderLog?.push('release:device');
        } catch {
          opts.acquireOrderLog?.push('release:device:error');
        }
      }
    } finally {
      try {
        await opts.leaseCoordinator.releaseMany([permitLease]);
        opts.acquireOrderLog?.push('release:permit');
      } catch { /* best effort permit release */ }
    }
  }
}

// ---------------------------------------------------------------------------
// Pool control service adapter for pool.* control specs (shared with M3-DMN-01 composition).
// ---------------------------------------------------------------------------

export interface PoolControlServiceDeps {
  broker: DirectoryPoolBroker;
  defaultRunnerId?: string;
}

function plainSlotSummary(s: PoolSlot): Record<string, unknown> {
  return {
    id: s.id,
    slotId: s.id,
    poolId: s.poolId,
    displayName: s.displayName,
    name: s.displayName,
    canonicalPath: s.canonicalPath,
    ownership: s.ownership,
    state: s.state,
    enabled: s.enabled,
    drainAfterRelease: s.drainAfterRelease,
    fencingGeneration: s.fencingGeneration,
    currentLeaseId: s.currentLeaseId ?? null,
    tags: [...s.tags],
    modules: [...s.modules],
    baselineBranch: s.baseline.repos[0]?.branchName ?? null,
  };
}

export function createPoolControlService(deps: PoolControlServiceDeps): PoolControlServiceLike {
  const broker = deps.broker;
  const db: DatabaseSync | undefined = broker.db;
  const runBackupRestoreHealth = (broker as unknown as {
    runBackupRestoreHealth?: (input: Record<string, unknown>) => Promise<{ ok: boolean; reasonCode?: string; detail?: string; backupId?: string; health: Record<string, unknown> }>;
  }).runBackupRestoreHealth;

  return {
    async list(input?: { poolId?: string }) {
      const filter: { poolId?: string } = {};
      if (input?.poolId) filter.poolId = input.poolId;
      const slots = broker.listSlots(filter).map(plainSlotSummary);
      return { ok: true, slots, total: slots.length };
    },
    async import(input: { dir: string; ownership: 'dedicated' | 'borrowed'; name?: string; poolId?: string; projectKey?: string; slotDirs?: string[] }) {
      const rawDir = path.resolve(input.dir);
      const isSingleGitDir = fs.existsSync(path.join(rawDir, '.git'));
      const parentDir = isSingleGitDir ? path.dirname(rawDir) : rawDir;
      const slotDirs = input.slotDirs ?? (isSingleGitDir ? [path.basename(rawDir)] : undefined);
      const projectKey = input.projectKey ?? input.poolId ?? 'default';
      const imp = broker.importPool({
        projectKey,
        runnerId: deps.defaultRunnerId ?? 'local',
        name: input.name ?? projectKey,
        parentDir,
        ownership: input.ownership,
        ...(slotDirs !== undefined ? { slotDirs } : {}),
      });
      return {
        ok: true,
        poolId: imp.poolId,
        importedCount: imp.importedCount,
        slots: imp.slots.map(plainSlotSummary),
        admissionRequired: true,
        message: '目录已导入，默认处于 admission_pending（未准入，enabled=false），不会自动派发任务；请通过 pool.admit 准入。',
      };
    },
    async admit(input: { slotId: string; confirmDirtyBaseline?: boolean }) {
      const r = await broker.admit(input.slotId, input.confirmDirtyBaseline !== undefined ? { confirmDirtyBaseline: input.confirmDirtyBaseline } : {});
      return { ...r, slot: r.slot ? plainSlotSummary(r.slot as PoolSlot) : null };
    },
    async disable(input: { slotId: string; reason?: string; quarantine?: boolean }) {
      const s = input.quarantine ? broker.quarantine(input.slotId, input.reason ?? 'pool.disable quarantine') : broker.disable(input.slotId);
      return { ok: true, slot: plainSlotSummary(s) };
    },
    async drain(input: { slotId: string; drainAfterRelease?: boolean; undrain?: boolean }) {
      const s = broker.drain(input.slotId, input.undrain ? false : (input.drainAfterRelease ?? true));
      return { ok: true, slot: plainSlotSummary(s) };
    },
    async undrain(input: { slotId: string }) {
      const s = broker.drain(input.slotId, false);
      return { ok: true, slot: plainSlotSummary(s) };
    },
    async quarantine(input: { slotId: string; reason?: string }) {
      const s = broker.quarantine(input.slotId, input.reason ?? 'pool.quarantine');
      return { ok: true, slot: plainSlotSummary(s) };
    },
    async reconcile(input: { slotId: string }) {
      const slotBefore = broker.getSlot(input.slotId);
      if (slotBefore.state === 'available' && slotBefore.enabled) {
        return { ok: true, restored: true, alreadyAvailable: true, state: 'available', slot: plainSlotSummary(slotBefore) };
      }
      const runner = runBackupRestoreHealth;
      if (typeof runner !== 'function' || !db) {
        return { ok: false, restored: false, state: slotBefore.state, reason: 'reconcile_health_runner_unavailable', slot: plainSlotSummary(slotBefore) };
      }
      const row = db.prepare('SELECT * FROM pool_slots WHERE id = ?').get(input.slotId) as Record<string, unknown> | undefined;
      if (!row) throw new Error(`slot ${input.slotId} not found`);

      const leaseRows = db.prepare('SELECT id FROM resource_leases WHERE pool_slot_id = ? AND released_at IS NULL').all(input.slotId) as Array<{ id: string }>;
      const evalRes = await runner.call(broker, {
        slotRow: row,
        leaseIds: leaseRows.map((r) => r.id),
        leaseId: leaseRows[0]?.id ?? `reconcile_${input.slotId}`,
        taskId: 'pool-reconcile',
        cleanupPolicy: 'bundle-and-restore',
        initialBackupKind: 'quarantine',
      });

      const now = Date.now();
      if (evalRes.ok) {
        db.prepare("UPDATE pool_slots SET state = 'available', enabled = 1, drain_after_release = 0, current_lease_id = NULL, last_health_json = ?, updated_at = ? WHERE id = ?")
          .run(JSON.stringify(evalRes.health ?? {}), now, input.slotId);
      } else {
        db.prepare("UPDATE pool_slots SET state = 'quarantined', enabled = 0, current_lease_id = NULL, last_health_json = ?, updated_at = ? WHERE id = ?")
          .run(JSON.stringify({ ...evalRes.health, reasonCode: evalRes.reasonCode ?? 'reconcile_failed' }), now, input.slotId);
      }
      const after = broker.getSlot(input.slotId);
      return {
        ok: evalRes.ok,
        restored: after.state === 'available',
        state: after.state,
        reason: evalRes.reasonCode ?? null,
        detail: evalRes.detail ?? null,
        slot: plainSlotSummary(after),
      };
    },
    async inspect(input: { slotId: string }) {
      const slot = broker.getSlot(input.slotId);
      const backups = broker.listSlotBackups(input.slotId).map((b) => ({
        id: b.backupId,
        backupId: b.backupId,
        backupKind: b.backupKind,
        tier: b.tier,
        createdAt: b.createdAt,
        notice: b.notice,
        restorable: b.restorable,
        blobAvailable: b.blobAvailable,
        sha256s: (b.manifest?.bundleSha256s ?? []),
      }));
      const activeLeases = db
        ? db.prepare('SELECT id, owner_task_id AS ownerTaskId, fencing_token AS fencingToken, state FROM resource_leases WHERE pool_slot_id = ? AND released_at IS NULL').all(input.slotId)
        : [];
      const bundleShas = backups.flatMap((b) => b.sha256s).slice(0, 5);
      const restoreGuidance = bundleShas.length > 0
        ? `从 CAS 提取 bundle 后执行 git bundle verify 与 git fetch 恢复：sha256=${bundleShas.join(', ')}`
        : '当前无可用增量 bundle 备份。';
      return {
        ok: true,
        slot: plainSlotSummary(slot),
        activeLeases,
        backups,
        restoreGuidance,
      };
    },
  };
}
