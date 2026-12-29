import { describe, it, expect, afterEach } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { openDatabase, closeDatabase, type WorkbenchDb } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import type { ProjectWorkspaceSpec } from '@wb/contracts/workspace';
import type { DeviceLease } from '@wb/contracts/devices';
import { FtcWorktreeProvider, withPooledVerificationResources } from '../src/pool/ftc-worktree-provider.js';
import type { FtcAdapterLike } from '../src/pool/ftc-worktree-provider.js';
import { LeaseCoordinator } from '../src/pool/lease-coordinator.js';
import { closeAllHostLockConnections } from '../src/pool/host-lock.js';

const tmpDirs: string[] = [];
const dbs: WorkbenchDb[] = [];

afterEach(() => {
  closeAllHostLockConnections();
  while (dbs.length > 0) {
    try { closeDatabase(dbs.pop()!); } catch { /* closed */ }
  }
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
    expect(path.basename(real).startsWith('wb-ftcwt-test-')).toBe(true);
    try {
      execFileSync('chmod', ['-R', 'u+w', real], { stdio: 'ignore' });
      fs.rmSync(real, { recursive: true, force: true, maxRetries: 3 });
    } catch { /* ignore */ }
  }
});

function makeTmp(prefix = 'wb-ftcwt-test-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  const real = fs.realpathSync(d);
  expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  expect(path.basename(real).startsWith(prefix)).toBe(true);
  tmpDirs.push(real);
  return real;
}

function git(cwd: string, args: string[]): string {
  return execFileSync('git', ['-c', 'user.name=FTC Test', '-c', 'user.email=ftc@test.local', '-c', 'core.hooksPath=/dev/null', ...args], {
    cwd,
    encoding: 'utf8',
    timeout: 30_000,
    env: { ...process.env, GIT_TERMINAL_PROMPT: '0', GIT_PAGER: 'cat', LC_ALL: 'C' },
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

function initRepo(dir: string): string {
  fs.mkdirSync(dir, { recursive: true });
  git(dir, ['init', '-q', '-b', 'main']);
  fs.writeFileSync(path.join(dir, 'README.md'), 'baseline\n');
  fs.mkdirSync(path.join(dir, 'src'), { recursive: true });
  fs.writeFileSync(path.join(dir, 'src', 'code.ts'), 'export const v = 1;\n');
  git(dir, ['add', '.']);
  git(dir, ['commit', '-qm', 'base']);
  return git(dir, ['rev-parse', 'HEAD']);
}

function cloneBareFrom(srcRepo: string, bareDest: string): string {
  fs.mkdirSync(path.dirname(bareDest), { recursive: true });
  execFileSync('git', ['clone', '--bare', srcRepo, bareDest], { stdio: 'ignore' });
  return bareDest;
}

interface LocalFtcAdapter extends FtcAdapterLike {
  calls: Array<{ method: string; slotDir: string; spec: Record<string, unknown>; auth: Record<string, unknown> }>;
  eventLog: string[];
  backupSlotForFtc(dir: string, task: string): Promise<{ ok: true }>;
}

function makeLocalFtcAdapter(origins: string[], stateDir: string, eventLog: string[]): LocalFtcAdapter {
  const calls: LocalFtcAdapter['calls'] = [];
  const populateModules = (slotDir: string, branch: string | undefined, createNew: boolean) => {
    fs.mkdirSync(path.join(slotDir, 'modules'), { recursive: true });
    origins.forEach((origin, i) => {
      const name = `mod${i + 1}`;
      const dst = path.join(slotDir, 'modules', name);
      execFileSync('git', ['clone', '--quiet', origin, dst], { stdio: 'ignore', env: { ...process.env, GIT_TERMINAL_PROMPT: '0' } });
      if (branch && createNew) {
        git(dst, ['checkout', '-q', '-b', branch]);
      } else if (branch) {
        git(dst, ['checkout', '-q', '-B', branch]);
      }
    });
  };

  return {
    calls,
    eventLog,
    async prepareBaseline(slotDir, specInput, auth) {
      eventLog.push(`ftc:baseline:${slotDir}`);
      calls.push({ method: 'prepareBaseline', slotDir, spec: specInput, auth: (auth ?? {}) as Record<string, unknown> });
      populateModules(slotDir, typeof specInput.entryBranch === 'string' ? specInput.entryBranch : undefined, false);
      return { ok: true, via: 'switch-registered' };
    },
    async createRequirement(slotDir, specOrBranch, auth) {
      eventLog.push(`ftc:create:${slotDir}`);
      const spec = (typeof specOrBranch === 'string' ? { branch: specOrBranch } : specOrBranch) as Record<string, unknown>;
      calls.push({ method: 'createRequirement', slotDir, spec, auth: (auth ?? {}) as Record<string, unknown> });
      populateModules(slotDir, String(spec.branch), true);
      return { ok: true, branch: String(spec.branch) };
    },
    async backupSlotForFtc(dir) {
      eventLog.push(`backup:${dir}`);
      if (!fs.existsSync(dir)) throw new Error('slot dir missing at backup time');
      const backupsDir = path.join(stateDir, 'ftc-backups');
      fs.mkdirSync(backupsDir, { recursive: true });
      const status = git(dir, ['status', '--porcelain']);
      fs.writeFileSync(path.join(backupsDir, `${path.basename(path.dirname(dir))}-${Date.now()}.txt`), status, 'utf8');
      return { ok: true };
    },
  };
}

function makeShellFixture(root: string, origins: string[]) {
  const shell = path.join(root, 'shell-source');
  fs.mkdirSync(shell);
  git(shell, ['init', '-q', '-b', 'main']);
  fs.writeFileSync(path.join(shell, '.futuclient-root'), 'futuclient root marker\n');
  fs.writeFileSync(path.join(shell, 'ftc.yaml'), 'modules: [mod1, mod2]\n');
  // Submodule placeholders ignored via info/exclude
  git(shell, ['add', '.futuclient-root', 'ftc.yaml']);
  git(shell, ['commit', '-qm', 'shell base']);
  const baseHead = git(shell, ['rev-parse', 'HEAD']);
  const spec: ProjectWorkspaceSpec = {
    projectKey: 'futu-shell',
    workspaceRoot: shell,
    topology: 'multi-git',
    isolationPolicy: 'ftc-worktree',
    includeBaselineChanges: true,
    repos: [{ id: 'shell', relPath: 'shell', originalRoot: shell, defaultBranch: 'main' }],
  };
  void origins;
  return { shell, baseHead, spec };
}

function makePoolDb(root: string): WorkbenchDb {
  const db = openDatabase(path.join(root, 'wb.sqlite'));
  runMigrations(db);
  dbs.push(db);
  return db;
}

describe('FtcWorktreeProvider shell worktree + ftc child mounts', () => {
  it('builds two concurrent isolated shell worktrees with child clones on branches, keeps source repo untouched and uses short git-common-meta leases', async () => {
    const root = makeTmp();
    const origins = [
      cloneBareFrom((() => { const s = path.join(root, 'seed1'); initRepo(s); return s; })(), path.join(root, 'origins', 'mod1.git')),
      cloneBareFrom((() => { const s = path.join(root, 'seed2'); initRepo(s); return s; })(), path.join(root, 'origins', 'mod2.git')),
    ];
    const { shell, baseHead, spec } = makeShellFixture(root, origins);
    // Untracked marker file in source shell to verify source never cleaned.
    fs.writeFileSync(path.join(shell, 'user-untracked.txt'), 'do not delete');

    const db = makePoolDb(root);
    const hostLockDir = path.join(root, 'host-locks');
    const coord = new LeaseCoordinator({ db, hostLockDir });
    const stateDir = path.join(root, 'state');
    fs.mkdirSync(stateDir, { recursive: true });
    const events: string[] = [];
    const ftc = makeLocalFtcAdapter(origins, stateDir, events);

    const leaseKinds: string[] = [];
    const origAcquire = coord.acquire.bind(coord);
    coord.acquire = async (reqs, ctx, o) => {
      for (const r of reqs) leaseKinds.push(r.kind);
      return origAcquire(reqs, ctx, o);
    };

    const provider = new FtcWorktreeProvider({ db, stateDir, leaseCoordinator: coord, ftcAdapter: ftc });

    const [hA, hB] = await Promise.all([
      provider.create({ spec, taskId: 'task-a', runnerId: 'local', branch: 'feat/existing-a', baseRef: baseHead, auth: { localOnly: true }, ftcAdapter: ftc, leaseCoordinator: coord, db, stateDir }),
      provider.create({ spec, taskId: 'task-b', runnerId: 'local', branch: 'feat/new-b', createNewBranch: true, fullScopeModules: ['mod1', 'mod2'], baseRef: baseHead, auth: { localOnly: true, remoteWrites: 'local-only' }, ftcAdapter: ftc, leaseCoordinator: coord, db, stateDir }),
    ]);

    expect(hA.rootDir).not.toBe(hB.rootDir);
    expect(fs.existsSync(path.join(hA.rootDir, '.futuclient-root'))).toBe(true);
    expect(fs.statSync(path.join(hA.rootDir, '.futuclient-root')).isFile()).toBe(true);
    expect(fs.statSync(path.join(hB.rootDir, '.futuclient-root')).isFile()).toBe(true);

    // Both used prepareBaseline (task A existing branch) and createRequirement (task B new branch localOnly).
    expect(ftc.calls.some((c) => c.method === 'prepareBaseline' && c.slotDir === hA.rootDir)).toBe(true);
    const createCall = ftc.calls.find((c) => c.method === 'createRequirement' && c.slotDir === hB.rootDir);
    expect(createCall).toBeDefined();
    expect(createCall!.spec.branch).toBe('feat/new-b');
    expect(createCall!.auth.localOnly).toBe(true);

    // Cross-repo layout preserved: modules/mod1 at same relative path inside both task worktrees.
    const mod1A = path.join(hA.rootDir, 'modules', 'mod1');
    const mod1B = path.join(hB.rootDir, 'modules', 'mod1');
    expect(fs.existsSync(path.join(mod1A, '.git'))).toBe(true);
    expect(fs.existsSync(path.join(mod1B, '.git'))).toBe(true);
    fs.writeFileSync(path.join(mod1A, 'feature.txt'), 'version A only\n');
    fs.writeFileSync(path.join(mod1B, 'feature.txt'), 'version B only\n');
    expect(fs.readFileSync(path.join(mod1A, 'feature.txt'), 'utf8')).toBe('version A only\n');
    expect(fs.readFileSync(path.join(mod1B, 'feature.txt'), 'utf8')).toBe('version B only\n');

    // Source shell repo completely untouched (HEAD, untracked user file, branches).
    expect(git(shell, ['rev-parse', 'HEAD'])).toBe(baseHead);
    expect(fs.readFileSync(path.join(shell, 'user-untracked.txt'), 'utf8')).toBe('do not delete');
    expect(fs.existsSync(path.join(shell, 'modules'))).toBe(false);

    // worktree list includes both while active; all non-null repos tracked in DB and snapshot computed.
    const wtListActive = git(shell, ['worktree', 'list', '--porcelain']);
    expect(wtListActive).toContain(hA.rootDir);
    expect(wtListActive).toContain(hB.rootDir);
    expect(hA.repos.length).toBeGreaterThanOrEqual(3); // shell-root + mod1 + mod2
    expect(hA.snapshot.kind).toBe('multi');
    expect(hA.boundRepos.every((r) => r.isolatedDir === hA.rootDir || r.isolatedDir.startsWith(hA.rootDir + path.sep))).toBe(true);

    // Short git-common-meta leases used and all released (no active git-common-meta lease leaked).
    expect(leaseKinds.length).toBeGreaterThanOrEqual(2);
    expect(leaseKinds.every((k) => k === 'git-common-meta')).toBe(true);
    const activeMeta = db.prepare("SELECT COUNT(*) AS n FROM resource_leases WHERE kind = 'git-common-meta' AND released_at IS NULL").get() as { n: number };
    expect(activeMeta.n).toBe(0);

    // Release A: dirty changes present -> backup runs BEFORE worktree remove; B stays intact.
    fs.writeFileSync(path.join(mod1A, 'untracked-local.log'), 'temp log');
    const relA = await hA.release();
    expect(relA.ok).toBe(true);
    expect(fs.existsSync(hA.rootDir)).toBe(false);
    expect(events.some((e) => e === `backup:${hA.rootDir}`)).toBe(true);
    const backupIdx = events.indexOf(`backup:${hA.rootDir}`);
    expect(backupIdx).toBeGreaterThan(-1);
    const wtListAfterA = git(shell, ['worktree', 'list', '--porcelain']);
    expect(wtListAfterA).not.toContain(hA.rootDir);
    expect(wtListAfterA).toContain(hB.rootDir);
    expect(fs.existsSync(hB.rootDir)).toBe(true);

    const dbRowA = db.prepare('SELECT released_at FROM workspace_sets WHERE id = ?').get(hA.workspaceSetId) as { released_at: number | null };
    expect(dbRowA.released_at).not.toBeNull();

    const relAAgain = await hA.release();
    expect(relAAgain.alreadyReleased).toBe(true);

    await hB.release();
    expect(git(shell, ['worktree', 'list', '--porcelain'])).not.toContain(hB.rootDir);
    expect(git(shell, ['rev-parse', 'HEAD'])).toBe(baseHead);
    expect(fs.readFileSync(path.join(shell, 'user-untracked.txt'), 'utf8')).toBe('do not delete');
  });

  it('refuses createNewBranch without auth permission (and cleans worktree) and refuses unsafe release path tampering', async () => {
    const root = makeTmp();
    const seed = path.join(root, 'seed');
    initRepo(seed);
    const origins = [cloneBareFrom(seed, path.join(root, 'mod1.git'))];
    const { shell, spec } = makeShellFixture(root, origins);
    const db = makePoolDb(root);
    const coord = new LeaseCoordinator({ db, hostLockDir: path.join(root, 'hl') });
    const stateDir = path.join(root, 'state');
    fs.mkdirSync(stateDir, { recursive: true });
    const ftc = makeLocalFtcAdapter(origins, stateDir, []);
    const provider = new FtcWorktreeProvider();

    await expect(
      provider.create({ spec, taskId: 'task-unauth', runnerId: 'local', createNewBranch: true, fullScopeModules: ['mod1'], auth: {}, ftcAdapter: ftc, leaseCoordinator: coord, db, stateDir }),
    ).rejects.toMatchObject({ reasonCode: 'create_branch_auth_required' });
    expect(ftc.calls.filter((c) => c.method === 'createRequirement')).toHaveLength(0);
    expect(git(shell, ['worktree', 'list', '--porcelain'])).not.toContain('task-unauth');

    const h = await provider.create({ spec, taskId: 'task-safe', runnerId: 'local', auth: { localOnly: true }, ftcAdapter: ftc, leaseCoordinator: coord, db, stateDir });
    // Tamper DB root_dir to outside task prefix -> release must refuse and never delete source shell.
    db.prepare('UPDATE workspace_sets SET root_dir = ? WHERE id = ?').run(shell, h.workspaceSetId);
    await expect(h.release({ skipBackup: true })).rejects.toMatchObject({ reasonCode: 'unsafe_release_path' });
    expect(fs.existsSync(shell)).toBe(true);
    // Restore original dir in DB for clean release verification.
    db.prepare('UPDATE workspace_sets SET root_dir = ? WHERE id = ?').run(h.rootDir, h.workspaceSetId);
    const okRel = await h.release();
    expect(okRel.removed).toBe(true);
  }, 30_000);
});

describe('withPooledVerificationResources permit -> device order and reverse release', () => {
  function makeFakeDeviceBroker(maxDevices = 2) {
    const free = Array.from({ length: maxDevices }, (_, i) => `SIM-${i + 1}`);
    const active = new Set<string>();
    const events: string[] = [];
    return {
      events,
      active,
      maxConcurrentObserved: 0,
      async acquire() {
        const udid = free.pop();
        if (!udid) {
          const err = new Error('no free fake simulator device') as Error & { code: string };
          err.code = 'DEVICE_BUSY';
          throw err;
        }
        active.add(udid);
        this.maxConcurrentObserved = Math.max(this.maxConcurrentObserved, active.size);
        events.push(`device-acquire:${udid}`);
        return {
          leaseId: `lease-${udid}`,
          deviceId: udid,
          nativeId: udid,
          platform: 'ios',
          kind: 'simulator',
          ownedByWorkbench: true,
          fencingToken: 1,
          status: 'active',
          cleanupPolicy: 'L1',
          expiresAt: Date.now() + 60_000,
        } as DeviceLease;
      },
      async release(leaseId: string) {
        const udid = leaseId.replace(/^lease-/, '');
        active.delete(udid);
        if (!free.includes(udid)) free.push(udid);
        events.push(`device-release:${udid}`);
      },
    };
  }

  it('limits 4 concurrent tasks to 2 build permits and 2 devices, enforces strict acquire/release order and never leaks on errors', async () => {
    const root = makeTmp();
    const db = makePoolDb(root);
    const coord = new LeaseCoordinator({ db, hostLockDir: path.join(root, 'hl') });
    const devBroker = makeFakeDeviceBroker(2);
    const orderLog: string[] = [];
    let maxConcurrentBuilds = 0;
    let activeBuilds = 0;

    const tasks = Array.from({ length: 4 }, (_, i) =>
      withPooledVerificationResources(
        {
          leaseCoordinator: coord,
          deviceBroker: devBroker,
          machineHeavyBuildSlots: 2,
          taskId: `task-${i}`,
          runnerId: 'runner',
          slotId: `slot-${i}`,
          derivedDataRoot: path.join(root, 'derived-data'),
          maxWaitMs: 8_000,
          acquireOrderLog: orderLog,
        },
        async (res) => {
          expect(res.derivedDataPath).toBe(path.join(root, 'derived-data', `slot-${i}`));
          activeBuilds++;
          maxConcurrentBuilds = Math.max(maxConcurrentBuilds, activeBuilds);
          await new Promise((r) => setTimeout(r, 40));
          activeBuilds--;
          return `ok-${i}`;
        },
      ),
    );

    const results = await Promise.all(tasks);
    expect(results.sort()).toEqual(['ok-0', 'ok-1', 'ok-2', 'ok-3']);
    expect(maxConcurrentBuilds).toBeLessThanOrEqual(2);
    expect(devBroker.maxConcurrentObserved).toBeLessThanOrEqual(2);
    expect(devBroker.active.size).toBe(0);
    expect(activeBuilds).toBe(0);

    // Per-task subsequence order: acquire:permit before acquire:device and release:device before release:permit.
    const globalOrder = orderLog.map((s) => s.split(':').slice(0, 2).join(':'));
    const firstDevAcq = globalOrder.indexOf('acquire:device');
    expect(firstDevAcq).toBeGreaterThan(0);
    expect(globalOrder[0].startsWith('acquire:permit')).toBe(true);
    const firstDevRel = globalOrder.indexOf('release:device');
    const firstPermRel = globalOrder.indexOf('release:permit');
    expect(firstDevRel).toBeGreaterThan(-1);
    expect(firstDevRel).toBeLessThan(firstPermRel);

    // Callback throws -> still releases device then permit.
    await expect(
      withPooledVerificationResources(
        { leaseCoordinator: coord, deviceBroker: devBroker, machineHeavyBuildSlots: 2, taskId: 'task-err', runnerId: 'r', derivedDataRoot: path.join(root, 'dd2') },
        async () => { throw new Error('build exploded'); },
      ),
    ).rejects.toThrow('build exploded');
    expect(devBroker.active.size).toBe(0);
    const activePermitsAfterErr = db.prepare("SELECT COUNT(*) AS n FROM resource_leases WHERE kind = 'build-permit' AND released_at IS NULL").get() as { n: number };
    expect(activePermitsAfterErr.n).toBe(0);

    // Device acquire fails -> permit already acquired must also be released (no permit leak).
    const failingBroker = {
      async acquire(): Promise<DeviceLease> { throw new Error('device pool down'); },
      async release() { return {}; },
    };
    await expect(
      withPooledVerificationResources(
        { leaseCoordinator: coord, deviceBroker: failingBroker, machineHeavyBuildSlots: 2, taskId: 'task-dfail', runnerId: 'r', derivedDataRoot: path.join(root, 'dd3') },
        async () => 'unreachable',
      ),
    ).rejects.toThrow('device pool down');
    const activePermitsAfterFail = db.prepare("SELECT COUNT(*) AS n FROM resource_leases WHERE kind = 'build-permit' AND released_at IS NULL").get() as { n: number };
    expect(activePermitsAfterFail.n).toBe(0);
  }, 30_000);
});
