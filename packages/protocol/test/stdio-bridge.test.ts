import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { PassThrough } from 'node:stream';
import { fileURLToPath } from 'node:url';
import { once } from 'node:events';
import { afterEach, describe, expect, it } from 'vitest';
import { z } from 'zod';
import type { ControlMethodSpec } from '@wb/contracts/control/core';
import { RpcRouter } from '../src/router.js';
import { UdsServer } from '../src/uds-server.js';
import { StdioBridge } from '../src/stdio-bridge.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..', '..');
const pluginDir = path.join(repoRoot, 'clients', 'tern-plugin');
const verifyScript = path.join(pluginDir, 'scripts', 'verify.mjs');
const bridgeTsPath = path.join(here, '..', 'src', 'stdio-bridge.ts');
const tsxLoader = import.meta.resolve('tsx');

const tempDirs: string[] = [];
const servers: UdsServer[] = [];
const bridges: StdioBridge[] = [];

function makeTmpDir(prefix = 'wb-stdio-bridge-test-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tempDirs.push(d);
  return fs.realpathSync(d);
}

afterEach(async () => {
  while (bridges.length) await bridges.pop()!.close().catch(() => {});
  while (servers.length) await servers.pop()!.close().catch(() => {});
  while (tempDirs.length) fs.rmSync(tempDirs.pop()!, { recursive: true, force: true });
});

async function waitFor(cond: () => boolean, timeoutMs = 10_000, label = 'condition'): Promise<void> {
  const start = Date.now();
  while (!cond()) {
    if (Date.now() - start > timeoutMs) throw new Error(`timed out after ${timeoutMs}ms waiting for ${label}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

interface TestEvent {
  seq: number;
  threadId: string;
  text: string;
}

interface SubscribeCall {
  threadId: string | undefined;
  afterSeq: number;
}

function createAsyncQueue<T>() {
  const items: T[] = [];
  let wake: (() => void) | null = null;
  let closed = false;
  return {
    push(v: T) {
      if (closed) return;
      items.push(v);
      const w = wake;
      wake = null;
      w?.();
    },
    close() {
      closed = true;
      const w = wake;
      wake = null;
      w?.();
    },
    async next(): Promise<IteratorResult<T>> {
      while (items.length === 0) {
        if (closed) return { done: true, value: undefined };
        await new Promise<void>((resolve) => {
          wake = resolve;
        });
      }
      return { done: false, value: items.shift()! };
    },
  };
}

interface FakeCoreState {
  events: TestEvent[];
  subscribers: Set<(ev: TestEvent) => void>;
  subscribeCalls: SubscribeCall[];
}

function makeFakeCoreState(): FakeCoreState {
  return { events: [], subscribers: new Set(), subscribeCalls: [] };
}

function emitCoreEvent(state: FakeCoreState, ev: TestEvent): void {
  state.events.push(ev);
  for (const fn of state.subscribers) fn(ev);
}

async function startFakeCore(socketPath: string, state: FakeCoreState): Promise<UdsServer> {
  const router = new RpcRouter();

  const eventsSubSpec: ControlMethodSpec = {
    name: 'events.subscribe',
    request: z.object({ afterSeq: z.number().int().nonnegative().default(0), threadId: z.string().optional() }).strict(),
    response: z.object({ seq: z.number(), threadId: z.string(), text: z.string() }).passthrough(),
    requiredScope: 'local:read',
    kind: 'subscription',
  };
  router.register(eventsSubSpec, (rawReq) => {
    const req = rawReq as { afterSeq: number; threadId?: string };
    state.subscribeCalls.push({ threadId: req.threadId, afterSeq: req.afterSeq });
    const queue = createAsyncQueue<TestEvent>();
    // Include boundary event seq === afterSeq to prove the bridge dedups seq <= lastSeq.
    for (const ev of state.events) {
      if (ev.seq >= req.afterSeq && (!req.threadId || ev.threadId === req.threadId)) queue.push(ev);
    }
    const listener = (ev: TestEvent) => {
      if (!req.threadId || ev.threadId === req.threadId) queue.push(ev);
    };
    state.subscribers.add(listener);
    return (async function* () {
      try {
        while (true) {
          const r = await queue.next();
          if (r.done) return;
          yield r.value;
        }
      } finally {
        state.subscribers.delete(listener);
      }
    })();
  });

  const snapshotSpec: ControlMethodSpec = {
    name: 'test.snapshot',
    request: z.object({}).passthrough(),
    response: z.object({ tasks: z.array(z.string()), marker: z.string() }).strict(),
    requiredScope: 'local:read',
    kind: 'query',
  };
  router.register(snapshotSpec, () => ({ tasks: ['task-alpha', 'task-beta'], marker: `snapshot-at-${state.events.length}` }));

  const taskListSpec: ControlMethodSpec = {
    name: 'task.list',
    request: z.object({ echoedTag: z.string().optional() }).strict(),
    response: z.object({ items: z.array(z.string()), echoedTag: z.string().optional() }).passthrough(),
    requiredScope: 'local:read',
    kind: 'query',
  };
  router.register(taskListSpec, (rawReq) => {
    const req = rawReq as { echoedTag?: string };
    return req.echoedTag ? { items: ['t1'], echoedTag: req.echoedTag } : { items: ['t1'] };
  });

  const failSpec: ControlMethodSpec = {
    name: 'test.fail',
    request: z.object({}).passthrough(),
    response: z.object({}).passthrough(),
    requiredScope: 'local:read',
    kind: 'command',
  };
  router.register(failSpec, () => {
    throw new Error('intentional core failure');
  });

  const server = new UdsServer({ socketPath, router });
  await server.start();
  servers.push(server);
  return server;
}

interface CapturedLines {
  messages: Record<string, unknown>[];
  rawLines: string[];
  parseErrors: string[];
  stderrText: () => string;
}

function captureBridgeIo(): { input: PassThrough; output: PassThrough; stderr: PassThrough; cap: CapturedLines } {
  const input = new PassThrough();
  const output = new PassThrough();
  const stderr = new PassThrough();
  const messages: Record<string, unknown>[] = [];
  const rawLines: string[] = [];
  const parseErrors: string[] = [];
  let stdoutBuf = '';
  let stderrBuf = '';
  output.on('data', (chunk: Buffer) => {
    stdoutBuf += chunk.toString('utf8');
    let idx = stdoutBuf.indexOf('\n');
    while (idx >= 0) {
      const line = stdoutBuf.slice(0, idx);
      stdoutBuf = stdoutBuf.slice(idx + 1);
      if (line.trim()) {
        rawLines.push(line);
        try {
          messages.push(JSON.parse(line) as Record<string, unknown>);
        } catch (err) {
          parseErrors.push(`${line}: ${err instanceof Error ? err.message : String(err)}`);
        }
      }
      idx = stdoutBuf.indexOf('\n');
    }
  });
  stderr.on('data', (chunk: Buffer) => {
    stderrBuf += chunk.toString('utf8');
  });
  return { input, output, stderr, cap: { messages, rawLines, parseErrors, stderrText: () => stderrBuf } };
}

function runVerify(args: string[], opts?: { cwd?: string }): { status: number; stdout: string; stderr: string } {
  const r = spawnSync(process.execPath, [verifyScript, ...args], {
    cwd: opts?.cwd ?? repoRoot,
    encoding: 'utf8',
    timeout: 90_000,
    maxBuffer: 32 * 1024 * 1024,
  });
  return { status: typeof r.status === 'number' ? r.status : 1, stdout: r.stdout || '', stderr: r.stderr || '' };
}

describe('stdio-bridge Core UDS connector', () => {
  it('forwards single and batch RPC requests over NDJSON stdin/stdout with clean framing and error payloads', async () => {
    const dir = makeTmpDir();
    const socketPath = path.join(dir, 'core.sock');
    const state = makeFakeCoreState();
    await startFakeCore(socketPath, state);

    const { input, output, stderr, cap } = captureBridgeIo();
    const bridge = new StdioBridge({ socketPath, input, output, stderr, requestTimeoutMs: 4_000 });
    bridges.push(bridge);
    await bridge.start();
    await bridge.ensureConnected(4_000);

    input.write(JSON.stringify({ id: 1, method: 'task.list', params: {} }) + '\n');
    input.write(JSON.stringify([{ id: 'b1', method: 'task.list', params: { echoedTag: 'A' } }, { id: 'b2', method: 'task.list', params: { echoedTag: 'B' } }]) + '\n');
    input.write('{not-valid-json}\n');
    input.write(JSON.stringify({ id: 'err1', method: 'test.fail', params: {} }) + '\n');
    input.write(JSON.stringify({ id: 'p1', method: 'bridge.ping', params: {} }) + '\n');

    await waitFor(() => [1, 'b1', 'b2', 'err1', 'p1'].every((id) => cap.messages.some((m) => m.id === id)), 8_000, 'all RPC responses');

    const byId = new Map(cap.messages.map((m) => [m.id, m]));
    expect(byId.get(1)).toMatchObject({ id: 1, result: { items: ['t1'] } });
    expect(byId.get('b1')).toMatchObject({ id: 'b1', result: { echoedTag: 'A' } });
    expect(byId.get('b2')).toMatchObject({ id: 'b2', result: { echoedTag: 'B' } });
    expect(byId.get('err1')?.error).toMatchObject({ message: expect.stringContaining('intentional core failure') });
    expect(byId.get('p1')?.result).toMatchObject({ ok: true, connected: true });
    expect(cap.parseErrors).toEqual([]);
    expect(cap.stderrText()).toContain('invalid JSON on stdin');

    await bridge.close();
    expect(bridge.isConnected).toBe(false);
  }, 30_000);

  it('reconnects after a 2s Core UDS outage, replays each subscription cursor, dedups, and pushes catch-up snapshots', async () => {
    const dir = makeTmpDir();
    const socketPath = path.join(dir, 'core.sock');
    const state = makeFakeCoreState();
    await startFakeCore(socketPath, state);

    const { input, output, stderr, cap } = captureBridgeIo();
    const bridge = new StdioBridge({
      socketPath,
      input,
      output,
      stderr,
      reconnectBaseDelayMs: 120,
      reconnectMaxDelayMs: 400,
      connectTimeoutMs: 500,
      requestTimeoutMs: 4_000,
    });
    bridges.push(bridge);
    await bridge.start();
    await bridge.ensureConnected(4_000);

    // Two block subscriptions with independent cursors and channels.
    input.write(
      JSON.stringify({
        id: 'sub-a',
        method: 'bridge.subscribe',
        params: { channel: 'mission:blockA', method: 'events.subscribe', params: { threadId: 'tA' }, snapshotMethod: 'test.snapshot' },
      }) + '\n'
    );
    input.write(
      JSON.stringify({
        id: 'sub-b',
        method: 'bridge.subscribe',
        params: { channel: 'mission:blockB', method: 'events.subscribe', params: { threadId: 'tB' }, snapshotMethod: 'test.snapshot' },
      }) + '\n'
    );
    await waitFor(() => cap.messages.some((m) => m.id === 'sub-a') && cap.messages.some((m) => m.id === 'sub-b'), 6_000, 'subscribe acks');

    emitCoreEvent(state, { seq: 1, threadId: 'tA', text: 'a1' });
    emitCoreEvent(state, { seq: 2, threadId: 'tA', text: 'a2' });
    emitCoreEvent(state, { seq: 3, threadId: 'tA', text: 'a3' });
    emitCoreEvent(state, { seq: 1, threadId: 'tB', text: 'b1' });
    const seqsFor = (ch: string) =>
      cap.messages
        .filter((m) => m.type === 'push' && m.channel === ch && typeof (m.data as { seq?: unknown })?.seq === 'number')
        .map((m) => (m.data as TestEvent).seq);

    await waitFor(() => seqsFor('mission:blockA').length === 3 && seqsFor('mission:blockB').length === 1, 5_000, 'initial live events');

    // Kill Core UDS server for 2 seconds, leaving bridge running and subscriptions pending.
    const srv1 = servers.pop()!;
    await srv1.close();
    await waitFor(() => cap.messages.some((m) => m.type === 'push' && m.channel === '__bridge__' && (m.data as { state?: string })?.state === 'disconnected'), 4_000, 'disconnected status push');
    await new Promise((r) => setTimeout(r, 2_000));
    expect(bridge.isConnected).toBe(false);

    // Persist events produced while Core was away (in shared backing store) before Core comes back.
    emitCoreEvent(state, { seq: 4, threadId: 'tA', text: 'a4-offline' });
    emitCoreEvent(state, { seq: 5, threadId: 'tA', text: 'a5-offline' });
    emitCoreEvent(state, { seq: 2, threadId: 'tB', text: 'b2-offline' });
    emitCoreEvent(state, { seq: 6, threadId: 'tA', text: 'a6-after-restart' });

    const callsBeforeRestart = state.subscribeCalls.length;
    await startFakeCore(socketPath, state);

    // Bridge status 'reconnected' is emitted only after all subscriptions resubscribed and snapshots fetched.
    await waitFor(
      () => cap.messages.some((m) => m.type === 'push' && m.channel === '__bridge__' && (m.data as { state?: string })?.state === 'reconnected'),
      8_000,
      'reconnected status push after Core restart'
    );
    expect(bridge.isConnected).toBe(true);

    const resubCalls = state.subscribeCalls.slice(callsBeforeRestart);
    const resubA = resubCalls.find((c) => c.threadId === 'tA');
    const resubB = resubCalls.find((c) => c.threadId === 'tB');
    expect(resubA?.afterSeq).toBe(3);
    expect(resubB?.afterSeq).toBe(1);

    expect(seqsFor('mission:blockA').sort((a, b) => a - b)).toEqual([1, 2, 3, 4, 5, 6]);
    expect(seqsFor('mission:blockB').sort((a, b) => a - b)).toEqual([1, 2]);

    const snapshotPushes = cap.messages.filter(
      (m) => m.type === 'push' && m.channel === 'mission:blockA' && (m.data as { kind?: string })?.kind === 'snapshot' && (m.data as { reason?: string })?.reason === 'reconnect'
    );
    expect(snapshotPushes.length).toBe(1);
    expect((snapshotPushes[0] as { data: { afterSeq: number; snapshot: { tasks: string[] } } }).data).toMatchObject({
      afterSeq: 3,
      snapshot: { tasks: ['task-alpha', 'task-beta'] },
    });

    // Every push line strictly matches { type: 'push', channel, data } keys.
    const pushes = cap.messages.filter((m) => m.type === 'push');
    expect(pushes.length).toBeGreaterThan(0);
    for (const p of pushes) expect(Object.keys(p).sort()).toEqual(['channel', 'data', 'type']);
    expect(cap.parseErrors).toEqual([]);

    // Unsubscribe blockB stops blockB pushes while blockA keeps flowing.
    input.write(JSON.stringify({ id: 'unsub-b', method: 'bridge.unsubscribe', params: { channel: 'mission:blockB' } }) + '\n');
    await waitFor(() => cap.messages.some((m) => m.id === 'unsub-b'), 4_000, 'unsubscribe ack');
    const countBBefore = seqsFor('mission:blockB').length;
    emitCoreEvent(state, { seq: 3, threadId: 'tB', text: 'b3-after-unsub' });
    emitCoreEvent(state, { seq: 7, threadId: 'tA', text: 'a7' });
    await waitFor(() => seqsFor('mission:blockA').includes(7), 4_000, 'blockA still receiving after blockB unsub');
    expect(seqsFor('mission:blockB').length).toBe(countBBefore);
  }, 40_000);

  it('runs as a real spawned Node stdio child process and exits cleanly when stdin closes', async () => {
    const dir = makeTmpDir();
    const socketPath = path.join(dir, 'core.sock');
    await startFakeCore(socketPath, makeFakeCoreState());

    const child = spawn(process.execPath, ['--conditions=source', '--import', tsxLoader, bridgeTsPath, '--socket', socketPath], {
      cwd: repoRoot,
      stdio: ['pipe', 'pipe', 'pipe'],
      env: { ...process.env },
    });
    let stdoutBuf = '';
    const lines: string[] = [];
    child.stdout.on('data', (c: Buffer) => {
      stdoutBuf += c.toString('utf8');
      let i = stdoutBuf.indexOf('\n');
      while (i >= 0) {
        lines.push(stdoutBuf.slice(0, i));
        stdoutBuf = stdoutBuf.slice(i + 1);
        i = stdoutBuf.indexOf('\n');
      }
    });
    let stderrText = '';
    child.stderr.on('data', (c: Buffer) => {
      stderrText += c.toString('utf8');
    });

    try {
      child.stdin.write(JSON.stringify({ id: 'child-rpc-1', method: 'task.list', params: {} }) + '\n');
      await waitFor(
        () => {
          if (child.exitCode !== null || child.signalCode !== null) {
            throw new Error(`bridge child exited early code=${child.exitCode} signal=${child.signalCode}\n${stderrText}`);
          }
          return lines.some((l) => (JSON.parse(l) as { id?: string }).id === 'child-rpc-1');
        },
        10_000,
        'child process RPC response'
      );
      const parsed = lines.map((l) => JSON.parse(l) as Record<string, unknown>);
      const resp = parsed.find((m) => m.id === 'child-rpc-1');
      expect(resp).toMatchObject({ id: 'child-rpc-1', result: { items: ['t1'] } });
      expect(stderrText).not.toContain('Error:');

      const exitPromise = once(child, 'exit') as Promise<[number | null, NodeJS.Signals | null]>;
      child.stdin.end();
      const [code, signal] = await Promise.race([
        exitPromise,
        new Promise<never>((_, reject) => setTimeout(() => reject(new Error('child did not exit within 5s after stdin EOF')), 5_000)),
      ]);
      expect(signal).toBeNull();
      expect(code).toBe(0);
    } finally {
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
    }
  }, 30_000);
});

describe('Tern plugin skeleton and verify.mjs headless tester', () => {
  it('declares manifest contract and predeclared modules with UI sandbox restrictions', () => {
    const manifest = fs.readFileSync(path.join(pluginDir, 'plugin.toml'), 'utf8');
    expect(manifest).toMatch(/schema\s*=\s*1/);
    expect(manifest).toMatch(/id\s*=\s*"workbench"/);
    expect(manifest).toMatch(/host\s*=\s*"host\.luau"/);
    expect(manifest).toMatch(/window\s*=\s*"window\.luau"/);
    expect(manifest).toMatch(/id\s*=\s*"mission"/);
    expect(manifest).toMatch(/title\s*=\s*"Mission Control"/);
    expect(manifest).toMatch(/ui\s*=\s*"main"/);

    const expectedModules = [
      'src/view-model.luau',
      'views/shared.luau',
      'views/overview.luau',
      'views/detail.luau',
      'views/gates.luau',
      'views/evidence.luau',
      'mr/model-mr.luau',
      'mr/views-mr.luau',
      'mr/actions-mr.luau',
    ];
    for (const rel of expectedModules) {
      expect(manifest).toContain(`"${rel}"`);
      const content = fs.readFileSync(path.join(pluginDir, rel), 'utf8');
      expect(content.trim().length).toBeGreaterThan(0);
      expect(content).toContain('return ');
      for (const forbidden of ['tern.process', 'tern.fetch', 'ui.cap']) {
        expect(content).not.toContain(forbidden);
      }
    }
    const uiSource = fs.readFileSync(path.join(pluginDir, 'ui.luau'), 'utf8');
    for (const forbidden of ['tern.process', 'tern.fetch', 'ui.cap']) {
      expect(uiSource).not.toContain(forbidden);
    }
    const luaRequire = (spec: string) => ['req', 'uire(', JSON.stringify(spec), ')'].join('');
    for (const stem of ['view-model', 'shared', 'overview', 'detail', 'gates', 'evidence']) {
      expect(uiSource).toContain(luaRequire(stem));
    }
    const hostSource = fs.readFileSync(path.join(pluginDir, 'host.luau'), 'utf8');
    expect(hostSource).toContain(luaRequire('./src/bridge-client'));
    expect(hostSource).toContain('model = function');
    expect(hostSource).toContain('tern.block.define("mission"');

    const pkgJson = JSON.parse(fs.readFileSync(path.join(pluginDir, 'package.json'), 'utf8')) as { name: string; scripts: Record<string, string> };
    expect(pkgJson.name).toBe('@wb/tern-plugin');
    expect(pkgJson.scripts.typecheck).toContain('verify.mjs');
    expect(pkgJson.scripts.test).toBeTruthy();
  });

  it('passes headless smoke (all 9 stems loaded, shot layouts parseable, clean stderr) and leaves no artifacts in repo', () => {
    const beforeFiles = fs.readdirSync(pluginDir).sort();
    const r = runVerify(['--mode', 'smoke']);
    expect(r.status, `stdout=${r.stdout}\nstderr=${r.stderr}`).toBe(0);
    expect(fs.existsSync(path.join(pluginDir, 'tern.d.luau'))).toBe(false);
    expect(fs.readdirSync(pluginDir).sort()).toEqual(beforeFiles);
    const strayLayouts = fs.readdirSync(pluginDir, { recursive: true }) as string[];
    expect(strayLayouts.filter((f) => f.endsWith('.layout.json') || f.endsWith('.png'))).toEqual([]);
  }, 90_000);

  it('runs --unit specs: passing assertions exit 0, failing assertion returns non-zero with file:line position on stderr', () => {
    const fixtureDir = makeTmpDir('wb-plg01-unit-fixture-');
    const passPath = path.join(fixtureDir, 'bridge_ok_spec.luau');
    fs.writeFileSync(
      passPath,
      [
        `local bridge = ${['req', 'uire'].join('')}('../src/bridge-client')`,
        `assert(type(bridge.create) == 'function', 'bridge.create must be exported')`,
        `return function()`,
        `\tlocal ok = true`,
        `\tassert(ok, 'returned function spec ran')`,
        `end`,
        '',
      ].join('\n')
    );
    const passRun = runVerify(['--unit', passPath]);
    expect(passRun.status, `stderr=${passRun.stderr}`).toBe(0);

    const failPath = path.join(fixtureDir, 'failing_case_spec.luau');
    fs.writeFileSync(
      failPath,
      [
        `local function double(x)`,
        `\treturn x * 3`,
        `end`,
        `local got = double(2)`,
        `assert(got == 4, 'WB_ASSERT_DOUBLE expected 4 got ' .. tostring(got))`,
        '',
      ].join('\n')
    );
    const failRun = runVerify(['--unit', failPath]);
    expect(failRun.status).not.toBe(0);
    expect(failRun.stderr).toContain('WB_ASSERT_DOUBLE');
    expect(failRun.stderr).toMatch(/failing_case_spec\.luau:5:/);

    // Package-relative spec path (as used by PLG-02 tests/model_spec.luau) also resolves.
    const pkgCopy = path.join(fixtureDir, 'pkg-copy');
    fs.cpSync(pluginDir, pkgCopy, { recursive: true });
    fs.mkdirSync(path.join(pkgCopy, 'tests'), { recursive: true });
    fs.copyFileSync(passPath, path.join(pkgCopy, 'tests', 'rel_spec.luau'));
    const relRun = runVerify(['--mode', 'unit', '--spec', 'tests/rel_spec.luau', '--package', pkgCopy], { cwd: fixtureDir });
    expect(relRun.status, `stderr=${relRun.stderr}`).toBe(0);
  }, 90_000);

  it('catches bad block host missing model via anti-fake-green triple check (non-zero + plugin failed to load)', () => {
    const fixtureDir = makeTmpDir('wb-plg01-badhost-');
    const pkgCopy = path.join(fixtureDir, 'pkg');
    fs.cpSync(pluginDir, pkgCopy, { recursive: true });
    fs.writeFileSync(
      path.join(pkgCopy, 'host.luau'),
      `tern.block.define("mission", { init = function() return {} end, view = function() return {} end })\n`
    );
    const r = runVerify(['--mode', 'smoke', '--package', pkgCopy]);
    expect(r.status).not.toBe(0);
    expect(r.stderr).toContain('plugin failed to load');
  }, 90_000);

  it('detects a broken required module in the ui bundle and fails smoke instead of fake-green', () => {
    const fixtureDir = makeTmpDir('wb-plg01-brokenmod-');
    const pkgCopy = path.join(fixtureDir, 'pkg');
    fs.cpSync(pluginDir, pkgCopy, { recursive: true });
    fs.writeFileSync(path.join(pkgCopy, 'views', 'gates.luau'), `error("WB_BROKEN_GATES_MODULE")\nreturn {}\n`);
    const r = runVerify(['--mode', 'smoke', '--package', pkgCopy]);
    expect(r.status).not.toBe(0);
    expect(r.stderr).toContain('wb-mission-root');
  }, 90_000);

  it('typechecks all Luau sources via tern.d.luau + luau-lsp and fails non-zero when luau-lsp is missing', () => {
    const okRun = runVerify(['--mode', 'typecheck']);
    expect(okRun.status, `stdout=${okRun.stdout}\nstderr=${okRun.stderr}`).toBe(0);
    expect(okRun.stdout).toContain('typecheck OK');
    expect(fs.existsSync(path.join(pluginDir, 'tern.d.luau'))).toBe(false);

    const missingRun = runVerify(['--mode', 'typecheck', '--luau-lsp', '/nonexistent-dir/luau-lsp']);
    expect(missingRun.status).not.toBe(0);
    expect(missingRun.stderr).toContain('luau-lsp');
  }, 60_000);
});
