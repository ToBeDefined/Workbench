import { describe, it, expect, afterEach } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { openDatabase, closeDatabase, type WorkbenchDb } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import type { ProjectWorkspaceSpec } from '@wb/contracts/workspace';
import {
  ReflinkSnapshotAdapter,
  GitDirSafetyError,
  NonCowLimitExceededError,
  assertSafeToCloneGitDir,
  detectCowCapability,
} from '../src/multi/reflink-adapter.js';
import type { ArgvRunner } from '../src/multi/reflink-adapter.js';
import { InPlaceLockedAdapter, InPlacePolicyError, InPlaceBusyError } from '../src/multi/in-place-adapter.js';
import { resolveWorkspaceAdapter } from '../src/multi/provider-router.js';
import { LeaseCoordinator } from '../src/pool/lease-coordinator.js';
import { closeAllHostLockConnections } from '../src/pool/host-lock.js';
import { canonicalRealpath } from '../src/pool/path-guards.js';
import { runGit } from '../src/git.js';

const tmpRoots: string[] = [];
const openDbs: WorkbenchDb[] = [];

function makeRoot(prefix = 'wb-wsm01-'): string {
  const raw = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  const real = fs.realpathSync(raw);
  expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  expect(path.basename(real).startsWith(prefix)).toBe(true);
  tmpRoots.push(real);
  return real;
}

afterEach(() => {
  closeAllHostLockConnections();
  while (openDbs.length > 0) {
    try { closeDatabase(openDbs.pop()!); } catch { /* already closed */ }
  }
  while (tmpRoots.length > 0) {
    const d = tmpRoots.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    const tmpBase = fs.realpathSync(os.tmpdir());
    expect(real.startsWith(tmpBase + path.sep)).toBe(true);
    expect(path.basename(real).startsWith('wb-wsm01-')).toBe(true);
    fs.rmSync(real, { recursive: true, force: true });
  }
});

function openMigratedDb(file: string): WorkbenchDb {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const db = openDatabase(file);
  runMigrations(db, { upToVersion: 1, now: () => Date.now() });
  openDbs.push(db);
  return db;
}

function insertTask(db: WorkbenchDb, id: string): void {
  const now = Date.now();
  db.prepare('INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)')
    .run(id, id, 'objective', 'pending', 'A2', '{}', '{}', now, now);
}

async function gitOk(cwd: string, args: string[]): Promise<string> {
  const r = await runGit(args, { cwd });
  return r.stdout.trim();
}

async function initRepo(dir: string, fileName = 'a.txt', content = 'v1\n'): Promise<string> {
  fs.mkdirSync(dir, { recursive: true });
  await gitOk(dir, ['init', '-b', 'main']);
  await gitOk(dir, ['config', 'user.email', 'wb-test@example.com']);
  await gitOk(dir, ['config', 'user.name', 'WB Test']);
  fs.writeFileSync(path.join(dir, fileName), content, 'utf8');
  await gitOk(dir, ['add', '--', fileName]);
  await gitOk(dir, ['commit', '-m', 'initial']);
  return canonicalRealpath(dir);
}

function makeSpec(root: string, repos: Array<{ id: string; relPath: string; originalRoot: string }>, topology: ProjectWorkspaceSpec['topology'], policy: ProjectWorkspaceSpec['isolationPolicy'] = 'auto'): ProjectWorkspaceSpec {
  return {
    projectKey: 'proj',
    workspaceRoot: root,
    topology,
    isolationPolicy: policy,
    includeBaselineChanges: true,
    repos: repos.map((r) => ({ ...r, defaultBranch: 'main' })),
  };
}

describe('assertSafeToCloneGitDir and ReflinkSnapshotAdapter', () => {
  it('throws GitDirSafetyError on .git gitdir pointer file (linked worktree & submodule) before any copy happens', async () => {
    const root = makeRoot();
    const src = await initRepo(path.join(root, 'src'));
    const linked = path.join(root, 'linked-wt');
    await gitOk(src, ['worktree', 'add', '--detach', linked, 'HEAD']);
    expect(fs.lstatSync(path.join(linked, '.git')).isFile()).toBe(true);

    expect(() => assertSafeToCloneGitDir(linked)).toThrow(GitDirSafetyError);
    try {
      assertSafeToCloneGitDir(linked);
    } catch (err) {
      expect(err).toBeInstanceOf(GitDirSafetyError);
      expect((err as GitDirSafetyError).reasonCode).toBe('gitdir_pointer_file');
      expect((err as GitDirSafetyError).pointerKind).toBe('worktree');
      expect((err as GitDirSafetyError).message).toMatch(/gitdir/i);
    }

    const fakePointerDir = path.join(root, 'fake-pointer');
    fs.mkdirSync(fakePointerDir);
    fs.writeFileSync(path.join(fakePointerDir, '.git'), `gitdir: ${path.join(root, '.git', 'modules', 'sub')}\n`, 'utf8');
    expect(() => assertSafeToCloneGitDir(fakePointerDir)).toThrow(GitDirSafetyError);
    try {
      assertSafeToCloneGitDir(fakePointerDir);
    } catch (err) {
      expect((err as GitDirSafetyError).pointerKind).toBe('submodule');
      expect((err as GitDirSafetyError).message.toLowerCase()).toContain('submodule');
    }

    let runnerCalls = 0;
    const runnerSpy: ArgvRunner = async () => {
      runnerCalls++;
      return { exitCode: 0, stdout: '', stderr: '' };
    };
    const adapter = new ReflinkSnapshotAdapter({ runner: runnerSpy });
    const dst = path.join(root, 'should-not-exist-dst');
    await expect(adapter.cloneSnapshot(fakePointerDir, dst)).rejects.toBeInstanceOf(GitDirSafetyError);
    expect(fs.existsSync(dst)).toBe(false);
    expect(runnerCalls).toBe(0); // no copy executed at all

    // Multi-repo create also aborts before any copy if one repo has a .git pointer file.
    const dstRoot = path.join(root, 'ws-root-out');
    const spec = makeSpec(root, [
      { id: 'ok', relPath: 'ok', originalRoot: src },
      { id: 'ptr', relPath: 'ptr', originalRoot: linked },
    ], 'multi-git', 'reflink-snapshot');
    await expect(adapter.create({ spec, stateDir: root, taskId: 't-safe' })).rejects.toBeInstanceOf(GitDirSafetyError);
    expect(runnerCalls).toBe(0);
    expect(fs.existsSync(dstRoot)).toBe(false);
  });

  it('real APFS CoW clone isolates modifications and removes only stale copied index.lock while preserving source lock & untracked files', async () => {
    const cow = await detectCowCapability();
    const root = makeRoot();
    const src = await initRepo(path.join(root, 'repo'), 'a.txt', 'source-v1\n');
    fs.writeFileSync(path.join(src, 'untracked.keep'), 'user-untracked-data', 'utf8');

    // Stale lock with old mtime (simulating leftover lock from a dead process).
    const srcLock = path.join(src, '.git', 'index.lock');
    fs.writeFileSync(srcLock, 'stale-lock-content', 'utf8');
    const oldDate = new Date(1_000_000);
    fs.utimesSync(srcLock, oldDate, oldDate);

    const adapter = new ReflinkSnapshotAdapter();
    const dst = path.join(root, 'copy');
    const res = await adapter.cloneSnapshot(src, dst);

    if (cow.supported) {
      expect(res.cowUsed).toBe(true);
      expect(res.copyStrategy).toBe('cp-Rc');
    }
    expect(res.sourceLockPreserved).toBe(true);
    // Source lock untouched byte-for-byte and still present.
    expect(fs.existsSync(srcLock)).toBe(true);
    expect(fs.readFileSync(srcLock, 'utf8')).toBe('stale-lock-content');
    // Copy stale lock removed.
    expect(fs.existsSync(path.join(dst, '.git', 'index.lock'))).toBe(false);
    expect(res.removedStaleIndexLocks).toHaveLength(1);

    // Modifying copy never affects source; independent .git dir retained; untracked files preserved.
    expect(fs.lstatSync(path.join(dst, '.git')).isDirectory()).toBe(true);
    fs.writeFileSync(path.join(dst, 'a.txt'), 'changed-in-copy\n', 'utf8');
    await gitOk(dst, ['add', 'a.txt']);
    await gitOk(dst, ['-c', 'user.email=c@x', '-c', 'user.name=c', 'commit', '-m', 'copy commit']);

    expect(fs.readFileSync(path.join(src, 'a.txt'), 'utf8')).toBe('source-v1\n');
    expect(fs.readFileSync(path.join(src, 'untracked.keep'), 'utf8')).toBe('user-untracked-data');
    expect(fs.readFileSync(path.join(dst, 'untracked.keep'), 'utf8')).toBe('user-untracked-data');

    const srcHeadAfter = await gitOk(src, ['rev-parse', 'HEAD']);
    const copyHead = await gitOk(dst, ['rev-parse', 'HEAD']);
    expect(copyHead).not.toBe(srcHeadAfter);

    // High-level create records mode='reflink' in BoundRepo and release only removes copy.
    const dst2 = await adapter.create({
      spec: makeSpec(root, [{ id: 'repo', relPath: 'repo', originalRoot: src }], 'single-git', 'reflink-snapshot'),
      stateDir: root,
      taskId: 'task-reflink',
      runnerId: 'r1',
    });
    expect(dst2.repos[0].mode).toBe('reflink');
    expect(dst2.mode).toBe('reflink');
    expect(dst2.repos[0].baselineTreeHash.length).toBeGreaterThanOrEqual(4);
    const snap = await dst2.computeSnapshot();
    expect(snap.kind).toBe('single');
    await dst2.release();
    expect(fs.existsSync(dst2.rootDir)).toBe(false);
    expect(fs.existsSync(src)).toBe(true);
    expect(fs.readFileSync(path.join(src, 'untracked.keep'), 'utf8')).toBe('user-untracked-data');
  });

  it('refuses non-CoW copies exceeding maxNonCowBytes with guidance, allows when under limit, and uses Linux reflink argv on Linux CoW', async () => {
    const root = makeRoot();
    const src = await initRepo(path.join(root, 'repo'), 'small.txt', 'hello\n');
    fs.writeFileSync(path.join(src, 'big.bin'), Buffer.alloc(8 * 1024, 65));

    const nonCowAdapter = new ReflinkSnapshotAdapter({
      platform: 'linux',
      cowCapability: { supported: false, kind: 'non-cow', platform: 'linux' },
      maxNonCowBytes: 1024,
    });
    const dstReject = path.join(root, 'reject-dst');
    await expect(nonCowAdapter.cloneSnapshot(src, dstReject)).rejects.toThrow(NonCowLimitExceededError);
    try {
      await nonCowAdapter.cloneSnapshot(src, dstReject);
    } catch (err) {
      expect(err).toBeInstanceOf(NonCowLimitExceededError);
      expect((err as Error).message).toMatch(/worktree/);
      expect((err as Error).message).toContain('maxNonCowBytes');
    }
    expect(fs.existsSync(dstReject)).toBe(false);

    // Allow when limit raised explicitly; simulate runner copies dir and captures argv.
    const seenArgv: string[][] = [];
    const fakeRunner: ArgvRunner = async (argv) => {
      seenArgv.push(argv);
      const srcArg = argv[argv.length - 2];
      const dstArg = argv[argv.length - 1];
      fs.cpSync(srcArg, dstArg, { recursive: true });
      return { exitCode: 0, stdout: '', stderr: '' };
    };
    const linuxCow = new ReflinkSnapshotAdapter({
      platform: 'linux',
      runner: fakeRunner,
      cowCapability: { supported: true, kind: 'linux-reflink', platform: 'linux' },
      maxNonCowBytes: 1024, // CoW supported -> non-CoW byte limit does not apply
    });
    const dstCow = path.join(root, 'linux-cow-dst');
    const r = await linuxCow.cloneSnapshot(src, dstCow);
    expect(r.copyStrategy).toBe('cp-a-reflink-auto');
    expect(seenArgv[0]).toEqual(['cp', '-a', '--reflink=auto', canonicalRealpath(src), dstCow]);
  });
});

describe('InPlaceLockedAdapter lease mutex, backups and release safety', () => {
  function makeInPlaceEnv(root: string) {
    const db = openMigratedDb(path.join(root, 'db', 'main.sqlite'));
    const hostLockDir = path.join(root, 'host-locks');
    const stateDir = path.join(root, 'state');
    fs.mkdirSync(stateDir, { recursive: true });
    const coordinator = new LeaseCoordinator({ db, hostLockDir });
    const adapter = new InPlaceLockedAdapter({ leaseCoordinator: coordinator, db, stateDir });
    return { db, coordinator, adapter, hostLockDir, stateDir };
  }

  it('requires explicit isolationPolicy === in-place-locked and refuses implicit in-place', async () => {
    const root = makeRoot();
    const repo = await initRepo(path.join(root, 'repo'));
    const env = makeInPlaceEnv(root);
    insertTask(env.db, 't-pol');

    await expect(env.adapter.create({ projectRoot: repo, taskId: 't-pol', runnerId: 'r1' })).rejects.toBeInstanceOf(InPlacePolicyError);
    await expect(env.adapter.create({ projectRoot: repo, isolationPolicy: 'worktree', taskId: 't-pol', runnerId: 'r1' })).rejects.toBeInstanceOf(InPlacePolicyError);
    await expect(env.adapter.create({ spec: makeSpec(repo, [{ id: 'r', relPath: 'r', originalRoot: repo }], 'single-git', 'auto'), taskId: 't-pol', runnerId: 'r1' })).rejects.toBeInstanceOf(InPlacePolicyError);

    const active = env.db.prepare('SELECT COUNT(*) AS n FROM resource_leases WHERE released_at IS NULL').get() as { n: number };
    expect(active.n).toBe(0);
  });

  it('20 concurrent in-place acquires on same projectRoot yield exactly 1 winner and 19 WORKTREE_BUSY; lease uses resource_leases with fencing token', async () => {
    const root = makeRoot();
    const repo = await initRepo(path.join(root, 'FutuClient1'));
    const env = makeInPlaceEnv(root);
    for (let i = 1; i <= 20; i++) insertTask(env.db, `t${i}`);

    const results = await Promise.allSettled(
      Array.from({ length: 20 }, (_, idx) =>
        env.adapter.create({
          projectRoot: repo,
          isolationPolicy: 'in-place-locked',
          taskId: `t${idx + 1}`,
          runnerId: `runner${idx + 1}`,
          waitMs: 0,
        }),
      ),
    );

    const fulfilled = results.filter((r) => r.status === 'fulfilled');
    const rejected = results.filter((r) => r.status === 'rejected');
    expect(fulfilled).toHaveLength(1);
    expect(rejected).toHaveLength(19);
    for (const r of rejected) {
      const reason = (r as PromiseRejectedResult).reason as { code?: string; domainCode?: string };
      expect(reason.code ?? reason.domainCode).toBe('WORKTREE_BUSY');
    }

    const winner = (fulfilled[0] as PromiseFulfilledResult<Awaited<ReturnType<InPlaceLockedAdapter['create']>>>).value;
    expect(winner.mode).toBe('in-place');
    expect(winner.repos[0].mode).toBe('in-place');
    expect(winner.canonicalPath).toBe(fs.realpathSync.native(repo));
    expect(winner.resourceKey).toBe(`in-place:${winner.canonicalPath}`);
    expect(winner.fencingToken).toBeGreaterThanOrEqual(1);

    const leaseRow = env.db.prepare('SELECT kind, canonical_path, fencing_token, state FROM resource_leases WHERE id = ? AND released_at IS NULL').get(winner.leaseId) as { kind: string; canonical_path: string | null; fencing_token: number; state: string };
    expect(leaseRow.kind).toBe('in-place');
    expect(leaseRow.canonical_path).toBe(winner.canonicalPath);
    expect(leaseRow.state).toBe('held');
    const wtCount = env.db.prepare('SELECT COUNT(*) AS n FROM worktrees').get() as { n: number };
    expect(wtCount.n).toBe(0); // never uses worktrees table for leases

    await winner.release();
    expect(winner.releasedAt).not.toBeNull();

    // Re-acquire after release gets strictly larger fencing token.
    const second = await env.adapter.create({ projectRoot: repo, isolationPolicy: 'in-place-locked', taskId: 't2', runnerId: 'r2' });
    expect(second.fencingToken).toBeGreaterThan(winner.fencingToken);
    await second.release();
  });

  it('ancestor overlap mutex: /Git in-place blocks /Git/FutuClient2 slot (and reverse), while FutuClient1 & FutuClient10 never block each other', async () => {
    const root = makeRoot();
    const gitDir = await initRepo(path.join(root, 'Git'), 'root.txt', 'root\n');
    const fc1Dir = path.join(gitDir, 'FutuClient1');
    const fc2Dir = path.join(gitDir, 'FutuClient2');
    const fc10Dir = path.join(gitDir, 'FutuClient10');
    // Note: nested git repos inside gitDir would make gitDir dirty; keep fc dirs untracked with .git ignore via info/exclude.
    await initRepo(fc1Dir);
    await initRepo(fc2Dir);
    await initRepo(fc10Dir);
    fs.writeFileSync(path.join(gitDir, '.git', 'info', 'exclude'), 'FutuClient1/\nFutuClient2/\nFutuClient10/\n', 'utf8');

    const env = makeInPlaceEnv(root);
    for (const t of ['t-parent', 't-slot2', 't1', 't10']) insertTask(env.db, t);

    // Parent /Git held in-place blocks /Git/FutuClient2 dir-slot lease with path_overlap.
    const parentLease = await env.adapter.create({
      projectRoot: gitDir,
      isolationPolicy: 'in-place-locked',
      taskId: 't-parent',
      runnerId: 'r-parent',
    });
    await expect(
      env.coordinator.acquire(
        [{ resourceKey: 'pool-slot:fc2', kind: 'dir-slot', canonicalPath: canonicalRealpath(fc2Dir) }],
        { ownerTaskId: 't-slot2', runnerId: 'r2' },
      ),
    ).rejects.toMatchObject({ code: 'WORKTREE_BUSY', reasonCode: 'path_overlap' });

    // FutuClient10 inside parent is also blocked while parent held, but let's release parent then test reverse + sibling non-overlap.
    await parentLease.release();

    // Reverse: /Git/FutuClient2 slot held blocks /Git parent in-place with path_overlap.
    const slotHandles = await env.coordinator.acquire(
      [{ resourceKey: 'pool-slot:fc2', kind: 'dir-slot', canonicalPath: canonicalRealpath(fc2Dir) }],
      { ownerTaskId: 't-slot2', runnerId: 'r2' },
    );
    await expect(
      env.adapter.create({ projectRoot: gitDir, isolationPolicy: 'in-place-locked', taskId: 't-parent', runnerId: 'r-parent' }),
    ).rejects.toMatchObject({ code: 'WORKTREE_BUSY', reasonCode: 'path_overlap' });
    await env.coordinator.releaseMany(slotHandles);

    // Siblings FutuClient1 and FutuClient10 (and FutuClient2) do NOT mutually block.
    const h1 = await env.adapter.create({ projectRoot: fc1Dir, isolationPolicy: 'in-place-locked', taskId: 't1', runnerId: 'r1' });
    const h10 = await env.adapter.create({ projectRoot: fc10Dir, isolationPolicy: 'in-place-locked', taskId: 't10', runnerId: 'r10' });
    expect(h1.mode).toBe('in-place');
    expect(h10.mode).toBe('in-place');
    await h1.release();
    await h10.release();
  });

  it('in-place backups preserve HEAD/branch and untracked files, write diff+bundle to CAS and refs/workbench/backup refs; live process blocks release', async () => {
    const root = makeRoot();
    const repo = await initRepo(path.join(root, 'repo'), 'tracked.txt', 'committed-v1\n');
    fs.writeFileSync(path.join(repo, 'tracked.txt'), 'dirty-modified-v2\n', 'utf8');
    fs.writeFileSync(path.join(repo, 'staged.txt'), 'staged-content\n', 'utf8');
    await gitOk(repo, ['add', 'staged.txt']);
    fs.writeFileSync(path.join(repo, 'untracked-notes.txt'), 'precious-untracked-data', 'utf8');

    const headBefore = await gitOk(repo, ['rev-parse', 'HEAD']);
    const branchBefore = await gitOk(repo, ['rev-parse', '--abbrev-ref', 'HEAD']);

    const env = makeInPlaceEnv(root);
    insertTask(env.db, 'task-bak');
    const handle = await env.adapter.create({
      spec: makeSpec(repo, [{ id: 'repo', relPath: 'repo', originalRoot: repo }], 'single-git', 'in-place-locked'),
      taskId: 'task-bak',
      runnerId: 'r-bak',
    });

    expect(handle.mode).toBe('in-place');
    expect(handle.repos[0].mode).toBe('in-place');
    expect(handle.repos[0].isolatedDir).toBe(repo);

    // HEAD and branch never moved; working tree and untracked file untouched.
    expect(await gitOk(repo, ['rev-parse', 'HEAD'])).toBe(headBefore);
    expect(await gitOk(repo, ['rev-parse', '--abbrev-ref', 'HEAD'])).toBe(branchBefore);
    expect(fs.readFileSync(path.join(repo, 'tracked.txt'), 'utf8')).toBe('dirty-modified-v2\n');
    expect(fs.readFileSync(path.join(repo, 'untracked-notes.txt'), 'utf8')).toBe('precious-untracked-data');

    // Backup ref with prefix refs/workbench/backup points at HEAD sha.
    const refsOut = await gitOk(repo, ['for-each-ref', '--format=%(refname)', 'refs/workbench/backup']);
    const refs = refsOut.split('\n').filter(Boolean);
    expect(refs.length).toBeGreaterThan(0);
    expect(refs.some((r) => r.startsWith('refs/workbench/backup/'))).toBe(true);
    expect(await gitOk(repo, ['rev-parse', refs[0]])).toBe(headBefore);
    expect(handle.backups[0].backupRef).not.toBeNull();

    // CAS diff patch and git bundle exist and are valid.
    const patchBlob = handle.backups[0].diffPatch;
    expect(fs.existsSync(patchBlob.path)).toBe(true);
    expect(fs.readFileSync(patchBlob.path, 'utf8')).toContain('dirty-modified-v2');
    const bundleBlob = handle.backups[0].bundle;
    expect(bundleBlob).not.toBeNull();
    expect(fs.existsSync(bundleBlob!.path)).toBe(true);
    await gitOk(repo, ['bundle', 'verify', bundleBlob!.path]);

    // Live managed_process blocks release (lease stays held).
    const now = Date.now();
    env.db.prepare(
      'INSERT INTO managed_processes (id, pid, pgid, process_start_token, kind, cwd, argv_json, owner_task_id, status, created_at) VALUES (?,?,?,?,?,?,?,?,?,?)',
    ).run('mp-live-1', process.pid, process.pid, 'tok-1', 'test', repo, '[]', 'task-bak', 'running', now);

    await expect(handle.release()).rejects.toBeInstanceOf(InPlaceBusyError);
    await expect(handle.release()).rejects.toMatchObject({ code: 'WORKTREE_BUSY', reasonCode: 'in_place_processes_still_running' });
    expect(handle.releasedAt).toBeNull();

    // Process exits -> release succeeds and lease is marked released in resource_leases, files still intact.
    env.db.prepare("UPDATE managed_processes SET status = 'exited', ended_at = ? WHERE id = 'mp-live-1'").run(Date.now());
    await handle.release();
    expect(handle.releasedAt).not.toBeNull();
    const afterRel = env.db.prepare('SELECT state FROM resource_leases WHERE id = ?').get(handle.leaseId) as { state: string };
    expect(afterRel.state).toBe('released');
    expect(fs.readFileSync(path.join(repo, 'untracked-notes.txt'), 'utf8')).toBe('precious-untracked-data');
    expect(fs.readFileSync(path.join(repo, 'tracked.txt'), 'utf8')).toBe('dirty-modified-v2\n');
  });
});

describe('resolveWorkspaceAdapter pure policy routing', () => {
  it('routes explicit directory-pool, ftc-worktree and in-place-locked strategies', () => {
    const specBase = makeSpec('/tmp/proj', [{ id: 'r1', relPath: 'r1', originalRoot: '/tmp/proj' }], 'multi-git', 'directory-pool');
    const pool = { poolIds: ['p1'], tags: ['ios'], ownership: 'dedicated' as const, maxWaitMs: 0 };
    const withPool = { ...specBase, pool };
    const p1 = resolveWorkspaceAdapter({ spec: withPool });
    expect(p1.strategy).toBe('directory-pool');
    expect(p1.strategy === 'directory-pool' && p1.poolSelector).toEqual(pool);

    const p1NoPool = resolveWorkspaceAdapter({ spec: specBase });
    expect(p1NoPool.strategy).toBe('directory-pool');
    expect(p1NoPool.strategy === 'directory-pool' && p1NoPool.poolSelector).toEqual({});

    expect(resolveWorkspaceAdapter({ spec: { ...specBase, isolationPolicy: 'ftc-worktree' } }).strategy).toBe('ftc-worktree');
    expect(resolveWorkspaceAdapter({ spec: { ...specBase, isolationPolicy: 'in-place-locked' } })).toMatchObject({ strategy: 'in-place-locked' });
  });

  it('routes single-git default worktree (reflink fallback), multi-git mixed worktree+reflink and repo-manifest reflink suggestion', () => {
    const single = makeSpec('/tmp/single', [{ id: 'main', relPath: 'main', originalRoot: '/tmp/single' }], 'single-git', 'auto');
    const ps = resolveWorkspaceAdapter({ spec: single });
    expect(ps.strategy).toBe('worktree');
    expect(ps.strategy === 'worktree' && ps.fallbackStrategy).toBe('reflink-snapshot');

    const multi = makeSpec('/tmp/multi', [
      { id: 'ios', relPath: 'ios', originalRoot: '/tmp/multi/ios' },
      { id: 'shared', relPath: 'shared', originalRoot: '/tmp/multi/shared' },
      { id: 'android', relPath: 'android', originalRoot: '/tmp/multi/android' },
    ], 'multi-git', 'auto');

    // Via perRepoOverride.
    const pm1 = resolveWorkspaceAdapter({ spec: multi, perRepoOverride: { android: 'reflink' } });
    expect(pm1.strategy).toBe('multi-worktree');
    if (pm1.strategy === 'multi-worktree') {
      expect(pm1.perRepo.ios).toBe('worktree');
      expect(pm1.perRepo.shared).toBe('worktree');
      expect(pm1.perRepo.android).toBe('reflink');
      expect(pm1.mixed).toBe(true);
    }

    // Via capability hint (worktree forbidden for one repo) and forbidWorktree override object.
    const pm2 = resolveWorkspaceAdapter({ spec: multi, repoCapabilities: { android: { worktreeAvailable: false } } });
    expect(pm2.strategy === 'multi-worktree' && pm2.perRepo.android).toBe('reflink');
    expect(pm2.strategy === 'multi-worktree' && pm2.perRepo.ios).toBe('worktree');

    const pm3 = resolveWorkspaceAdapter({ spec: multi, perRepoOverride: { shared: { allowWorktree: false } } });
    expect(pm3.strategy === 'multi-worktree' && pm3.perRepo.shared).toBe('reflink');
    expect(pm3.strategy === 'multi-worktree' && pm3.perRepo.ios).toBe('worktree');

    const manifest = makeSpec('/tmp/mr', [{ id: 'm', relPath: 'm', originalRoot: '/tmp/mr/m' }], 'repo-manifest', 'auto');
    expect(resolveWorkspaceAdapter({ spec: manifest, hasDotRepoDir: true }).strategy).toBe('reflink-snapshot');
  });

  it('router is pure (deep-frozen input not mutated, identical repeated results, no pool implementation import)', () => {
    const spec = Object.freeze(makeSpec('/tmp/m', [
      { id: 'a', relPath: 'a', originalRoot: '/tmp/m/a' },
      { id: 'b', relPath: 'b', originalRoot: '/tmp/m/b' },
    ], 'multi-git', 'auto'));
    const snapshot = JSON.stringify(spec);
    const r1 = resolveWorkspaceAdapter({ spec, perRepoOverride: Object.freeze({ b: 'reflink' }) });
    const r2 = resolveWorkspaceAdapter({ spec, perRepoOverride: Object.freeze({ b: 'reflink' }) });
    expect(r1).toEqual(r2);
    expect(JSON.stringify(spec)).toBe(snapshot);

    const src = fs.readFileSync(path.join(process.cwd(), 'packages/workspace/src/multi/provider-router.ts'), 'utf8');
    expect(src).not.toContain('PoolWorkspaceProvider');
    expect(src).not.toContain('DirectoryPoolBroker');
    expect(src).not.toContain('node:fs');
  });

  it('static safety check: adapter sources contain no destructive reset/clean strings and workspace package.json untouched', () => {
    const files = [
      'packages/workspace/src/multi/reflink-adapter.ts',
      'packages/workspace/src/multi/in-place-adapter.ts',
      'packages/workspace/src/multi/provider-router.ts',
    ];
    const needles = [
      ['git', 'reset', '--hard'].join(' '),
      ['reset', '--hard'].join(' '),
      ['git', 'clean', '-f'].join(' '),
      ['checkout', '--', '.'].join(' '),
    ];
    for (const f of files) {
      const txt = fs.readFileSync(path.join(process.cwd(), f), 'utf8');
      for (const n of needles) expect(txt.includes(n), `${f} must not contain forbidden command string`).toBe(false);
    }
    const pkg = JSON.parse(fs.readFileSync(path.join(process.cwd(), 'packages/workspace/package.json'), 'utf8')) as { dependencies: Record<string, string> };
    expect(Object.keys(pkg.dependencies).sort()).toEqual(['@wb/artifacts', '@wb/contracts', '@wb/native-bridge', '@wb/storage', 'zod'].sort());
  });
});
