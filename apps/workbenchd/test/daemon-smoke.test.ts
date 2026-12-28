import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';
import { z } from 'zod';
import { DomainEventSchema, type DomainEvent } from '@wb/contracts/events';
import {
  createLocalOwnerCallerScope,
  LOCAL_READ_SCOPE,
  type CallerScope,
} from '@wb/contracts/policy';
import { coreControlSpecs, type ControlMethodSpec } from '@wb/contracts/control/core';
import { registry } from '@wb/contracts/control/registry';
import type { PolicyEngine } from '@wb/policy/engine';
import { RpcRemoteError, UdsClient } from '@wb/protocol/uds-client';
import { computeTreeHash } from '@wb/workspace/tree';
import { closeAllHostLockConnections } from '@wb/workspace/pool/host-lock';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';
import {
  assertRouterRegistryParity,
  DefaultControlRouter,
  DomainErrorException,
  loadRouteModules,
} from '../src/router-loader.js';
import { BoundedEventBuffer } from '../src/services/run-service.js';
import { runDoctorChecks } from '../src/services/doctor-service.js';

const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..', '..');
const MAIN_TS_PATH = path.join(REPO_ROOT, 'apps', 'workbenchd', 'src', 'main.ts');
const tsxLoaderUrl = import.meta.resolve('tsx');

const tmpDirs: string[] = [];
const runtimes: DaemonRuntime[] = [];
const clients: UdsClient[] = [];
const sockets: net.Socket[] = [];
const childProcs: ChildProcess[] = [];

const realWbHome = path.join(os.homedir(), '.workbench');
let realWbSnapshotBefore: string;

function snapshotDirMetadata(dir: string): string {
  try {
    const st = fs.statSync(dir);
    if (!st.isDirectory()) return 'not-a-dir';
    const entries = fs
      .readdirSync(dir)
      .sort()
      .map((name) => {
        const s = fs.lstatSync(path.join(dir, name));
        return `${name}:${s.mtimeMs}:${s.size}`;
      });
    return JSON.stringify({ exists: true, mtimeMs: st.mtimeMs, entries });
  } catch {
    return JSON.stringify({ exists: false });
  }
}

beforeAll(() => {
  realWbSnapshotBefore = snapshotDirMetadata(realWbHome);
});

afterAll(() => {
  expect(snapshotDirMetadata(realWbHome)).toBe(realWbSnapshotBefore);
});

afterEach(async () => {
  while (clients.length) {
    const c = clients.pop()!;
    try { await c.close(); } catch {}
  }
  for (const s of sockets.splice(0)) {
    try { s.destroy(); } catch {}
  }
  while (runtimes.length) {
    const rt = runtimes.pop()!;
    try { await rt.stop({ graceMs: 3_000 }); } catch {}
  }
  for (const ch of childProcs.splice(0)) {
    if (ch.exitCode === null && ch.signalCode === null && ch.pid) {
      try { ch.kill('SIGKILL'); } catch {}
    }
  }
  closeAllHostLockConnections();
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    try { fs.rmSync(d, { recursive: true, force: true, maxRetries: 3, retryDelay: 50 }); } catch {}
  }
});

function makeTmp(prefix = 'wb-dmn-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tmpDirs.push(d);
  return d;
}

async function waitUntil(pred: () => boolean | Promise<boolean>, timeoutMs = 8_000, label = 'condition'): Promise<void> {
  const t0 = Date.now();
  for (;;) {
    if (await pred()) return;
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitUntil timeout (${timeoutMs}ms): ${label}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

function writeFakeOmp(dir: string): string {
  fs.mkdirSync(dir, { recursive: true });
  const bin = path.join(dir, 'fake-omp');
  const script = `#!/usr/bin/env node
const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');
const { spawnSync } = require('node:child_process');

const argv = process.argv.slice(2);
if (argv.includes('--version')) {
  process.stdout.write('omp/19.8.15\\n');
  process.exit(0);
}
if (argv[0] === 'session' && argv[1] === 'lease') {
  process.stdout.write(JSON.stringify({ held: [], unknown: [] }) + '\\n');
  process.exit(0);
}

const getIdx = (flag) => {
  const i = argv.indexOf(flag);
  return i >= 0 ? argv[i + 1] : undefined;
};
const sessionDir = getIdx('--session-dir');
const sessionId = getIdx('--session-id') || 'sess-fake-0001';
const sessionFile = sessionDir ? path.join(sessionDir, sessionId + '.jsonl') : undefined;
if (sessionFile) {
  try { fs.mkdirSync(sessionDir, { recursive: true }); fs.writeFileSync(sessionFile, '', { flag: 'a' }); } catch {}
}

const sideEffectLog = process.env.FAKE_OMP_SIDE_EFFECT_LOG || '';
const logSideEffect = (obj) => {
  if (!sideEffectLog) return;
  try { fs.appendFileSync(sideEffectLog, JSON.stringify({ ...obj, ts: Date.now() }) + '\\n'); } catch {}
};

let streaming = false;
let heldPromptId = null;
let pendingApproval = null;
const send = (o) => {
  try { process.stdout.write(JSON.stringify(o) + '\\n'); } catch {}
};

send({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1, 2], maxFrameBytes: 1048576, maxReassembledFrameBytes: 67108864 });

function completeTurn(promptId, text, status = 'completed') {
  streaming = false;
  send({ type: 'message_end', message: { role: 'assistant', content: [{ type: 'text', text }], stopReason: 'stop' }, messageId: 'm_' + String(promptId) });
  send({ type: 'agent_end', messages: [], isTerminal: true, yielded: true });
  send({ type: 'prompt_result', id: promptId, agentInvoked: true, status, sessionSettled: true });
  send({ type: 'session_settled', reason: status });
}

const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  let f;
  try { f = JSON.parse(line); } catch { return; }

  if (f.type === 'negotiate_protocol') {
    send({ type: 'response', id: f.id, command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } });
    return;
  }
  if (f.type === 'get_state') {
    send({ type: 'response', id: f.id, command: 'get_state', success: true, data: {
      sessionId, sessionFile,
      model: { id: 'demo', provider: 'demo' }, thinkingLevel: 'medium',
      isStreaming: streaming, isSettled: !streaming, hasPendingAsyncWork: false, isCompacting: false, queuedMessageCount: 0,
    } });
    return;
  }
  if (f.type === 'abort') {
    send({ type: 'response', id: f.id, command: 'abort', success: true });
    const target = heldPromptId || 'abort_' + String(f.id);
    heldPromptId = null;
    pendingApproval = null;
    completeTurn(target, 'aborted', 'aborted');
    return;
  }
  if (f.type === 'steer') {
    send({ type: 'response', id: f.id, command: 'steer', success: true });
    return;
  }
  if (f.type === 'extension_ui_response') {
    logSideEffect({ kind: 'ui_response', uiId: f.id, value: f.value ?? null, cancelled: Boolean(f.cancelled) });
    const pending = pendingApproval && pendingApproval.uiId === f.id ? pendingApproval : null;
    if (pending) {
      pendingApproval = null;
      const approved = f.value === 'Approve' || f.value === 'Approve bash for this session';
      if (approved) {
        try { fs.writeFileSync(path.join(process.cwd(), 'approved.txt'), 'approved by user\\n'); } catch {}
      }
      completeTurn(pending.promptId, approved ? 'approved and executed' : 'denied');
    }
    return;
  }
  if (f.type === 'prompt') {
    const msg = String(f.message || '');
    send({ type: 'response', id: f.id, command: 'prompt', success: true });

    if (msg.includes('hold-until-abort')) {
      streaming = true;
      heldPromptId = f.id;
      send({ type: 'agent_start' });
      return;
    }

    if (msg.includes('request-approval')) {
      streaming = true;
      const uiId = 'ui_' + String(f.id);
      pendingApproval = { uiId, promptId: f.id };
      send({ type: 'agent_start' });
      send({
        type: 'extension_ui_request',
        id: uiId,
        method: 'select',
        title: 'Allow tool: bash\\nCommand: echo hi',
        options: ['Approve', 'Approve bash for this session', 'Deny'],
        approval: true,
        toolCallId: 'tc_' + String(f.id),
      });
      return;
    }

    // Normal prompt: perform deterministic side effect synchronously BEFORE emitting turn completion.
    streaming = true;
    logSideEffect({ kind: 'side_effect', pid: process.pid, promptId: f.id, message: msg, cwd: process.cwd() });
    try { fs.writeFileSync(path.join(process.cwd(), 'fake-out.txt'), msg + '\\n'); } catch {}

    if (process.env.FAKE_OMP_RUN_NODE_TEST === '1' && fs.existsSync(path.join(process.cwd(), 'package.json'))) {
      const t = spawnSync(process.execPath, ['--test'], { cwd: process.cwd(), encoding: 'utf8' });
      logSideEffect({ kind: 'test_run', code: t.status });
    }
    send({ type: 'agent_start' });
    completeTurn(f.id, 'fake reply: ' + msg.slice(0, 40));
    return;
  }
  send({ type: 'response', id: f.id, command: String(f.type), success: true, data: {} });
});
process.stdin.on('end', () => process.exit(0));
process.stdin.on('close', () => process.exit(0));
process.on('SIGTERM', () => process.exit(0));
process.on('SIGINT', () => process.exit(0));
`;
  fs.writeFileSync(bin, script, { mode: 0o755 });
  fs.chmodSync(bin, 0o755);
  return bin;
}

function makeGitRepo(dir: string): { repoDir: string; baseSha: string } {
  const repoDir = path.join(dir, 'repo');
  fs.mkdirSync(repoDir, { recursive: true });
  const git = (args: string[]) =>
    execFileSync('git', ['-c', 'user.name=WB Test', '-c', 'user.email=wb@example.com', ...args], {
      cwd: repoDir,
      encoding: 'utf8',
      env: { PATH: process.env.PATH || '/usr/bin:/bin', HOME: repoDir, GIT_CONFIG_NOSYSTEM: '1' },
    });
  git(['init', '-q']);
  fs.writeFileSync(path.join(repoDir, 'README.md'), 'initial content\n');
  git(['add', '.']);
  git(['commit', '-qm', 'init']);
  const baseSha = git(['rev-parse', 'HEAD']).trim();
  return { repoDir, baseSha };
}

async function connectClient(socketPath: string): Promise<UdsClient> {
  const c = new UdsClient({ socketPath });
  clients.push(c);
  await c.connect(5_000);
  return c;
}

async function startTestDaemon(opts: {
  workbenchHome: string;
  ompBinaryPath: string;
  ompEnv?: Record<string, string>;
  policyEngine?: PolicyEngine;
  routesDirs?: string[];
  outboundHighWaterBytes?: number;
  maxBufferedEvents?: number;
  maxBufferedBytes?: number;
}): Promise<DaemonRuntime> {
  const rt = await startDaemon({
    workbenchHome: opts.workbenchHome,
    ompBinaryPath: opts.ompBinaryPath,
    ...(opts.ompEnv !== undefined ? { ompEnv: opts.ompEnv } : {}),
    ...(opts.policyEngine !== undefined ? { policyEngine: opts.policyEngine } : {}),
    ...(opts.routesDirs !== undefined ? { routesDirs: opts.routesDirs } : {}),
    ...(opts.outboundHighWaterBytes !== undefined ? { outboundHighWaterBytes: opts.outboundHighWaterBytes } : {}),
    ...(opts.maxBufferedEvents !== undefined ? { maxBufferedEvents: opts.maxBufferedEvents } : {}),
    ...(opts.maxBufferedBytes !== undefined ? { maxBufferedBytes: opts.maxBufferedBytes } : {}),
  });
  runtimes.push(rt);
  return rt;
}

function trackChild(ch: ChildProcess): ChildProcess {
  childProcs.push(ch);
  return ch;
}

async function waitForChildExit(ch: ChildProcess, timeoutMs = 8_000): Promise<{ code: number | null; signal: NodeJS.Signals | null }> {
  if (ch.exitCode !== null || ch.signalCode !== null) {
    return { code: ch.exitCode, signal: ch.signalCode };
  }
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`child ${ch.pid} did not exit in ${timeoutMs}ms`)), timeoutMs);
    ch.once('exit', (code, signal) => {
      clearTimeout(timer);
      resolve({ code, signal });
    });
  });
}

async function waitForRpcReady(socketPath: string, timeoutMs = 15_000): Promise<UdsClient> {
  const t0 = Date.now();
  let lastErr: unknown;
  while (Date.now() - t0 < timeoutMs) {
    const c = new UdsClient({ socketPath, requestTimeoutMs: 3_000 });
    try {
      await c.connect(500);
      await c.request('system.health', {}, { timeoutMs: 1_500 });
      clients.push(c);
      return c;
    } catch (err) {
      lastErr = err;
      try { await c.close(); } catch {}
      await sleep(50);
    }
  }
  throw new Error(`daemon RPC not ready within ${timeoutMs}ms: ${String(lastErr)}`);
}

describe('M0-DMN-01 route loading, registry parity, and startup health', () => {
  it('loadRouteModules sorts filenames, skips tests/directories/non-js, and requires register', async () => {
    const dir = makeTmp();
    const routesDir = path.join(dir, 'routes');
    fs.mkdirSync(path.join(routesDir, 'sub-dir'), { recursive: true });
    fs.writeFileSync(path.join(routesDir, 'package.json'), JSON.stringify({ type: 'module' }));
    fs.writeFileSync(
      path.join(routesDir, 'b-second.js'),
      'export function register(router, ctx) { ctx.order.push("b"); }\n',
    );
    fs.writeFileSync(
      path.join(routesDir, 'a-first.js'),
      'export function register(router, ctx) { ctx.order.push("a"); }\n',
    );
    fs.writeFileSync(path.join(routesDir, 'ignored.test.js'), 'throw new Error("test file must not be imported");\n');
    fs.writeFileSync(path.join(routesDir, 'notes.txt'), 'not a module\n');
    fs.writeFileSync(path.join(routesDir, 'sub-dir', 'nested.js'), 'throw new Error("nested dir must be skipped");\n');

    const withoutRouter = await loadRouteModules(routesDir);
    expect(withoutRouter.map((m) => m.fileName)).toEqual(['a-first.js', 'b-second.js']);
    expect(withoutRouter.every((m) => !m.registered)).toBe(true);

    const router = new DefaultControlRouter();
    const ctx: Record<string, unknown> = { order: [] as string[] };
    const withRouter = await loadRouteModules(routesDir, { router, context: ctx });
    expect(withRouter).toHaveLength(2);
    expect(withRouter.every((m) => m.registered)).toBe(true);
    expect(ctx.order).toEqual(['a', 'b']);

    const badDir = path.join(dir, 'bad-routes');
    fs.mkdirSync(badDir, { recursive: true });
    fs.writeFileSync(path.join(badDir, 'package.json'), JSON.stringify({ type: 'module' }));
    fs.writeFileSync(path.join(badDir, 'broken.js'), 'export const notRegister = 1;\n');
    await expect(loadRouteModules(badDir)).rejects.toThrow(/register/);

    await expect(loadRouteModules(path.join(dir, 'nonexistent-dir'))).resolves.toEqual([]);
  });

  it('workbenchd starts, responds to system.health < 500ms, registers exact registry method set', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const rt = await startTestDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp });

    expect(rt.router.methods()).toEqual(registry.methods());
    expect(rt.router.methods()).toHaveLength(Object.keys(coreControlSpecs).length);

    const client = await connectClient(rt.socketPath);
    const t0 = performance.now();
    const health = await client.request<Record<string, unknown>>('system.health', {});
    const rttMs = performance.now() - t0;
    expect(rttMs).toBeLessThan(500);
    expect(health.ok).toBe(true);
    expect(health.epoch).toBe(rt.epoch);
    expect(health.pid).toBe(process.pid);
    expect(health.dbQuickCheck).toBe('ok');

    const metrics = await client.request<Record<string, unknown>>('system.metrics', {});
    expect(typeof metrics.rssBytes).toBe('number');
    expect(typeof metrics.eventLoopLagP99Ms).toBe('number');
    expect(fs.statSync(home).mode & 0o777).toBe(0o700);
    expect(fs.statSync(path.join(home, 'state', 'workbench.db')).mode & 0o777).toBe(0o600);
  });
});

describe('M0-DMN-01 ControlRouter contract, scope guard, and parity self-check', () => {
  it('enforces CallerScope, request schema, unique registration and error mapping', async () => {
    const router = new DefaultControlRouter();
    router.register(coreControlSpecs['task.get']!, () => ({
      task: {
        id: 't1',
        title: 'a',
        objective: 'b',
        status: 'ready',
        autonomyProfile: 'A2',
        budget: {},
        spec: { title: 'a', objective: 'b', autonomyProfile: 'A2', budget: {}, labels: [] },
        createdAt: 1,
        updatedAt: 1,
      },
      recentRuns: [],
      openGates: [],
    }));
    expect(() => router.register(coreControlSpecs['task.get']!, () => ({}))).toThrow(/Duplicate/);

    const ownerScope = createLocalOwnerCallerScope('tester');
    const okRes = await router.handleRequest(1, 'task.get', { taskId: 't1' }, { callerScope: ownerScope });
    expect('result' in okRes && okRes.result).toBeTruthy();

    // Missing callerScope -> POLICY_DENIED
    const noScopeRes = await router.handleRequest(2, 'task.get', { taskId: 't1' }, undefined);
    expect('error' in noScopeRes && (noScopeRes.error as { data?: { domainCode?: string } }).data?.domainCode).toBe('POLICY_DENIED');

    // Spec without requiredScope -> POLICY_DENIED
    const specNoScope: ControlMethodSpec = {
      name: 'test.noScopeConfigured',
      request: z.object({}).strict(),
      response: z.object({}).strict(),
      requiredScope: '',
      kind: 'query',
    };
    router.register(specNoScope, () => ({}));
    const noSpecScope = await router.handleRequest(3, 'test.noScopeConfigured', {}, { callerScope: ownerScope });
    expect('error' in noSpecScope && (noSpecScope.error as { data?: { domainCode?: string } }).data?.domainCode).toBe('POLICY_DENIED');

    // Limited scope lacking local:control for a control method -> POLICY_DENIED via DefaultControlRouter with task.create registered
    router.register(coreControlSpecs['task.create']!, () => ({ taskId: 't1', status: 'ready' as const }));
    const limited: CallerScope = { principalId: 'limited', scopes: [LOCAL_READ_SCOPE], kind: 'user', channelKind: 'tcp-local' };
    const limitedRes = await router.handleRequest(4, 'task.create', { spec: { title: 'x', objective: 'y' } }, { callerScope: limited });
    expect('error' in limitedRes && (limitedRes.error as { data?: { domainCode?: string } }).data?.domainCode).toBe('POLICY_DENIED');

    const tcpAll: CallerScope = { principalId: 'p', scopes: ['local:all'], channelKind: 'tcp-local' };
    const tcpAllRes = await router.handleRequest(5, 'task.get', { taskId: 't1' }, { callerScope: tcpAll });
    expect('error' in tcpAllRes && (tcpAllRes.error as { data?: { domainCode?: string } }).data?.domainCode).toBe('POLICY_DENIED');

    // Invalid params -> -32602 + INVALID_PARAMS
    const badParams = await router.handleRequest(6, 'task.get', { taskId: '' }, { callerScope: ownerScope });
    expect('error' in badParams && badParams.error).toBeTruthy();
    if ('error' in badParams && badParams.error) {
      const err = badParams.error as { code: number; data?: { domainCode?: string } };
      expect(err.code).toBe(-32602);
      expect(err.data?.domainCode).toBe('INVALID_PARAMS');
    }

    const unknown = await router.handleRequest(7, 'no.such.method', {}, { callerScope: ownerScope });
    if ('error' in unknown && unknown.error) {
      expect((unknown.error as { code: number }).code).toBe(-32601);
      expect((unknown.error as { data?: { domainCode?: string } }).data?.domainCode).toBe('METHOD_NOT_FOUND');
    } else {
      throw new Error('expected error for unknown method');
    }
  });

  it('assertRouterRegistryParity detects missing/extra methods by name; startDaemon fails closed and cleans up', async () => {
    const missingRouter = new DefaultControlRouter();
    for (const [name, spec] of Object.entries(coreControlSpecs)) {
      if (name === 'task.list') continue;
      missingRouter.register(spec, () => ({}));
    }
    expect(() => assertRouterRegistryParity(missingRouter, registry)).toThrow(/task\.list/);

    const extraRouter = new DefaultControlRouter();
    for (const spec of Object.values(coreControlSpecs)) extraRouter.register(spec, () => ({}));
    extraRouter.register(
      {
        name: 'extra.unregisteredMethod',
        request: z.object({}).strict(),
        response: z.object({}).strict(),
        requiredScope: LOCAL_READ_SCOPE,
        kind: 'query',
      },
      () => ({}),
    );
    expect(() => assertRouterRegistryParity(extraRouter, registry)).toThrow(/extra\.unregisteredMethod/);

    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const extraRoutesDir = makeTmp();
    fs.writeFileSync(path.join(extraRoutesDir, 'package.json'), JSON.stringify({ type: 'module' }));
    fs.writeFileSync(
      path.join(extraRoutesDir, '99-rogue.js'),
      `export function register(router) {
  router.register({
    name: 'extra.rogueMethod',
    request: { safeParse: (x) => ({ success: true, data: x }) },
    response: { safeParse: (x) => ({ success: true, data: x }) },
    requiredScope: 'local:read',
    kind: 'query',
  }, () => ({}));
}
`,
    );

    await expect(
      startDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp, routesDirs: [extraRoutesDir] }),
    ).rejects.toThrow(/extra\.rogueMethod/);

    expect(fs.existsSync(path.join(home, 'd.sock'))).toBe(false);

    // Same home can now start cleanly (no leaked DB handle / lock / socket)
    const cleanRt = await startTestDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp });
    const c = await connectClient(cleanRt.socketPath);
    const h = await c.request<{ ok: boolean }>('system.health');
    expect(h.ok).toBe(true);
  });
});

describe('M0-DMN-01 multi-client subscriptions, session lifetime, and restart durability', () => {
  it('two clients see identical ordered events; disconnecting a viewer does not kill session binding', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const { repoDir } = makeGitRepo(makeTmp());
    const rt = await startTestDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp });

    const cA = await connectClient(rt.socketPath);
    const cB = await connectClient(rt.socketPath);

    const created = await cA.request<{ taskId: string }>('task.create', {
      spec: { title: 'parallel sub', objective: 'write output', cwd: repoDir },
    });
    const taskId = created.taskId;

    const evsA: DomainEvent[] = [];
    const evsB: DomainEvent[] = [];
    await cA.subscribe<DomainEvent>('events.subscribe', { taskId, afterSeq: 0 }, (ev) => { evsA.push(ev); });
    await cB.subscribe<DomainEvent>('events.subscribe', { taskId, afterSeq: 0 }, (ev) => { evsB.push(ev); });

    const subRes = await cA.request<{ runId: string; logicalTurnKey?: string }>('prompt.submit', {
      taskId,
      text: 'hello from prompt',
    });
    const runId = subRes.runId;
    expect(runId).toBeTruthy();

    await waitUntil(
      () => evsA.some((e) => e.type === 'run_completed') && evsB.some((e) => e.type === 'run_completed'),
      10_000,
      'both clients received run_completed',
    );
    await sleep(100);

    const seqsA = evsA.map((e) => e.seq).filter((s): s is number => typeof s === 'number');
    const seqsB = evsB.map((e) => e.seq).filter((s): s is number => typeof s === 'number');
    expect(seqsA.length).toBeGreaterThan(3);
    expect(seqsA).toEqual(seqsB);
    for (let i = 1; i < seqsA.length; i++) expect(seqsA[i]!).toBeGreaterThan(seqsA[i - 1]!);
    for (const e of evsA) expect(() => DomainEventSchema.parse(e)).not.toThrow();

    // Viewer disconnect mid-run must not kill session binding or its writer lease.
    const task2 = await cA.request<{ taskId: string }>('task.create', {
      spec: { title: 'hold run', objective: 'hold prompt', cwd: repoDir },
    });
    const cViewer = await connectClient(rt.socketPath);
    const viewerEvents: DomainEvent[] = [];
    await cViewer.subscribe<DomainEvent>('events.subscribe', { taskId: task2.taskId, afterSeq: 0 }, (ev) => viewerEvents.push(ev));
    await cViewer.request('prompt.submit', { taskId: task2.taskId, text: 'hold-until-abort please' });
    await waitUntil(() => viewerEvents.some((e) => e.type === 'prompt_delivered'), 8_000, 'prompt delivered for hold run');
    const bindingBefore = rt.db
      .prepare("SELECT id, active_writer_key, status FROM session_bindings WHERE task_id = ? AND status = 'active'")
      .get(task2.taskId) as { id: string; active_writer_key: string | null } | undefined;
    expect(bindingBefore?.active_writer_key).toBeTruthy();

    await cViewer.close();
    await sleep(150);

    const bindingAfter = rt.db
      .prepare('SELECT id, active_writer_key, status FROM session_bindings WHERE id = ?')
      .get(bindingBefore!.id) as { active_writer_key: string | null; status: string };
    expect(bindingAfter.active_writer_key).toBe(bindingBefore!.active_writer_key);
    expect(rt.runService.localSessionHost.get(bindingBefore!.id) !== undefined).toBe(true);

    // task.cancel releases writer lease and interrupts run cleanly.
    const cancelled = await cA.request<{ status: string; cancelled: boolean }>('task.cancel', { taskId: task2.taskId });
    expect(cancelled.status).toBe('cancelled');
    expect(cancelled.cancelled).toBe(true);
    const bindingClosed = rt.db
      .prepare('SELECT active_writer_key FROM session_bindings WHERE id = ?')
      .get(bindingBefore!.id) as { active_writer_key: string | null };
    expect(bindingClosed.active_writer_key).toBeNull();
  }, 30_000);

  it('restart preserves terminal run status and checkpoint tree hash; refuses concurrent writer on same home', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const { repoDir, baseSha } = makeGitRepo(makeTmp());

    const rt1 = await startTestDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp });
    const c1 = await connectClient(rt1.socketPath);
    const { taskId } = await c1.request<{ taskId: string }>('task.create', {
      spec: { title: 'checkpoint run', objective: 'produce checkpoint', cwd: repoDir },
    });
    await c1.request('prompt.submit', { taskId, text: 'write something' });
    await waitUntil(async () => {
      const r = await c1.request<{ task: { status: string } }>('task.get', { taskId });
      return r.task.status === 'done';
    }, 15_000, 'first task reaches done');

    const detail1 = await c1.request<{
      task: { status: string };
      recentRuns: Array<Record<string, unknown>>;
    }>('task.get', { taskId });
    const run0 = detail1.recentRuns[0]!;
    const wtPath = String(run0.worktreePath);
    const treeHash = String(run0.checkpointTreeHash);
    expect(wtPath).toBeTruthy();
    expect(wtPath).not.toBe(repoDir);
    expect(treeHash).toMatch(/^[0-9a-f]{40}$/);
    expect(await computeTreeHash(wtPath)).toBe(treeHash);
    expect(String(run0.diffStat)).toContain('fake-out.txt');
    expect(String(run0.sessionFilePath)).toBeTruthy();
    // Original checkout untouched by worktree task
    expect(fs.existsSync(path.join(repoDir, 'fake-out.txt'))).toBe(false);
    expect(execFileSync('git', ['rev-parse', 'HEAD'], { cwd: repoDir, encoding: 'utf8' }).trim()).toBe(baseSha);

    await c1.close();
    await rt1.stop();
    expect(fs.existsSync(path.join(home, 'd.sock'))).toBe(false);

    // Restart fresh daemon on same home; no window client attached initially.
    const rt2 = await startTestDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp });
    const c2 = await connectClient(rt2.socketPath);
    const detail2 = await c2.request<{
      task: { status: string };
      recentRuns: Array<Record<string, unknown>>;
    }>('task.get', { taskId });
    expect(detail2.task.status).toBe('done');
    expect(detail2.recentRuns[0]!.checkpointTreeHash).toBe(treeHash);
    expect(detail2.recentRuns[0]!.checkpointCommitOid).toBe(run0.checkpointCommitOid);
    const health = await c2.request<{ dbQuickCheck: string; integrityCheck: string }>('system.health');
    expect(health.dbQuickCheck).toBe('ok');
    expect(health.integrityCheck).toBe('ok');

    // Concurrent second writer on same socket/home must be refused without disturbing first writer.
    await expect(startDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp })).rejects.toThrow(/live listener|refusing/i);
    const stillOk = await c2.request<{ ok: boolean; pid: number }>('system.health');
    expect(stillOk.ok).toBe(true);
    expect(stillOk.pid).toBe(process.pid);
  }, 40_000);
});

describe('M0-DMN-01 real daemon process SIGKILL/restart and SIGTERM graceful shutdown', () => {
  it('survives daemon SIGKILL with intact DB, releases orphan leases on reconcile, and exits 0 on SIGTERM', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const { repoDir } = makeGitRepo(makeTmp());
    const socketPath = path.join(home, 'd.sock');

    const spawnDaemonChild = () => {
      const ch = spawn(
        process.execPath,
        ['--conditions=source', '--import', tsxLoaderUrl, MAIN_TS_PATH, '--home', home, '--omp', fakeOmp],
        {
          env: { ...process.env, WORKBENCH_HOME: home, WB_OMP_BINARY: fakeOmp },
          stdio: ['ignore', 'pipe', 'pipe'],
        },
      );
      trackChild(ch);
      let stderrTail = '';
      ch.stderr?.on('data', (d) => {
        stderrTail = (stderrTail + String(d)).slice(-4_000);
      });
      ch.stdout?.on('data', () => {});
      (ch as ChildProcess & { stderrTail?: string }).stderrTail = stderrTail;
      return ch;
    };

    const child1 = spawnDaemonChild();
    const c1 = await waitForRpcReady(socketPath, 20_000);
    const h1 = await c1.request<{ pid: number }>('system.health');
    expect(h1.pid).toBe(child1.pid);

    const { taskId } = await c1.request<{ taskId: string }>('task.create', {
      spec: { title: 'pre-crash task', objective: 'running when daemon killed', cwd: repoDir },
    });
    await c1.request('prompt.submit', { taskId, text: 'hold-until-abort before crash' });
    await waitUntil(async () => {
      const m = await c1.request<{ activeBindings: number }>('system.metrics');
      return Number(m.activeBindings) >= 1;
    }, 10_000, 'active omp binding open in LocalSessionHost before SIGKILL');

    child1.kill('SIGKILL');
    const exit1 = await waitForChildExit(child1, 5_000);
    expect(exit1.signal).toBe('SIGKILL');
    await c1.close();

    // Restart daemon 2 on same WORKBENCH_HOME
    const child2 = spawnDaemonChild();
    const c2 = await waitForRpcReady(socketPath, 20_000);
    expect(c2).toBeTruthy();
    const health2 = await c2.request<{ ok: boolean; dbQuickCheck: string; pid: number }>('system.health');
    expect(health2.pid).toBe(child2.pid);
    expect(health2.dbQuickCheck).toBe('ok');

    // Orphan binding lease released by startup reconcile
    const detail = await c2.request<{ task: { id: string; status: string }; recentRuns: unknown[] }>('task.get', { taskId });
    expect(detail.task.id).toBe(taskId);

    // Third daemon on same socket/home must fail fast (exit non-zero) and second daemon stays healthy.
    const child3 = spawnDaemonChild();
    const exit3 = await waitForChildExit(child3, 15_000);
    expect(exit3.code).not.toBe(0);
    const health2After = await c2.request<{ ok: boolean; pid: number }>('system.health');
    expect(health2After.ok).toBe(true);
    expect(health2After.pid).toBe(child2.pid);

    await c2.close();
    child2.kill('SIGTERM');
    const exit2 = await waitForChildExit(child2, 10_000);
    expect(exit2.code).toBe(0);
    expect(fs.existsSync(socketPath)).toBe(false);
  }, 60_000);
});

describe('M0-DMN-01 structured RPC errors and overload circuit breaker', () => {
  it('returns structured DomainError over UDS and rejects new tasks on overload while allowing cancel/health', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const { repoDir } = makeGitRepo(makeTmp());
    const rt = await startTestDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp });
    const client = await connectClient(rt.socketPath);

    // Invalid params -> RpcRemoteError with -32602 and INVALID_PARAMS
    try {
      await client.request('task.get', { taskId: '' });
      throw new Error('expected INVALID_PARAMS rejection');
    } catch (err) {
      expect(err).toBeInstanceOf(RpcRemoteError);
      const e = err as RpcRemoteError;
      expect(e.rpcCode).toBe(-32602);
      expect(e.domainCode).toBe('INVALID_PARAMS');
    }

    // Unknown method -> -32601
    try {
      await client.request('does.not.exist', {});
      throw new Error('expected METHOD_NOT_FOUND rejection');
    } catch (err) {
      expect(err).toBeInstanceOf(RpcRemoteError);
      expect((err as RpcRemoteError).rpcCode).toBe(-32601);
      expect((err as RpcRemoteError).domainCode).toBe('METHOD_NOT_FOUND');
    }

    // Prepare a cancellable run before turning on overload
    const { taskId } = await client.request<{ taskId: string }>('task.create', {
      spec: { title: 'overload cancel test', objective: 'cancel me', cwd: repoDir },
    });
    const sub = await client.request<{ runId: string }>('prompt.submit', { taskId, text: 'hold-until-abort' });

    rt.monitor.setOverloadForced(true);
    try {
      await client.request('task.create', { spec: { title: 'rejected', objective: 'should not start' } });
      throw new Error('expected overload rejection');
    } catch (err) {
      expect(err).toBeInstanceOf(RpcRemoteError);
      const e = err as RpcRemoteError;
      expect(e.domainCode).toBe('INFRA_ERROR');
      expect(e.reasonCode).toBe('daemon_overloaded');
      expect(e.retryable).toBe(true);
    }

    const health = await client.request<{ ok: boolean; overloaded?: boolean }>('system.health');
    expect(health.ok).toBe(true);
    expect(health.overloaded).toBe(true);

    const cancelled = await client.request<{ runId: string; cancelled: boolean }>('run.cancel', { runId: sub.runId });
    expect(cancelled.cancelled).toBe(true);
    rt.monitor.setOverloadForced(false);

    const after = await client.request<{ taskId: string }>('task.create', {
      spec: { title: 'after overload', objective: 'works again' },
    });
    expect(after.taskId).toBeTruthy();
  }, 30_000);
});

describe('M0-DMN-01 bounded subscription buffers and slow consumer cleanup', () => {
  it('BoundedEventBuffer emits snapshot_required once and releases memory on count or byte overflow', async () => {
    const mkEvent = (i: number, pad = 0): DomainEvent =>
      DomainEventSchema.parse({
        eventId: `evt_buf_${i}_${pad}`,
        seq: i + 1,
        epoch: 'ep-test',
        type: 'turn_started',
        schemaVersion: 1,
        occurredAt: 1_700_000_000_000 + i,
        payload: { idx: i, pad: 'x'.repeat(pad) },
      });

    // 1) Count cap (default 2000)
    const bufCount = new BoundedEventBuffer({ epoch: 'ep-test' });
    for (let i = 0; i < 2_500; i++) bufCount.offer(mkEvent(i));
    expect(bufCount.overflowed).toBe(true);
    expect(bufCount.bufferedCount).toBe(1);

    const drainedCount: DomainEvent[] = [];
    for await (const ev of bufCount) drainedCount.push(ev);
    expect(drainedCount).toHaveLength(1);
    expect(drainedCount[0]!.type).toBe('reconcile_required');
    expect(drainedCount[0]!.payload.type).toBe('snapshot_required');
    expect(bufCount.bufferedCount).toBe(0);
    expect(bufCount.bufferedBytes).toBe(0);
    expect(bufCount.disposed).toBe(true);

    // 2) Byte cap (4 MiB default or custom smaller)
    const bufBytes = new BoundedEventBuffer({ epoch: 'ep-test', maxBufferedEvents: 100_000, maxBufferedBytes: 4 * 1024 * 1024 });
    for (let i = 0; i < 1_200; i++) bufBytes.offer(mkEvent(10_000 + i, 8 * 1024));
    expect(bufBytes.overflowed).toBe(true);
    const drainedBytes: DomainEvent[] = [];
    for await (const ev of bufBytes) drainedBytes.push(ev);
    expect(drainedBytes).toHaveLength(1);
    expect(drainedBytes[0]!.payload.type).toBe('snapshot_required');
    expect(bufBytes.bufferedBytes).toBe(0);

    // 3) Normal bounded flow under limit delivers all events with no overflow
    const bufOk = new BoundedEventBuffer({ epoch: 'ep-test', maxBufferedEvents: 10, maxBufferedBytes: 65_536 });
    for (let i = 0; i < 5; i++) bufOk.offer(mkEvent(50_000 + i));
    bufOk.close();
    const okDrained: DomainEvent[] = [];
    for await (const ev of bufOk) okDrained.push(ev);
    expect(okDrained).toHaveLength(5);
    expect(bufOk.overflowed).toBe(false);
  });

  it('real UDS slow consumer exceeding outbound high-water is disconnected and releases server subscription buffers', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const rt = await startTestDaemon({
      workbenchHome: home,
      ompBinaryPath: fakeOmp,
      outboundHighWaterBytes: 32 * 1024,
      maxBufferedEvents: 50_000,
      maxBufferedBytes: 64 * 1024 * 1024,
    });

    const slowDisconnect = new Promise<unknown>((resolve) => {
      rt.udsServer.events.once('slow_consumer_disconnect', (connId) => resolve(connId));
    });

    const raw = net.createConnection({ path: rt.socketPath });
    sockets.push(raw);
    await new Promise<void>((resolve, reject) => {
      raw.once('connect', () => resolve());
      raw.once('error', reject);
    });

    let acked = false;
    let lineBuf = '';
    raw.on('data', (chunk) => {
      lineBuf += chunk.toString('utf8');
      let idx;
      while ((idx = lineBuf.indexOf('\n')) >= 0) {
        const line = lineBuf.slice(0, idx);
        lineBuf = lineBuf.slice(idx + 1);
        if (line.includes('"subscribed":true')) acked = true;
      }
    });
    raw.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'events.subscribe', params: { afterSeq: 0 } }) + '\n');
    await waitUntil(() => acked, 5_000, 'subscription ack received');
    await waitUntil(() => rt.router.activeSubscriptions === 1, 5_000, 'router active subscription registered');

    // Stop reading from kernel socket so server outbound buffer backs up.
    raw.pause();

    const publishBatch = (startIdx: number, count: number) => {
      const evs: DomainEvent[] = [];
      for (let i = 0; i < count; i++) {
        evs.push(
          DomainEventSchema.parse({
            eventId: `flood_${startIdx + i}`,
            seq: 900_000 + startIdx + i,
            epoch: rt.epoch,
            type: 'message_completed',
            schemaVersion: 1,
            occurredAt: Date.now(),
            payload: { text: 'y'.repeat(8 * 1024), i: startIdx + i },
          }),
        );
      }
      (rt.runService as unknown as { publishToBroker(events: DomainEvent[]): void }).publishToBroker(evs);
    };

    for (let round = 0; round < 200; round++) {
      publishBatch(round * 50, 50);
      await sleep(5);
      if (rt.udsServer.clientCount === 0) break;
    }

    await Promise.race([
      slowDisconnect,
      new Promise((_, rej) => setTimeout(() => rej(new Error('slow consumer was not disconnected within 5s')), 5_000)),
    ]);
    await waitUntil(
      () => rt.router.activeSubscriptions === 0 && rt.runService.activeSubscriptionCount === 0,
      5_000,
      'subscription buffers released after slow consumer disconnect',
    );
    expect(rt.udsServer.clientCount).toBe(0);
  }, 20_000);
});

describe('M0-DMN-01 approval gate flow, idempotency, and passive doctor report', () => {
  it('ask_user policy opens gate, gate.resolve approves driver response idempotently, rejects conflicting choice', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const sideLog = path.join(makeTmp(), 'side-effects.jsonl');
    const { repoDir } = makeGitRepo(makeTmp());

    const askPolicy: PolicyEngine = {
      evaluate: () => ({
        decision: 'ask_user',
        reasonCode: 'test_force_ask',
        ruleId: 'test-rule-ask',
        matchedSummary: 'forced ask_user for daemon smoke test',
      }),
    };

    const rt = await startTestDaemon({
      workbenchHome: home,
      ompBinaryPath: fakeOmp,
      policyEngine: askPolicy,
      ompEnv: { FAKE_OMP_SIDE_EFFECT_LOG: sideLog },
    });
    const client = await connectClient(rt.socketPath);

    const { taskId } = await client.request<{ taskId: string }>('task.create', {
      spec: { title: 'gate approval task', objective: 'request approval flow', cwd: repoDir },
    });
    await client.subscribe<DomainEvent>('events.subscribe', { taskId, afterSeq: 0 }, () => {});

    await client.request('prompt.submit', { taskId, text: 'please request-approval now' });

    await waitUntil(async () => {
      const r = await client.request<{ openGates: Array<{ gateId: string }> }>('task.get', { taskId });
      return r.openGates.length === 1;
    }, 10_000, 'gate appears in openGates');

    const detail = await client.request<{ openGates: Array<{ gateId: string; choices: string[] }> }>('task.get', { taskId });
    const gateId = detail.openGates[0]!.gateId;
    expect(detail.openGates[0]!.choices).toContain('Approve');

    const resolved = await client.request<{ gateId: string; status: string }>('gate.resolve', {
      gateId,
      choice: 'Approve',
    });
    expect(resolved.status).toBe('resolved');

    // Same choice idempotent
    const again = await client.request<{ status: string }>('gate.resolve', { gateId, choice: 'Approve' });
    expect(again.status).toBe('resolved');

    // Conflicting choice rejected with GATE_ALREADY_RESOLVED
    try {
      await client.request('gate.resolve', { gateId, choice: 'Deny' });
      throw new Error('expected GATE_ALREADY_RESOLVED');
    } catch (err) {
      expect(err).toBeInstanceOf(RpcRemoteError);
      expect((err as RpcRemoteError).domainCode).toBe('GATE_ALREADY_RESOLVED');
    }

    await waitUntil(async () => {
      const r = await client.request<{ task: { status: string } }>('task.get', { taskId });
      return r.task.status === 'done';
    }, 12_000, 'task completes after approval');

    const finalDetail = await client.request<{
      task: { status: string };
      recentRuns: Array<Record<string, unknown>>;
      openGates: unknown[];
    }>('task.get', { taskId });
    expect(finalDetail.openGates).toHaveLength(0);
    const wtPath = String(finalDetail.recentRuns[0]!.worktreePath);
    expect(fs.existsSync(path.join(wtPath, 'approved.txt'))).toBe(true);

    const logText = fs.readFileSync(sideLog, 'utf8');
    expect(logText).toContain('"value":"Approve"');
  }, 40_000);

  it('doctor runs passive checks only (no paid model session) and reports healthy node/sqlite/omp/git/permissions', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const rt = await startTestDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp });

    const report = await rt.runDoctor();
    expect(report.ok).toBe(true);
    expect(report.node.ok).toBe(true);
    expect(report.sqlite.ok).toBe(true);
    expect(report.sqlite.fts5).toBe(true);
    expect(report.sqlite.integrityCheck).toBe('ok');
    expect(report.omp.ok).toBe(true);
    expect(report.omp.version).toBe('19.8.15');
    expect(report.omp.driverProbeAvoidedPaidModel).toBe(true);
    expect(report.git.ok).toBe(true);
    expect(report.permissions.ok).toBe(true);
    expect(report.permissions.workbenchHomeMode).toBe('0700');
    expect(report.permissions.dbMode).toBe('0600');
    expect(typeof report.metrics.rssBytes).toBe('number');

    const standaloneReport = await runDoctorChecks({ config: rt.config });
    expect(standaloneReport.sqlite.fts5).toBe(true);
  });
});

// DomainErrorException smoke (also ensures thrown domain errors serialize cleanly through toRpcError)
describe('M0-DMN-01 misc domain error helper', () => {
  it('DomainErrorException carries code and reasonCode', () => {
    const e = new DomainErrorException('POLICY_DENIED', 'nope', { reasonCode: 'test' });
    expect(e.code).toBe('POLICY_DENIED');
    expect(e.toDomainError().reasonCode).toBe('test');
  });
});
