import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import type { AcpSessionControlPort } from '../src/session.js';
import { AcpV1Driver } from '../src/driver.js';
import '../src/event-map.js'; // registers event-map, steering and turn-tracker extensions
import { isSteeringAdvertised, steerViaAcpExtension } from '../src/steering.js';
import { TurnTracker } from '../src/turn-tracker.js';
import type { SteerAck } from '@wb/contracts/agent';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';

let sharedDir = '';
let fakeScript = '';
const cleanDirs: string[] = [];

beforeAll(() => {
  sharedDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-steer-shared-'));
  fakeScript = path.join(sharedDir, 'fake-steer-server.mjs');
  fs.writeFileSync(fakeScript, FAKE_STEER_SERVER, { mode: 0o700 });
});

afterEach(() => {
  while (cleanDirs.length) {
    try { fs.rmSync(cleanDirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function makeSandbox(fakeCfg: Record<string, unknown>) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-steer-sb-'));
  cleanDirs.push(dir);
  const logFile = path.join(dir, 'wire.jsonl');
  return { dir, logFile, configJson: JSON.stringify({ ...fakeCfg, logFile }) };
}

async function openWithFake(fakeCfg: Record<string, unknown>, driverOpts: ConstructorParameters<typeof AcpV1Driver>[0] = {}) {
  const sb = makeSandbox(fakeCfg);
  const driver = new AcpV1Driver({
    program: process.execPath,
    args: [fakeScript],
    env: { FAKE_CFG: sb.configJson, HOME: sb.dir },
    closeGraceMs: 500,
    ...driverOpts,
  });
  const handle = await driver.open({ cwd: sb.dir }, { principalId: 'test' });
  return { handle, logFile: sb.logFile, sb };
}

function readLog(fp: string): Array<Record<string, unknown>> {
  if (!fs.existsSync(fp)) return [];
  return fs.readFileSync(fp, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
}

describe('ACP _session/steering capability gating and outcome mapping', () => {
  it('only advertises steering when initialize._meta.steering.supported === true; never sends _session/steering otherwise', async () => {
    expect(isSteeringAdvertised({ _meta: { steering: { supported: true } } })).toBe(true);
    expect(isSteeringAdvertised({ _meta: { steering: { supported: false } } })).toBe(false);
    expect(isSteeringAdvertised({})).toBe(false);
    expect(isSteeringAdvertised(null)).toBe(false);

    const { handle, logFile } = await openWithFake({ steerSupported: false, steerOutcome: 'injected' });
    expect(handle.capabilities.activeSteering).toBe('none');
    const ack = await handle.steer({ text: 'must not go on wire' }, new AbortController().signal);
    expect(ack).toEqual({ kind: 'unsupported' });
    await handle.close({});
    expect(readLog(logFile).filter((r) => r.method === '_session/steering')).toHaveLength(0);
  });

  it('maps injected / startedNewTurn to injected, promptRequired to prompt_required WITHOUT resending prompt text', async () => {
    const textToSteer = 'STEER_TEXT_NO_RESEND_12345';
    for (const [outcome, expectedKind] of [
      ['injected', 'injected'],
      ['startedNewTurn', 'injected'],
      ['promptRequired', 'prompt_required'],
      ['failed', 'prompt_required'],
      ['method_not_found', 'prompt_required'],
    ] as const) {
      const { handle, logFile } = await openWithFake({ steerSupported: true, steerOutcome: outcome });
      expect(handle.capabilities.activeSteering).toBe('extension_prompt');
      const ack = await handle.steer({ text: textToSteer }, new AbortController().signal);
      expect(ack.kind).toBe(expectedKind);

      const rows = readLog(logFile);
      const steerReqs = rows.filter((r) => r.method === '_session/steering');
      const promptReqs = rows.filter((r) => r.method === 'session/prompt');
      expect(steerReqs.length).toBe(1);
      expect(promptReqs.length).toBe(0); // never resent text as a new prompt
      const sentParams = steerReqs[0]!.params as Record<string, unknown>;
      expect((sentParams._meta as Record<string, unknown>).steering).toMatchObject({ idleBehavior: 'promptRequired' });
      expect(JSON.stringify(sentParams.prompt)).toContain(textToSteer);
      await handle.close({});
    }
  });

  it('parses real recorded omp-acp _session/steering fixture outcomes correctly', async () => {
    const fixturePath = path.resolve(process.cwd(), 'packages/testkit/fixtures/acp-v1/omp-acp/07-fork-steering-close-subagent.jsonl');
    const lines = fs.readFileSync(fixturePath, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const recordedResults: Array<{ outcome: string; queue?: string }> = [];
    for (const r of lines) {
      const f = r.frame;
      if (f && f.result && typeof f.result.outcome === 'string') recordedResults.push(f.result);
    }
    expect(recordedResults.length).toBeGreaterThan(0);
    expect(recordedResults.some((r) => r.outcome === 'promptRequired')).toBe(true);
    expect(recordedResults.some((r) => r.outcome === 'injected')).toBe(true);

    const { handle, logFile } = await openWithFake({ steerSupported: true, steerResultQueue: recordedResults });
    for (const expected of recordedResults) {
      const ack: SteerAck = await handle.steer({ text: 'fixture steering replay' }, new AbortController().signal);
      if (expected.outcome === 'injected') expect(ack).toEqual({ kind: 'injected' });
      else expect(ack.kind).toBe('prompt_required');
    }
    expect(readLog(logFile).filter((r) => r.method === 'session/prompt')).toHaveLength(0);
    await handle.close({});
  });

  it('steerViaAcpExtension pure function never calls session/prompt and passes exact promptRequired meta', async () => {
    const calls: Array<{ method: string; params: unknown }> = [];
    const ctrl: AcpSessionControlPort = {
      nativeSessionId: 's1',
      bindingId: 'b1',
      capabilities: { activeSteering: 'extension_prompt' } as AcpSessionControlPort['capabilities'],
      request: async (method, params) => {
        calls.push({ method, params });
        return { outcome: 'promptRequired', queue: 'steering' };
      },
      notify: async () => {},
      isTurnActive: () => true,
      holdSettle: () => {},
      releaseSettle: () => {},
      markChildSession: () => {},
      unmarkChildSession: () => {},
      isChildSession: () => false,
    };
    const ack = await steerViaAcpExtension({ text: 'pure unit steer' }, new AbortController().signal, ctrl);
    expect(ack.kind).toBe('prompt_required');
    expect(calls).toHaveLength(1);
    expect(calls[0]!.method).toBe('_session/steering');
  });
});

describe('TurnTracker logical idle rules', () => {
  it('holds logical idle for active children, unknown children grace, unclosed terminals and pending permissions', async () => {
    let clock = 1_000;
    const t = new TurnTracker({ unknownChildTimeoutMs: 100, now: () => clock });
    const releases: string[] = [];
    let turnActive = true;
    const mockCtrl = {
      isTurnActive: () => turnActive,
      releaseSettle: (k: string) => releases.push(k),
      holdSettle: () => {},
    } as unknown as AcpSessionControlPort;

    turnActive = true;
    expect(t.isLogicalIdle(mockCtrl)).toBe(false);

    // Parent prompt settled via session turn tracker (isTurnActive false)
    turnActive = false;
    t.notePromptSettled(mockCtrl);
    expect(t.isLogicalIdle(mockCtrl)).toBe(true);

    // Running child blocks idle
    t.upsertChildState('c1', 'running');
    expect(t.isLogicalIdle(mockCtrl)).toBe(false);
    t.upsertChildState('c1', 'idle');
    expect(t.isLogicalIdle(mockCtrl)).toBe(true);

    // requires_action child blocks idle
    t.upsertChildState('c2', 'requires_action');
    expect(t.isLogicalIdle(mockCtrl)).toBe(false);
    t.upsertChildState('c2', 'idle');

    // Unknown child conservatively blocks idle within grace window then releases
    t.upsertChildState('c3', 'unknown');
    expect(t.isLogicalIdle(mockCtrl)).toBe(false);
    clock += 120;
    expect(t.isLogicalIdle(mockCtrl)).toBe(true);

    // Pending terminal & pending permission block idle
    t.noteTerminalStarted('term1');
    expect(t.isLogicalIdle(mockCtrl)).toBe(false);
    t.noteTerminalEnded('term1');
    t.notePermissionRequested('perm1');
    expect(t.isLogicalIdle(mockCtrl)).toBe(false);
    t.notePermissionResolved('perm1');
    expect(t.isLogicalIdle(mockCtrl)).toBe(true);

    // Real timer releases settle hold after unknown grace expires with no further updates
    let releasedByTimer = 0;
    const t2 = new TurnTracker({ unknownChildTimeoutMs: 50, now: () => Date.now() });
    const ctrl2 = {
      isTurnActive: () => false,
      releaseSettle: () => { releasedByTimer += 1; },
      holdSettle: () => {},
    } as unknown as AcpSessionControlPort;
    t2.notePromptSettled(ctrl2);
    t2.upsertChildState('cu', 'unknown');
    expect(t2.isLogicalIdle(ctrl2)).toBe(false);
    t2.applyHoldOrRelease(ctrl2); // sets lastCtrl
    const tEnd = Date.now() + 2_000;
    while (Date.now() < tEnd && releasedByTimer === 0) await sleep(10);
    expect(releasedByTimer).toBeGreaterThan(0);
  });

  it('end-to-end on real AcpSessionHandle: session_settled held while child running and released once child idle', async () => {
    const { handle } = await openWithFake({ steerSupported: false, childLifecyclePrompt: true, childFinishDelayMs: 180 });
    await handle.send({ text: 'parent turn spawning child_hold_1' }, new AbortController().signal);
    const events: RuntimeEvent[] = [];
    void (async () => {
      for await (const ev of handle.subscribe()) events.push(ev);
    })().catch(() => {});
    const start = Date.now();
    while (Date.now() - start < 4_000 && !events.some((e) => e.type === 'session_settled')) {
      await sleep(10);
    }

    const turnCompleted = events.find((e) => e.type === 'turn_completed');
    const settled = events.find((e) => e.type === 'session_settled');
    const childIdle = events.find((e) => e.type === 'subagent_state_changed' && (e as unknown as { childSessionId: string; state: string }).childSessionId === 'child_hold_1' && (e as unknown as { state: string }).state === 'idle');
    expect(turnCompleted).toBeDefined();
    expect(childIdle).toBeDefined();
    expect(settled).toBeDefined();
    // session_settled must come AFTER child became idle and after a real delay (not immediately on parent prompt response)
    expect(childIdle!.nativeSeq).toBeLessThan(settled!.nativeSeq);
    expect(settled!.occurredAt - turnCompleted!.occurredAt).toBeGreaterThanOrEqual(80);
    expect(events.filter((e) => e.type === 'subagent_announced').map((e) => (e as unknown as { childSessionId: string }).childSessionId)[0]).toBe('child_hold_1');
    await handle.close({});
  });
});

const FAKE_STEER_SERVER = `
import fs from 'node:fs';
import readline from 'node:readline';
const cfg = JSON.parse(process.env.FAKE_CFG || '{}');
const logFile = cfg.logFile;
let promptN = 0;
const rl = readline.createInterface({ input: process.stdin });

function log(o) { try { fs.appendFileSync(logFile, JSON.stringify(o) + '\\n'); } catch {} }
function send(o) { process.stdout.write(JSON.stringify(o) + '\\n'); }
function notif(update) { send({ jsonrpc: '2.0', method: 'session/update', params: { sessionId: 's_steer', update } }); }

rl.on('line', (line) => {
  if (!line.trim()) return;
  const m = JSON.parse(line);
  if (m.method === 'session/cancel') {
    try { fs.appendFileSync(logFile, JSON.stringify({ method: 'session/cancel', params: m.params }) + '\\n'); } catch {}
    return;
  }
  if (!m.method || m.id === undefined) return;
  log({ method: m.method, params: m.params });

  if (m.method === 'initialize') {
    const res = { protocolVersion: 1, agentInfo: { name: 'fake-steer', version: '1' }, agentCapabilities: { loadSession: true, sessionCapabilities: {} } };
    if (cfg.steerSupported) res._meta = { steering: { supported: true } };
    send({ jsonrpc: '2.0', id: m.id, result: res });
    return;
  }
  if (m.method === 'session/new') {
    send({ jsonrpc: '2.0', id: m.id, result: { sessionId: 's_steer' } });
    return;
  }
  if (m.method === 'session/set_config_option') {
    send({ jsonrpc: '2.0', id: m.id, result: { configOptions: [] } });
    return;
  }
  if (m.method === '_session/steering') {
    if (Array.isArray(cfg.steerResultQueue) && cfg.steerResultQueue.length > 0) {
      const r = cfg.steerResultQueue.shift();
      send({ jsonrpc: '2.0', id: m.id, result: r });
      return;
    }
    if (cfg.steerOutcome === 'method_not_found') {
      send({ jsonrpc: '2.0', id: m.id, error: { code: -32601, message: 'Method not found' } });
      return;
    }
    send({ jsonrpc: '2.0', id: m.id, result: { outcome: cfg.steerOutcome || 'promptRequired', queue: 'steering', reason: 'steer_rejected' } });
    return;
  }
  if (m.method === 'session/prompt') {
    promptN++;
    if (cfg.childLifecyclePrompt) {
      notif({ sessionUpdate: 'subagent_update', sessionId: 'child_hold_1', state: { state: 'running' } });
      send({ jsonrpc: '2.0', id: m.id, result: { stopReason: 'end_turn' } });
      setTimeout(() => {
        notif({ sessionUpdate: 'subagent_update', sessionId: 'child_hold_1', state: { state: 'idle', stopReason: 'end_turn' } });
      }, cfg.childFinishDelayMs || 180);
      return;
    }
    setTimeout(() => send({ jsonrpc: '2.0', id: m.id, result: { stopReason: 'end_turn' } }), 15);
    return;
  }
  if (m.method === 'session/close') {
    send({ jsonrpc: '2.0', id: m.id, result: {} });
    return;
  }
  send({ jsonrpc: '2.0', id: m.id, result: {} });
});
process.stdin.on('end', () => process.exit(0));
`;
