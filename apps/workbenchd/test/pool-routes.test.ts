import { describe, it, expect, afterEach } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { openDatabase, closeDatabase, type WorkbenchDb } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { openArtifactStore } from '@wb/artifacts/cas';
import { LeaseCoordinator } from '@wb/workspace/pool/lease-coordinator';
import { closeAllHostLockConnections } from '@wb/workspace/pool/host-lock';
import { DirectoryPoolBroker } from '@wb/workspace/pool/directory-pool-broker';
import { poolControlSpecs } from '@wb/contracts/control/pool';
import { createLocalOwnerCallerScope, LOCAL_READ_SCOPE, LOCAL_CONTROL_SCOPE } from '@wb/contracts/policy';
import { DefaultControlRouter, loadRouteModules } from '../src/router-loader.js';
import { register as registerPoolRoutes, createPoolControlService } from '../src/routes/pool.js';
import type { PoolControlServiceLike } from '../src/routes/pool.js';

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
    expect(path.basename(real).startsWith('wb-poolroutes-test-')).toBe(true);
    fs.rmSync(real, { recursive: true, force: true, maxRetries: 3 });
  }
});

function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-poolroutes-test-'));
  const real = fs.realpathSync(d);
  expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  tmpDirs.push(real);
  return real;
}

function git(cwd: string, args: string[]): string {
  return execFileSync('git', ['-c', 'user.name=Pool Route Test', '-c', 'user.email=p@test.local', '-c', 'core.hooksPath=/dev/null', ...args], {
    cwd,
    encoding: 'utf8',
    timeout: 20_000,
    env: { ...process.env, GIT_TERMINAL_PROMPT: '0', GIT_PAGER: 'cat', LC_ALL: 'C' },
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

function initCleanRepo(dir: string): void {
  fs.mkdirSync(dir, { recursive: true });
  git(dir, ['init', '-q', '-b', 'main']);
  fs.writeFileSync(path.join(dir, 'README.md'), 'clean baseline\n');
  git(dir, ['add', '.']);
  git(dir, ['commit', '-qm', 'init']);
}

function insertTask(db: WorkbenchDb, id: string): void {
  const now = Date.now();
  db.prepare('INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)')
    .run(id, id, 'obj', 'pending', 'A2', '{}', '{}', now, now);
}

describe('poolControlSpecs and routes/pool.ts registration contract', () => {
  it('defines 7 specs with read scopes on queries and control scopes on commands', () => {
    const expected = ['pool.list', 'pool.import', 'pool.admit', 'pool.disable', 'pool.drain', 'pool.reconcile', 'pool.inspect'].sort();
    expect(Object.keys(poolControlSpecs).sort()).toEqual(expected);
    expect(poolControlSpecs['pool.list'].kind).toBe('query');
    expect(poolControlSpecs['pool.list'].requiredScope).toBe(LOCAL_READ_SCOPE);
    expect(poolControlSpecs['pool.inspect'].kind).toBe('query');
    expect(poolControlSpecs['pool.inspect'].requiredScope).toBe(LOCAL_READ_SCOPE);
    for (const name of ['pool.import', 'pool.admit', 'pool.disable', 'pool.drain', 'pool.reconcile']) {
      expect(poolControlSpecs[name].kind).toBe('command');
      expect(poolControlSpecs[name].requiredScope).toBe(LOCAL_CONTROL_SCOPE);
    }
  });

  it('mounts every spec via router.register(spec, handler) and skips registration when ctx.pool absent (registry parity safe)', () => {
    const emptyRouter = new DefaultControlRouter();
    registerPoolRoutes(emptyRouter, {});
    expect(emptyRouter.methods()).toEqual([]);

    const router = new DefaultControlRouter();
    const registeredSpecs: string[] = [];
    const origReg = router.register.bind(router);
    router.register = (spec, handler) => {
      registeredSpecs.push(spec.name);
      expect(Object.values(poolControlSpecs)).toContain(spec); // exact spec object passed, not raw bare handler
      origReg(spec, handler);
    };
    const mockPool: PoolControlServiceLike = {
      list: async () => ({ ok: true, slots: [] }),
      import: async () => ({ ok: true }),
      admit: async () => ({ ok: true }),
      disable: async () => ({ ok: true }),
      drain: async () => ({ ok: true }),
      reconcile: async () => ({ ok: true }),
      inspect: async () => ({ ok: true, slot: {} }),
    };
    registerPoolRoutes(router, { pool: mockPool });
    expect(registeredSpecs.sort()).toEqual(Object.keys(poolControlSpecs).sort());
    expect(router.methods().sort()).toEqual(Object.keys(poolControlSpecs).sort());

    // Duplicate registration throws on DefaultControlRouter.
    expect(() => registerPoolRoutes(router, { pool: mockPool })).toThrow(/Duplicate control method/);
  });

  it('loadRouteModules discovers real routes/pool.ts and registers cleanly with mock ctx.pool', async () => {
    const loaded = await loadRouteModules(path.resolve('apps/workbenchd/src/routes'));
    const poolMod = loaded.find((m) => m.fileName === 'pool.ts');
    expect(poolMod).toBeDefined();
    const router = new DefaultControlRouter();
    const mockPool: PoolControlServiceLike = {
      list: async () => ({ ok: true, slots: [{ id: 's1' }] }),
      import: async () => ({ ok: true }),
      admit: async () => ({ ok: true }),
      disable: async () => ({ ok: true }),
      drain: async () => ({ ok: true }),
      reconcile: async () => ({ ok: true }),
      inspect: async () => ({ ok: true }),
    };
    (poolMod!.module.register as (r: DefaultControlRouter, c: Record<string, unknown>) => void)(router, { pool: mockPool });
    expect(router.methods().length).toBe(7);
  });

  it('enforces requiredScope, strict request Zod validation before handler, and handler delegation to mock ctx.pool', async () => {
    const calls: Array<{ method: string; req: unknown }> = [];
    const mockPool: PoolControlServiceLike = {
      list: async (r: unknown) => { calls.push({ method: 'list', req: r }); return { ok: true, slots: [] }; },
      import: async (r: unknown) => { calls.push({ method: 'import', req: r }); return { ok: true, importedCount: 2 }; },
      admit: async (r: unknown) => { calls.push({ method: 'admit', req: r }); return { ok: true, admitted: true }; },
      disable: async (r: unknown) => { calls.push({ method: 'disable', req: r }); return { ok: true }; },
      drain: async (r: unknown) => { calls.push({ method: 'drain', req: r }); return { ok: true }; },
      reconcile: async (r: unknown) => { calls.push({ method: 'reconcile', req: r }); return { ok: true }; },
      inspect: async (r: unknown) => { calls.push({ method: 'inspect', req: r }); return { ok: true, backups: [] }; },
    };
    const router = new DefaultControlRouter();
    registerPoolRoutes(router, { pool: mockPool });
    const owner = createLocalOwnerCallerScope();

    await router.call('pool.list', { poolId: 'p1' }, { callerScope: owner });
    expect(calls[0]).toMatchObject({ method: 'list', req: { poolId: 'p1' } });

    // Invalid params rejected before handler invoked.
    await expect(router.call('pool.admit', {}, { callerScope: owner })).rejects.toMatchObject({ code: 'INVALID_PARAMS' });
    await expect(router.call('pool.list', { bogusKey: true }, { callerScope: owner })).rejects.toMatchObject({ code: 'INVALID_PARAMS' });
    expect(calls).toHaveLength(1);

    // Read-only scope caller allowed pool.list but denied pool.import (scope check before handler).
    const readOnlyCaller = { principalId: 'reader', scopes: [LOCAL_READ_SCOPE], kind: 'local-owner' as const, channelKind: 'uds-owner' as const };
    await router.call('pool.list', {}, { callerScope: readOnlyCaller });
    await expect(
      router.call('pool.import', { dir: '/tmp/x', ownership: 'dedicated' }, { callerScope: readOnlyCaller }),
    ).rejects.toMatchObject({ code: 'POLICY_DENIED' });
    expect(calls.filter((c) => c.method === 'import')).toHaveLength(0);
  });

  it('pool.reconcile on quarantined slot never reports available on failure and updates pool.list after healthy restore (mock ctx.pool)', async () => {
    let healWorks = false;
    const slotState = { id: 'slot-q1', state: 'quarantined', enabled: false };
    const mockPool: PoolControlServiceLike = {
      list: async () => ({ ok: true, slots: [{ ...slotState }] }),
      import: async () => ({ ok: true }),
      admit: async () => ({ ok: true }),
      disable: async () => ({ ok: true }),
      drain: async () => ({ ok: true }),
      reconcile: async () => {
        if (!healWorks) return { ok: false, restored: false, state: 'quarantined', reason: 'unarchived_changes_still_present' };
        slotState.state = 'available';
        slotState.enabled = true;
        return { ok: true, restored: true, state: 'available' };
      },
      inspect: async () => ({ ok: true }),
    };
    const router = new DefaultControlRouter();
    registerPoolRoutes(router, { pool: mockPool });
    const ctx = { callerScope: createLocalOwnerCallerScope() };

    const r1 = (await router.call('pool.reconcile', { slotId: 'slot-q1' }, ctx)) as { ok: boolean; state: string };
    expect(r1.ok).toBe(false);
    expect(r1.state).toBe('quarantined');
    const l1 = (await router.call('pool.list', {}, ctx)) as { slots: Array<{ state: string }> };
    expect(l1.slots[0].state).toBe('quarantined');

    healWorks = true;
    const r2 = (await router.call('pool.reconcile', { slotId: 'slot-q1' }, ctx)) as { ok: boolean; state: string };
    expect(r2.ok).toBe(true);
    const l2 = (await router.call('pool.list', {}, ctx)) as { slots: Array<{ state: string }> };
    expect(l2.slots[0].state).toBe('available');
  });
});

describe('pool-routes real DirectoryPoolBroker integration E2E', () => {
  it('import -> unadmitted not allocatable -> admit 2 -> 3 concurrent only 2 acquire (pool_exhausted for 3rd, no user dir grabbed) -> release back to available with cache preserved', async () => {
    const root = makeTmp();
    const parent = path.join(root, 'user-dirs');
    for (let i = 1; i <= 3; i++) initCleanRepo(path.join(parent, `Dedicated${i}`));
    for (let i = 1; i <= 3; i++) initCleanRepo(path.join(parent, `Borrowed${i}`));

    const db = openDatabase(path.join(root, 'wb.sqlite'));
    runMigrations(db);
    dbs.push(db);
    const cas = await openArtifactStore({ casRoot: path.join(root, 'cas'), db });
    const coord = new LeaseCoordinator({ db, hostLockDir: path.join(root, 'host-locks') });
    const broker = new DirectoryPoolBroker(db, cas, coord, { stateDir: path.join(root, 'state') });

    for (const t of ['task_a', 'task_b', 'task_c', 'task_pre']) insertTask(db, t);

    const poolService = createPoolControlService({ broker });
    const router = new DefaultControlRouter();
    registerPoolRoutes(router, { pool: poolService });
    const ctx = { callerScope: createLocalOwnerCallerScope() };

    // Import via RPC: all 6 land in admission_pending with enabled=false.
    const impDed = (await router.call('pool.import', {
      dir: parent,
      ownership: 'dedicated',
      name: 'D3',
      projectKey: 'futu-pool-e2e',
      slotDirs: ['Dedicated1', 'Dedicated2', 'Dedicated3'],
    }, ctx)) as { ok: boolean; poolId: string; slots: Array<{ id: string; state: string; enabled: boolean }> };
    const impBor = (await router.call('pool.import', {
      dir: parent,
      ownership: 'borrowed',
      projectKey: 'futu-pool-e2e',
      slotDirs: ['Borrowed1', 'Borrowed2', 'Borrowed3'],
    }, ctx)) as { slots: Array<{ id: string }> };

    expect(impDed.slots).toHaveLength(3);
    for (const s of impDed.slots) {
      expect(s.state).toBe('admission_pending');
      expect(s.enabled).toBe(false);
    }
    expect(impBor.slots).toHaveLength(3);

    // Unadmitted slots are never allocated.
    await expect(
      broker.acquireForTask({ taskId: 'task_pre', runnerId: 'local', projectKey: 'futu-pool-e2e', maxWaitMs: 40 }),
    ).rejects.toMatchObject({ code: 'WORKTREE_BUSY', reasonCode: 'pool_exhausted' });

    // Admit 2 dedicated slots via router.
    const a1 = (await router.call('pool.admit', { slotId: impDed.slots[0].id }, ctx)) as { admitted: boolean };
    const a2 = (await router.call('pool.admit', { slotId: impDed.slots[1].id }, ctx)) as { admitted: boolean };
    expect(a1.admitted).toBe(true);
    expect(a2.admitted).toBe(true);

    const listAfterAdmit = (await router.call('pool.list', { poolId: impDed.poolId }, ctx)) as { slots: Array<{ id: string; state: string; enabled: boolean }> };
    expect(listAfterAdmit.slots.filter((s) => s.state === 'available' && s.enabled)).toHaveLength(2);
    expect(listAfterAdmit.slots.filter((s) => s.state === 'admission_pending')).toHaveLength(4); // 1 dedicated + 3 borrowed still protected

    // 3 concurrent acquires -> only 2 get slots, 3rd gets pool_exhausted.
    const attempts = await Promise.allSettled([
      broker.acquireForTask({ taskId: 'task_a', runnerId: 'local', projectKey: 'futu-pool-e2e', maxWaitMs: 60 }),
      broker.acquireForTask({ taskId: 'task_b', runnerId: 'local', projectKey: 'futu-pool-e2e', maxWaitMs: 60 }),
      broker.acquireForTask({ taskId: 'task_c', runnerId: 'local', projectKey: 'futu-pool-e2e', maxWaitMs: 60 }),
    ]);
    const okOnes = attempts.filter((a): a is PromiseFulfilledResult<Awaited<ReturnType<DirectoryPoolBroker['acquireForTask']>>> => a.status === 'fulfilled');
    const busyOnes = attempts.filter((a) => a.status === 'rejected');
    expect(okOnes).toHaveLength(2);
    expect(busyOnes).toHaveLength(1);
    const busyReason = (busyOnes[0] as PromiseRejectedResult).reason as { code?: string; reasonCode?: string };
    expect(busyReason.code ?? 'WORKTREE_BUSY').toBe('WORKTREE_BUSY');
    expect(busyReason.reasonCode).toBe('pool_exhausted');
    expect(new Set(okOnes.map((o) => o.value.slotId)).size).toBe(2);
    expect(okOnes.every((o) => o.value.ownership === 'dedicated')).toBe(true);

    // Still 4 unadmitted slots untouched.
    expect(broker.listSlots().filter((s) => s.state === 'admission_pending')).toHaveLength(4);

    // Release 2 acquired -> hot cache / baseline retained and state back to available.
    for (const o of okOnes) {
      const rel = await o.value.release({ fencingToken: o.value.fencingToken });
      expect(rel.ok).toBe(true);
      expect(rel.state).toBe('available');
    }
    const listAfterRel = (await router.call('pool.list', { poolId: impDed.poolId }, ctx)) as { slots: Array<{ id: string; state: string; enabled: boolean; baselineBranch?: string }> };
    const avail = listAfterRel.slots.filter((s) => s.state === 'available' && s.enabled);
    expect(avail).toHaveLength(2);

    // inspect + drain/undrain/disable via router with real pool service.
    const insp = (await router.call('pool.inspect', { slotId: impDed.slots[0].id }, ctx)) as { ok: boolean; slot: { id: string }; backups: unknown[]; restoreGuidance: string };
    expect(insp.ok).toBe(true);
    expect(insp.slot.id).toBe(impDed.slots[0].id);
    expect(Array.isArray(insp.backups)).toBe(true);
    expect(typeof insp.restoreGuidance).toBe('string');

    const drained = (await router.call('pool.drain', { slotId: impDed.slots[2].id, drainAfterRelease: true }, ctx)) as { slot: { state: string; drainAfterRelease: boolean } };
    expect(drained.slot.drainAfterRelease).toBe(true);
    const undrained = (await router.call('pool.drain', { slotId: impDed.slots[2].id, undrain: true }, ctx)) as { slot: { drainAfterRelease: boolean } };
    expect(undrained.slot.drainAfterRelease).toBe(false);
  }, 30_000);
});
