import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { openArtifactStore, type ArtifactStore } from '@wb/artifacts/cas';
import { linkArtifactsInTx } from '@wb/artifacts/links';
import { inTransaction } from '@wb/storage/tx';
import { LeaseCoordinator } from '../src/pool/lease-coordinator.js';
import { closeAllHostLockConnections } from '../src/pool/host-lock.js';
import {
  DirectoryPoolBroker,
  PoolBrokerError,
  enforcePoolBackupRetention,
  type PoolBrokerOptions,
} from '../src/pool/directory-pool-broker.js';
import { createPoolProvider } from '../src/pool/pool-workspace-provider.js';
import { readCasBytes, backupSlotState } from '../src/pool/slot-snapshot-backup.js';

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

function makeTmp(prefix = 'wb-lpb-test-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  dirs.push(d);
  return d;
}

function git(cwd: string, args: string[], allowFail = false): string {
  try {
    return execFileSync('git', ['-c', 'user.name=WB Pool Test', '-c', 'user.email=pool@test.local', '-c', 'core.hooksPath=/dev/null', ...args], {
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

function initRepo(dir: string, opts: { branch?: string; remoteRef?: boolean; gitignoreCaches?: boolean } = {}): string {
  fs.mkdirSync(dir, { recursive: true });
  git(dir, ['init', '-q', '-b', opts.branch ?? 'main']);
  fs.mkdirSync(path.join(dir, 'src'), { recursive: true });
  fs.writeFileSync(path.join(dir, 'src', 'app.js'), 'export const value = 1;\n');
  fs.writeFileSync(path.join(dir, 'README.md'), 'baseline readme\n');
  if (opts.gitignoreCaches !== false) {
    fs.writeFileSync(path.join(dir, '.gitignore'), 'Pods/\nbuild/\n.gradle/\nDerivedData/\nnode_modules/\n');
  }
  git(dir, ['add', '.']);
  git(dir, ['commit', '-qm', 'base commit']);
  if (opts.remoteRef) {
    git(dir, ['update-ref', 'refs/remotes/origin/main', 'HEAD']);
  }
  return git(dir, ['rev-parse', 'HEAD']);
}

function treeShaSnapshot(rootDir: string): string {
  const h = crypto.createHash('sha256');
  const walk = (cur: string) => {
    const entries = fs.readdirSync(cur, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name));
    for (const e of entries) {
      const full = path.join(cur, e.name);
      const rel = path.relative(rootDir, full);
      if (e.isDirectory()) {
        h.update(`D:${rel}\n`);
        walk(full);
      } else if (e.isFile()) {
        h.update(`F:${rel}:${crypto.createHash('sha256').update(fs.readFileSync(full)).digest('hex')}\n`);
      } else if (e.isSymbolicLink()) {
        h.update(`L:${rel}:${fs.readlinkSync(full)}\n`);
      }
    }
  };
  if (fs.existsSync(rootDir)) walk(rootDir);
  return h.digest('hex');
}

async function setupBroker(opts: {
  now?: () => number;
  maxUntrackedFileBytes?: number;
  processProbe?: PoolBrokerOptions['processProbe'];
  hooks?: PoolBrokerOptions['hooks'];
} = {}) {
  const dir = makeTmp('wb-lpb-env-');
  const db = openDatabase(path.join(dir, 'wb.db'));
  runMigrations(db);
  dbs.push(db);
  const cas = await openArtifactStore({ casRoot: path.join(dir, 'cas'), db });
  const leaseCoordinator = new LeaseCoordinator({ db, hostLockDir: path.join(dir, 'host-locks') });
  const broker = new DirectoryPoolBroker(db, cas, leaseCoordinator, {
    stateDir: path.join(dir, 'state'),
    ...(opts.now !== undefined ? { now: opts.now } : {}),
    ...(opts.maxUntrackedFileBytes !== undefined ? { maxUntrackedFileBytes: opts.maxUntrackedFileBytes } : {}),
    ...(opts.processProbe !== undefined ? { processProbe: opts.processProbe } : {}),
    ...(opts.hooks !== undefined ? { hooks: opts.hooks } : {}),
  });
  return { dir, db, cas: cas as ArtifactStore & typeof cas, leaseCoordinator, broker };
}

const isPoolExhausted = (r: PromiseSettledResult<unknown>): boolean =>
  r.status === 'rejected' && (r.reason as { code?: string })?.code === 'WORKTREE_BUSY' && (r.reason as { reasonCode?: string })?.reasonCode === 'pool_exhausted';

describe('DirectoryPoolBroker admission, states and ownership isolation', () => {
  it('imports 6 user dirs (incl .futuclient-root own marker, dirty edits & branches) as admission_pending+enabled=false; default acquire never touches borrowed dirs (hash snapshot identical)', async () => {
    const { db, broker } = await setupBroker();
    const parent = makeTmp('wb-fake-user-dirs-');
    const dirNames = Array.from({ length: 6 }, (_, i) => `FutuClient${i + 1}`);
    for (let i = 0; i < 6; i++) {
      const d = path.join(parent, dirNames[i]!);
      initRepo(d, { branch: `feat/user-${i + 1}` });
      fs.writeFileSync(path.join(d, '.futuclient-root'), 'futuclient root marker\n');
      fs.writeFileSync(path.join(d, 'src', 'app.js'), `export const value = ${100 + i};\n`); // uncommitted user edit
      fs.writeFileSync(path.join(d, 'user-local-note.txt'), `user note ${i}\n`);
    }

    const beforeHashes = dirNames.map((n) => treeShaSnapshot(path.join(parent, n)));
    const imp = broker.importPool({ projectKey: 'futu-multi', runnerId: 'local', name: 'User Futu dirs', parentDir: parent, ownership: 'borrowed' });
    expect(imp.slots).toHaveLength(6);
    for (const s of imp.slots) {
      expect(s.state).toBe('admission_pending');
      expect(s.enabled).toBe(false);
      expect(s.ownership).toBe('borrowed');
    }

    // 10 concurrent default acquires -> 0 user directories assigned
    const results = await Promise.allSettled(
      Array.from({ length: 10 }, (_, i) =>
        broker.acquireForTask({ taskId: `t_${i}`, runnerId: 'local', projectKey: 'futu-multi' }),
      ),
    );
    expect(results.every(isPoolExhausted)).toBe(true);
    expect(broker.listSlots({ poolId: imp.poolId }).filter((s) => s.state === 'active' || s.state === 'reserved')).toHaveLength(0);

    // Explicit selector.ownership borrowed still cannot take admission_pending slots
    await expect(broker.acquireForTask({ taskId: 't_b', projectKey: 'futu-multi', selector: { ownership: 'borrowed' } as never })).rejects.toMatchObject({
      code: 'WORKTREE_BUSY',
      reasonCode: 'pool_exhausted',
    });

    const afterHashes = dirNames.map((n) => treeShaSnapshot(path.join(parent, n)));
    expect(afterHashes).toEqual(beforeHashes);

    // Dirty admit without confirmation keeps admission_pending (performed after full-tree hash comparison)
    const firstAdmit = await broker.admit(imp.slots[0]!.id);
    expect(firstAdmit.admitted).toBe(false);
    expect(firstAdmit.state).toBe('admission_pending');

    // Nested candidate slots inside another slot rejected atomically
    const nestRoot = makeTmp('wb-nest-parent-');
    const outerDir = path.join(nestRoot, 'outer');
    initRepo(outerDir);
    initRepo(path.join(outerDir, 'inner-repo'));
    expect(() => broker.importPool({ projectKey: 'nest', parentDir: nestRoot, ownership: 'dedicated', slotDirs: ['outer', 'outer/inner-repo'] })).toThrow(/overlap|nested/i);

    // Slot nested INSIDE a directory that contains .futuclient-root ancestor rejected with foreign_workspace_root_ancestor
    const foreignRoot = makeTmp('wb-foreign-root-');
    fs.writeFileSync(path.join(foreignRoot, '.futuclient-root'), 'marker\n');
    initRepo(path.join(foreignRoot, 'child-ws'));
    let foreignErr: unknown;
    try {
      broker.importPool({ projectKey: 'foreign', parentDir: foreignRoot, ownership: 'borrowed', slotDirs: ['child-ws'] });
    } catch (e) {
      foreignErr = e;
    }
    expect(foreignErr).toBeInstanceOf(Error);
    expect((foreignErr as PoolBrokerError).reasonCode).toBe('foreign_workspace_root_ancestor');

    // pool_slots DB state unchanged after failed imports
    expect((db.prepare('SELECT COUNT(*) AS c FROM pool_slots').get() as { c: number }).c).toBe(6);
  });

  it('admitting 2 dedicated slots gives at most 2 of 10 concurrent acquires; releases cleanly and createPoolProvider works', async () => {
    const { broker, db } = await setupBroker();
    const parent = makeTmp('wb-ded-parent-');
    // 6 dirs: 3 dedicated clean, 3 borrowed dirty
    for (let i = 0; i < 3; i++) initRepo(path.join(parent, `Dedicated${i + 1}`));
    for (let i = 0; i < 3; i++) {
      const d = path.join(parent, `Borrowed${i + 1}`);
      initRepo(d);
      fs.writeFileSync(path.join(d, 'dirty.txt'), `dirty ${i}\n`);
    }

    const impDed = broker.importPool({ projectKey: 'mix-proj', runnerId: 'local', parentDir: parent, ownership: 'dedicated', slotDirs: ['Dedicated1', 'Dedicated2', 'Dedicated3'] });
    broker.importPool({ projectKey: 'mix-proj', runnerId: 'local', parentDir: parent, ownership: 'borrowed', slotDirs: ['Borrowed1', 'Borrowed2', 'Borrowed3'] });

    const r1 = await broker.admit(impDed.slots[0]!.id);
    const r2 = await broker.admit(impDed.slots[1]!.id);
    expect(r1.admitted).toBe(true);
    expect(r2.admitted).toBe(true);

    const attempts = await Promise.allSettled(
      Array.from({ length: 10 }, (_, i) =>
        broker.acquireForTask({ taskId: `task_${i}`, runnerId: 'local', projectKey: 'mix-proj', maxWaitMs: 80 }),
      ),
    );
    const okOnes = attempts.filter((a): a is PromiseFulfilledResult<Awaited<ReturnType<DirectoryPoolBroker['acquireForTask']>>> => a.status === 'fulfilled');
    const busyOnes = attempts.filter((a) => isPoolExhausted(a));
    expect(okOnes).toHaveLength(2);
    expect(busyOnes).toHaveLength(8);
    expect(new Set(okOnes.map((o) => o.value.slotId)).size).toBe(2);
    for (const o of okOnes) {
      expect(o.value.ownership).toBe('dedicated');
      expect(o.value.slot.state).toBe('active');
      expect(o.value.env.WB_POOL_SLOT_ID).toBe(o.value.slotId);
      expect(o.value.env.WB_POOL_FENCING_TOKEN).toBe(String(o.value.fencingToken));
      expect(o.value.workspaceSet.workspaceRoot).toBe(o.value.canonicalPath);
      expect(o.value.workspaceSet.repos.every((r) => r.mode === 'pool')).toBe(true);
      const snap = await o.value.workspaceSet.computeSnapshot();
      expect(Object.keys(snap.perRepo).length).toBeGreaterThanOrEqual(1);
      o.value.assertValid();
    }

    // No third active/reserved or borrowed slot grabbed (D3 still admission_pending)
    const states = broker.listSlots();
    expect(states.filter((s) => s.state === 'active')).toHaveLength(2);
    expect(states.filter((s) => s.ownership === 'borrowed' && s.state !== 'admission_pending')).toHaveLength(0);
    void db;

    // Release via provider and direct release both clean back to available
    const provider = createPoolProvider({ db: (broker as unknown as { db: DatabaseSync }).db, cas: broker.cas, broker });
    for (const o of okOnes) {
      const rel = await o.value.release({ fencingToken: o.value.fencingToken });
      expect(rel.ok).toBe(true);
      expect(rel.state).toBe('available');
      expect(rel.slot.enabled).toBe(true);
    }
    const viaProvider = await provider.acquire({ taskId: 'via-prov', runnerId: 'local', projectKey: 'mix-proj' });
    expect(viaProvider.ok).toBe(true);
    const relP = await provider.release(viaProvider.leaseId, { fencingToken: viaProvider.fencingToken });
    expect(relP.state).toBe('available');
  });

  it('concurrent contention on one slot gives exactly 1 active; fencing_generation strictly +1 per claim; stale fencingToken release rejected with STALE_GENERATION', async () => {
    const { broker } = await setupBroker();
    const parent = makeTmp('wb-single-slot-');
    initRepo(path.join(parent, 'slotA'));
    const imp = broker.importPool({ projectKey: 'single-proj', runnerId: 'local', parentDir: parent, ownership: 'dedicated', slotDirs: ['slotA'] });
    await broker.admit(imp.slots[0]!.id);
    expect(broker.getSlot(imp.slots[0]!.id).fencingGeneration).toBe(0);

    const [a, b] = await Promise.allSettled([
      broker.acquireForTask({ taskId: 'cA', projectKey: 'single-proj' }),
      broker.acquireForTask({ taskId: 'cB', projectKey: 'single-proj' }),
    ]);
    const winner = a.status === 'fulfilled' ? a.value : b.status === 'fulfilled' ? b.value : null;
    expect(winner).not.toBeNull();
    expect([a, b].filter(isPoolExhausted)).toHaveLength(1);
    expect(winner!.fencingToken).toBe(1);
    expect(broker.getSlot(winner!.slotId).state).toBe('active');

    // Stale fencingToken release rejected and slot stays active
    await expect(broker.releaseSlot(winner!.leaseId, { fencingToken: winner!.fencingToken - 1 })).rejects.toMatchObject({
      code: 'STALE_GENERATION',
    });
    expect(broker.getSlot(winner!.slotId).state).toBe('active');

    const rel1 = await broker.releaseSlot(winner!.leaseId, { fencingToken: winner!.fencingToken });
    expect(rel1.state).toBe('available');

    const second = await broker.acquireForTask({ taskId: 'cC', projectKey: 'single-proj' });
    expect(second.fencingToken).toBe(winner!.fencingToken + 1);
    const rel2 = await broker.releaseSlot({ leaseId: second.leaseId, fencingToken: second.fencingToken });
    expect(rel2.ok).toBe(true);
  });
});

describe('Crash reconcile, two-phase release, caches, drain and quarantine', () => {
  it('crashed task unpushed commits backed up as verifiable CAS git bundle and restored cleanly before slot returns to available for B', async () => {
    const { broker, cas, db, dir } = await setupBroker();
    const parent = makeTmp('wb-crash-parent-');
    const slotDir = path.join(parent, 'slotX');
    const baseHead = initRepo(slotDir, { remoteRef: true });
    const imp = broker.importPool({ projectKey: 'crash-proj', runnerId: 'local', parentDir: parent, ownership: 'dedicated', slotDirs: ['slotX'] });
    const adm = await broker.admit(imp.slots[0]!.id);
    expect(adm.admitted).toBe(true);

    const acquiredA = await broker.acquireForTask({ taskId: 'taskA', runnerId: 'local', projectKey: 'crash-proj' });
    // Simulate task A unpushed work: modify tracked file and commit locally (2 unpushed commits)
    fs.writeFileSync(path.join(slotDir, 'src', 'feature.js'), 'export const f = 42;\n');
    git(slotDir, ['add', 'src/feature.js']);
    git(slotDir, ['commit', '-qm', 'task A unpushed work 1']);
    const commitA = git(slotDir, ['rev-parse', 'HEAD']);
    fs.appendFileSync(path.join(slotDir, 'README.md'), 'task A uncommitted trailing edit\n');

    // Simulate daemon crash WITHOUT releasing -> brand new broker instance on same DB runs startup reconcile
    const newLeaseCoord = new LeaseCoordinator({ db, hostLockDir: path.join(dir, 'host-locks') });
    const brokerAfterRestart = new DirectoryPoolBroker(db, cas, newLeaseCoord, { stateDir: path.join(dir, 'state2') });
    const rec = await brokerAfterRestart.reconcileOnStartup('local');
    expect(rec.items.length).toBeGreaterThanOrEqual(1);
    const item = rec.items.find((i) => i.slotId === acquiredA.slotId)!;
    expect(['available', 'quarantined']).toContain(item.toState);
    expect(item.toState).toBe('available'); // clean restore expected

    const backups = brokerAfterRestart.listSlotBackups(acquiredA.slotId);
    expect(backups.length).toBeGreaterThanOrEqual(1);
    const backup = backups[0]!;
    expect(backup.blobAvailable).toBe(true);
    expect(backup.manifest.bundleSha256s.length).toBe(1);

    // Extract incremental bundle from CAS -> verify and fetch into a repo with base prerequisite to recover commitA
    const bundleSha = backup.manifest.bundleSha256s[0]!;
    const bundleBytes = await readCasBytes(cas, bundleSha);
    const bundleDir = makeTmp('wb-bundle-verify-');
    const bundlePath = path.join(bundleDir, 'recover.bundle');
    fs.writeFileSync(bundlePath, bundleBytes);

    const freshRepo = path.join(bundleDir, 'fresh');
    initRepo(freshRepo, { branch: 'main' });
    // Fetch base commit from slot into freshRepo so prerequisite exists, without taking task commit
    git(freshRepo, ['fetch', '-q', slotDir, 'refs/remotes/origin/main']);
    expect(git(freshRepo, ['cat-file', '-t', baseHead])).toBe('commit');
    expect(git(freshRepo, ['cat-file', '-t', commitA], true)).toBe(''); // commitA not present before bundle fetch
    execFileSync('git', ['bundle', 'verify', bundlePath], { cwd: freshRepo, stdio: 'pipe' });
    git(freshRepo, ['fetch', bundlePath, 'HEAD']);
    expect(git(freshRepo, ['rev-parse', 'FETCH_HEAD'])).toBe(commitA);

    // Slot healthy at baseline before B acquires
    const afterSlot = brokerAfterRestart.getSlot(acquiredA.slotId);
    expect(afterSlot.state).toBe('available');
    expect(afterSlot.enabled).toBe(true);
    const bAcq = await brokerAfterRestart.acquireForTask({ taskId: 'taskB', runnerId: 'local', projectKey: 'crash-proj' });
    expect(bAcq.slotId).toBe(acquiredA.slotId);
    expect(fs.existsSync(path.join(slotDir, 'src', 'feature.js'))).toBe(false);
    expect(fs.readFileSync(path.join(slotDir, 'README.md'), 'utf8')).toBe('baseline readme\n');
    await bAcq.release();
  });

  it('releasing state blocks concurrent acquire during 300ms cleanup; Pods/build caches byte-identical; drainAfterRelease disables on release', async () => {
    let releaseStartedResolve: (() => void) | null = null;
    const releaseStarted = new Promise<void>((r) => { releaseStartedResolve = r; });
    const { broker } = await setupBroker({
      hooks: {
        afterMarkedReleasing: async () => {
          releaseStartedResolve?.();
          await new Promise((r) => setTimeout(r, 300));
        },
      },
    });
    const parent = makeTmp('wb-two-phase-');
    const slotDir = path.join(parent, 'poolDir');
    initRepo(slotDir, { gitignoreCaches: true });
    const imp = broker.importPool({ projectKey: 'tp-proj', runnerId: 'local', parentDir: parent, ownership: 'dedicated', slotDirs: ['poolDir'] });
    await broker.admit(imp.slots[0]!.id);

    const acq = await broker.acquireForTask({ taskId: 'tA', projectKey: 'tp-proj' });
    fs.writeFileSync(path.join(slotDir, 'src', 'app.js'), 'export const value = 999;\n');
    fs.writeFileSync(path.join(slotDir, 'src', 'extra-task.js'), 'export const x = 1;\n');

    const podsMarker = path.join(slotDir, 'Pods', 'CacheLib', 'marker.bin');
    const buildMarker = path.join(slotDir, 'build', 'obj', 'marker.o');
    fs.mkdirSync(path.dirname(podsMarker), { recursive: true });
    fs.mkdirSync(path.dirname(buildMarker), { recursive: true });
    fs.writeFileSync(podsMarker, Buffer.from('pods-cache-bytes-012345'));
    fs.writeFileSync(buildMarker, Buffer.from('build-cache-bytes-6789'));
    const podsHashBefore = sha256File(podsMarker);
    const buildHashBefore = sha256File(buildMarker);

    const relPromise = broker.releaseSlot(acq.leaseId, { fencingToken: acq.fencingToken });
    await releaseStarted;
    expect(broker.getSlot(acq.slotId).state).toBe('releasing');

    // Concurrent acquire during releasing cannot get this slot
    await expect(broker.acquireForTask({ taskId: 'tConcurrent', projectKey: 'tp-proj', maxWaitMs: 60 })).rejects.toMatchObject({
      code: 'WORKTREE_BUSY',
      reasonCode: 'pool_exhausted',
    });

    const rel = await relPromise;
    expect(rel.ok).toBe(true);
    expect(rel.state).toBe('available');
    expect(sha256File(podsMarker)).toBe(podsHashBefore);
    expect(sha256File(buildMarker)).toBe(buildHashBefore);
    expect(fs.readFileSync(path.join(slotDir, 'src', 'app.js'), 'utf8')).toBe('export const value = 1;\n');
    expect(fs.existsSync(path.join(slotDir, 'src', 'extra-task.js'))).toBe(false);

    // Now acquire again + set drainAfterRelease during active
    const acq2 = await broker.acquireForTask({ taskId: 'tD', projectKey: 'tp-proj' });
    const drained = broker.setSlotDrain(acq2.slotId, true);
    expect(drained.drainAfterRelease).toBe(true);
    expect(drained.state).toBe('active'); // does not preempt current running task

    const rel2 = await broker.releaseSlot(acq2.leaseId, { fencingToken: acq2.fencingToken });
    expect(rel2.state).toBe('disabled');
    expect(rel2.slot.enabled).toBe(false);
    await expect(broker.acquireForTask({ taskId: 'afterDrain', projectKey: 'tp-proj' })).rejects.toMatchObject({ reasonCode: 'pool_exhausted' });
  });

  it('injected mid-restore error or external process occupancy on borrowed slot sends slot to quarantined and never returns it to pool', async () => {
    const parent = makeTmp('wb-quar-');
    const bDir = path.join(parent, 'borrowed-user-dir');
    initRepo(bDir);

    // (a) Injected error during restore -> quarantined
    const envA = await setupBroker({
      hooks: {
        beforeRestore: async () => {
          throw new Error('injected mid-release failure before restore');
        },
      },
    });
    const impA = envA.broker.importPool({ projectKey: 'q-proj', runnerId: 'local', parentDir: parent, ownership: 'dedicated', slotDirs: ['borrowed-user-dir'] });
    await envA.broker.admit(impA.slots[0]!.id);
    const aA = await envA.broker.acquireForTask({ taskId: 'qTaskA', projectKey: 'q-proj' });
    fs.writeFileSync(path.join(bDir, 'src', 'app.js'), 'export const value = 77;\n');
    const relA = await envA.broker.releaseSlot(aA.leaseId, { fencingToken: aA.fencingToken });
    expect(relA.quarantined).toBe(true);
    expect(relA.state).toBe('quarantined');
    expect(envA.broker.getSlot(aA.slotId).enabled).toBe(false);

    // (b) Borrowed slot modified externally with processProbe occupied -> quarantined (not force cleaned)
    const bDir2 = path.join(parent, 'borrowed-user-dir-2');
    initRepo(bDir2);
    let externalBusy = false;
    const envB = await setupBroker({
      processProbe: () => ({ occupied: externalBusy, externalCount: externalBusy ? 1 : 0 }),
    });
    const impB = envB.broker.importPool({ projectKey: 'q-borrow', runnerId: 'local', parentDir: parent, ownership: 'borrowed', slotDirs: ['borrowed-user-dir-2'] });
    await envB.broker.admit(impB.slots[0]!.id);
    // Borrowed slot is admitted but only selected when caller explicitly requests ownership borrowed
    const acqB = await envB.broker.acquireForTask({ taskId: 'qTaskB', projectKey: 'q-borrow', selector: { ownership: 'borrowed' } as never });
    expect(acqB.ownership).toBe('borrowed');
    externalBusy = true;
    fs.writeFileSync(path.join(bDir2, 'src', 'app.js'), 'export const value = 4242; // user external edit\n');
    const relB = await envB.broker.releaseSlot(acqB.leaseId, { fencingToken: acqB.fencingToken });
    expect(relB.quarantined).toBe(true);
    expect(envB.broker.getSlot(acqB.slotId).state).toBe('quarantined');
    await expect(envB.broker.acquireForTask({ taskId: 'tryGetQ', projectKey: 'q-borrow', selector: { ownership: 'any' } as never })).rejects.toMatchObject({ reasonCode: 'pool_exhausted' });
  });

  it('enforcePoolBackupRetention keep=3, TTL, real CAS GC blob survival, quarantine protection, pinned pin, and pool.inspect blobAvailable=false', async () => {
    let clock = 1_800_000_000_000;
    const { broker, db, cas } = await setupBroker({ now: () => clock });
    const parent = makeTmp('wb-ret-parent-');
    initRepo(path.join(parent, 'rslot'));
    const imp = broker.importPool({ projectKey: 'ret-proj', runnerId: 'local', parentDir: parent, ownership: 'dedicated', slotDirs: ['rslot'] });
    const slotId = imp.slots[0]!.id;
    const ttlMs = 100_000;

    const makeRealBackup = async (kind: string, tier: 'rolling' | 'pinned', label: string): Promise<{ id: string; sha: string }> => {
      const put = await cas.putStream(Buffer.from(`payload-${label}`), { mimeType: 'application/octet-stream' });
      const id = `pb_${label}`;
      const keepUntil = tier === 'pinned' ? null : clock + ttlMs;
      inTransaction(db, () => {
        db.prepare(
          `INSERT INTO pool_backups (id, pool_slot_id, task_id, lease_id, backup_kind, tier, manifest_json, keep_until, cleaned_at, created_at)
           VALUES (?, ?, NULL, NULL, ?, ?, ?, ?, NULL, ?)`,
        ).run(id, slotId, kind, tier, JSON.stringify({ repos: [], bundleSha256s: [put.sha256], label }), keepUntil, clock);
        linkArtifactsInTx(db, [put.sha256], 'pool_backup', id);
      });
      return { id, sha: put.sha256 };
    };

    const b1 = await makeRealBackup('release', 'rolling', 'b1');
    clock += 1_000;
    const b2 = await makeRealBackup('release', 'rolling', 'b2');
    clock += 1_000;
    const b3 = await makeRealBackup('release', 'rolling', 'b3');
    clock += 1_000;
    const b4 = await makeRealBackup('release', 'rolling', 'b4');
    clock += 1_000;

    // Default keep=3, all within TTL: oldest b1 cleaned (links removed, manifest sha retained), b2..b4 intact
    const r1 = enforcePoolBackupRetention({ db, slotId, rollingKeepCount: 3, now: clock });
    expect(r1.cleanedCount).toBe(1);
    expect(r1.cleanedBackupIds).toEqual([b1.id]);
    const b1Row = db.prepare('SELECT cleaned_at, manifest_json FROM pool_backups WHERE id = ?').get(b1.id) as { cleaned_at: number | null; manifest_json: string };
    expect(b1Row.cleaned_at).not.toBeNull();
    expect(b1Row.manifest_json).toContain(b1.sha); // audit sha summary still present
    expect(Number((db.prepare('SELECT COUNT(*) AS c FROM artifact_links WHERE owner_kind = ? AND owner_id = ?').get('pool_backup', b1.id) as { c: number }).c)).toBe(0);
    expect(Number((db.prepare('SELECT COUNT(*) AS c FROM artifact_links WHERE owner_kind = ? AND owner_id = ?').get('pool_backup', b4.id) as { c: number }).c)).toBe(1);
    expect(Number((db.prepare('SELECT COUNT(*) AS c FROM artifact_links WHERE owner_kind = ? AND owner_id = ?').get('pool_backup', b3.id) as { c: number }).c)).toBe(1);

    // GC with grace=0 reclaims unlinked blob while linked b2..b4 blobs survive
    await cas.collectGarbage({ graceMs: 0 });
    expect(fs.existsSync(cas.getArtifactAbsPath(b1.sha))).toBe(false);
    expect(fs.existsSync(cas.getArtifactAbsPath(b4.sha))).toBe(true);

    // pool.inspect shape: cleaned returns blobAvailable=false + honest notice, never claims restorable
    const inspectAfterClean = broker.inspectPool({ slotId });
    const b1Inspect = inspectAfterClean.backups.find((x) => x.backupId === b1.id)!;
    expect(b1Inspect.blobAvailable).toBe(false);
    expect(b1Inspect.restorable).toBe(false);
    expect(b1Inspect.notice).toMatch(/回收|仅剩审计/);
    expect(b1Inspect.manifest.bundleSha256).toEqual([b1.sha]);
    const b4Inspect = inspectAfterClean.backups.find((x) => x.backupId === b4.id)!;
    expect(b4Inspect.blobAvailable).toBe(true);

    // TTL expiry cleans b2 once clock > its keep_until even if within count
    clock = b2_keep_until_of(db, b2.id) + 1;
    const r2 = enforcePoolBackupRetention({ db, slotId, now: clock });
    expect(r2.cleanedBackupIds).toContain(b2.id);

    // Quarantined slot's latest quarantine backup protected beyond TTL & generation
    broker.quarantineSlot(slotId, 'test_quarantine');
    clock += 1_000;
    const qBack = await makeRealBackup('quarantine', 'rolling', 'qprot');
    // Push clock far past keep_until and create 4 newer rolling rows to push it out of top 3
    clock += ttlMs + 100_000;
    for (let i = 0; i < 4; i++) {
      await makeRealBackup('release', 'rolling', `newer_${i}`);
      clock += 1_000;
    }
    const rq = enforcePoolBackupRetention({ db, slotId, rollingKeepCount: 3, now: clock });
    expect(rq.skippedProtectedIds).toContain(qBack.id);
    const qRow = db.prepare('SELECT cleaned_at FROM pool_backups WHERE id = ?').get(qBack.id) as { cleaned_at: number | null };
    expect(qRow.cleaned_at).toBeNull();

    // Once reconciled back to available, protection lifts
    db.prepare("UPDATE pool_slots SET state = 'available', enabled = 1 WHERE id = ?").run(slotId);
    enforcePoolBackupRetention({ db, slotId, rollingKeepCount: 1, now: clock });
    const qRow2 = db.prepare('SELECT cleaned_at FROM pool_backups WHERE id = ?').get(qBack.id) as { cleaned_at: number | null };
    expect(qRow2.cleaned_at).not.toBeNull();

    // Pinned backup never cleaned regardless of count/TTL or repeated runs (use dedicated never-cleaned backup)
    const pinB = await makeRealBackup('manual', 'rolling', 'to-be-pinned');
    db.prepare("UPDATE pool_backups SET tier = 'pinned', keep_until = NULL WHERE id = ?").run(pinB.id);
    for (let i = 0; i < 3; i++) {
      const rp = enforcePoolBackupRetention({ db, slotId, rollingKeepCount: 0, now: clock + 999_999_999 });
      expect(rp.cleanedBackupIds).not.toContain(pinB.id);
    }
    await cas.collectGarbage({ graceMs: 0 });
    expect(fs.existsSync(cas.getArtifactAbsPath(pinB.sha))).toBe(true);
    expect(Number((db.prepare('SELECT COUNT(*) AS c FROM artifact_links WHERE owner_kind = ? AND owner_id = ?').get('pool_backup', pinB.id) as { c: number }).c)).toBe(1);
  });

  it('backup perf & correctness: 10 clean repos needBundle=false (zero bundle output) and 1 repo with 2 unpushed commits -> 1 verified incremental bundle', async () => {
    const { cas } = await setupBroker();
    const parent = makeTmp('wb-multi-repo-parent-');
    const slotDir = path.join(parent, 'multiSlot');
    fs.mkdirSync(slotDir, { recursive: true });

    const cleanDirs: string[] = [];
    for (let i = 0; i < 10; i++) {
      const d = path.join(slotDir, `clean-repo-${i}`);
      initRepo(d, { remoteRef: true });
      cleanDirs.push(d);
    }
    const dirtyRepo = path.join(slotDir, 'unpushed-repo');
    const baseC = initRepo(dirtyRepo, { remoteRef: true });
    fs.writeFileSync(path.join(dirtyRepo, 'f1.txt'), 'one\n');
    git(dirtyRepo, ['add', '.']);
    git(dirtyRepo, ['commit', '-qm', 'unpushed 1']);
    const c1 = git(dirtyRepo, ['rev-parse', 'HEAD']);
    fs.writeFileSync(path.join(dirtyRepo, 'f2.txt'), 'two\n');
    git(dirtyRepo, ['add', '.']);
    git(dirtyRepo, ['commit', '-qm', 'unpushed 2']);
    const c2 = git(dirtyRepo, ['rev-parse', 'HEAD']);

    const indexHashBefore = new Map<string, string>();
    for (const d of [...cleanDirs, dirtyRepo]) {
      indexHashBefore.set(d, sha256File(path.join(d, '.git', 'index')));
    }

    const t0 = Date.now();
    const m = await backupSlotState(slotDir, 'perf-task', cas, {});
    const elapsedMs = Date.now() - t0;

    expect(m.repos).toHaveLength(11);
    const cleanRepoEntries = m.repos.filter((r) => r.relPath !== 'unpushed-repo');
    const bundleRepoEntries = m.repos.filter((r) => r.relPath === 'unpushed-repo');
    expect(cleanRepoEntries).toHaveLength(10);
    expect(cleanRepoEntries.every((r) => r.needsBundle === false && r.bundleSha256 === undefined && r.bundleVerified === false)).toBe(true);
    expect(bundleRepoEntries).toHaveLength(1);
    const be = bundleRepoEntries[0]!;
    expect(be.needsBundle).toBe(true);
    expect(be.bundleVerified).toBe(true);
    expect(be.bundleSha256).toBeTruthy();
    expect(be.prerequisiteShas.length).toBeGreaterThan(0);
    expect(be.prerequisiteShas).toContain(baseC);
    expect(m.bundleSha256s).toHaveLength(1);
    expect(elapsedMs).toBeLessThan(20_000);

    // Real .git/index bytes untouched by backup on all 11 repos
    for (const [d, h] of indexHashBefore) {
      expect(sha256File(path.join(d, '.git', 'index'))).toBe(h);
    }

    // Incremental bundle fetches BOTH unpushed commits into a repo that only has prerequisite base objects
    const bBytes = await readCasBytes(cas, be.bundleSha256!);
    expect(bBytes.length).toBeLessThan(1_000_000);
    const verifyDir = makeTmp('wb-bundle-fresh-verify-');
    const freshRepo = path.join(verifyDir, 'fresh');
    initRepo(freshRepo);
    const bundlePath = path.join(verifyDir, 'inc.bundle');
    fs.writeFileSync(bundlePath, bBytes);

    git(freshRepo, ['fetch', '-q', dirtyRepo, 'refs/remotes/origin/main']);
    expect(git(freshRepo, ['cat-file', '-t', baseC])).toBe('commit');
    expect(git(freshRepo, ['cat-file', '-t', c1], true)).toBe('');
    expect(git(freshRepo, ['cat-file', '-t', c2], true)).toBe('');

    execFileSync('git', ['bundle', 'verify', bundlePath], { cwd: freshRepo, stdio: 'pipe' });
    git(freshRepo, ['fetch', bundlePath, 'HEAD']);
    expect(git(freshRepo, ['rev-parse', 'FETCH_HEAD'])).toBe(c2);
    expect(git(freshRepo, ['cat-file', '-t', c1])).toBe('commit');
    expect(git(freshRepo, ['rev-list', '--count', 'FETCH_HEAD', '^' + baseC])).toBe('2');
  }, 60_000);
});

function sha256File(p: string): string {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

function b2_keep_until_of(db: DatabaseSync, id: string): number {
  return Number((db.prepare('SELECT keep_until FROM pool_backups WHERE id = ?').get(id) as { keep_until: number }).keep_until);
}
