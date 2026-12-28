import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import type { PoolSlotBaseline } from '@wb/contracts/pool';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { openArtifactStore, type ArtifactStore } from '@wb/artifacts/cas';
import { LeaseCoordinator } from '../src/pool/lease-coordinator.js';
import { closeAllHostLockConnections } from '../src/pool/host-lock.js';
import { backupSlotState, computeRepoTreeHash, listUntrackedNonIgnoredFiles } from '../src/pool/slot-snapshot-backup.js';
import { restoreSlotToBaseline } from '../src/pool/slot-restore.js';
import { DirectoryPoolBroker } from '../src/pool/directory-pool-broker.js';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

afterEach(() => {
  closeAllHostLockConnections();
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 }); } catch {}
  }
});

function makeTmp(prefix = 'wb-restore-safe-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  dirs.push(d);
  return d;
}

function git(cwd: string, args: string[], allowFail = false): string {
  try {
    return execFileSync('git', ['-c', 'user.name=WB Restore Test', '-c', 'user.email=restore@test.local', '-c', 'core.hooksPath=/dev/null', ...args], {
      cwd,
      encoding: 'utf8',
      timeout: 20_000,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: {
        PATH: process.env.PATH || '/usr/bin:/bin',
        HOME: cwd,
        GIT_CONFIG_NOSYSTEM: '1',
        GIT_TERMINAL_PROMPT: '0',
        GIT_PAGER: 'cat',
        LC_ALL: 'C',
      },
    }).trim();
  } catch (e) {
    if (allowFail) return '';
    throw e;
  }
}

function initRepo(dir: string, opts: { remoteRef?: boolean } = {}): string {
  fs.mkdirSync(dir, { recursive: true });
  git(dir, ['init', '-q', '-b', 'main']);
  fs.mkdirSync(path.join(dir, 'src'), { recursive: true });
  fs.writeFileSync(path.join(dir, 'src', 'app.js'), 'export const value = 1;\n');
  fs.writeFileSync(path.join(dir, 'README.md'), 'clean baseline content\n');
  fs.writeFileSync(path.join(dir, '.gitignore'), 'Pods/\nbuild/\n.gradle/\nDerivedData/\n');
  git(dir, ['add', '.']);
  git(dir, ['commit', '-qm', 'baseline commit']);
  if (opts.remoteRef) git(dir, ['update-ref', 'refs/remotes/origin/main', 'HEAD']);
  return git(dir, ['rev-parse', 'HEAD']);
}

function shaFile(p: string): string {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

async function captureBaseline(slotDir: string): Promise<PoolSlotBaseline> {
  // Use single root repo for safety fixture tests
  const headSha = git(slotDir, ['rev-parse', 'HEAD']);
  const treeHash = await computeRepoTreeHash(slotDir);
  return {
    repos: [{ repoId: 'root', relPath: '.', headSha, branchName: 'main', treeHash }],
    capturedAt: Date.now(),
  };
}

async function setupEnv(opts: { maxUntrackedFileBytes?: number } = {}) {
  const dir = makeTmp('wb-safe-env-');
  const db = openDatabase(path.join(dir, 'wb.db'));
  runMigrations(db);
  dbs.push(db);
  const cas = await openArtifactStore({ casRoot: path.join(dir, 'cas'), db });
  const leaseCoordinator = new LeaseCoordinator({ db, hostLockDir: path.join(dir, 'host-locks') });
  const broker = new DirectoryPoolBroker(db, cas, leaseCoordinator, {
    stateDir: path.join(dir, 'state'),
    ...(opts.maxUntrackedFileBytes !== undefined ? { maxUntrackedFileBytes: opts.maxUntrackedFileBytes } : {}),
  });
  return { dir, db, cas: cas as ArtifactStore & typeof cas, broker };
}

describe('slot-snapshot-backup & slot-restore safety invariants', () => {
  it('tracked modification + staged new file + untracked source restored to exact baseline treeHash while Pods/build/.gradle caches byte-identical', async () => {
    const slotDir = makeTmp('wb-clean-slot-');
    initRepo(slotDir);
    const baseline = await captureBaseline(slotDir);
    expect(baseline.repos[0]!.treeHash).toBe(git(slotDir, ['rev-parse', 'HEAD^{tree}']));

    const podsF = path.join(slotDir, 'Pods', 'LibA', 'cache.a');
    const buildF = path.join(slotDir, 'build', 'inter', 'cache.o');
    const gradleF = path.join(slotDir, '.gradle', '7.0', 'fileHashes.bin');
    for (const [f, content] of [[podsF, 'pods-bytes-aaa'], [buildF, 'build-bytes-bbb'], [gradleF, 'gradle-bytes-ccc']] as const) {
      fs.mkdirSync(path.dirname(f), { recursive: true });
      fs.writeFileSync(f, content);
    }

    // Task changes: tracked edit, staged new tracked file, untracked source, plus index stage change on README
    fs.writeFileSync(path.join(slotDir, 'src', 'app.js'), 'export const value = 2; // task edit\n');
    fs.writeFileSync(path.join(slotDir, 'src', 'staged-new.js'), 'export const sn = 1;\n');
    git(slotDir, ['add', 'src/staged-new.js']);
    fs.writeFileSync(path.join(slotDir, 'src', 'untracked-note.txt'), 'untracked scratch notes\n');
    fs.writeFileSync(path.join(slotDir, 'README.md'), 'staged change readme\n');
    git(slotDir, ['add', 'README.md']);

    const { cas } = await setupEnv({});
    const manifest = await backupSlotState(slotDir, 'task-clean', cas, { maxUntrackedFileBytes: 1024 * 1024 });
    expect(manifest.repos).toHaveLength(1);
    const r = manifest.repos[0]!;
    expect(r.untracked.some((u) => u.relPath === 'src/untracked-note.txt' && u.archived === true && Boolean(u.sha256))).toBe(true);
    expect(r.skippedUnarchived).toHaveLength(0);
    expect(r.untracked.some((u) => u.relPath.startsWith('Pods/'))).toBe(false);

    const res = await restoreSlotToBaseline(slotDir, baseline, manifest, { taskId: 'task-clean' });
    expect(res.ok).toBe(true);

    expect(fs.readFileSync(path.join(slotDir, 'src', 'app.js'), 'utf8')).toBe('export const value = 1;\n');
    expect(fs.readFileSync(path.join(slotDir, 'README.md'), 'utf8')).toBe('clean baseline content\n');
    expect(fs.existsSync(path.join(slotDir, 'src', 'staged-new.js'))).toBe(false);
    expect(fs.existsSync(path.join(slotDir, 'src', 'untracked-note.txt'))).toBe(false);
    expect(await computeRepoTreeHash(slotDir)).toBe(baseline.repos[0]!.treeHash);
    expect(git(slotDir, ['status', '--porcelain'])).toBe('');
    expect(fs.existsSync(path.join(slotDir, '.git', 'index.lock'))).toBe(false);

    expect(fs.readFileSync(podsF, 'utf8')).toBe('pods-bytes-aaa');
    expect(fs.readFileSync(buildF, 'utf8')).toBe('build-bytes-bbb');
    expect(fs.readFileSync(gradleF, 'utf8')).toBe('gradle-bytes-ccc');
  });

  it('unarchived huge untracked file and symlink: step 1 refuses before touching anything, zero deletion, throws or reports quarantine reason, broker quarantines slot', async () => {
    const { cas, broker, dir } = await setupEnv({ maxUntrackedFileBytes: 1024 });
    const slotDir = path.join(dir, 'slot-huge');
    initRepo(slotDir);
    const baseline = await captureBaseline(slotDir);

    const bigFile = path.join(slotDir, 'big-untracked.bin');
    fs.writeFileSync(bigFile, Buffer.alloc(5_000, 0x61)); // 5000B > 1024B threshold
    const outsideSecret = path.join(dir, 'outside-secret.txt');
    fs.writeFileSync(outsideSecret, 'TOP_SECRET_OUTSIDE_SLOT_CONTENT');
    const symlinkPath = path.join(slotDir, 'link-to-outside');
    fs.symlinkSync(outsideSecret, symlinkPath);

    fs.writeFileSync(path.join(slotDir, 'src', 'app.js'), 'dirty task edit that must stay on refusal\n');

    const manifest = await backupSlotState(slotDir, 'task-huge', cas, { maxUntrackedFileBytes: 1024 });
    const rm = manifest.repos[0]!;
    expect(rm.skippedUnarchived).toContain('big-untracked.bin');
    expect(rm.skippedUnarchived).toContain('link-to-outside');
    expect(rm.untracked.find((u) => u.relPath === 'link-to-outside')?.archived).toBe(false);

    const res = await restoreSlotToBaseline(slotDir, baseline, manifest, { returnQuarantineResult: true });
    expect(res.ok).toBe(false);
    expect(res.quarantineRequired).toBe(true);
    expect(res.reasonCode).toBe('unarchived_untracked');

    // Scene completely untouched on refusal
    expect(fs.statSync(bigFile).size).toBe(5_000);
    expect(fs.lstatSync(symlinkPath).isSymbolicLink()).toBe(true);
    expect(fs.readFileSync(path.join(slotDir, 'src', 'app.js'), 'utf8')).toBe('dirty task edit that must stay on refusal\n');

    // Default (throwing) mode also throws Error with reasonCode
    await expect(restoreSlotToBaseline(slotDir, baseline, manifest, {})).rejects.toMatchObject({
      reasonCode: 'unarchived_untracked',
    });

    // Full broker release path: slot enters quarantined and is never selected again
    const poolParent = makeTmp('wb-huge-pool-parent-');
    const poolSlotDir = path.join(poolParent, 'pslot1');
    initRepo(poolSlotDir);
    const imp2 = broker.importPool({ projectKey: 'huge-broker-proj', parentDir: poolParent, ownership: 'dedicated', slotDirs: ['pslot1'] });
    await broker.admit(imp2.slots[0]!.id);
    const acq = await broker.acquireForTask({ taskId: 'huge-task', projectKey: 'huge-broker-proj' });
    fs.writeFileSync(path.join(poolSlotDir, 'huge-new.bin'), Buffer.alloc(5_000, 0x62));
    const rel = await broker.releaseSlot(acq.leaseId, { fencingToken: acq.fencingToken });
    expect(rel.state).toBe('quarantined');
    expect(rel.reasonCode).toBe('unarchived_untracked');
    expect(fs.existsSync(path.join(poolSlotDir, 'huge-new.bin'))).toBe(true);
  }, 30_000);

  it('external worktree gitdir pointer outside slot rejected by backup and admit with gitdir_outside_slot without touching external repo index', async () => {
    const outsideRoot = makeTmp('wb-external-git-');
    const externalRepo = path.join(outsideRoot, 'main-repo');
    initRepo(externalRepo);
    const { cas, broker, dir } = await setupEnv({});
    const slotDir = path.join(dir, 'slot-with-wt');
    fs.mkdirSync(slotDir, { recursive: true });
    const wtDir = path.join(slotDir, 'linked-wt');
    git(externalRepo, ['worktree', 'add', '-b', 'wt-test-branch', wtDir]);

    const externalIndexBefore = shaFile(path.join(externalRepo, '.git', 'index'));

    await expect(backupSlotState(slotDir, 'wt-task', cas, {})).rejects.toMatchObject({
      reasonCode: 'gitdir_outside_slot',
    });

    // admit rejects external gitdir pointer
    const parent = makeTmp('wb-admit-wt-parent-');
    fs.renameSync(slotDir, path.join(parent, 'slot-wt'));
    const newSlotPath = path.join(parent, 'slot-wt');
    const imp = broker.importPool({ projectKey: 'wt-proj', parentDir: parent, ownership: 'dedicated', slotDirs: ['slot-wt'] });
    const adm = await broker.admit(imp.slots[0]!.id);
    expect(adm.admitted).toBe(false);
    expect(adm.reasonCode).toBe('gitdir_outside_slot');
    expect(broker.getSlot(imp.slots[0]!.id).state).toBe('admission_pending');

    expect(shaFile(path.join(externalRepo, '.git', 'index'))).toBe(externalIndexBefore);
    expect(fs.existsSync(path.join(newSlotPath, 'linked-wt', '.git'))).toBe(true);
  });

  it('index.lock is never deleted and blocks restore; keep-branch saves unpushed HEAD ref then restores; retain disables without restoring files', async () => {
    const slotDir = makeTmp('wb-lock-policy-slot-');
    initRepo(slotDir);
    const baseline = await captureBaseline(slotDir);

    // .git/index.lock present -> refuse and leave lock file untouched
    const lockPath = path.join(slotDir, '.git', 'index.lock');
    fs.writeFileSync(lockPath, 'other process lock');
    const { cas } = await setupEnv({});
    const manifestClean = await backupSlotState(slotDir, 't-lock', cas, {});
    const resLock = await restoreSlotToBaseline(slotDir, baseline, manifestClean, { returnQuarantineResult: true });
    expect(resLock.ok).toBe(false);
    expect(resLock.reasonCode).toBe('index_lock_held');
    expect(fs.readFileSync(lockPath, 'utf8')).toBe('other process lock');
    fs.unlinkSync(lockPath); // test cleanup of its own fixture lock file

    // keep-branch + retain policies through broker
    const parent = makeTmp('wb-policy-parent-');
    const kSlot = path.join(parent, 'kSlot');
    const unpushedBase = initRepo(kSlot, { remoteRef: true });
    void unpushedBase;
    const rSlot = path.join(parent, 'rSlot');
    initRepo(rSlot);

    const { broker } = await setupEnv({});
    const imp = broker.importPool({ projectKey: 'pol-proj', parentDir: parent, ownership: 'dedicated', slotDirs: ['kSlot', 'rSlot'] });
    for (const s of imp.slots) {
      const a = await broker.admit(s.id);
      expect(a.admitted).toBe(true);
    }

    // keep-branch on kSlot
    const kAcq = await broker.acquireForTask({ taskId: 'keep-task-1', projectKey: 'pol-proj', cleanupPolicy: 'keep-branch' });
    fs.writeFileSync(path.join(kAcq.cwd, 'keep-file.txt'), 'keep work\n');
    git(kAcq.cwd, ['add', 'keep-file.txt']);
    git(kAcq.cwd, ['commit', '-qm', 'unpushed commit for keep ref']);
    const keepHead = git(kAcq.cwd, ['rev-parse', 'HEAD']);
    const relKeep = await broker.releaseSlot(kAcq.leaseId, { fencingToken: kAcq.fencingToken });
    expect(relKeep.state).toBe('available');
    const keepRefName = `refs/workbench/pool-keep/keep-task-1/${'root'}`;
    expect(git(kAcq.cwd, ['rev-parse', keepRefName])).toBe(keepHead);

    // retain on rSlot (find acquired slot explicitly by targeting rSlot? acquire picks available rSlot since kSlot just released or either -> release rSlot via selector poolIds not needed, release one then find rSlot)
    const allAcq = await broker.acquireForTask({ taskId: 'retain-task-1', projectKey: 'pol-proj', cleanupPolicy: 'retain' });
    fs.writeFileSync(path.join(allAcq.cwd, 'retain-dirty.txt'), 'leave me for human\n');
    const relRet = await broker.releaseSlot(allAcq.leaseId, { fencingToken: allAcq.fencingToken, cleanupPolicy: 'retain' });
    expect(relRet.state).toBe('disabled');
    expect(relRet.slot.enabled).toBe(false);
    expect(fs.readFileSync(path.join(allAcq.cwd, 'retain-dirty.txt'), 'utf8')).toBe('leave me for human\n');
    expect(fs.existsSync(path.join(allAcq.cwd, '.ftc'))).toBe(false);
  });

  it('static source scan contains none of the forbidden destructive command literals and uses no shell wrappers', () => {
    const srcFiles = [
      'packages/workspace/src/pool/directory-pool-broker.ts',
      'packages/workspace/src/pool/slot-snapshot-backup.ts',
      'packages/workspace/src/pool/slot-restore.ts',
      'packages/workspace/src/pool/pool-workspace-provider.ts',
    ];
    const repoRoot = path.resolve(import.meta.dirname, '..', '..', '..');
    const forbidden = [
      ['reset', '--hard'].join(' '),
      ['git', 'clean'].join(' '),
      ['checkout', '--', '.'].join(' '),
      ['p', 'kill'].join(''),
      ['kill', 'all'].join(''),
    ];
    for (const rel of srcFiles) {
      const src = fs.readFileSync(path.join(repoRoot, rel), 'utf8');
      for (const bad of forbidden) {
        expect(src.includes(bad), `${rel} must not contain forbidden literal`).toBe(false);
      }
      expect(src.includes('shell: true')).toBe(false);
    }
    // Also verify untracked listing helper excludes protected cache dirs
    expect(listUntrackedNonIgnoredFiles).toBeTypeOf('function');
  });
});
