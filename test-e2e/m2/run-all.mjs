#!/usr/bin/env node
// M2 real isolated Tern `tern-acpchat`, ACP Facade wire contract and Mission Control plugin E2E suite.
// Offline only: scripted fake Core over UDS, zero paid model API calls, zero simulator clicks.
// Usage: node test-e2e/m2/run-all.mjs [--out <report.json>] [--artifacts-dir <dir>]
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createRequire } from 'node:module';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');

if (!process.env.WB_M2_E2E_TSX) {
  const require = createRequire(path.join(REPO_ROOT, 'package.json'));
  const tsxPath = require.resolve('tsx');
  const r = spawnSync(
    process.execPath,
    ['--conditions=source', '--import', tsxPath, fileURLToPath(import.meta.url), ...process.argv.slice(2)],
    { stdio: 'inherit', env: { ...process.env, WB_M2_E2E_TSX: '1' } },
  );
  process.exit(r.status ?? 1);
}

const helpers = await import('./helpers.mjs');
const { createFakeCore } = await import('./fake-core.mjs');
const verifyMod = await import(pathToFileURL(path.join(REPO_ROOT, 'clients/tern-plugin/scripts/verify.mjs')).href);

const {
  sleep,
  TERN_BIN,
  makeWorkspace,
  safeRemoveWorkspace,
  writeWrapper,
  startTernAt,
  waitUntilFn,
  waitCaptureIncludes,
  collectBlockIds,
  processesReferencing,
  listProcesses,
  spawnOfficialClient,
  textOfUpdates,
  snapshotDefaultTern,
  assertDefaultTernUnchanged,
  snapshotUserTernFiles,
  assertUserTernFilesUnchanged,
} = helpers;
const { copyPluginPackage, buildIsolatedEnv, evaluateTripleCheck, BAD_OUTPUT_MARKERS } = verifyMod;

function assert(cond, msg) {
  if (!cond) throw new Error(`Assertion failed: ${msg}`);
}

function logProgress(msg) {
  process.stderr.write(`[m2-e2e] ${msg}\n`);
}

function parseArgs(argv) {
  const out = { out: null, artifactsDir: null };
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--out') out.out = argv[++i];
    else if (argv[i].startsWith('--out=')) out.out = argv[i].slice('--out='.length);
    else if (argv[i] === '--artifacts-dir') out.artifactsDir = argv[++i];
    else if (argv[i].startsWith('--artifacts-dir=')) out.artifactsDir = argv[i].slice('--artifacts-dir='.length);
  }
  return out;
}

function ensureProtocolBuilt() {
  const distBridge = path.join(REPO_ROOT, 'packages/protocol/dist/stdio-bridge.js');
  const r = spawnSync('pnpm', ['--filter', '@wb/protocol', 'run', 'build'], {
    cwd: REPO_ROOT,
    encoding: 'utf8',
    timeout: 120_000,
  });
  if (r.status !== 0) {
    if (fs.existsSync(distBridge)) {
      logProgress('pnpm build of @wb/protocol unavailable; using existing dist/stdio-bridge.js');
      return;
    }
    throw new Error(`@wb/protocol build failed: ${r.stderr || r.stdout || r.error}`);
  }
  assert(fs.existsSync(distBridge), 'packages/protocol/dist/stdio-bridge.js exists after build');
}

function runCommandAsync(argv, { env, cwd, timeoutMs = 90_000 }) {
  return new Promise((resolve) => {
    const child = spawn(argv[0], argv.slice(1), { cwd, env, stdio: ['ignore', 'pipe', 'pipe'], shell: false });
    let stdout = '';
    let stderr = '';
    let timedOut = false;
    child.stdout.on('data', (d) => { stdout += d.toString('utf8'); });
    child.stderr.on('data', (d) => { stderr += d.toString('utf8'); });
    const timer = setTimeout(() => {
      timedOut = true;
      try { child.kill('SIGKILL'); } catch { /* ignore */ }
    }, timeoutMs);
    child.once('error', (err) => {
      clearTimeout(timer);
      stderr += String(err.message || err);
      resolve({ code: -1, signal: null, stdout, stderr, timedOut: true });
    });
    child.once('exit', (code, signal) => {
      clearTimeout(timer);
      resolve({ code: code ?? -1, signal: signal || null, stdout, stderr, timedOut });
    });
  });
}

async function captureInto(ctx, h, blockId, name) {
  const cap = await h.captureSurfaces(blockId).catch((e) => `capture error: ${e.message}`);
  ctx.artifacts[`capture-${name}-${blockId}.txt`] = cap;
  return cap;
}

function makeScenarioContext(ws, scenarioId, artifactsDir) {
  const harnesses = [];
  const fakeCores = [];
  const clients = [];
  const artifacts = {};
  const evidence = {};
  return {
    ws,
    scenarioId,
    artifactsDir,
    harnesses,
    fakeCores,
    clients,
    artifacts,
    evidence,
    async newFakeCore() {
      const fc = await createFakeCore({ socketPath: path.join(ws.root, 'core.sock') });
      fakeCores.push(fc);
      return fc;
    },
    trackHarness(h) {
      harnesses.push(h);
      return h;
    },
    trackClient(c) {
      clients.push(c);
      return c;
    },
  };
}

function openFacadePane(h, name, extraArgs = []) {
  return h.newSessionWithCommand({
    name,
    cwd: h.runner.cwd,
    argv: [h.ternBin, 'acp', 'wb-test', ...extraArgs],
    keepOpen: true,
  });
}

const SCENARIOS = [
  {
    id: 's01-welcome-streaming',
    title: 'TUI welcome, tern wait/capture surfaces and streaming prompt reply',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const { wrapperPath } = writeWrapper({ dir: ctx.ws.root, coreSocket: fc.socketPath, scenario: 's01' });
      const h = ctx.trackHarness(await startTernAt(path.join(ctx.ws.root, 't'), wrapperPath, 's01'));
      const ns = await openFacadePane(h, 'm2-s01');
      const b = ns.block;
      ctx.evidence.blockId = b;
      await waitCaptureIncludes(h, b, 'WB Test Facade', 15_000);
      await waitCaptureIncludes(h, b, '0.1.0', 10_000);
      const w = await h.runner.cli(['wait', String(b), '--until', 'idle=200', '--timeout', '3', '--json']);
      assert(w.code === 0 || w.code === 124, `tern wait CLI returned unexpected code ${w.code}: ${w.stderr}`);
      ctx.evidence.ternWaitCode = w.code;
      await h.sendText(b, 'WB_TAG_S1 hello streaming');
      await h.sendKeys(b, ['enter']);
      await waitCaptureIncludes(h, b, 'WB_REPLY_S1_OK', 12_000);
      assert(fc.state.promptLog.some((p) => p.text.includes('WB_TAG_S1 hello')), 'Core received prompt text');
      await captureInto(ctx, h, b, 'reply');
    },
  },
  {
    id: 's02-tool-card',
    title: 'TUI tool call card start/completion and tool reply rendering',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const { wrapperPath } = writeWrapper({ dir: ctx.ws.root, coreSocket: fc.socketPath, scenario: 's02' });
      const h = ctx.trackHarness(await startTernAt(path.join(ctx.ws.root, 't'), wrapperPath, 's02'));
      const b = (await openFacadePane(h, 'm2-s02')).block;
      await waitCaptureIncludes(h, b, 'WB Test Facade', 15_000);
      await h.sendText(b, 'WB_TAG_T2 TOOL');
      await h.sendKeys(b, ['enter']);
      await waitCaptureIncludes(h, b, 'WB_TOOL_DONE_4242', 12_000);
      await waitCaptureIncludes(h, b, 'WB_TOOL_REPLY_T2_OK', 12_000);
      const thread = fc.threadsAll().find((t) => t.agent.promptCount >= 1);
      assert(thread, 'thread created');
      assert(thread.events.some((e) => e.type === 'tool_started') && thread.events.some((e) => e.type === 'tool_completed'), 'tool lifecycle events emitted');
      await captureInto(ctx, h, b, 'tool');
    },
  },
  {
    id: 's03-permission-approve',
    title: 'TUI permission card stays open until Enter, then resolves Core gate allow_once',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const { wrapperPath } = writeWrapper({ dir: ctx.ws.root, coreSocket: fc.socketPath, scenario: 's03' });
      const h = ctx.trackHarness(await startTernAt(path.join(ctx.ws.root, 't'), wrapperPath, 's03'));
      const b = (await openFacadePane(h, 'm2-s03')).block;
      await waitCaptureIncludes(h, b, 'WB Test Facade', 15_000);
      await h.sendText(b, 'WB_TAG_P3 PERM');
      await h.sendKeys(b, ['enter']);
      await waitUntilFn(() => fc.state.gates.size >= 1 && fc.state.wirePermissionRequests.length >= 1, 10_000, 'permission gate and wire request');
      await sleep(450);
      const before = [...fc.state.gates.values()][0];
      assert(before.status === 'open', `gate must stay open before approval, got ${before.status}`);
      ctx.evidence.gateStayedOpenBeforeEnter = true;
      await h.sendKeys(b, ['enter']);
      await waitUntilFn(() => [...fc.state.gates.values()].some((g) => g.status === 'resolved' && g.choice === 'allow_once'), 10_000, 'gate resolved allow_once');
      await waitCaptureIncludes(h, b, 'WB_PERM_APPROVED_OK', 12_000);
      ctx.evidence.gateChoice = 'allow_once';
      await captureInto(ctx, h, b, 'approved');
    },
  },
  {
    id: 's04-steer-injected',
    title: 'TUI steering injected into active LONG turn via _session/steering',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const { wrapperPath } = writeWrapper({ dir: ctx.ws.root, coreSocket: fc.socketPath, scenario: 's04' });
      const h = ctx.trackHarness(await startTernAt(path.join(ctx.ws.root, 't'), wrapperPath, 's04'));
      const b = (await openFacadePane(h, 'm2-s04')).block;
      await waitCaptureIncludes(h, b, 'WB Test Facade', 15_000);
      await h.sendText(b, 'WB_TAG_L4 LONG');
      await h.sendKeys(b, ['enter']);
      await waitCaptureIncludes(h, b, 'WB_LONG_RUNNING_L4', 12_000);
      await waitUntilFn(() => fc.threadsAll().some((t) => t.currentTurn !== null), 8000, 'active turn running');
      await h.sendText(b, 'steer into turn now');
      await h.sendKeys(b, ['enter']);
      await waitUntilFn(() => fc.state.steerLog.some((s) => s.outcome === 'injected' && s.text === 'steer into turn now'), 10_000, 'steer injected recorded');
      await waitCaptureIncludes(h, b, 'WB_STEER_ACK', 12_000);
      assert(fc.state.acpRpcLog.some((r) => r.method === '_session/steering'), 'ACP _session/steering method reached facade');
      ctx.evidence.steerOutcome = 'injected';
      await captureInto(ctx, h, b, 'steer');
    },
  },
  {
    id: 's05-steer-prompt-required',
    title: 'TUI steering refusal falls back and re-queues text as a normal prompt',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const { wrapperPath } = writeWrapper({ dir: ctx.ws.root, coreSocket: fc.socketPath, scenario: 's05' });
      const h = ctx.trackHarness(await startTernAt(path.join(ctx.ws.root, 't'), wrapperPath, 's05'));
      const b = (await openFacadePane(h, 'm2-s05')).block;
      try {
        await waitCaptureIncludes(h, b, 'WB Test Facade', 15_000);
        fc.state.forceSteerRefusal = true;
        await h.sendText(b, 'WB_TAG_SR LONG');
        await h.sendKeys(b, ['enter']);
        await waitCaptureIncludes(h, b, 'WB_LONG_RUNNING_SR', 12_000);
        await h.sendText(b, 'fallback steer text after refusal');
        await h.sendKeys(b, ['enter']);
        await waitUntilFn(() => fc.state.steerLog.some((s) => s.outcome === 'refused_promptRequired'), 10_000, 'steer refusal recorded');
        await waitUntilFn(() => fc.state.promptLog.some((p) => p.text.includes('fallback steer text after refusal')), 15_000, 'refused steer requeued as prompt');
        ctx.evidence.requeuedAsPrompt = true;
        await captureInto(ctx, h, b, 'steer-fallback');
      } finally {
        fc.state.forceSteerRefusal = false;
      }
    },
  },
  {
    id: 's06-cancel-escape',
    title: 'TUI Escape cancels running turn and emits cancelled session_settled',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const { wrapperPath } = writeWrapper({ dir: ctx.ws.root, coreSocket: fc.socketPath, scenario: 's06' });
      const h = ctx.trackHarness(await startTernAt(path.join(ctx.ws.root, 't'), wrapperPath, 's06'));
      const b = (await openFacadePane(h, 'm2-s06')).block;
      await waitCaptureIncludes(h, b, 'WB Test Facade', 15_000);
      await h.sendText(b, 'WB_TAG_C6 LONG');
      await h.sendKeys(b, ['enter']);
      await waitCaptureIncludes(h, b, 'WB_LONG_RUNNING_C6', 12_000);
      await waitUntilFn(() => fc.threadsAll().some((t) => t.currentTurn !== null), 8000, 'active LONG turn');
      await h.sendKeys(b, ['escape']);
      await waitUntilFn(() => fc.state.cancelLog.length >= 1, 10_000, 'Core cancel received');
      await waitUntilFn(() => fc.threadsAll().some((t) => t.events.some((e) => e.type === 'session_settled' && e.payload.cancelled === true)), 10_000, 'cancelled session_settled event');
      const cap = await waitUntilFn(async () => {
        const c = await h.captureSurfaces(b).catch(() => '');
        return /interrupt/i.test(c) ? c : false;
      }, 10_000, 'TUI shows interrupted state');
      ctx.artifacts['capture-cancel.txt'] = cap;
      ctx.evidence.cancelled = true;
    },
  },
  {
    id: 's07-tui-fork-pane',
    title: 'TUI /fork opens new pane replaying parent prefix and persists child thread in Core',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const { wrapperPath } = writeWrapper({ dir: ctx.ws.root, coreSocket: fc.socketPath, scenario: 's07' });
      const h = ctx.trackHarness(await startTernAt(path.join(ctx.ws.root, 't'), wrapperPath, 's07'));
      const b = (await openFacadePane(h, 'm2-s07')).block;
      await waitCaptureIncludes(h, b, 'WB Test Facade', 15_000);
      await h.sendText(b, 'WB_TAG_F7 base prompt');
      await h.sendKeys(b, ['enter']);
      await waitCaptureIncludes(h, b, 'WB_REPLY_F7_OK', 12_000);
      const parentThreadId = fc.state.promptLog[0].threadId;
      const beforeIds = collectBlockIds(await h.lsJson());
      ctx.evidence.beforeBlockIds = [...beforeIds];
      await h.sendText(b, '/fork');
      await h.sendKeys(b, ['enter']);
      const newId = await waitUntilFn(async () => {
        const ids = collectBlockIds(await h.lsJson().catch(() => null));
        return [...ids].find((id) => !beforeIds.has(id));
      }, 12_000, 'new block spawned by /fork');
      ctx.evidence.newBlockId = newId;
      await waitUntilFn(() => fc.state.threads.size >= 2, 10_000, 'child thread persisted in Core');
      await waitCaptureIncludes(h, newId, 'WB_REPLY_F7_OK', 12_000);
      const newCap = await h.captureSurfaces(newId);
      assert(newCap.includes('WB_TAG_F7') || newCap.includes('base prompt'), 'forked pane replays parent user prompt');
      const childThread = [...fc.state.threads.values()].find((t) => t.threadId !== parentThreadId);
      assert(childThread && childThread.events.some((e) => e.type === 'prompt_sent' && String(e.payload.text || '').includes('WB_TAG_F7')), 'Core child thread has parent prefix events');
      ctx.evidence.childThreadId = childThread.threadId;
      ctx.artifacts['capture-fork-new-pane.txt'] = newCap;
      await h.runner.cli(['close', String(newId)]).catch(() => {});
    },
  },
  {
    id: 's08-close-pane-resume',
    title: 'Closing pane keeps Core agent alive; --resume reloads full history',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const { wrapperPath } = writeWrapper({ dir: ctx.ws.root, coreSocket: fc.socketPath, scenario: 's08' });
      const h = ctx.trackHarness(await startTernAt(path.join(ctx.ws.root, 't'), wrapperPath, 's08'));
      const b = (await openFacadePane(h, 'm2-s08-a')).block;
      await waitCaptureIncludes(h, b, 'WB Test Facade', 15_000);
      await h.sendText(b, 'WB_TAG_R8 persist');
      await h.sendKeys(b, ['enter']);
      await waitCaptureIncludes(h, b, 'WB_REPLY_R8_OK', 12_000);
      await h.sendText(b, 'WB_TAG_T8 TOOL');
      await h.sendKeys(b, ['enter']);
      await waitCaptureIncludes(h, b, 'WB_TOOL_DONE_4242', 12_000);
      await sleep(400);
      const threadId = fc.state.promptLog[0].threadId;
      const thread = fc.state.threads.get(threadId);
      const agentId = thread.agent.id;
      const acpCountBefore = fc.state.acpRpcLog.length;
      await h.runner.cli(['close', String(b)]);
      await sleep(800);
      assert(thread.agent.running === true && thread.agent.id === agentId, 'Core agent still running after pane close');
      const ns2 = await openFacadePane(h, 'm2-s08-b', ['--resume', threadId]);
      const b2 = ns2.block;
      await waitCaptureIncludes(h, b2, 'WB_REPLY_R8_OK', 12_000);
      await waitCaptureIncludes(h, b2, 'WB_TOOL_DONE_4242', 12_000);
      assert(thread.agent.id === agentId, 'same Core agent identity reused on resume');
      const resumedMethods = fc.state.acpRpcLog.slice(acpCountBefore).map((r) => r.method);
      assert(resumedMethods.includes('session/load') || resumedMethods.includes('session/resume'), `resume issued session/load or session/resume, got ${resumedMethods.join(',')}`);
      ctx.evidence.agentId = agentId;
      ctx.evidence.resumeMethods = resumedMethods;
      await captureInto(ctx, h, b2, 'resumed');
    },
  },
  {
    id: 's09-daemon-restart-resume',
    title: 'Isolated Tern daemon restart does not kill Core agent; --resume replays history',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const { wrapperPath } = writeWrapper({ dir: ctx.ws.root, coreSocket: fc.socketPath, scenario: 's09' });
      const h1 = ctx.trackHarness(await startTernAt(path.join(ctx.ws.root, 't1'), wrapperPath, 's09a'));
      const b1 = (await openFacadePane(h1, 'm2-s09-a')).block;
      await waitCaptureIncludes(h1, b1, 'WB Test Facade', 15_000);
      await h1.sendText(b1, 'WB_TAG_D9 survive');
      await h1.sendKeys(b1, ['enter']);
      await waitCaptureIncludes(h1, b1, 'WB_REPLY_D9_OK', 12_000);
      const threadId = fc.state.promptLog[0].threadId;
      const thread = fc.state.threads.get(threadId);
      const agentId = thread.agent.id;
      await h1.stop();
      assert(thread.agent.running === true && thread.agent.id === agentId, 'Core agent survives isolated Tern daemon stop');
      const h2 = ctx.trackHarness(await startTernAt(path.join(ctx.ws.root, 't2'), wrapperPath, 's09b'));
      const b2 = (await openFacadePane(h2, 'm2-s09-b', ['--resume', threadId])).block;
      await waitCaptureIncludes(h2, b2, 'WB_REPLY_D9_OK', 12_000);
      await waitCaptureIncludes(h2, b2, 'WB_TAG_D9', 12_000);
      assert(thread.agent.id === agentId, 'Core agent identity unchanged after daemon restart');
      ctx.evidence.agentId = agentId;
      await captureInto(ctx, h2, b2, 'daemon-restarted');
    },
  },
  {
    id: 's10-official-acp-wire',
    title: 'Official ACP client wire contract: new/prompt/steer both/cancel/fork-load cut/multi-client/perm/EOF exit 0',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const { wrapperPath } = writeWrapper({ dir: ctx.ws.root, coreSocket: fc.socketPath, scenario: 's10' });
      const c1 = ctx.trackClient(await spawnOfficialClient({ wrapperPath, cwd: ctx.ws.root }));
      const { conn } = c1;
      const cwd = ctx.ws.root;

      const init = await conn.agent.request('initialize', { protocolVersion: 1, clientCapabilities: {} });
      assert(init && typeof init === 'object', 'initialize response object');

      const sNew = await conn.agent.request('session/new', { cwd, mcpServers: [] });
      const sid = sNew.sessionId;
      assert(typeof sid === 'string' && sid.length > 0, 'session/new returns sessionId');

      const p1 = await conn.agent.request('session/prompt', { sessionId: sid, prompt: [{ type: 'text', text: 'WB_TAG_W1 wire' }] });
      assert(p1.stopReason === 'end_turn', `expected end_turn, got ${p1.stopReason}`);
      await waitUntilFn(() => textOfUpdates(c1.updates).includes('WB_REPLY_W1_OK'), 8000, 'streaming chunks include W1 reply');

      const forkRes = await conn.agent.request('session/fork', { sessionId: sid, cwd });
      const childId = forkRes.sessionId;
      assert(typeof childId === 'string' && childId.length > 0 && childId !== sid, 'session/fork returns distinct child sessionId');

      const pAfter = await conn.agent.request('session/prompt', { sessionId: sid, prompt: [{ type: 'text', text: 'WB_TAG_AFTER1 later' }] });
      assert(pAfter.stopReason === 'end_turn', 'parent post-fork prompt settled');

      c1.updates.length = 0;
      await conn.agent.request('session/load', { sessionId: childId, cwd, mcpServers: [] });
      await sleep(500);
      const childReplay = textOfUpdates(c1.updates);
      assert(childReplay.includes('WB_REPLY_W1_OK'), 'child session/load replays pre-fork parent prefix');
      assert(!childReplay.includes('WB_REPLY_AFTER1_OK'), 'child session/load excludes post-fork parent events');
      ctx.evidence.forkPrefixCutVerified = true;

      const longP = conn.agent.request('session/prompt', { sessionId: sid, prompt: [{ type: 'text', text: 'LONG WB_TAG_W2' }] });
      await waitUntilFn(() => fc.state.threads.get(sid) && fc.state.threads.get(sid).currentTurn !== null, 8000, 'wire LONG turn running');
      const st1 = await conn.agent.request('_session/steering', {
        sessionId: sid,
        prompt: [{ type: 'text', text: 'wire steer A' }],
        _meta: { steering: { idleBehavior: 'promptRequired' } },
      });
      assert(st1 && st1.outcome === 'injected', `expected steer injected outcome, got ${JSON.stringify(st1)}`);
      await longP;
      ctx.evidence.steerInjectedOutcome = st1.outcome;

      const st2 = await conn.agent.request('_session/steering', {
        sessionId: sid,
        prompt: [{ type: 'text', text: 'wire steer idle' }],
        _meta: { steering: { idleBehavior: 'promptRequired' } },
      });
      assert(st2 && st2.outcome === 'promptRequired', `expected steer promptRequired outcome, got ${JSON.stringify(st2)}`);
      ctx.evidence.steerPromptRequiredOutcome = st2.outcome;

      const longP2 = conn.agent.request('session/prompt', { sessionId: sid, prompt: [{ type: 'text', text: 'LONG WB_TAG_W3' }] });
      await waitUntilFn(() => fc.state.threads.get(sid) && fc.state.threads.get(sid).currentTurn !== null, 8000, 'wire cancel LONG running');
      await conn.agent.notify('session/cancel', { sessionId: sid });
      const cRes = await longP2;
      assert(cRes.stopReason === 'cancelled', `expected cancelled stopReason, got ${JSON.stringify(cRes)}`);

      const permP = conn.agent.request('session/prompt', { sessionId: sid, prompt: [{ type: 'text', text: 'WB_TAG_WP PERM' }] });
      await permP;
      assert(c1.permRequests.length >= 1 && Array.isArray(c1.permRequests[0].options) && c1.permRequests[0].options.length >= 1, 'wire session/request_permission delivered with options');
      await waitUntilFn(() => [...fc.state.gates.values()].some((g) => g.status === 'resolved' && g.choice === 'allow_once'), 8000, 'wire permission gate resolved allow_once');

      const c2 = ctx.trackClient(await spawnOfficialClient({ wrapperPath, cwd: ctx.ws.root }));
      await c2.conn.agent.request('initialize', { protocolVersion: 1, clientCapabilities: {} });
      await c2.conn.agent.request('session/load', { sessionId: sid, cwd, mcpServers: [] });
      await waitUntilFn(() => textOfUpdates(c2.updates).includes('WB_REPLY_W1_OK'), 8000, 'second independent client session/load replay');
      ctx.evidence.multiClientLoad = true;
      const r2 = await c2.closeAndExit(8000);
      assert(r2.timedOut === false && r2.code === 0, `second client child exit clean, got code=${r2.code} timedOut=${r2.timedOut} stderr=${r2.stderr.slice(-400)}`);

      const r1 = await c1.closeAndExit(8000);
      assert(r1.timedOut === false && r1.code === 0, `first client child exit 0 on stdin EOF, got code=${r1.code} timedOut=${r1.timedOut} stderr=${r1.stderr.slice(-400)}`);
      ctx.evidence.childExitCode = r1.code;
      ctx.artifacts['wire-summary.json'] = JSON.stringify({ sid, childId, st1, st2, cancel: cRes, permCount: c1.permRequests.length }, null, 2);
    },
  },
  {
    id: 's11-plugin-gate-approve',
    title: 'Mission Control plugin: tern plugin test triple-check and headless click approve resolves Core gate',
    async run(ctx) {
      const fc = await ctx.newFakeCore();
      const gateId = 'g-m2-plugin-1';
      fc.state.gates.set(gateId, {
        gateId,
        threadId: null,
        title: 'Approve E2E release',
        summary: 'Release gate summary for Mission Control E2E',
        riskClass: 'A2',
        status: 'open',
        choice: null,
        openedAt: Date.now(),
        revision: 1,
      });

      const pkgCopy = copyPluginPackage(path.join(REPO_ROOT, 'clients/tern-plugin'), path.join(ctx.ws.root, 'pkg'));
      const env = {
        ...buildIsolatedEnv(path.join(ctx.ws.root, 'env')),
        WORKBENCH_CORE_SOCKET: fc.socketPath,
        WB_STDIO_BRIDGE_PATH: path.join(REPO_ROOT, 'packages/protocol/dist/stdio-bridge.js'),
        WB_BRIDGE_NODE: process.execPath,
      };
      delete env.TMUX_PANE;

      const smokeSc = path.join(ctx.ws.root, 'mc-smoke.txt');
      fs.writeFileSync(smokeSc, [
        'palette "New Mission Control"',
        'key Enter',
        'expect-node "main .wb-mission-root"',
        'expect-node "main button[data-tab=gates]"',
        'shot mc-open',
        '',
      ].join('\n'), { mode: 0o600 });
      const outSmoke = path.join(ctx.ws.root, 'out-smoke');
      const r1 = await runCommandAsync([TERN_BIN, 'plugin', 'test', pkgCopy, smokeSc, '--out', outSmoke], {
        env,
        cwd: ctx.ws.root,
        timeoutMs: 90_000,
      });
      const check1 = evaluateTripleCheck({ exitCode: r1.code, signal: r1.signal, error: null, stdout: r1.stdout, stderr: r1.stderr, outDir: outSmoke });
      assert(!r1.timedOut && check1.ok, `tern plugin test triple-check failed: ${check1.reasons.join('; ')} stderr=${r1.stderr.slice(-500)}`);
      for (const pl of check1.parsedLayouts) {
        const hasRoot = pl.json.elements.some((el) => typeof el.path === 'string' && el.path.includes('wb-mission-root'));
        assert(hasRoot, `layout ${pl.file} contains wb-mission-root`);
      }
      ctx.evidence.pluginTestLayouts = check1.parsedLayouts.length;

      const preludePath = path.join(ctx.ws.root, 'prelude.txt');
      fs.writeFileSync(preludePath, `plugins load "${pkgCopy}"\n`, { mode: 0o600 });
      const clickSc = path.join(ctx.ws.root, 'click-approve.txt');
      fs.writeFileSync(clickSc, [
        'palette "New Mission Control"',
        'key Enter',
        'expect-node "main button[data-tab=gates]"',
        'click "main button[data-tab=gates]"',
        'expect-node "main button.wb-btn-approve"',
        'click "main button.wb-btn-approve"',
        'expect-node "main section.wb-gate-row[data-status=resolved]"',
        'shot after-approve',
        '',
      ].join('\n'), { mode: 0o600 });
      const outClick = path.join(ctx.ws.root, 'out-click');
      const r2 = await runCommandAsync([TERN_BIN, 'shot', '--theme', 'light', '--prelude', preludePath, '--out', outClick, clickSc], {
        env,
        cwd: ctx.ws.root,
        timeoutMs: 90_000,
      });
      const combined2 = `${r2.stdout}\n${r2.stderr}`;
      const badMarkers = BAD_OUTPUT_MARKERS.filter((m) => combined2.includes(m));
      assert(!r2.timedOut && r2.code === 0 && badMarkers.length === 0, `shot click scenario failed code=${r2.code} timedOut=${r2.timedOut} markers=${badMarkers.join(',')} stderr=${r2.stderr.slice(-500)}`);

      const layoutPath = path.join(outClick, 'click-approve', 'after-approve.layout.json');
      const pngPath = path.join(outClick, 'click-approve', 'after-approve.png');
      const layout = JSON.parse(fs.readFileSync(layoutPath, 'utf8'));
      assert(layout.elements.some((el) => typeof el.path === 'string' && el.path.includes('wb-mission-root')), 'click layout has wb-mission-root');
      assert(!layout.elements.some((el) => typeof el.path === 'string' && el.path.includes('wb-btn-approve')), 'approve button removed after server-confirmed resolution');
      assert(!layout.elements.some((el) => typeof el.path === 'string' && el.path.includes('wb-gate-pending')), 'pending marker cleared after server confirmation');

      const gate = fc.state.gates.get(gateId);
      assert(gate.status === 'resolved' && gate.choice === 'approve', `Core gate resolved with approve choice, got ${JSON.stringify(gate)}`);
      assert(fc.state.resolveCalls.some((c) => c.gateId === gateId && c.choice === 'approve'), 'fake Core recorded gate.resolve RPC from plugin bridge');

      ctx.artifacts['after-approve.png'] = fs.readFileSync(pngPath);
      ctx.artifacts['after-approve.layout.json'] = JSON.stringify(layout, null, 2);
      const smokeLayouts = check1.layoutFiles;
      for (const lf of smokeLayouts) {
        ctx.artifacts[path.basename(lf)] = fs.readFileSync(lf);
      }
      ctx.evidence.coreGateStatus = gate.status;
      ctx.evidence.coreGateChoice = gate.choice;
      ctx.evidence.resolveCallCount = fc.state.resolveCalls.length;
    },
  },
];

async function runOneScenario(def, artifactsDir) {
  const t0 = Date.now();
  const ws = makeWorkspace(def.id);
  const ctx = makeScenarioContext(ws, def.id, artifactsDir);
  const scenArtifactDir = path.join(artifactsDir, def.id);
  let ok = false;
  let errorMessage = null;
  let leftovers = [];
  let cleanupNotes = [];

  try {
    logProgress(`START ${def.id} — ${def.title}`);
    await def.run(ctx);
    ok = true;
    logProgress(`PASS  ${def.id} (${Date.now() - t0}ms)`);
  } catch (err) {
    errorMessage = err instanceof Error ? `${err.message}\n${err.stack || ''}` : String(err);
    logProgress(`FAIL  ${def.id}: ${err instanceof Error ? err.message : String(err)}`);
  } finally {
    for (const c of [...ctx.clients].reverse()) {
      try { await c.closeAndExit(4000); } catch { /* best effort */ }
    }
    for (const h of [...ctx.harnesses].reverse()) {
      try { await h.stop(); } catch (e) { cleanupNotes.push(`h.stop: ${e.message}`); }
    }
    for (const fc of ctx.fakeCores) {
      try { await fc.close(); } catch (e) { cleanupNotes.push(`fakeCore.close: ${e.message}`); }
    }
    await sleep(400);
    leftovers = processesReferencing(ws.root);
    if (leftovers.length > 0) {
      const leakedDescription = JSON.stringify(leftovers);
      cleanupNotes.push(`leftover processes found: ${leakedDescription}`);
      for (const p of leftovers) {
        try { process.kill(p.pid, 'SIGKILL'); } catch { /* already exited */ }
      }
      await sleep(200);
      leftovers = processesReferencing(ws.root);
      if (ok) {
        ok = false;
        errorMessage = (errorMessage ? errorMessage + '\n' : '') + `Scenario leaked processes that required SIGKILL: ${leakedDescription}`;
      }
    }
    if (cleanupNotes.length > 0 && ok) ctx.evidence.cleanupNotes = cleanupNotes;

    const logSources = [
      path.join(ws.root, 'facade-stderr.log'),
      path.join(ws.root, 't', 'daemon.stderr.log'),
      path.join(ws.root, 't1', 'daemon.stderr.log'),
      path.join(ws.root, 't2', 'daemon.stderr.log'),
    ];
    for (const lp of logSources) {
      try {
        if (fs.existsSync(lp)) {
          const tail = fs.readFileSync(lp, 'utf8').slice(-8000);
          if (tail.trim()) ctx.artifacts[`log-${path.basename(path.dirname(lp))}-${path.basename(lp)}.txt`] = tail;
        }
      } catch { /* ignore */ }
    }

    try {
      fs.mkdirSync(scenArtifactDir, { recursive: true, mode: 0o700 });
      for (const [name, content] of Object.entries(ctx.artifacts)) {
        const safeName = path.basename(name);
        const target = path.join(scenArtifactDir, safeName);
        if (Buffer.isBuffer(content)) fs.writeFileSync(target, content);
        else fs.writeFileSync(target, String(content), 'utf8');
      }
      const summary = {
        id: def.id,
        title: def.title,
        ok,
        durationMs: Date.now() - t0,
        error: errorMessage,
        evidence: ctx.evidence,
        cleanupNotes,
        leftoverProcesses: leftovers,
      };
      fs.writeFileSync(path.join(scenArtifactDir, 'summary.json'), JSON.stringify(summary, null, 2), 'utf8');
    } catch (e) {
      cleanupNotes.push(`artifact write: ${e.message}`);
    }

    try {
      safeRemoveWorkspace(ws);
    } catch (e) {
      ok = false;
      errorMessage = (errorMessage ? errorMessage + '\n' : '') + `safeRemoveWorkspace failed: ${e.message}`;
    }
  }

  return {
    id: def.id,
    title: def.title,
    ok,
    durationMs: Date.now() - t0,
    error: errorMessage,
    evidence: ctx.evidence,
    artifactsDir: scenArtifactDir,
    leftoverProcesses: leftovers,
  };
}

function runPluginUnitChecks() {
  const verifyScript = path.join(REPO_ROOT, 'clients/tern-plugin/scripts/verify.mjs');
  const specs = ['tests/model_spec.luau', 'tests/window_spec.luau', 'tests/host_store_spec.luau'];
  return specs.map((spec) => {
    const r = spawnSync(process.execPath, [verifyScript, '--unit', spec], {
      cwd: path.join(REPO_ROOT, 'clients/tern-plugin'),
      encoding: 'utf8',
      timeout: 120_000,
    });
    return { spec, ok: r.status === 0, exitCode: r.status, outputTail: `${r.stdout || ''}${r.stderr || ''}`.slice(-600) };
  });
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const suiteStart = Date.now();
  const artifactsDir = args.artifactsDir
    ? path.resolve(args.artifactsDir)
    : fs.mkdtempSync(path.join(os.tmpdir(), 'wb-m2-e2e-artifacts-'));
  fs.mkdirSync(artifactsDir, { recursive: true, mode: 0o700 });

  const defaultBefore = snapshotDefaultTern();
  const userFilesBefore = snapshotUserTernFiles();

  ensureProtocolBuilt();
  logProgress(`running ${SCENARIOS.length} scenarios serially; artifacts at ${artifactsDir}`);
  const pluginUnitChecks = runPluginUnitChecks();

  const results = [];
  for (const def of SCENARIOS) {
    const r = await runOneScenario(def, artifactsDir);
    results.push(r);
  }

  let configUnchanged = true;
  let configError = null;
  try {
    assertDefaultTernUnchanged(defaultBefore);
    assertUserTernFilesUnchanged(userFilesBefore);
  } catch (e) {
    configUnchanged = false;
    configError = e.message;
  }

  const leftoverGlobal = listProcesses().filter((p) => (p.command.includes('/private/tmp/wb2-') || p.command.includes('/tmp/wb2-')));
  const tuiCount = SCENARIOS.length - 2; // scenarios 1-9 are real tern-acpchat TUI scenarios
  const totalPassed = results.filter((r) => r.ok).length;
  const totalFailed = results.length - totalPassed;
  const totalDurationMs = Date.now() - suiteStart;

  const report = {
    ok:
      totalFailed === 0 &&
      configUnchanged &&
      leftoverGlobal.length === 0 &&
      pluginUnitChecks.every((c) => c.ok) &&
      totalDurationMs < 600_000 &&
      tuiCount >= 8,
    totalPassed,
    totalFailed,
    ternAcpchatScenarioCount: tuiCount,
    totalDurationMs,
    underTenMinutes: totalDurationMs < 600_000,
    offlineOnly: true,
    paidModelCallsMade: 0,
    userTernConfigUnchanged: configUnchanged,
    userTernConfigError: configError,
    leftoverProcesses: leftoverGlobal,
    pluginUnitChecks,
    artifactsDir,
    scenarios: results,
  };

  const reportJson = JSON.stringify(report, null, 2);
  fs.writeFileSync(path.join(artifactsDir, 'report.json'), reportJson, 'utf8');
  if (args.out) {
    const outAbs = path.resolve(args.out);
    fs.mkdirSync(path.dirname(outAbs), { recursive: true });
    fs.writeFileSync(outAbs, reportJson, 'utf8');
  }
  process.stdout.write(reportJson + '\n');
  process.exit(report.ok ? 0 : 1);
}

main().catch((err) => {
  const report = { ok: false, fatal: err instanceof Error ? `${err.stack || err.message}` : String(err) };
  process.stdout.write(JSON.stringify(report, null, 2) + '\n');
  process.exit(1);
});
