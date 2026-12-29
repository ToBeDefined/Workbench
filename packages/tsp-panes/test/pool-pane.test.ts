import { describe, it, expect, vi, afterEach } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { View } from '@stencil-hq/tern';
import type { Node } from '@stencil-hq/tern';
import { z } from 'zod';
import { UdsServer } from '@wb/protocol/uds-server';
import { RpcRouter } from '@wb/protocol/router';
import { poolControlSpecs } from '@wb/contracts/control/pool';
import type { ControlMethodSpec } from '@wb/contracts/control/core';
import {
  POOL_SLOT_STATES,
  POOL_SLOT_STATE_TONES,
  buildPoolViewModel,
  poolSlotStateTone,
} from '../src/pool-view-model.js';
import { renderPoolPane, startPoolPane } from '../src/pool-pane.js';
import type { PoolSlotInput } from '../src/pool-view-model.js';

const tmpDirs: string[] = [];
const servers: UdsServer[] = [];

const repoRoot = path.resolve(path.dirname(new URL(import.meta.url).pathname), '..', '..', '..');
const wbBinTs = path.join(repoRoot, 'apps', 'wb', 'src', 'bin.ts');
const tsxLoader = import.meta.resolve('tsx');

function makeTmp(prefix = 'wb-poolpane-test-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  const real = fs.realpathSync(d);
  expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  expect(path.basename(real).startsWith(prefix)).toBe(true);
  tmpDirs.push(real);
  return real;
}

afterEach(async () => {
  while (servers.length > 0) {
    try { await servers.pop()!.close(); } catch { /* closed */ }
  }
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
    expect(path.basename(real).startsWith('wb-poolpane-test-')).toBe(true);
    fs.rmSync(real, { recursive: true, force: true });
  }
});

function sampleSlots(): PoolSlotInput[] {
  return [
    { id: 's-avail', poolId: 'poolA', displayName: 'FutuClient1', ownership: 'dedicated', state: 'available', enabled: true, fencingGeneration: 2, baselineBranch: 'main', cacheHot: true },
    { id: 's-act1', poolId: 'poolA', displayName: 'FutuClient2', ownership: 'dedicated', state: 'active', enabled: true, fencingGeneration: 5, ownerTaskId: 'task-1' },
    { id: 's-act2', poolId: 'poolB', displayName: 'FutuClient3', ownership: 'borrowed', state: 'active', enabled: true, fencingGeneration: 1 },
    { id: 's-pend', poolId: 'poolB', displayName: 'FutuClient4', ownership: 'borrowed', state: 'admission_pending', enabled: false, fencingGeneration: 0 },
  ];
}

function isNode(v: unknown): v is Node {
  return Boolean(v && typeof v === 'object' && typeof (v as { kind?: unknown }).kind === 'string' && Array.isArray((v as { children?: unknown }).children));
}

function walk(n: unknown): Node[] {
  if (!isNode(n)) return [];
  const out: Node[] = [n];
  for (const c of n.children) out.push(...walk(c));
  return out;
}

function assertKeysValidAndUnique(root: unknown): void {
  const all = walk(root);
  const globalKeys = new Set<unknown>();
  for (const n of all) {
    const sibSeen = new Set<unknown>();
    for (const c of n.children) {
      const k = (c as Node).props?.key;
      if (k !== undefined && k !== null) {
        expect(sibSeen.has(k)).toBe(false);
        sibSeen.add(k);
      }
    }
    const ownKey = (n as Node).props?.key;
    if (ownKey !== undefined && ownKey !== null) {
      expect(globalKeys.has(ownKey), `duplicate key ${String(ownKey)} anywhere in tree`).toBe(false);
      globalKeys.add(ownKey);
    }
  }
}

function collectKinds(root: unknown): string[] {
  return walk(root).map((n) => n.kind);
}

function runWbCli(argv: string[], envExtra: Record<string, string> = {}): { status: number; stdout: string; stderr: string } {
  const home = makeTmp();
  const r = spawnSync(process.execPath, ['--conditions=source', '--import', tsxLoader, wbBinTs, ...argv], {
    cwd: repoRoot,
    encoding: 'utf8',
    timeout: 30_000,
    env: {
      ...process.env,
      ...envExtra,
      WORKBENCH_HOME: home,
      WORKBENCH_CORE_SOCKET: path.join(home, 'nonexistent.sock'),
    },
  });
  return { status: typeof r.status === 'number' ? r.status : 1, stdout: r.stdout ?? '', stderr: r.stderr ?? '' };
}

async function runWbCliAsync(argv: string[], envExtra: Record<string, string> = {}): Promise<{ status: number; stdout: string; stderr: string }> {
  const home = makeTmp();
  return new Promise((resolve) => {
    const child = spawn(process.execPath, ['--conditions=source', '--import', tsxLoader, wbBinTs, ...argv], {
      cwd: repoRoot,
      env: {
        ...process.env,
        ...envExtra,
        WORKBENCH_HOME: home,
        WORKBENCH_CORE_SOCKET: path.join(home, 'nonexistent.sock'),
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (d: string) => { stdout += d; });
    child.stderr.on('data', (d: string) => { stderr += d; });
    const timer = setTimeout(() => { child.kill('SIGKILL'); }, 25_000);
    child.on('close', (code) => {
      clearTimeout(timer);
      resolve({ status: typeof code === 'number' ? code : 1, stdout, stderr });
    });
  });
}

describe('M3-LPB-01 pool-view-model pure mapping', () => {
  it('covers all 7 slot states with explicit tones, 4 stats, pool filter tabs, ownership badges and blobAvailable=false honesty', () => {
    expect(POOL_SLOT_STATES).toEqual([
      'admission_pending', 'available', 'reserved', 'active', 'releasing', 'quarantined', 'disabled',
    ]);
    const tones = new Set(POOL_SLOT_STATES.map((s) => poolSlotStateTone(s)));
    for (const s of POOL_SLOT_STATES) {
      expect(POOL_SLOT_STATE_TONES[s]).toBe(poolSlotStateTone(s));
    }
    expect(tones.size).toBeGreaterThanOrEqual(4);

    const vm = buildPoolViewModel({
      slots: sampleSlots(),
      loading: false,
      queueDepth: 3,
      backups: [
        { backupId: 'b-ok', backupKind: 'release', tier: 'rolling', blobAvailable: true, sha256s: ['0123456789abcdef'] },
        { backupId: 'b-gc', backupKind: 'quarantine', tier: 'rolling', blobAvailable: false, sha256s: ['fedcba9876543210'] },
      ],
    });
    expect(vm.state).toBe('success');
    expect(vm.stats).toHaveLength(4);
    expect(vm.stats.map((s) => s.value)).toEqual(['1', '2', '3', '1']); // availDedicated=1, occupied=2, queued=3, protectedUnadmitted=1 (s-pend admission_pending; s-act2 borrowed but admitted+active)

    expect(vm.tabs.length).toBe(3); // all + poolA + poolB
    expect(vm.rows).toHaveLength(4);
    const firstRow = vm.rows[0];
    expect((firstRow.cells.ownership as { badge: { text: string } }).badge.text).toBe('dedicated');
    expect((firstRow.cells.state as { badge: { tone: string } }).badge.tone).toBe(POOL_SLOT_STATE_TONES.available);

    expect(vm.backups).toHaveLength(2);
    expect(vm.backups[1].blobAvailable).toBe(false);
    expect(vm.backups[1].text).toContain('sha256');
    expect(vm.backups[1].text).toContain('已回收');
    expect(vm.backups[1].restoreHint).toContain('blobAvailable=false');
    expect(vm.detailKv.length).toBeGreaterThan(4);

    const filtered = buildPoolViewModel({ slots: sampleSlots(), loading: false, poolFilter: 'poolB' });
    expect(filtered.rows).toHaveLength(2);
    expect(filtered.rows.every((r) => r.id.startsWith('s-'))).toBe(true);
  });

  it('provides loading / error / empty / success four states and is pure on frozen input', () => {
    const frozenSlots = Object.freeze(sampleSlots().map((s) => Object.freeze({ ...s })));
    const input = Object.freeze({ slots: frozenSlots, loading: false });
    const before = JSON.stringify(input);
    const a = buildPoolViewModel(input);
    const b = buildPoolViewModel(input);
    expect(a).toEqual(b);
    expect(JSON.stringify(input)).toBe(before);

    expect(buildPoolViewModel({ slots: [], loading: true }).state).toBe('loading');
    expect(buildPoolViewModel({ slots: [], loading: false, error: 'boom rpc' }).state).toBe('error');
    expect(buildPoolViewModel({ slots: [], loading: false }).state).toBe('empty');
    expect(buildPoolViewModel({ slots: sampleSlots(), loading: false }).state).toBe('success');
  });
});

describe('M3-LPB-01 pool-pane TSX rendering and interactions', () => {
  it('renders all 4 states through View.from without ViewError, with globally unique keys and expected component kinds', () => {
    for (const input of [
      { slots: sampleSlots(), loading: true },
      { slots: sampleSlots(), loading: false, error: '<err>failed</err>' },
      { slots: [], loading: false },
      { slots: sampleSlots(), loading: false, backups: [{ backupId: 'b1', blobAvailable: false, backupKind: 'release' }] },
    ]) {
      const root = renderPoolPane(input, {});
      expect(() => View.from(root)).not.toThrow();
      assertKeysValidAndUnique(root);
      const kinds = collectKinds(root);
      expect(kinds).toContain('col');
      expect(kinds).toContain('stats');
      expect(kinds).toContain('tabs');
      expect(kinds).toContain('badge');
    }
    const successKinds = collectKinds(renderPoolPane({ slots: sampleSlots(), loading: false }, {}));
    expect(successKinds).toContain('table');
    expect(successKinds).toContain('card');
    expect(successKinds).toContain('kv');
    expect(successKinds).toContain('button');
  });

  it('wires RPC-only command handlers and table/tab selection callbacks (no local shell/file side effects)', () => {
    const onAdmit = vi.fn();
    const onDrain = vi.fn();
    const onDisable = vi.fn();
    const onReconcile = vi.fn();
    const onSelectSlot = vi.fn();
    const onSelectPoolTab = vi.fn();
    const onRefresh = vi.fn();

    const root = renderPoolPane(
      { slots: sampleSlots(), loading: false, selectedSlotId: 's-avail' },
      { onAdmit, onDrain, onDisable, onReconcile, onSelectSlot, onSelectPoolTab, onRefresh },
    );
    View.from(root);
    const nodes = walk(root);

    const byKey = (k: string) => nodes.find((n) => (n.props as Record<string, unknown>).key === k)!;
    const invoke = (k: string, field: 'onClick' | 'onSelect' | 'onChange', ev: unknown) => {
      const n = byKey(k);
      expect(n, `node with key ${k} exists`).toBeTruthy();
      if (field === 'onClick') expect((n.props as Record<string, unknown>).actions).toBeTruthy();
      const fn = (n.handlers as unknown as Record<string, ((e: unknown) => unknown) | undefined> | undefined)?.[field];
      expect(typeof fn, `${k} ${field} handler wired`).toBe('function');
      fn!(ev);
    };
    invoke('pool-action-admit-btn', 'onClick', {});
    invoke('pool-action-drain-btn', 'onClick', {});
    invoke('pool-action-disable-btn', 'onClick', {});
    invoke('pool-action-reconcile-btn', 'onClick', {});
    expect(onAdmit).toHaveBeenCalledWith('s-avail');
    expect(onDrain).toHaveBeenCalledWith('s-avail');
    expect(onDisable).toHaveBeenCalledWith('s-avail');
    expect(onReconcile).toHaveBeenCalledWith('s-avail');

    invoke('pool-slots-table', 'onSelect', { item: 's-act1' });
    expect(onSelectSlot).toHaveBeenCalledWith('s-act1');

    invoke('pool-filter-tabs', 'onChange', { value: 'pool:poolB' });
    expect(onSelectPoolTab).toHaveBeenCalledWith('poolB');

    invoke('pool-head-refresh-btn', 'onClick', {});
    expect(onRefresh).toHaveBeenCalled();
  });

  it('startPoolPane loads via pool.list/pool.inspect RPC only and renders valid TSP trees then closes cleanly', async () => {
    const rpcCalls: Array<{ method: string; params: unknown }> = [];
    const rpc = {
      async request(method: string, params?: unknown) {
        rpcCalls.push({ method, params });
        if (method === 'pool.list') {
          return { ok: true, slots: sampleSlots() };
        }
        if (method === 'pool.inspect') {
          return { ok: true, backups: [{ backupId: 'b1', backupKind: 'release', tier: 'rolling', blobAvailable: false, sha256s: ['abcd1234ef56'] }] };
        }
        return { ok: true };
      },
    };

    const rendered: unknown[] = [];
    let wake: ((v: unknown) => void) | null = null;
    const mockSurface = {
      render(v: unknown) {
        View.from(v);
        rendered.push(v);
      },
      async close() {},
    };
    const session = {
      open() { return mockSurface; },
      next() { return new Promise((resolve) => { wake = resolve; }); },
      async close() { const w = wake; wake = null; w?.(null); },
    };

    const handle = await startPoolPane({ rpc, connectImpl: async () => session as never });
    expect(handle).not.toBeNull();
    expect(rpcCalls.some((c) => c.method === 'pool.list')).toBe(true);
    expect(rpcCalls.some((c) => c.method === 'pool.inspect')).toBe(true);
    // UI only ever calls pool.* RPC methods.
    expect(rpcCalls.every((c) => c.method.startsWith('pool.'))).toBe(true);
    expect(rendered.length).toBeGreaterThan(0);
    assertKeysValidAndUnique(rendered[rendered.length - 1]);

    await handle!.close();
    expect(handle!.isClosed).toBe(true);
  });
});

describe('wb pane and wb pool CLI integration', () => {
  it('wb pane open --kind pool --print-argv outputs JSON argv array with pool-pane entry; mission unchanged', () => {
    const rPool = runWbCli(['pane', 'open', '--kind', 'pool', '--print-argv']);
    expect(rPool.status, rPool.stderr).toBe(0);
    const argv = JSON.parse(rPool.stdout) as string[];
    expect(Array.isArray(argv)).toBe(true);
    expect(argv.every((x) => typeof x === 'string')).toBe(true);
    expect(argv.some((s) => s.includes('pool-pane'))).toBe(true);
    const ki = argv.indexOf('--kind');
    expect(ki).toBeGreaterThan(-1);
    expect(argv[ki + 1]).toBe('pool');

    const rMission = runWbCli(['pane', 'open', '--kind', 'mission', '--print-argv']);
    expect(rMission.status).toBe(0);
    const mArgv = JSON.parse(rMission.stdout) as string[];
    expect(mArgv.some((s) => s.endsWith('runtime.js'))).toBe(true);
    expect(mArgv).toContain('mission');
  });

  it('wb pool list/import/admit commands over real UDS return pure JSON-parseable stdout and admission_pending hint on human import', async () => {
    const dir = makeTmp('wb-poolpane-test-uds-');
    const socketPath = path.join(dir, 'core.sock');
    const serverCalls: Array<{ method: string; req: unknown }> = [];

    const router = new RpcRouter();
    const healthSpec: ControlMethodSpec = {
      name: 'system.health',
      request: z.object({}).passthrough(),
      response: z.object({ ok: z.boolean() }).passthrough(),
      requiredScope: 'local:read',
      kind: 'query',
    };
    router.register(healthSpec, () => ({ ok: true }));
    for (const spec of Object.values(poolControlSpecs)) {
      router.register(spec, (req) => {
        serverCalls.push({ method: spec.name, req });
        if (spec.name === 'pool.list') return { ok: true, slots: [{ id: 'slot-1', state: 'available' }] };
        if (spec.name === 'pool.import') return { ok: true, poolId: 'p1', importedCount: 1, slots: [{ id: 'slot-9', state: 'admission_pending', enabled: false }], message: 'imported' };
        return { ok: true, slotId: 'slot-1' };
      });
    }
    const srv = new UdsServer({ socketPath, router });
    await srv.start();
    servers.push(srv);

    const listRes = await runWbCliAsync(['pool', 'list', '--pool', 'p1', '--json', '--socket', socketPath, '--no-spawn']);
    expect(listRes.status, listRes.stderr || listRes.stdout).toBe(0);
    const parsedList = JSON.parse(listRes.stdout.trim()) as { slots: Array<{ id: string }> };
    expect(Array.isArray(parsedList.slots)).toBe(true);

    const impJson = await runWbCliAsync(['pool', 'import', '--dir', '/tmp/pool-parent', '--ownership', 'dedicated', '--name', 'demo', '--json', '--socket', socketPath, '--no-spawn']);
    expect(impJson.status, impJson.stderr || impJson.stdout).toBe(0);
    const parsedImp = JSON.parse(impJson.stdout.trim()) as { poolId: string; importedCount: number };
    expect(parsedImp.poolId).toBe('p1');
    expect(parsedImp.importedCount).toBe(1);
    // Human hint NOT polluting JSON stdout.
    expect(impJson.stdout).not.toContain('提示');

    const impHuman = await runWbCliAsync(['pool', 'import', '--dir', '/tmp/pool-parent', '--ownership', 'dedicated', '--name', 'demo', '--socket', socketPath, '--no-spawn']);
    expect(impHuman.status, impHuman.stderr || impHuman.stdout).toBe(0);
    expect(impHuman.stdout).toContain('admission_pending');

    const admitRes = await runWbCliAsync(['pool', 'admit', 'slot-9', '--json', '--socket', socketPath, '--no-spawn']);
    expect(admitRes.status, admitRes.stderr).toBe(0);
    JSON.parse(admitRes.stdout.trim());

    const importRpc = serverCalls.filter((c) => c.method === 'pool.import')[0];
    expect(importRpc.req).toEqual({ dir: '/tmp/pool-parent', ownership: 'dedicated', name: 'demo' });
  }, 40_000);
});
