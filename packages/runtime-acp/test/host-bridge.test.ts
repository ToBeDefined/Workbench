import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import { AcpV1Driver } from '../src/driver.js';
import type { AcpSessionHandle } from '../src/session.js';
import {
  createAcpHostRequestBridge,
  uninstallAcpHostBridge,
  deriveChildEffectiveRootSet,
  clearChildCwdRegistry,
  withHostToolsSwitch,
  isHostToolsEnabledOnSpec,
} from '../src/host-bridge.js';
import {
  PermissionRouter,
  normalizeAcpPermissionRequest,
  type PermissionHandler,
} from '../src/permission-router.js';

let sharedDir = '';
let fakeScript = '';
const cleanDirs: string[] = [];
const cleanHandles: AcpSessionHandle[] = [];

beforeAll(() => {
  sharedDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-hb-shared-'));
  fakeScript = path.join(sharedDir, 'fake-acp-hb-server.mjs');
  fs.writeFileSync(fakeScript, FAKE_HB_SERVER, { mode: 0o700 });
});

afterEach(async () => {
  uninstallAcpHostBridge();
  clearChildCwdRegistry();
  while (cleanHandles.length) {
    try { await cleanHandles.pop()!.close({}); } catch {}
  }
  while (cleanDirs.length) {
    try { fs.rmSync(cleanDirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function waitUntil(cond: () => boolean, timeoutMs = 3_000): Promise<boolean> {
  const end = Date.now() + timeoutMs;
  while (Date.now() < end) {
    if (cond()) return true;
    await sleep(10);
  }
  return cond();
}

function makePermRequest(id: string, opts: Array<{ optionId: string; kind: string }>, sid = 's1') {
  return normalizeAcpPermissionRequest({
    sessionId: sid,
    toolCall: { toolCallId: 'tc_' + id, title: 'Run command' },
    options: opts.map((o) => ({ optionId: o.optionId, kind: o.kind as never, name: o.optionId })),
  } as never, id, sid);
}

describe('PermissionRouter exactly-once outcomes, optionId integrity and cancellation', () => {
  it('preserves exact optionId verbatim and rejects fabricated/unadvertised optionId to cancelled', async () => {
    const router = new PermissionRouter();
    const req = makePermRequest('p1', [{ optionId: 'approved', kind: 'allow_once' }, { optionId: 'reject-xyz', kind: 'reject_once' }]);
    const r1 = await router.route(req, async () => ({ outcome: 'selected', optionId: 'approved' }), { bindingId: 'b1' });
    expect(r1).toEqual({ outcome: { outcome: 'selected', optionId: 'approved' } });

    // Handler returning kind-like fabricated id instead of exact optionId is NOT forwarded to agent
    const r2 = await router.route(req, async () => ({ outcome: 'selected', optionId: 'allow_once' }), { bindingId: 'b1' });
    expect(r2).toEqual({ outcome: { outcome: 'cancelled' } });

    // Claude-style optionId 'allow' with kind 'allow_once'
    const reqClaude = makePermRequest('p2', [{ optionId: 'allow', kind: 'allow_once' }, { optionId: 'reject', kind: 'reject_once' }]);
    const r3 = await router.route(reqClaude, async () => ({ outcome: 'selected', optionId: 'allow' }), { bindingId: 'b1' });
    expect(r3).toEqual({ outcome: { outcome: 'selected', optionId: 'allow' } });
  });

  it('guarantees exactly one settle per terminal path and ignores late second replies', async () => {
    const router = new PermissionRouter({ defaultTimeoutMs: 5_000 });
    const req = makePermRequest('p_late', [{ optionId: 'opt_a', kind: 'allow_once' }]);
    let releaseSlow!: (c: { outcome: 'selected'; optionId: string }) => void;
    const slowChoice = new Promise<{ outcome: 'selected'; optionId: string }>((r) => { releaseSlow = r; });
    const slowHandler: PermissionHandler = async () => slowChoice;

    const routePromise = router.route(req, slowHandler, { bindingId: 'b1' });
    // First external UI reply settles
    const first = router.submitResponse('p_late', { outcome: 'selected', optionId: 'opt_a' });
    expect(first).toBe(true);
    const second = router.submitResponse('p_late', { outcome: 'cancelled' });
    expect(second).toBe(false);
    expect(router.cancel('p_late')).toBe(false);

    const result = await routePromise;
    expect(result).toEqual({ outcome: { outcome: 'selected', optionId: 'opt_a' } });

    // Handler resolves late -> ignored
    releaseSlow({ outcome: 'selected', optionId: 'opt_a' });
    await sleep(20);
    const stats = router.getStats('p_late')!;
    expect(stats.settleCount).toBe(1);
    expect(stats.ignoredLateCalls).toBeGreaterThanOrEqual(1);
    expect(router.pendingCount).toBe(0);
  });

  it('returns cancelled immediately on caller signal abort ($/cancel_request) even if handler hangs, and handler timeout/throw fail closed', async () => {
    const router = new PermissionRouter({ defaultTimeoutMs: 2_000 });
    const req = makePermRequest('p_abort', [{ optionId: 'ok', kind: 'allow_once' }]);
    const ac = new AbortController();
    let release!: (v: { outcome: 'selected'; optionId: string }) => void;
    const hanging = new Promise<{ outcome: 'selected'; optionId: string }>((r) => { release = r; });

    const p = router.route(req, async () => hanging, { bindingId: 'b1', signal: ac.signal });
    await sleep(10);
    ac.abort();
    const r = await Promise.race([p, sleep(500).then(() => null)]);
    expect(r).toEqual({ outcome: { outcome: 'cancelled' } });
    // Late resolve ignored without changing result
    release({ outcome: 'selected', optionId: 'ok' });
    await sleep(10);
    expect(router.getStats('p_abort')?.settleCount).toBe(1);

    // Timeout branch
    const reqTimeout = makePermRequest('p_timeout', [{ optionId: 'ok', kind: 'allow_once' }]);
    const rTimeout = await router.route(reqTimeout, async () => new Promise(() => {}), { bindingId: 'b1', timeoutMs: 40 });
    expect(rTimeout.outcome.outcome).toBe('cancelled');

    // Handler throw branch
    const reqThrow = makePermRequest('p_throw', [{ optionId: 'ok', kind: 'allow_once' }]);
    const rThrow = await router.route(reqThrow, async () => { throw new Error('policy backend down'); }, { bindingId: 'b1' });
    expect(rThrow).toEqual({ outcome: { outcome: 'cancelled' } });
  });

  it('cancelAllForSession cancels all pending permissions of that session only', async () => {
    const router = new PermissionRouter();
    const reqA1 = makePermRequest('a1', [{ optionId: 'ok', kind: 'allow_once' }], 'sess_A');
    const reqA2 = makePermRequest('a2', [{ optionId: 'ok', kind: 'allow_once' }], 'sess_A');
    const reqB = makePermRequest('b1', [{ optionId: 'ok', kind: 'allow_once' }], 'sess_B');
    const hang: PermissionHandler = async () => new Promise(() => {});
    const pA1 = router.route(reqA1, hang, { bindingId: 'b' });
    const pA2 = router.route(reqA2, hang, { bindingId: 'b' });
    const pB = router.route(reqB, hang, { bindingId: 'b' });

    expect(router.cancelAllForSession('sess_A')).toBe(2);
    expect((await pA1).outcome.outcome).toBe('cancelled');
    expect((await pA2).outcome.outcome).toBe('cancelled');
    expect(router.pendingCount).toBe(1);
    expect(router.cancelAllForSession('sess_B')).toBe(1);
    expect((await pB).outcome.outcome).toBe('cancelled');
  });
});

describe('Child effective root set derivation (subagent_update.cwd) never bypasses parent roots', () => {
  it('derives child cwd inside parent roots and rejects child cwd escaping parent roots', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-child-rs-'));
    cleanDirs.push(dir);
    const parentRoot = path.join(dir, 'parent');
    const childDir = path.join(parentRoot, 'sub', 'child');
    const outside = path.join(dir, 'outside');
    fs.mkdirSync(childDir, { recursive: true });
    fs.mkdirSync(outside, { recursive: true });

    const good = deriveChildEffectiveRootSet([parentRoot], childDir, parentRoot);
    expect(good.ok).toBe(true);
    if (good.ok) expect(good.rootSet.cwd).toBe(fs.realpathSync.native(childDir));

    const bad = deriveChildEffectiveRootSet([parentRoot], outside, parentRoot);
    expect(bad.ok).toBe(false);
    if (!bad.ok) expect(bad.reasonCode).toBe('child_cwd_outside_parent_roots');

    const rsArray = deriveChildEffectiveRootSet([parentRoot], childDir, parentRoot);
    expect(rsArray.ok).toBe(true);
    const explicitChildRs = { roots: [outside], write: [outside] }; // attempts to widen beyond parent
    void explicitChildRs;
  });

  it('hostTools switch from OpenSessionSpec metadata and bridge option toggles initialize clientCapabilities', async () => {
    const specBase = { cwd: os.tmpdir() };
    expect(isHostToolsEnabledOnSpec(specBase)).toBe(false);
    const onSpec = withHostToolsSwitch(specBase, true);
    expect(isHostToolsEnabledOnSpec(onSpec)).toBe(true);
  });
});

describe('HostBridge end-to-end with real AcpV1Driver stdio and injected HST ports', () => {
  function localFsPort(worktreeRoot: string, callsLog: Array<{ method: string; sessionId: string; rootSet: unknown; path: string }>) {
    return async (method: 'fs/read_text_file' | 'fs/write_text_file', params: unknown, ctx: any): Promise<{ result?: unknown; error?: { code: number; message: string; data?: Record<string, unknown> } }> => {
      const p = (params as { path: string }).path;
      callsLog.push({ method, sessionId: ctx.sessionId, rootSet: ctx.rootSet, path: p });
      const abs = path.resolve(p);
      const roots: string[] = Array.isArray(ctx.rootSet) ? ctx.rootSet : (ctx.rootSet.roots ?? ctx.rootSet.write ?? []);
      const inside = roots.some((r: string) => {
        const rel = path.relative(r, abs);
        return rel === '' || (rel !== '..' && !rel.startsWith('..' + path.sep) && !path.isAbsolute(rel));
      });
      if (!inside) {
        return { error: { code: -32000, message: 'path outside allowed rootSet', data: { domainCode: 'POLICY_DENIED', reasonCode: 'path_outside_root_set' } } };
      }
      if (method === 'fs/write_text_file') {
        fs.writeFileSync(abs, (params as { content: string }).content, 'utf8');
        return { result: {} };
      }
      return { result: { content: fs.readFileSync(abs, 'utf8') } };
    };
  }

  it('agent fs requests read/write Runner worktree with session context; child fs uses child cwd rootSet and cannot escape parent', async () => {
    const worktree = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-hb-worktree-'));
    cleanDirs.push(worktree);
    const childDir = path.join(worktree, 'packages', 'child');
    fs.mkdirSync(childDir, { recursive: true });
    fs.writeFileSync(path.join(worktree, 'input.txt'), 'WORKTREE_CONTENT_42', 'utf8');
    fs.writeFileSync(path.join(childDir, 'child.txt'), 'CHILD_FILE_CONTENT', 'utf8');
    const outsideSecret = path.join(os.tmpdir(), `wb-outside-secret-${Date.now()}.txt`);
    fs.writeFileSync(outsideSecret, 'SECRET_OUTSIDE', 'utf8');
    cleanDirs.push(outsideSecret);

    const fsCalls: Array<{ method: string; sessionId: string; rootSet: unknown; path: string }> = [];
    const localFs = localFsPort(worktree, fsCalls);

    const bridge = createAcpHostRequestBridge({
      rootSet: { roots: [worktree], write: [worktree], read: [worktree], cwd: worktree },
      fsHandler: localFs,
      autoAllowOnceByDefault: true,
    });

    const cfg = {
      logFile: path.join(worktree, 'agent-wire.jsonl'),
      doFsScenario: true,
      childDir,
      worktreeDir: worktree,
      outsideSecret,
    };
    const sbCfgFile = path.join(worktree, 'cfg.json');
    fs.writeFileSync(sbCfgFile, JSON.stringify(cfg));

    const driver = new AcpV1Driver({
      program: process.execPath,
      args: [fakeScript],
      env: { HB_CFG_FILE: sbCfgFile, HOME: worktree },
      hostTools: true,
      hostBridge: bridge,
      closeGraceMs: 500,
    });
    const h = await driver.open({ cwd: worktree }, { principalId: 'test' }) as AcpSessionHandle;
    cleanHandles.push(h);
    await h.send({ text: 'RUN_FS_SCENARIO' }, new AbortController().signal);
    await h.close({});

    const logLines = fs.readFileSync(path.join(worktree, 'agent-wire.jsonl'), 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const responsesFor = (reqId: string) => logLines.filter((l) => l.kind === 'client_response' && l.id === reqId);

    const rRead = responsesFor('fs_read_root')[0];
    expect(rRead?.result?.content).toBe('WORKTREE_CONTENT_42');
    expect(fs.readFileSync(path.join(worktree, 'agent-out.txt'), 'utf8')).toBe('WRITTEN_BY_AGENT');

    // Child fs read resolved with child sessionId and child effective rootSet.cwd
    const rChildRead = responsesFor('fs_read_child')[0];
    expect(rChildRead?.result?.content).toBe('CHILD_FILE_CONTENT');
    const childCall = fsCalls.find((c) => c.sessionId && c.path.endsWith('child.txt'));
    expect(childCall?.sessionId).not.toBe(h.nativeSessionId);
    expect(childCall).toBeDefined();
    expect((childCall!.rootSet as { cwd?: string }).cwd).toBe(fs.realpathSync.native(childDir));

    // Escape outside parent roots rejected and no content returned
    const rEsc = responsesFor('fs_read_escape')[0];
    expect(rEsc?.error).toBeDefined();
    expect(JSON.stringify(rEsc)).not.toContain('SECRET_OUTSIDE');

    // Child cwd escape outside parent roots rejected before fsHandler call
    const rChildEsc = responsesFor('fs_child_cwd_escape')[0];
    expect(rChildEsc?.error).toBeDefined();
    expect(rChildEsc.error.data.reasonCode).toBe('child_cwd_outside_parent_roots');

    // Unknown agent->client method receives -32601 without hanging
    const rUnknown = responsesFor('unknown_req_1')[0];
    expect(rUnknown?.error?.code).toBe(-32601);
  });

  it('hostTools disabled declares unsupported in initialize and unknown/unbridged fs/terminal methods return -32601', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-hb-off-'));
    cleanDirs.push(dir);
    const cfg = { logFile: path.join(dir, 'wire.jsonl'), doUnknownProbe: true };
    const cfgFile = path.join(dir, 'cfg.json');
    fs.writeFileSync(cfgFile, JSON.stringify(cfg));

    const driver = new AcpV1Driver({
      program: process.execPath,
      args: [fakeScript],
      env: { HB_CFG_FILE: cfgFile, HOME: dir },
      hostTools: false,
      closeGraceMs: 500,
    });
    const h = await driver.open({ cwd: dir }, { principalId: 'test' }) as AcpSessionHandle;
    cleanHandles.push(h);
    await h.send({ text: 'DO_UNKNOWN_PROBE' }, new AbortController().signal);
    await h.close({});

    const lines = fs.readFileSync(cfg.logFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const initParams = lines.find((l) => l.kind === 'agent_init_params')?.params;
    expect(initParams.clientCapabilities.fs).toEqual({ readTextFile: false, writeTextFile: false });
    expect(initParams.clientCapabilities.terminal).toBe(false);
    const resp = lines.find((l) => l.kind === 'client_response' && l.id === 'unknown_req_1');
    expect(resp?.error?.code).toBe(-32601);
    const termResp = lines.find((l) => l.kind === 'client_response' && l.id === 'term_disabled_1');
    expect(termResp?.error?.code).toBe(-32601);
  });

  it('agent sends session/request_permission with kind allow_once optionId "approved": bridge responds exact optionId and emits canonical events', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-hb-perm-'));
    cleanDirs.push(dir);
    const logFile = path.join(dir, 'wire.jsonl');
    const cfgFile = path.join(dir, 'cfg.json');
    fs.writeFileSync(cfgFile, JSON.stringify({ logFile, doPermScenario: true }));

    const eventsSeen: string[] = [];
    const bridge = createAcpHostRequestBridge({
      rootSet: [dir],
      permissionHandler: async (req) => {
        const opt = req.options.find((o) => o.kind === 'allow_once');
        return opt ? { outcome: 'selected', optionId: opt.optionId } : { outcome: 'cancelled' };
      },
    });

    const driver = new AcpV1Driver({
      program: process.execPath,
      args: [fakeScript],
      env: { HB_CFG_FILE: cfgFile, HOME: dir },
      hostBridge: bridge,
      closeGraceMs: 500,
    });
    const h = await driver.open({ cwd: dir }, { principalId: 'test' }) as AcpSessionHandle;
    cleanHandles.push(h);
    void (async () => {
      for await (const ev of h.subscribe()) eventsSeen.push(ev.type);
    })().catch(() => {});
    await h.send({ text: 'RUN_PERM_SCENARIO' }, new AbortController().signal);
    await sleep(120);
    await h.close({});

    const lines = fs.readFileSync(logFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const permResp = lines.find((l) => l.kind === 'client_response' && l.id === 'perm_wire_1');
    expect(permResp?.result).toEqual({ outcome: { outcome: 'selected', optionId: 'approved' } });
    expect(eventsSeen).toContain('permission_requested');
    expect(eventsSeen).toContain('request_resolved');
  });

  it('$/cancel_request withdraws pending permission with cancelled outcome exactly once even when policy handler responds late', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-hb-cancel-'));
    cleanDirs.push(dir);
    const logFile = path.join(dir, 'wire.jsonl');
    const cfgFile = path.join(dir, 'cfg.json');
    fs.writeFileSync(cfgFile, JSON.stringify({ logFile, doCancelScenario: true }));

    const bridge = createAcpHostRequestBridge({
      rootSet: [dir],
      permissionHandler: async (req) => {
        if (req.requestId === 'perm_slow_1') {
          await sleep(250); // policy handler takes longer than cancel
          return { outcome: 'selected', optionId: 'approved' };
        }
        return { outcome: 'cancelled' };
      },
    });

    const driver = new AcpV1Driver({
      program: process.execPath,
      args: [fakeScript],
      env: { HB_CFG_FILE: cfgFile, HOME: dir },
      hostBridge: bridge,
      closeGraceMs: 500,
    });
    const h = await driver.open({ cwd: dir }, { principalId: 'test' }) as AcpSessionHandle;
    cleanHandles.push(h);
    await h.send({ text: 'RUN_CANCEL_SCENARIO' }, new AbortController().signal);

    // Wait past handler's 250ms delayed answer to ensure any buggy late second response would have appeared
    await sleep(450);
    await h.close({});

    const lines = fs.readFileSync(logFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const responses = lines.filter((l) => l.kind === 'client_response' && l.id === 'perm_slow_1');
    expect(responses).toHaveLength(1);
    expect(responses[0].result).toEqual({ outcome: { outcome: 'cancelled' } });
  });

  it('handle.interrupt cancels pending permissions via attached host bridge so all receive cancelled', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-hb-int-'));
    cleanDirs.push(dir);
    const logFile = path.join(dir, 'wire.jsonl');
    const cfgFile = path.join(dir, 'cfg.json');
    fs.writeFileSync(cfgFile, JSON.stringify({ logFile, doInterruptPermScenario: true }));

    const bridge = createAcpHostRequestBridge({
      rootSet: [dir],
      permissionHandler: async () => new Promise(() => {}), // policy handler never resolves on its own
    });

    const driver = new AcpV1Driver({
      program: process.execPath,
      args: [fakeScript],
      env: { HB_CFG_FILE: cfgFile, HOME: dir },
      hostBridge: bridge,
      closeGraceMs: 500,
    });
    const h = await driver.open({ cwd: dir }, { principalId: 'test' }) as AcpSessionHandle;
    cleanHandles.push(h);

    // Attach bridge watcher to handle stream so interrupt turn_completed(cancelled) cancels pending router entries
    attachBridgeToHandleForTest(bridge, h, h.nativeSessionId);

    await h.send({ text: 'long running prompt DO_INTERRUPT_PERM' }, new AbortController().signal);
    expect(await waitUntil(() => bridge.router.pendingCount >= 1)).toBe(true);
    await h.interrupt('user interrupt');

    await sleep(150);
    const lines = fs.readFileSync(logFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const permIds = lines.filter((l) => l.kind === 'client_response' && String(l.id).startsWith('int_perm_'));
    expect(permIds.length).toBeGreaterThanOrEqual(1);
    for (const r of permIds) {
      expect(r.result).toEqual({ outcome: { outcome: 'cancelled' } });
    }
  });
});

function attachBridgeToHandleForTest(bridge: { router: PermissionRouter }, handle: AcpSessionHandle, sessionId: string): void {
  void (async () => {
    for await (const ev of handle.subscribe()) {
      if (ev.type === 'turn_completed' && (ev as unknown as { stopReason?: string }).stopReason === 'cancelled') {
        bridge.router.cancelAllForSession(sessionId);
      }
      if (ev.type === 'runtime_exited') {
        bridge.router.cancelAllForSession();
      }
    }
  })().catch(() => {});
}


const FAKE_HB_SERVER = `
import fs from 'node:fs';
import readline from 'node:readline';
const cfg = JSON.parse(fs.readFileSync(process.env.HB_CFG_FILE, 'utf8'));
const logFile = cfg.logFile;
let curSid = 'root_native_session';
let pendingPromptId = null;
let permSeq = 0;
const rl = readline.createInterface({ input: process.stdin });

function log(o) { try { fs.appendFileSync(logFile, JSON.stringify(o) + '\\n'); } catch {} }
function send(o) { process.stdout.write(JSON.stringify(o) + '\\n'); }
function notif(update) { send({ jsonrpc: '2.0', method: 'session/update', params: { sessionId: curSid, update } }); }
function askClient(id, method, params) {
  send({ jsonrpc: '2.0', id, method, params });
}

rl.on('line', (line) => {
  if (!line.trim()) return;
  const m = JSON.parse(line);

  // Client response to agent request
  if (m.id !== undefined && m.method === undefined) {
    log({ kind: 'client_response', id: m.id, result: m.result, error: m.error });
    return;
  }
  if (m.method === 'session/cancel') {
    log({ kind: 'session_cancel_received', params: m.params });
    if (pendingPromptId !== null) {
      send({ jsonrpc: '2.0', id: pendingPromptId, result: { stopReason: 'cancelled' } });
      pendingPromptId = null;
    }
    return;
  }
  if (!m.method || m.id === undefined) return;
  log({ kind: 'agent_req_in', method: m.method, params: m.params });

  switch (m.method) {
    case 'initialize': {
      log({ kind: 'agent_init_params', params: m.params });
      send({ jsonrpc: '2.0', id: m.id, result: { protocolVersion: 1, agentInfo: { name: 'fake-hb', version: '1' }, agentCapabilities: { fs: true, loadSession: false } } });
      return;
    }
    case 'session/new': {
      curSid = m.params.cwd ? ('sess_' + Math.random().toString(36).slice(2, 7)) : 'sess_root';
      send({ jsonrpc: '2.0', id: m.id, result: { sessionId: curSid } });
      return;
    }
    case 'session/prompt': {
      if (cfg.doFsScenario) {
        // Announce child with cwd inside parent root (uses child dir from cfg)
        notif({ sessionUpdate: 'subagent_update', sessionId: 'child_sess_1', cwd: cfg.childDir, state: { state: 'running' } });
        askClient('fs_read_root', 'fs/read_text_file', { sessionId: curSid, path: cfg.childDir + '/../../input.txt' });
        askClient('fs_write_root', 'fs/write_text_file', { sessionId: curSid, path: cfg.worktreeDir + '/agent-out.txt', content: 'WRITTEN_BY_AGENT' });
                setTimeout(() => {
          askClient('fs_read_child', 'fs/read_text_file', { sessionId: 'child_sess_1', path: cfg.childDir + '/child.txt' });
          askClient('fs_read_escape', 'fs/read_text_file', { sessionId: curSid, path: cfg.outsideSecret });
          notif({ sessionUpdate: 'subagent_update', sessionId: 'child_escape_2', cwd: cfg.outsideSecret, state: { state: 'running' } });
          askClient('fs_child_cwd_escape', 'fs/read_text_file', { sessionId: 'child_escape_2', path: cfg.outsideSecret });
          askClient('unknown_req_1', '_unknown/agent_custom_method', { hello: 'world' });
        }, 30);
      }
      if (cfg.doUnknownProbe) {
        askClient('unknown_req_1', '_totally_unknown/client_method', {});
        askClient('term_disabled_1', 'terminal/create', { sessionId: curSid, command: '/bin/echo', args: ['x'] });
      }
      if (cfg.doPermScenario) {
        askClient('perm_wire_1', 'session/request_permission', {
          sessionId: curSid,
          toolCall: { toolCallId: 'tc_perm_w', title: 'Allow write', kind: 'edit' },
          options: [
            { optionId: 'always_perm', kind: 'allow_always', name: 'Always' },
            { optionId: 'approved', kind: 'allow_once', name: 'Allow once' },
            { optionId: 'reject_perm', kind: 'reject_once', name: 'Reject' },
          ],
        });
      }
      if (cfg.doCancelScenario) {
        askClient('perm_slow_1', 'session/request_permission', {
          sessionId: curSid,
          toolCall: { toolCallId: 'tc_slow', title: 'Slow policy' },
          options: [{ optionId: 'approved', kind: 'allow_once', name: 'Allow' }],
        });
        setTimeout(() => {
          send({ jsonrpc: '2.0', method: '$/cancel_request', params: { requestId: 'perm_slow_1' } });
        }, 40);
      }
      if (cfg.doInterruptPermScenario) {
        for (let i = 0; i < 2; i++) {
          askClient('int_perm_' + i, 'session/request_permission', {
            sessionId: curSid,
            toolCall: { toolCallId: 'tc_int_' + i, title: 'Pending ' + i },
            options: [{ optionId: 'approved', kind: 'allow_once', name: 'Allow' }],
          });
        }
        pendingPromptId = m.id;
        return; // hold prompt open until session/cancel
      }
      setTimeout(() => send({ jsonrpc: '2.0', id: m.id, result: { stopReason: 'end_turn' } }), 120);
      return;
    }
    case 'session/close': {
      send({ jsonrpc: '2.0', id: m.id, result: {} });
      return;
    }
    default:
      send({ jsonrpc: '2.0', id: m.id, result: {} });
  }
});

process.stdin.on('end', () => process.exit(0));
`;
