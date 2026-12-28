import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import { AcpV1Driver, buildAcpMcpServers, buildInitializeClientCapabilities, buildSessionSetupRequest } from '../src/driver.js';
import { AcpRuntimeError } from '../src/errors.js';

const REPO_ROOT = path.resolve(process.cwd());
const FIXTURES_BASE = path.join(REPO_ROOT, 'packages/testkit/fixtures/acp-v1');

let tmpRoot = '';
let fakeServerPath = '';
let sharedRoot = '';
const dirsToClean: string[] = [];

beforeAll(() => {
  sharedRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-acp-shared-'));
  tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-acp-lifecycle-home-'));
  fakeServerPath = path.join(sharedRoot, 'fake-acp-server.mjs');
  fs.writeFileSync(fakeServerPath, FAKE_SERVER_SCRIPT, { mode: 0o700 });
});

afterAll(() => {
  for (const d of [sharedRoot, tmpRoot]) {
    if (d) try { fs.rmSync(d, { recursive: true, force: true }); } catch {}
  }
});

afterEach(() => {
  while (dirsToClean.length) {
    const d = dirsToClean.pop()!;
    try { fs.rmSync(d, { recursive: true, force: true }); } catch {}
  }
});

function makeSandbox(config: Record<string, unknown>): { cwd: string; logFile: string; pidFile: string; configJson: string } {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-acp-sb-'));
  dirsToClean.push(dir);
  const cwd = path.join(dir, 'work');
  fs.mkdirSync(cwd, { recursive: true });
  fs.writeFileSync(path.join(cwd, 'README.md'), 'hello\n');
  const logFile = path.join(dir, 'wire-log.jsonl');
  const pidFile = path.join(dir, 'child.pid');
  const configJson = JSON.stringify({ ...config, logFile, pidFile });
  return { cwd, logFile, pidFile, configJson };
}

function makeDriver(sandbox: { configJson: string }, opts: ConstructorParameters<typeof AcpV1Driver>[0] = {}): AcpV1Driver {
  return new AcpV1Driver({
    program: process.execPath,
    args: [fakeServerPath],
    env: { FAKE_CONFIG: sandbox.configJson, HOME: tmpRoot, TMPDIR: tmpRoot },
    autoApprovePermissions: true,
    closeGraceMs: 600,
    initializeTimeoutMs: 5_000,
    openTimeoutMs: 8_000,
    ...opts,
  });
}

function readLog(logFile: string): Array<Record<string, unknown>> {
  if (!fs.existsSync(logFile)) return [];
  return fs.readFileSync(logFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
}

function findSentParams(log: Array<Record<string, unknown>>, method: string): Record<string, unknown> | undefined {
  const row = log.find((r) => r.dir === 'in' && r.method === method);
  return row?.params as Record<string, unknown> | undefined;
}

function isPidAlive(pid: number): boolean {
  try { process.kill(pid, 0); return true; } catch { return false; }
}

function collectBackground(handle: { subscribe(after?: number): AsyncIterable<RuntimeEvent> }) {
  const events: RuntimeEvent[] = [];
  let done = false;
  const p = (async () => {
    for await (const ev of handle.subscribe()) events.push(ev);
    done = true;
  })();
  return {
    events,
    isDone: () => done,
    finished: p,
  };
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

const FAKE_SERVER_SCRIPT = `
import fs from 'node:fs';
import readline from 'node:readline';

const cfg = JSON.parse(process.env.FAKE_CONFIG || '{}');
const adv = cfg.advertise || {};
const logFile = cfg.logFile;

function log(obj) {
  try { fs.appendFileSync(logFile, JSON.stringify({ ...obj, at: Date.now() }) + '\\n'); } catch {}
}
try { fs.writeFileSync(cfg.pidFile, String(process.pid)); } catch {}

const rl = readline.createInterface({ input: process.stdin });
let sessionCounter = 1;
const sessions = new Map();
let currentPrompt = null;

const baseConfigOptions = () => [
  { id: 'mode', name: 'Mode', category: 'mode', type: 'select', currentValue: 'default', options: [{ value: 'default', name: 'Default' }, { value: 'plan', name: 'Plan' }] },
  { id: 'model', name: 'Model', category: 'model', type: 'select', currentValue: 'm1', options: [{ value: 'm1', name: 'Model 1' }, { value: 'm2', name: 'Model 2' }] },
  { id: 'thinking', name: 'Thinking', category: 'thought_level', type: 'select', currentValue: 'medium', options: [{ value: 'low', name: 'Low' }, { value: 'medium', name: 'Medium' }] },
];

let configOptions = baseConfigOptions();
let modes = { currentModeId: 'default', availableModes: [{ id: 'default', name: 'Default' }, { id: 'plan', name: 'Plan' }] };

function send(obj) {
  log({ dir: 'out', ...obj });
  process.stdout.write(JSON.stringify(obj) + '\\n');
}
function notify(method, params) { send({ jsonrpc: '2.0', method, params }); }

function finishPrompt(stopReason) {
  if (!currentPrompt) return;
  const p = currentPrompt;
  currentPrompt = null;
  if (p.timer) clearTimeout(p.timer);
  const res = { stopReason };
  send({ jsonrpc: '2.0', id: p.id, result: res });
}

rl.on('line', (line) => {
  if (!line.trim()) return;
  let m;
  try { m = JSON.parse(line); } catch { return; }

  if (m.method && m.id !== undefined) {
    log({ dir: 'in', method: m.method, id: m.id, params: m.params });

    if (cfg.crashOnMethod === m.method || (cfg.crashOnPromptText && m.method === 'session/prompt' && JSON.stringify(m.params).includes(cfg.crashOnPromptText))) {
      log({ dir: 'in', event: 'crashing_now' });
      fs.appendFileSync(logFile, '');
      process.kill(process.pid, 'SIGKILL');
      return;
    }

    switch (m.method) {
      case 'initialize': {
        const sc = {};
        if (adv.resume) sc.resume = {};
        if (adv.close) sc.close = {};
        if (adv.fork) sc.fork = {};
        if (adv.systemPrompt) sc.systemPrompt = {};
        if (adv.additionalDirectories) sc.additionalDirectories = {};
        if (adv.options) sc.options = {};
        const ac = {
          loadSession: adv.loadSession !== false,
          promptCapabilities: { image: adv.image !== false, embeddedContext: true },
          mcpCapabilities: { http: adv.httpMcp !== false, sse: true },
          sessionCapabilities: sc,
        };
        const res = { protocolVersion: 1, agentCapabilities: ac, agentInfo: { name: 'fake-acp-v1', version: '1.2.3' } };
        if (adv.steering) res._meta = { steering: { supported: true } };
        send({ jsonrpc: '2.0', id: m.id, result: res });
        return;
      }
      case 'session/new': {
        const sid = 'sess_' + (sessionCounter++);
        sessions.set(sid, { id: sid, cwd: m.params.cwd });
        const r = { sessionId: sid };
        if (cfg.legacyOnly) {
          if (adv.legacyModels !== false) r.models = { currentModelId: 'm1', availableModels: [{ modelId: 'm1', name: 'M1' }, { modelId: 'm2', name: 'M2' }] };
          r.modes = modes;
        } else {
          r.configOptions = configOptions;
          if (adv.includeLegacyModes !== false) r.modes = modes;
        }
        send({ jsonrpc: '2.0', id: m.id, result: r });
        return;
      }
      case 'session/load': {
        const sid = m.params.sessionId;
        notify('session/update', { sessionId: sid, update: { sessionUpdate: 'user_message_chunk', content: { type: 'text', text: 'old user message' } } });
        notify('session/update', { sessionId: sid, update: { sessionUpdate: 'tool_call', toolCallId: 'replay_tc_1', title: 'read', kind: 'read' } });
        notify('session/update', { sessionId: sid, update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'old assistant reply' } } });
        const r = { configOptions };
        if (adv.includeLegacyModes !== false) r.modes = modes;
        send({ jsonrpc: '2.0', id: m.id, result: r });
        return;
      }
      case 'session/resume': {
        if (adv.resumeErrorMethodNotFound) {
          send({ jsonrpc: '2.0', id: m.id, error: { code: -32601, message: 'Method not found', data: 'session/resume' } });
          return;
        }
        const r = { configOptions };
        if (adv.includeLegacyModes !== false) r.modes = modes;
        if (!adv.omitSessionIdOnResume) r.sessionId = m.params.sessionId;
        send({ jsonrpc: '2.0', id: m.id, result: r });
        return;
      }
      case 'session/set_config_option': {
        const respond = () => {
          const cfgId = m.params.configId;
          const val = m.params.value;
          configOptions = configOptions.map((o) => o.id === cfgId ? { ...o, currentValue: val } : o);
          if (cfgId === 'mode') modes = { ...modes, currentModeId: String(val) };
          if (cfgId === 'model' && cfg.badModelValues && cfg.badModelValues.includes(val)) {
            send({ jsonrpc: '2.0', id: m.id, error: { code: -32602, message: 'Invalid model value: ' + val } });
            return;
          }
          send({ jsonrpc: '2.0', id: m.id, result: { configOptions } });
          notify('session/update', { sessionId: m.params.sessionId, update: { sessionUpdate: 'config_option_update', configOptions } });
        };
        if (cfg.setConfigDelayMs) setTimeout(respond, cfg.setConfigDelayMs);
        else respond();
        return;
      }
      case 'session/set_mode': {
        modes = { ...modes, currentModeId: m.params.modeId };
        send({ jsonrpc: '2.0', id: m.id, result: {} });
        notify('session/update', { sessionId: m.params.sessionId, update: { sessionUpdate: 'current_mode_update', currentModeId: m.params.modeId } });
        return;
      }
      case 'session/set_model': {
        send({ jsonrpc: '2.0', id: m.id, result: {} });
        return;
      }
      case 'session/prompt': {
        const sid = m.params.sessionId;
        const text = (m.params.prompt || []).filter((b) => b.type === 'text').map((b) => b.text).join(' ');
        if (cfg.triggerPermission) {
          setTimeout(() => {
            send({ jsonrpc: '2.0', id: 'perm_' + Date.now(), method: 'session/request_permission', params: {
              sessionId: sid,
              toolCall: { toolCallId: 'tc_perm_1', title: 'Run echo', kind: 'execute' },
              options: [
                { optionId: 'approved', name: 'Yes, proceed', kind: 'allow_once' },
                { optionId: 'reject-opt', name: 'No', kind: 'reject_once' },
              ],
            } });
          }, 10);
        }
        notify('session/update', { sessionId: sid, update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'reply:' } } });
        const isHold = text.includes('long running prompt') || text.includes('active steer target prompt');
        currentPrompt = { id: m.id, timer: null };
        if (!isHold) {
          currentPrompt.timer = setTimeout(() => {
            if (currentPrompt) send({ jsonrpc: '2.0', id: currentPrompt.id, result: { stopReason: 'end_turn' } });
            currentPrompt = null;
          }, 25);
        }
        return;
      }
      case '_session/steering': {
        send({ jsonrpc: '2.0', id: m.id, result: { outcome: 'promptRequired', queue: 'steering' } });
        return;
      }
      case 'session/fork': {
        send({ jsonrpc: '2.0', id: m.id, result: { sessionId: 'fork_' + (sessionCounter++), configOptions } });
        return;
      }
      case 'session/close': {
        finishPrompt('cancelled');
        if (adv.close) send({ jsonrpc: '2.0', id: m.id, result: {} });
        else send({ jsonrpc: '2.0', id: m.id, error: { code: -32601, message: 'Method not found' } });
        return;
      }
      default:
        send({ jsonrpc: '2.0', id: m.id, error: { code: -32601, message: 'Method not found: ' + m.method } });
        return;
    }
  } else if (m.id !== undefined) {
    log({ dir: 'in', responseId: m.id, result: m.result, error: m.error });
  } else if (m.method === 'session/cancel') {
    log({ dir: 'in', method: 'session/cancel', params: m.params });
    finishPrompt('cancelled');
  }
});

process.stdin.on('end', () => { process.exit(0); });
`;

const FIXTURE_REPLAY_SERVER = `
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

const cfg = JSON.parse(process.env.FAKE_CONFIG || '{}');
const dir = cfg.fixtureDir;
function readNd(name) {
  const fp = path.join(dir, name);
  if (!fs.existsSync(fp)) return [];
  return fs.readFileSync(fp, 'utf8').split('\\n').filter(Boolean).map((l) => JSON.parse(l).frame);
}
function log(obj) { try { fs.appendFileSync(cfg.logFile, JSON.stringify({ ...obj }) + '\\n'); } catch {} }
try { fs.writeFileSync(cfg.pidFile, String(process.pid)); } catch {}

const f01 = readNd('01-initialize.jsonl');
const f02 = readNd('02-session-new-config.jsonl');
const f03 = readNd('03-prompt-tool-diff-usage.jsonl');
const meta = JSON.parse(fs.readFileSync(path.join(dir, 'meta.json'), 'utf8'));

function findResponse(frames, method) {
  for (let i = 0; i < frames.length; i++) {
    if (frames[i].method === method && frames[i].id !== undefined) {
      const id = frames[i].id;
      for (let j = i + 1; j < frames.length; j++) {
        if (frames[j].id === id && !frames[j].method) return frames[j];
      }
    }
  }
  return null;
}

const initRes = findResponse(f01, 'initialize');
const newRes = findResponse(f02, 'session/new');
const setCfgRes = findResponse(f02, 'session/set_config_option');
const setModeRes = findResponse(f02, 'session/set_mode');
const promptRes = findResponse(f03, 'session/prompt');

let currentSid = 'replay_session';
let counter = 1;

function send(obj) { log({ dir: 'out', ...obj }); process.stdout.write(JSON.stringify(obj) + '\\n'); }

const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const m = JSON.parse(line);
  if (m.id !== undefined && m.method) {
    log({ dir: 'in', method: m.method, id: m.id, params: m.params });
    if (m.method === 'initialize' && initRes?.result) { send({ jsonrpc: '2.0', id: m.id, result: initRes.result }); return; }
    if (m.method === 'session/new' && newRes?.result) {
      currentSid = newRes.result.sessionId || ('s' + counter++);
      send({ jsonrpc: '2.0', id: m.id, result: { ...newRes.result, sessionId: m.params?.resumeSessionId || newRes.result.sessionId } });
      return;
    }
    if (m.method === 'session/load' && newRes?.result) {
      currentSid = m.params.sessionId;
      for (const f of f03) {
        if (f.method === 'session/update') send({ jsonrpc: '2.0', method: 'session/update', params: { ...f.params, sessionId: currentSid } });
      }
      send({ jsonrpc: '2.0', id: m.id, result: { configOptions: newRes.result.configOptions ?? null, ...(newRes.result.modes ? { modes: newRes.result.modes } : {}) } });
      return;
    }
    if (m.method === 'session/resume') {
      currentSid = m.params.sessionId;
      send({ jsonrpc: '2.0', id: m.id, result: { ...(newRes?.result?.configOptions ? { configOptions: newRes.result.configOptions } : {}), ...(newRes?.result?.modes ? { modes: newRes.result.modes } : {}) } });
      return;
    }
    if (m.method === 'session/set_config_option') {
      const baseOpts = (newRes?.result?.configOptions || setCfgRes?.result?.configOptions || []).map((o) => ({ ...o }));
      const cfgId = m.params.configId;
      const nextOpts = baseOpts.map((o) => o.id === cfgId ? { ...o, currentValue: m.params.value } : o);
      send({ jsonrpc: '2.0', id: m.id, result: { configOptions: nextOpts } });
      return;
    }
    if (m.method === 'session/set_mode') {
      if (setModeRes?.result !== undefined) send({ jsonrpc: '2.0', id: m.id, result: setModeRes.result });
      else send({ jsonrpc: '2.0', id: m.id, result: {} });
      return;
    }
    if (m.method === 'session/prompt') {
      const outs = [];
      for (const f of f03) {
        if (f.method === 'session/update') outs.push({ jsonrpc: '2.0', method: 'session/update', params: { ...f.params, sessionId: currentSid } });
      }
      let i = 0;
      const next = () => {
        if (i < outs.length) { send(outs[i++]); setTimeout(next, 2); }
        else if (promptRes?.result) send({ jsonrpc: '2.0', id: m.id, result: promptRes.result });
        else send({ jsonrpc: '2.0', id: m.id, result: { stopReason: 'end_turn' } });
      };
      next();
      return;
    }
    if (m.method === 'session/close') {
      if (meta.findings?.closeSupported) send({ jsonrpc: '2.0', id: m.id, result: {} });
      else send({ jsonrpc: '2.0', id: m.id, error: { code: -32601, message: 'Method not found' } });
      return;
    }
    send({ jsonrpc: '2.0', id: m.id, result: {} });
  }
});
process.stdin.on('end', () => process.exit(0));
`;

describe('AcpV1Driver capability-gated requests and initialize negotiation', () => {
  it('sends protocolVersion=1, clientCapabilities by hostTools mode, subagents {}, and omits unadvertised systemPrompt/additionalDirectories/configOptions', async () => {
    const sb = makeSandbox({ advertise: { systemPrompt: false, additionalDirectories: false, options: false, resume: true, close: true } });
    const driver = makeDriver(sb, { hostTools: false });
    const handle = await driver.open({
      cwd: sb.cwd,
      model: 'm2',
      systemPromptAppend: 'TRUSTED_SYSTEM_APPEND_MUST_BE_GATED',
      additionalDirectories: [path.join(sb.cwd, 'extra')],
      configOptions: { custom_flag: 'abc' },
    }, { principalId: 'test' });

    const log = readLog(sb.logFile);
    const initParams = findSentParams(log, 'initialize')!;
    expect(initParams.protocolVersion).toBe(1);
    const cc = initParams.clientCapabilities as Record<string, unknown>;
    expect(cc.fs).toEqual({ readTextFile: false, writeTextFile: false });
    expect(cc.terminal).toBe(false);
    expect(cc.subagents).toEqual({});

    const newParams = findSentParams(log, 'session/new')!;
    expect('systemPrompt' in newParams).toBe(false);
    expect('additionalDirectories' in newParams).toBe(false);
    expect('configOptions' in newParams).toBe(false);
    // Unadvertised initial configOptions omitted, applied post-new via set_config_option instead
    expect(newParams.mcpServers).toEqual([]);
    const setCfgRows = log.filter((r) => r.method === 'session/set_config_option');
    expect(setCfgRows.length).toBeGreaterThan(0);

    await handle.close({});
    const sid = handle.nativeRef.sessionId!;
    void sid;
  });

  it('sends systemPrompt, additionalDirectories, initial configOptions when advertised, and re-sends full additionalDirectories on load & resume', async () => {
    // Resume path (advertised resume)
    const sb = makeSandbox({ advertise: { systemPrompt: true, additionalDirectories: true, options: true, resume: true, close: true } });
    const driver = makeDriver(sb, { hostTools: true });
    const handle = await driver.open({
      cwd: sb.cwd,
      resumeSessionId: 'native_resume_123',
      systemPromptAppend: 'APPEND_ONLY_TRUSTED',
      additionalDirectories: [],
    }, { principalId: 'test' });

    const log = readLog(sb.logFile);
    const initCc = findSentParams(log, 'initialize')!.clientCapabilities as Record<string, unknown>;
    expect(initCc.fs).toEqual({ readTextFile: true, writeTextFile: true });
    expect(initCc.terminal).toBe(true);
    expect(initCc.subagents).toEqual({});

    const resParams = findSentParams(log, 'session/resume')!;
    expect(resParams.sessionId).toBe('native_resume_123');
    expect('additionalDirectories' in resParams).toBe(true);
    expect(resParams.additionalDirectories).toEqual([]);
    expect(resParams.systemPrompt).toMatchObject({ mode: 'append' });
    expect(handle.nativeRef.sessionId).toBe('native_resume_123'); // fake omits sessionId on resume unless set -> fallback works
    await handle.close({});
    expect(readLog(sb.logFile).some((r) => r.method === 'session/close')).toBe(true);

    // Load path: advertised additionalDirectories re-sent even when empty
    const sb2 = makeSandbox({ advertise: { additionalDirectories: true, loadSession: true, resume: false } });
    const d2 = makeDriver(sb2);
    const h2 = await d2.open({ cwd: sb2.cwd, resumeSessionId: 'load_target_9', additionalDirectories: [sb2.cwd] }, { principalId: 'test' });
    const log2 = readLog(sb2.logFile);
    const loadParams = findSentParams(log2, 'session/load')!;
    expect(loadParams.sessionId).toBe('load_target_9');
    expect(loadParams.additionalDirectories).toEqual([sb2.cwd]);
    // Buffered replay notifications during load must appear in history with strictly increasing nativeSeq
    const hist: RuntimeEvent[] = [];
    for await (const ev of h2.subscribe()) {
      hist.push(ev);
      if (hist.length > 50) break;
      // hub returns queued replay + runtime_ready then blocks; stop once we have seen tool_started from replay & runtime_ready
      if (hist.some((e) => e.type === 'tool_started') && hist.some((e) => e.type === 'runtime_ready')) break;
    }
    const seqs = hist.map((e) => e.nativeSeq);
    expect([...seqs].sort((a, b) => a - b)).toEqual(seqs);
    expect(new Set(seqs).size).toBe(seqs.length);
    expect(hist.some((e) => e.type === 'tool_started' && (e as unknown as { toolCallId: string }).toolCallId === 'replay_tc_1')).toBe(true);
    await h2.close({});

    // Pure builder unit checks (no process needed)
    const reqNoCap = buildSessionSetupRequest({
      method: 'session/load', cwd: '/tmp', sessionId: 's1', mcpServers: [], additionalDirectories: ['/a'],
      systemPromptAppend: 'sys', initialConfigOptions: [{ configId: 'model', value: 'x' }],
      agentCapabilities: { sessionCapabilities: {} },
    }) as Record<string, unknown>;
    expect('additionalDirectories' in reqNoCap).toBe(false);
    expect('systemPrompt' in reqNoCap).toBe(false);
    expect('configOptions' in reqNoCap).toBe(false);

    const ccFalse = buildInitializeClientCapabilities({ hostToolsEnabled: false });
    expect(ccFalse.subagents).toEqual({});
    expect(ccFalse.elicitation).toBeUndefined();
  });

  it('legacy-only agents (no configOptions, modes/models only) use isolated legacy set_mode / set_model', async () => {
    const sb = makeSandbox({ legacyOnly: true, advertise: { legacyModels: true, includeLegacyModes: true } });
    const driver = makeDriver(sb);
    const h = await driver.open({ cwd: sb.cwd }, { principalId: 'test' });
    const st = await h.configure({ mode: 'plan' });
    expect(st.mode).toBe('plan');
    const st2 = await h.configure({ model: 'm2' });
    expect(st2.model).toBe('m2');
    const log = readLog(sb.logFile);
    expect(log.some((r) => r.method === 'session/set_mode' && (r.params as Record<string, unknown>).modeId === 'plan')).toBe(true);
    expect(log.some((r) => r.method === 'session/set_model' && (r.params as Record<string, unknown>).modelId === 'm2')).toBe(true);
    await h.close({});
  });

  it('filters HTTP MCP servers by advertised mcpCapabilities.http and formats stdio env array', () => {
    const r = buildAcpMcpServers([
      { name: 'stdio_a', command: '/bin/node', args: ['s.js'], env: { B: '2', A: '1' } },
      { name: 'http_b', url: 'http://127.0.0.1:9999/mcp', type: 'http' },
      { name: 'stdio_a', command: '/bin/dup' },
    ], { mcpCapabilities: { http: false } });
    expect(r.servers).toHaveLength(1);
    expect(r.servers[0]).toEqual({ name: 'stdio_a', command: '/bin/node', args: ['s.js'], env: [{ name: 'A', value: '1' }, { name: 'B', value: '2' }] });
    expect(r.omitted.map((o) => o.reason)).toEqual(expect.arrayContaining(['mcp_http_not_advertised', 'duplicate_name']));

    const r2 = buildAcpMcpServers([{ name: 'http_b', url: 'http://127.0.0.1:9999/mcp', type: 'http' }], { mcpCapabilities: { http: true } });
    expect(r2.servers[0]).toMatchObject({ type: 'http', url: 'http://127.0.0.1:9999/mcp' });
  });
});

describe('AcpV1Driver configure serialization, prompt/interrupt/close lifecycle', () => {
  it('serializes concurrent configure calls and waits for set_config_option response confirmation', async () => {
    const sb = makeSandbox({ setConfigDelayMs: 40 });
    const driver = makeDriver(sb);
    const h = await driver.open({ cwd: sb.cwd }, { principalId: 'test' });
    const [, s2] = await Promise.all([
      h.configure({ model: 'm2' }),
      h.configure({ mode: 'plan' }),
    ]);
    expect(s2.model).toBe('m2');
    expect(s2.mode).toBe('plan');
    expect(h.configStateSnapshot.model).toBe('m2');
    expect(h.configStateSnapshot.mode).toBe('plan');
    const logAfterCfg = readLog(sb.logFile);
    const rows = logAfterCfg.filter((r) => r.method === 'session/set_config_option' && r.dir === 'in');
    const ids = new Set(rows.map((r) => r.id));
    const reqCount = rows.length;
    const resCount = logAfterCfg.filter((r) => r.dir === 'in' && 'responseId' in r && ids.has(r.responseId as never)).length + logAfterCfg.filter((r) => r.dir === 'out' && ids.has(r.id as never)).length;
    expect(reqCount).toBe(2);
    expect(resCount).toBe(2);
    await h.close({});
  });

  it('resume model failure falls back to available model without failing open', async () => {
    const sb = makeSandbox({ badModelValues: ['nonexistent-model'] });
    const driver = makeDriver(sb);
    const h = await driver.open({ cwd: sb.cwd, resumeSessionId: 'sess_exist_1', model: 'nonexistent-model' }, { principalId: 'test' });
    expect(h.configStateSnapshot.model).not.toBe('nonexistent-model');
    expect(h.configStateSnapshot.model).toBeTruthy();
    await h.close({});
  });

  it('send -> turn_started -> message_completed -> session_settled, interrupt idempotent and settles, close terminates subscriptions', async () => {
    const sb = makeSandbox({});
    const driver = makeDriver(sb);
    const h = await driver.open({ cwd: sb.cwd }, { principalId: 'test' });
    const c = collectBackground(h);

    const ack = await h.send({ text: 'hello world' }, new AbortController().signal);
    expect(ack.localPromptId).toBeTruthy();
    const deadline = Date.now() + 3_000;
    while (Date.now() < deadline && !c.events.some((e) => e.type === 'session_settled')) await sleep(10);
    const types = c.events.map((e) => e.type);
    expect(types).toContain('turn_started');
    expect(types).toContain('message_completed');
    expect(types.indexOf('turn_started')).toBeLessThan(types.indexOf('message_completed'));
    expect(types.indexOf('message_completed')).toBeLessThan(types.lastIndexOf('session_settled'));

    // Interrupt active turn
    const firstSettledCount = c.events.filter((e) => e.type === 'session_settled').length;
    await h.send({ text: 'long running prompt for interrupt' }, new AbortController().signal);
    await sleep(40);
    await Promise.all([h.interrupt('a'), h.interrupt('b')]);
    await sleep(20);
    expect(c.events.filter((e) => e.type === 'session_settled').length).toBeGreaterThan(firstSettledCount);
    // Interrupt while idle resolves fast and does not emit extra session_settled
    const settledBeforeIdleInterrupt = c.events.filter((e) => e.type === 'session_settled').length;
    await h.interrupt('idle repeat');
    expect(c.events.filter((e) => e.type === 'session_settled').length).toBe(settledBeforeIdleInterrupt);

    // Next prompt allowed after interrupt settled
    await h.send({ text: 'after interrupt' }, new AbortController().signal);
    await sleep(80);

    const it = h.subscribe()[Symbol.asyncIterator]();
    await Promise.all([h.close({}), h.close({})]);
    await h.close({});
    let gotDone = false;
    for (let i = 0; i < 50; i++) {
      const r = await it.next();
      if (r.done) { gotDone = true; break; }
    }
    expect(gotDone).toBe(true);
    const pid = Number(fs.readFileSync(sb.pidFile, 'utf8'));
    expect(isPidAlive(pid)).toBe(false);
    await c.finished.catch(() => {});
  });

  it('maps steer via capabilities and _session/steering promptRequired to prompt_required', async () => {
    const sbNoSteer = makeSandbox({ advertise: { steering: false } });
    const d1 = makeDriver(sbNoSteer);
    const h1 = await d1.open({ cwd: sbNoSteer.cwd }, { principalId: 'test' });
    expect(h1.capabilities.activeSteering).toBe('none');
    expect(await h1.steer({ text: 'hi' }, new AbortController().signal)).toEqual({ kind: 'unsupported' });
    await h1.close({});

    const sbSteer = makeSandbox({ advertise: { steering: true } });
    const d2 = makeDriver(sbSteer);
    const h2 = await d2.open({ cwd: sbSteer.cwd }, { principalId: 'test' });
    expect(h2.capabilities.activeSteering).toBe('extension_prompt');
    const ack = await h2.steer({ text: 'idle steer' }, new AbortController().signal);
    expect(ack.kind).toBe('prompt_required');
    await h2.close({});
  });

  it('auto permission handler selects exact optionId by allow_once kind (not fabricating optionId)', async () => {
    const sb = makeSandbox({ triggerPermission: true });
    const driver = makeDriver(sb);
    const h = await driver.open({ cwd: sb.cwd }, { principalId: 'test' });
    const c = collectBackground(h);
    await h.send({ text: 'run permission tool' }, new AbortController().signal);
    await sleep(150);
    const log = readLog(sb.logFile);
    const permRes = log.filter((r) => r.dir === 'in' && 'responseId' in r && typeof r.responseId === 'string' && r.responseId.startsWith('perm_'));
    expect(permRes.length).toBe(1);
    expect((permRes[0] as Record<string, unknown>).result).toEqual({ outcome: { outcome: 'selected', optionId: 'approved' } });
    expect(c.events.some((e) => e.type === 'permission_requested')).toBe(true);
    expect(c.events.some((e) => e.type === 'request_resolved')).toBe(true);
    await h.close({});
    await c.finished.catch(() => {});
  });
});

describe('AcpV1Driver process crash handling and child process reclamation', () => {
  it('rejects open when agent exits mid session/new, rejects pending promises, and reaps child process', async () => {
    const sb = makeSandbox({ crashOnMethod: 'session/new' });
    const driver = makeDriver(sb);
    await expect(driver.open({ cwd: sb.cwd }, { principalId: 'test' })).rejects.toThrow();
    const pid = Number(fs.readFileSync(sb.pidFile, 'utf8'));
    expect(isPidAlive(pid)).toBe(false);
  });

  it('rejects open when process exits mid initialize and never spawns orphan', async () => {
    const sb = makeSandbox({ crashOnMethod: 'initialize' });
    const driver = makeDriver(sb);
    await expect(driver.open({ cwd: sb.cwd }, { principalId: 'test' })).rejects.toBeInstanceOf(Error);
    const pid = Number(fs.readFileSync(sb.pidFile, 'utf8'));
    expect(isPidAlive(pid)).toBe(false);
  });

  it('emits runtime_exited and settles active turn on mid-turn crash without hanging subscribers', async () => {
    const sb = makeSandbox({ crashOnPromptText: 'CRASH_NOW_TOKEN' });
    const driver = makeDriver(sb);
    const h = await driver.open({ cwd: sb.cwd }, { principalId: 'test' });
    const c = collectBackground(h);
    await h.send({ text: 'CRASH_NOW_TOKEN' }, new AbortController().signal);
    await c.finished; // stream must terminate cleanly via hub.close()
    expect(c.events.some((e) => e.type === 'runtime_exited')).toBe(true);
    await expect(h.send({ text: 'after crash' }, new AbortController().signal)).rejects.toBeInstanceOf(AcpRuntimeError);
    const pid = Number(fs.readFileSync(sb.pidFile, 'utf8'));
    const deadline = Date.now() + 1_500;
    while (Date.now() < deadline && isPidAlive(pid)) await sleep(15);
    expect(isPidAlive(pid)).toBe(false);
  });
});

describe('AcpV1Driver against real recorded ACP v1 fixtures (fixture replay open -> configure -> close)', () => {
  for (const slug of ['omp-acp', 'claude-code-acp', 'codex-acp']) {
    it(`replays recorded fixtures for ${slug}: open, capabilities derived, configure, close without process leak`, async () => {
      const fixtureDir = path.join(FIXTURES_BASE, slug);
      expect(fs.existsSync(path.join(fixtureDir, 'meta.json'))).toBe(true);
      const sbDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-acp-fixreplay-'));
      dirsToClean.push(sbDir);
      const logFile = path.join(sbDir, 'log.jsonl');
      const pidFile = path.join(sbDir, 'pid');
      const cfg = JSON.stringify({ fixtureDir, logFile, pidFile });
      const fixtureServerPath = path.join(sbDir, 'replay-server.mjs');
      fs.writeFileSync(fixtureServerPath, FIXTURE_REPLAY_SERVER, { mode: 0o700 });

      const meta = JSON.parse(fs.readFileSync(path.join(fixtureDir, 'meta.json'), 'utf8'));
      const driver = new AcpV1Driver({
        program: process.execPath,
        args: [fixtureServerPath],
        env: { FAKE_CONFIG: cfg, HOME: sbDir },
        autoApprovePermissions: true,
        closeGraceMs: 600,
      });

      const h = await driver.open({ cwd: sbDir, resumeSessionId: slug === 'claude-code-acp' ? undefined : undefined }, { principalId: 'replay-test' });
      expect(h.capabilities.activeSteering).toBe(meta.agentCapabilities && meta.initializeMeta?.steering?.supported === true ? 'extension_prompt' : 'none');
      expect(h.capabilities.systemPromptAppend).toBe(meta.capabilities?.sessionCapabilities?.systemPrompt != null);
      expect(h.nativeRef.sessionId).toBeTruthy();

      // configure model using option value available in fixture configOptions (or model category option)
      const modelOpt = h.configOptionsSnapshot.find((o) => o.category === 'model' || o.id === 'model');
      if (modelOpt && modelOpt.type === 'select') {
        const optsArr = modelOpt.options as unknown as Array<{ value: string }>;
        const targetVal = optsArr[0]?.value;
        if (targetVal && modelOpt.currentValue !== targetVal) {
          await h.configure({ model: targetVal });
        }
      }
      const modeOpt = h.configOptionsSnapshot.find((o) => o.category === 'mode');
      if (!modeOpt && h.capabilities.modes) {
        // Claude legacy modes present -> configure mode uses session/set_mode
        const cur = h.configStateSnapshot.mode;
        if (cur !== 'plan') {
          try { await h.configure({ mode: 'plan' }); } catch { /* mode availability varies */ }
        }
      }

      await Promise.all([h.close({}), h.close({})]);
      const pid = Number(fs.readFileSync(pidFile, 'utf8'));
      expect(isPidAlive(pid)).toBe(false);

      const log = readLog(logFile);
      const closeSent = log.some((r) => r.method === 'session/close');
      expect(closeSent).toBe(Boolean(meta.capabilities?.sessionCapabilities?.close != null));
    }, 20_000);
  }

  it('passive probe returns DriverHealth via --version and does not create ACP session', async () => {
    const driver = new AcpV1Driver({ program: process.execPath, args: ['/nonexistent-script.js'] });
    const health = await driver.probe({ id: 'p1', driverKind: 'acp-v1', program: process.execPath });
    expect(health.ok).toBe(true);
    expect(health.status).toBe('healthy');
    expect(health.version).toContain(process.version);
  });
});
