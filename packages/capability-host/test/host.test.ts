import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { z } from 'zod';
import type { CapabilityContext, CapabilityManifest } from '@wb/contracts/capability';
import { createLocalOwnerCallerScope } from '@wb/contracts/policy';
import { ToolRegistry } from '@wb/tool-gateway/registry';
import { ToolGatewayError } from '@wb/tool-gateway/types';
import type { ToolCallContextInput } from '@wb/tool-gateway/types';
import { ScopeContainer } from '../src/scope.js';
import { ToolNamespaceError, type PackContext } from '../src/pack-context.js';
import { CapabilityPackHost } from '../src/host.js';

const TMP_PREFIX = 'wb-cap1-test-';
const tmpDirs: string[] = [];
const hosts: CapabilityPackHost[] = [];

const silentLogger = { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} };

afterEach(async () => {
  while (hosts.length) {
    try { await hosts.pop()!.close(); } catch { /* ignore */ }
  }
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep) && path.basename(real).startsWith(TMP_PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch { /* ignore */ }
  }
});

function makeTmp(): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  tmpDirs.push(d);
  return d;
}

function makeManifest(id: string, extra: Partial<CapabilityManifest> = {}): CapabilityManifest {
  return CapabilityManifestSchemaLike({ id, version: '1.0.0', apiVersion: 1, displayName: id, requiredScopes: [], ...extra });
}

function CapabilityManifestSchemaLike(m: CapabilityManifest): CapabilityManifest {
  return m;
}

function ownerToolCtx(): ToolCallContextInput {
  return { callerScope: createLocalOwnerCallerScope('cap-test-owner') };
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

async function waitUntil(pred: () => boolean, timeoutMs = 4_000, label = 'condition'): Promise<void> {
  const t0 = Date.now();
  while (!pred()) {
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitUntil timeout: ${label}`);
    await sleep(15);
  }
}

function isPidAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

describe('M4-CAP-01 ScopeContainer LIFO and pack timer cleanup', () => {
  it('ScopeContainer runs disposers LIFO, aborts signal, and is idempotent on repeat dispose', async () => {
    const scope = new ScopeContainer();
    const order: number[] = [];
    scope.add(() => { order.push(1); });
    scope.add(() => { order.push(2); });
    scope.add(async () => { order.push(3); });
    await scope.dispose();
    await scope.dispose();
    expect(order).toEqual([3, 2, 1]);
    expect(scope.signal.aborted).toBe(true);
    expect(scope.isDisposed).toBe(true);
  });

  it('pack interval/timeout timers registered via ctx.jobs never fire after disable(packId)', async () => {
    const host = new CapabilityPackHost({ logger: silentLogger });
    hosts.push(host);
    let ticks = 0;
    let timeoutsFired = 0;
    const pack = {
      manifest: makeManifest('timer-pack'),
      activate(rawCtx: CapabilityContext) {
        const ctx = rawCtx as unknown as PackContext;
        ctx.jobs.setInterval(() => { ticks += 1; }, 15);
        ctx.jobs.setTimeout(() => { timeoutsFired += 1; }, 60);
      },
      deactivate() {},
    };
    await host.registerLocal(pack);
    await sleep(45);
    expect(ticks).toBeGreaterThan(0);
    expect(timeoutsFired).toBe(0);

    expect(await host.disable('timer-pack')).toBe(true);
    const snapTicks = ticks;
    const snapTimeouts = timeoutsFired;
    await sleep(100);
    expect(ticks).toBe(snapTicks);
    expect(timeoutsFired).toBe(snapTimeouts);
    expect(host.list()).toHaveLength(0);
    expect(host.list({ includeDisabled: true })).toHaveLength(1);
    expect(host.list({ includeDisabled: true })[0].enabled).toBe(false);

    // Idempotent repeat disable: safe, returns false without side effects.
    expect(await host.disable('timer-pack')).toBe(false);
    expect(await host.disable('unknown-never-registered')).toBe(false);
  });
});

describe('M4-CAP-01 namespace, built-in collision, atomic batch and PackContext isolation', () => {
  it('rejects unnamespaced tools, cross-pack namespaces, wb_ built-in names and name collisions; batch is atomic', async () => {
    const toolRegistry = new ToolRegistry();
    toolRegistry.register({
      name: 'pack_a_builtin',
      description: 'builtin tool',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      handler: async () => ({ content: [{ type: 'text', text: 'builtin' }] }),
    });
    const host = new CapabilityPackHost({
      toolRegistry,
      logger: silentLogger,
      reservedToolNames: ['pack_a_reserved'],
    });
    hosts.push(host);

    let ctxA: CapabilityContext | undefined;
    const packA = {
      manifest: makeManifest('pack-a'),
      activate(rawCtx: CapabilityContext) {
        const ctx = rawCtx as unknown as PackContext;
        ctxA = ctx;
        ctx.registerTools([{ name: 'pack_a_ping', description: 'ping' }]);
      },
    };
    await host.registerLocal(packA);
    const c = ctxA as unknown as PackContext;

    expect(() => c.registerTools([{ name: 'no_namespace', handler: async () => ({ ok: true }) }])).toThrow(/namespace/i);
    expect(() => c.registerTools([{ name: 'pack_b_steal', handler: async () => ({ ok: true }) }])).toThrow(/namespace/i);
    expect(() => c.registerTools([{ name: 'wb_hijack', handler: async () => ({ ok: true }) }])).toThrow(ToolNamespaceError);
    expect(() => c.registerTools([{ name: 'pack_a_builtin', handler: async () => ({ ok: true }) }])).toThrow(/collides/i);
    expect(() => c.registerTools([{ name: 'pack_a_reserved', handler: async () => ({ ok: true }) }])).toThrow(/collides/i);

    // Atomic batch: first valid tool must NOT remain registered when second is invalid.
    expect(() => c.registerTools([
      { name: 'pack_a_would_be_valid', handler: async () => ({ ok: true }) },
      { name: 'pack_a_builtin', handler: async () => ({ ok: true }) },
    ])).toThrow(/collides/i);
    expect(host.toolRegistry.has('pack_a_would_be_valid')).toBe(false);
    expect(host.toolRegistry.has('pack_a_builtin')).toBe(true); // original builtin untouched
    expect(host.toolRegistry.has('pack_a_ping')).toBe(true);

    // Duplicate name within same batch rejected atomically too.
    expect(() => c.registerTools([
      { name: 'pack_a_dup', handler: async () => ({ ok: true }) },
      { name: 'pack_a_dup', handler: async () => ({ ok: true }) },
    ])).toThrow(/duplicate/i);
    expect(host.toolRegistry.has('pack_a_dup')).toBe(false);
  });

  it('pack context exposes ONLY facade keys (no db/SQLite/raw storage), isolates KV per packId, and strips secret config', async () => {
    const logSpy = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
    const host = new CapabilityPackHost({ logger: logSpy });
    hosts.push(host);

    let ctx1: PackContext | undefined;
    let ctx2: PackContext | undefined;
    await host.registerLocal({
      manifest: makeManifest('iso-one'),
      activate(c: CapabilityContext) {
        ctx1 = c as unknown as PackContext;
        ctx1.scopedStorage.set('sharedKey', { owner: 1, nested: { n: 1 } });
      },
    }, { config: { limit: 5, apiToken: 'top-secret-token', password: 'pw123', nested: { ok: true, secretKey: 'shh' } } });

    await host.registerLocal({
      manifest: makeManifest('iso-two'),
      activate(c: CapabilityContext) {
        ctx2 = c as unknown as PackContext;
        ctx2.scopedStorage.set('sharedKey', { owner: 2 });
      },
    });

    expect(Object.keys(ctx1!).sort()).toEqual(['config', 'events', 'jobs', 'logger', 'registerTools', 'scopedStorage']);
    expect('db' in ctx1!).toBe(false);
    expect('sqlite' in ctx1!).toBe(false);
    expect('storage' in ctx1!).toBe(false);
    expect(Object.isFrozen(ctx1!)).toBe(true);

    expect(ctx1!.scopedStorage.get('sharedKey')).toEqual({ owner: 1, nested: { n: 1 } });
    expect(ctx2!.scopedStorage.get('sharedKey')).toEqual({ owner: 2 });
    const got = ctx1!.scopedStorage.get('sharedKey') as { owner: number; nested: { n: number } };
    got.nested.n = 999;
    expect((ctx1!.scopedStorage.get('sharedKey') as { nested: { n: number } }).nested.n).toBe(1);

    expect(ctx1!.config()).toEqual({ limit: 5, nested: { ok: true } });
    const cfg = ctx1!.config();
    cfg.limit = 999;
    expect(ctx1!.config().limit).toBe(5);

    ctx1!.logger.info('hello world');
    expect(logSpy.info).toHaveBeenCalledWith('[iso-one] hello world', undefined);
  });
});

describe('M4-CAP-01 in-flight tool cancellation and async event queue isolation', () => {
  it('Pack A tool registered during activation removed from catalog on disable and in-flight hung call is cancelled', async () => {
    const toolRegistry = new ToolRegistry();
    const host = new CapabilityPackHost({ toolRegistry, logger: silentLogger });
    hosts.push(host);
    let started = false;

    const pack = {
      manifest: makeManifest('cancel-pack'),
      activate(rawCtx: CapabilityContext) {
        const ctx = rawCtx as unknown as PackContext;
        ctx.registerTools([
          {
            name: 'cancel_pack_hang',
            description: 'hangs until cancelled',
            inputSchema: z.object({}),
            handler: async () => {
              started = true;
              return new Promise(() => { /* never resolves on its own */ });
            },
          },
        ]);
      },
    };
    await host.registerLocal(pack);
    expect(host.toolRegistry.list().map((t) => t.name)).toContain('cancel_pack_hang');

    const execPromise = host.toolRegistry.execute('cancel_pack_hang', {}, ownerToolCtx());
    await waitUntil(() => started, 2_000, 'handler started');
    await host.disable('cancel-pack');

    const res = await execPromise; // resolves quickly due to scope abort race
    expect(res.isError).toBe(true);
    expect((res.details as { code: string }).code).toBe('PACK_DISABLED');

    // Removed from catalog after disable.
    expect(host.toolRegistry.has('cancel_pack_hang')).toBe(false);
    await expect(host.toolRegistry.execute('cancel_pack_hang', {}, ownerToolCtx())).rejects.toBeInstanceOf(ToolGatewayError);
  });

  it('events.subscribe delivers via async FIFO queue without awaiting handlers in emit; unsubscribes on disable', async () => {
    const host = new CapabilityPackHost({ logger: silentLogger });
    hosts.push(host);
    const received: number[] = [];
    const eventError = new Error('handler internal failure');

    const pack = {
      manifest: makeManifest('evt-pack'),
      activate(rawCtx: CapabilityContext) {
        const ctx = rawCtx as unknown as PackContext;
        ctx.events.subscribe('job.done', async (ev) => {
          const n = (ev as { n: number }).n;
          await sleep(10);
          if (n === 99) throw eventError; // errors must not break queue
          received.push(n);
        });
      },
    };
    await host.registerLocal(pack);

    host.emitEvent('job.done', { n: 1 });
    host.emitEvent('job.done', { n: 99 });
    host.emitEvent('job.done', { n: 2 });
    // Synchronous immediately after emit: plugin async handlers have NOT completed -> emitter never awaited them.
    expect(received).toEqual([]);

    await waitUntil(() => received.length === 2, 3_000, 'queued handlers drained');
    expect(received).toEqual([1, 2]);

    // Queue event 3 and immediately disable before it can complete -> dropped.
    host.emitEvent('job.done', { n: 3 });
    await host.disable('evt-pack');
    host.emitEvent('job.done', { n: 4 });
    await sleep(50);
    expect(received).toEqual([1, 2]);
  });
});

const SIDECAR_SCRIPT = `#!/usr/bin/env node
import readline from 'node:readline';

const rl = readline.createInterface({ input: process.stdin });
function send(obj) { process.stdout.write(JSON.stringify(obj) + '\\n'); }

rl.on('line', (line) => {
  if (!line.trim()) return;
  let msg;
  try { msg = JSON.parse(line); } catch { return; }
  const { id, method, params } = msg;
  if (method === 'activate') {
    send({
      jsonrpc: '2.0', id,
      result: {
        manifest: { id: 'sidecar-demo', version: '1.2.0', apiVersion: 1, displayName: 'Sidecar Demo', requiredScopes: [] },
        tools: [{ name: 'sidecar_demo_echo', description: 'Echo via sidecar', inputSchema: { type: 'object' } }],
      },
    });
    return;
  }
  if (method === 'tool') {
    const args = (params && params.args) || {};
    if (args.crash === true) {
      process.exit(1); // hard sidecar exit during tool call
      return;
    }
    send({ jsonrpc: '2.0', id, result: { ok: true, echo: args.text ?? 'default', fromPid: process.pid } });
    return;
  }
  if (method === 'job') {
    send({ jsonrpc: '2.0', id, result: { jobOk: true, kind: params && params.kind } });
    return;
  }
  if (method === 'deactivate') {
    send({ jsonrpc: '2.0', id, result: { ok: true } });
    setTimeout(() => process.exit(0), 10);
    return;
  }
  if (id !== undefined) send({ jsonrpc: '2.0', id, error: { code: -32601, message: 'unknown method' } });
});
`;

describe('M4-CAP-01 Sidecar pack isolation, crash survival and PACK_UNAVAILABLE', () => {
  it('loads sidecar via stdio JSON-RPC (activate/tool/job), survives process.exit(1) with PACK_UNAVAILABLE, cleans on disable', async () => {
    const dir = makeTmp();
    const scriptPath = path.join(dir, 'sidecar.mjs');
    fs.writeFileSync(scriptPath, SIDECAR_SCRIPT, { mode: 0o755 });

    const toolRegistry = new ToolRegistry();
    toolRegistry.register({
      name: 'core_alive_check',
      description: 'core liveness probe',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      handler: async () => ({ content: [{ type: 'text', text: JSON.stringify({ coreAlive: true }) }], structuredContent: { coreAlive: true } }),
    });

    const host = new CapabilityPackHost({ toolRegistry, logger: silentLogger });
    hosts.push(host);
    const summary = await host.loadSidecarPack({
      command: process.execPath,
      args: [scriptPath],
    });
    expect(summary.id).toBe('sidecar-demo');
    expect(summary.enabled).toBe(true);
    expect(summary.tools).toContain('sidecar_demo_echo');

    const pid = host.getSidecarPid('sidecar-demo');
    expect(typeof pid).toBe('number');

    // Normal RPC 'tool' call works.
    const ok = await host.toolRegistry.execute('sidecar_demo_echo', { text: 'hello-from-sidecar' }, ownerToolCtx());
    expect(ok.isError).not.toBe(true);
    expect((ok.structuredContent as { echo: string }).echo).toBe('hello-from-sidecar');

    // RPC 'job' method works.
    const jobRes = (await host.callSidecarJob('sidecar-demo', 'demo_job', { n: 1 })) as { jobOk: boolean; kind: string };
    expect(jobRes).toEqual({ jobOk: true, kind: 'demo_job' });

    // Trigger process.exit(1) inside sidecar during tool call -> in-flight call gets PACK_UNAVAILABLE, Core stays alive.
    const crashCall = await host.toolRegistry.execute('sidecar_demo_echo', { crash: true }, ownerToolCtx());
    expect(crashCall.isError).toBe(true);
    expect((crashCall.details as { code: string }).code).toBe('PACK_UNAVAILABLE');
    expect(JSON.stringify(crashCall.content)).toContain('PACK_UNAVAILABLE');

    // Subsequent tool calls after crash still return PACK_UNAVAILABLE (fast tombstone path, not 30s timeout).
    const afterCrash = await host.toolRegistry.execute('sidecar_demo_echo', { text: 'after-crash' }, ownerToolCtx());
    expect(afterCrash.isError).toBe(true);
    expect((afterCrash.details as { code: string }).code).toBe('PACK_UNAVAILABLE');
    await waitUntil(() => host.getPackStatus('sidecar-demo') === 'failed', 2_000, 'pack status marked failed');

    // Core itself is alive and unaffected.
    const alive = await host.toolRegistry.execute('core_alive_check', {}, ownerToolCtx());
    expect((alive.structuredContent as { coreAlive: boolean }).coreAlive).toBe(true);

    // Disable after crash cleans tombstone tools from ToolRegistry and is idempotent.
    await host.disable('sidecar-demo');
    expect(host.toolRegistry.has('sidecar_demo_echo')).toBe(false);
    await host.disable('sidecar-demo');
  }, 20_000);

  it('clean disable on live sidecar terminates child process (no leaked sidecar process) and removes tools', async () => {
    const dir = makeTmp();
    const scriptPath = path.join(dir, 'sidecar2.mjs');
    fs.writeFileSync(scriptPath, SIDECAR_SCRIPT, { mode: 0o755 });

    const host = new CapabilityPackHost({ logger: silentLogger });
    hosts.push(host);
    await host.loadSidecarPack({ command: process.execPath, args: [scriptPath] });
    const pid = host.getSidecarPid('sidecar-demo')!;
    expect(isPidAlive(pid)).toBe(true);

    await host.disable('sidecar-demo');
    await waitUntil(() => !isPidAlive(pid), 3_000, 'sidecar child process terminated');
    expect(isPidAlive(pid)).toBe(false);
    expect(host.toolRegistry.has('sidecar_demo_echo')).toBe(false);
    expect(host.list()).toHaveLength(0);
  }, 15_000);
});
