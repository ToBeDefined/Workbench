import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import { AcpV1Driver } from '../src/driver.js';
import { AcpChildSessionForbiddenError } from '../src/errors.js';
import {
  AcpSessionHandle,
  registerAcpSessionExtension,
  unregisterAcpSessionExtension,
  type AcpSessionControlPort,
  type AcpSessionRuntimeContext,
  type RuntimeEventDraft,
} from '../src/session.js';
import '../src/event-map.js'; // installs integrated event-map, steering, turn-tracker extensions
import { mapSessionUpdateToEvents, extractRootCostAmount } from '../src/event-map.js';
import {
  SubagentTable,
  getSubagentTableForBinding,
  clearSubagentTables,
  assertNoChildSessionRpc,
  markHandleAsChildOnly,
} from '../src/subagents.js';
import { TurnTracker, clearTurnTrackers } from '../src/turn-tracker.js';
import type { SessionUpdate } from '@agentclientprotocol/sdk';

let fakeScript = '';
let sharedDir = '';
const cleanDirs: string[] = [];
const cleanHandles: AcpSessionHandle[] = [];

beforeAll(() => {
  sharedDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-acp03-shared-'));
  fakeScript = path.join(sharedDir, 'fake-acp-sub.mjs');
  fs.writeFileSync(fakeScript, FAKE_SERVER, { mode: 0o700 });
});

afterEach(async () => {
  while (cleanHandles.length) {
    try { await cleanHandles.pop()!.close({}); } catch {}
  }
  unregisterAcpSessionExtension('test-ctrl-capture');
  clearSubagentTables();
  clearTurnTrackers();
  while (cleanDirs.length) {
    try { fs.rmSync(cleanDirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function makeHandle(opts: { logFile?: string; extraEnv?: Record<string, string> } = {}): Promise<{ handle: AcpSessionHandle; logFile: string; dir: string }> {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-acp03-h-'));
  cleanDirs.push(dir);
  const logFile = opts.logFile ?? path.join(dir, 'wire.jsonl');
  const driver = new AcpV1Driver({
    program: process.execPath,
    args: [fakeScript],
    env: { FAKE_LOG: logFile, HOME: dir, ...opts.extraEnv },
    closeGraceMs: 500,
  });
  const handle = (await driver.open({ cwd: dir }, { principalId: 'test' })) as AcpSessionHandle;
  cleanHandles.push(handle);
  return { handle, logFile, dir };
}

function readWire(logFile: string): Array<Record<string, unknown>> {
  if (!fs.existsSync(logFile)) return [];
  return fs.readFileSync(logFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
}

function ctxFor(nativeSessionId: string, bindingId: string, sink: RuntimeEventDraft[], isReplaying = false): AcpSessionRuntimeContext {
  return {
    nativeSessionId,
    bindingId,
    isReplaying,
    pipelineState: {},
    configOptions: [],
    emit: (d) => sink.push(d),
  };
}

describe('SessionUpdate full branch mapping', () => {
  it('maps tool/plan/compaction/notice/session_info/session_message and delegates stateful branches', () => {
    const table = new SubagentTable({ rootSessionId: 'root_1' });
    const tracker = new TurnTracker();
    const sink: RuntimeEventDraft[] = [];
    const sctx = ctxFor('root_1', 'b_map', sink);
    const deps = { table, tracker };

    // Stateful branches delegate to session.ts built-in mapper via null
    for (const k of ['agent_message_chunk', 'agent_thought_chunk', 'user_message_chunk', 'config_option_update', 'current_mode_update']) {
      expect(mapSessionUpdateToEvents({ sessionUpdate: k } as unknown as SessionUpdate, sctx, deps)).toBeNull();
    }

    const toolStart = mapSessionUpdateToEvents({ sessionUpdate: 'tool_call', toolCallId: 'tc_1', name: 'read', kind: 'read', rawInput: { p: 1 } } as unknown as SessionUpdate, sctx, deps);
    expect(toolStart?.[0]?.type).toBe('tool_started');

    const toolFail = mapSessionUpdateToEvents({ sessionUpdate: 'tool_call_update', toolCallId: 'tc_1', status: 'failed', content: [{ type: 'content', content: { type: 'text', text: 'boom' } }] } as unknown as SessionUpdate, sctx, deps);
    expect(toolFail?.[0]).toMatchObject({ type: 'tool_completed', isError: true });

    const plan = mapSessionUpdateToEvents({ sessionUpdate: 'plan', entries: [{ content: 'step 1' }] } as unknown as SessionUpdate, sctx, deps);
    expect(plan?.[0]?.type).toBe('plan_updated');

    const comp = mapSessionUpdateToEvents({ sessionUpdate: 'compaction', summary: 'compacted summary' } as unknown as SessionUpdate, sctx, deps);
    expect(comp?.[0]).toMatchObject({ type: 'context_compaction', summary: 'compacted summary' });

    const notice = mapSessionUpdateToEvents({ sessionUpdate: 'notice', message: 'watch out' } as unknown as SessionUpdate, sctx, deps);
    expect(notice?.[0]?.type).toBe('extension_notice');
    const info = mapSessionUpdateToEvents({ sessionUpdate: 'session_info_update', title: 'My Session' } as unknown as SessionUpdate, sctx, deps);
    expect(info?.[0]?.method).toBe('session/session_info_update');
  });
});

describe('SubagentTable announce-before-traffic, child state and reload live flags', () => {
  it('buffers unknown child traffic without emitting child events before subagent_announced, then flushes after announce', () => {
    const table = new SubagentTable({ rootSessionId: 'root_1' });
    const before = table.handleChildSessionTraffic('child_un', { sessionUpdate: 'tool_call', toolCallId: 't1', title: 'bash' });
    // No subagent_* canonical event allowed before announce
    expect(before.some((d) => d.type.startsWith('subagent_'))).toBe(false);
    expect(before.some((d) => d.type === 'extension_notice' && d.method === 'wb/subagent_unannounced_update_buffered')).toBe(true);
    expect(table.getBufferedUnannouncedCount('child_un')).toBe(1);

    table.handleChildSessionTraffic('child_un', { sessionUpdate: 'tool_progress', toolCallId: 't1' });
    expect(table.getBufferedUnannouncedCount('child_un')).toBe(2);

    const after = table.announceChild({ childSessionId: 'child_un', parentSessionId: 'root_1', state: 'running' });
    expect(after[0]?.type).toBe('subagent_announced');
    const idxAnn = after.findIndex((d) => d.type === 'subagent_announced');
    const idxFirstChildPayload = after.findIndex((d, i) => i > idxAnn && d.type === 'subagent_message');
    expect(idxFirstChildPayload).toBeGreaterThan(idxAnn);
    expect(table.getBufferedUnannouncedCount('child_un')).toBe(0);
  });

  it('state:idle with stopReason:error is never treated as successful completion', () => {
    const table = new SubagentTable({ rootSessionId: 'root_1' });
    table.announceChild({ childSessionId: 'c_err', parentSessionId: 'root_1', state: 'running' });
    const drafts = table.handleStandardSubagentUpdate({ sessionUpdate: 'subagent_update', sessionId: 'c_err', state: { state: 'idle', stopReason: 'error' } });
    const stateDraft = drafts.find((d) => d.type === 'subagent_state_changed');
    expect(stateDraft).toBeDefined();
    const stopMsg = drafts.find((d) => d.type === 'subagent_message' && (d.message as { kind?: string }).kind === 'subagent_turn_stopped');
    expect(stopMsg).toBeDefined();
    const msg = stopMsg!.message as { stopReason: string; isError: boolean; success: boolean };
    expect(msg.stopReason).toBe('error');
    expect(msg.isError).toBe(true);
    expect(msg.success).toBe(false);
    expect(table.get('c_err')?.stopReason).toBe('error');
    expect(JSON.stringify(drafts)).not.toContain('end_turn');
  });

  it('tracks live flag (replay historical vs post-response live) and resets child state on reload', () => {
    const table = new SubagentTable({ rootSessionId: 'root_1' });
    table.handleStandardSubagentUpdate({ sessionUpdate: 'subagent_update', type: 'spawned', childSessionId: 'c_live', state: 'running' }, true);
    expect(table.get('c_live')?.live).toBe(false); // replay -> live=false

    table.handleChildSessionTraffic('c_live', { sessionUpdate: 'tool_call', toolCallId: 'tc_x' }, false);
    expect(table.get('c_live')?.live).toBe(true);

    table.resetForReload();
    expect(table.get('c_live')?.live).toBe(false);
    expect(table.get('c_live')?.state).toBe('unknown');
    expect(table.isKnownChild('c_live')).toBe(true);
  });

  it('child tool diff/rawOutput payloads are byte-trimmed with explicit truncation and spilled when sink provided', () => {
    const spilled: string[] = [];
    const table = new SubagentTable({
      rootSessionId: 'root_1',
      maxRawOutputBytes: 512,
      maxPreviewChars: 120,
      spill: (text) => { spilled.push(text); return { artifactId: 'art_spill_123' }; },
    });
    table.announceChild({ childSessionId: 'c_tool', state: 'running' });
    const drafts = table.handleChildSessionTraffic('c_tool', {
      sessionUpdate: 'tool_call_update',
      toolCallId: 'tc_big',
      status: 'completed',
      rawOutput: { output: 'Z'.repeat(50_000) },
      content: [{ type: 'diff', path: '/src/a.ts', oldText: 'o'.repeat(500), newText: 'n'.repeat(500) }],
    });
    expect(spilled).toHaveLength(1);
    expect(spilled[0]).toContain('Z'.repeat(100));
    const msgDraft = drafts.find((d) => d.type === 'subagent_message');
    expect(msgDraft).toBeDefined();
    const m = msgDraft!.message as Record<string, unknown>;
    expect(m.rawOutputTruncated).toBe(true);
    expect(m.rawOutputArtifactId).toBe('art_spill_123');
    expect(typeof m.rawOutputSha256).toBe('string');
    expect((m.rawOutput as string).length).toBeLessThan(6_000);
    expect(JSON.stringify(drafts).length).toBeLessThan(10_000);
  });
});

describe('Child session write protection, cancel gating and root-only cost accounting', () => {
  it('rejects outbound session/prompt/load/resume/close/set_config to child locally with ZERO wire bytes emitted', async () => {
    let capturedCtrl: AcpSessionControlPort | null = null;
    registerAcpSessionExtension('test-ctrl-capture', {
      onSessionOpened: (_m, _r, ctrl) => { capturedCtrl = ctrl; },
    });
    const { handle, logFile } = await makeHandle();
    expect(capturedCtrl).not.toBeNull();

    const table = getSubagentTableForBinding(handle.bindingId, handle.nativeSessionId);
    table.announceChild({ childSessionId: 'child_ro_1', parentSessionId: handle.nativeSessionId, state: 'running' });
    expect(handle.childSessionIds.has('child_ro_1')).toBe(true);

    const methods = ['session/prompt', 'session/load', 'session/resume', 'session/close', 'session/set_config_option', 'session/set_mode'];
    for (const method of methods) {
      await expect(Promise.resolve().then(() => capturedCtrl!.request(method, { sessionId: 'child_ro_1' }))).rejects.toBeInstanceOf(AcpChildSessionForbiddenError);
    }
    // Also handle-level child guard via markAsChildSession on a separate child view handle
    const childView = await new AcpV1Driver({ program: process.execPath, args: [fakeScript], env: { FAKE_LOG: path.join(cleanDirs[cleanDirs.length - 1]!, 'child-handle.log'), HOME: cleanDirs[cleanDirs.length - 1]! } }).open({ cwd: cleanDirs[cleanDirs.length - 1]! }, { principalId: 't' }) as AcpSessionHandle;
    cleanHandles.push(childView);
    markHandleAsChildOnly(childView);
    await expect(childView.send({ text: 'child direct prompt' }, new AbortController().signal)).rejects.toBeInstanceOf(AcpChildSessionForbiddenError);

    await sleep(60);
    const rootLog = readWire(logFile);
    const childLog = readWire(path.join(cleanDirs[cleanDirs.length - 1]!, 'child-handle.log'));
    expect(rootLog.filter((r) => r.method === 'session/prompt')).toHaveLength(0);
    expect(rootLog.filter((r) => methods.includes(String(r.method)))).toHaveLength(0);
    expect(childLog.filter((r) => r.method === 'session/prompt')).toHaveLength(0);

    // Pure table guard also rejects
    expect(() => assertNoChildSessionRpc(table, 'session/prompt', 'child_ro_1')).toThrowError(AcpChildSessionForbiddenError);
  });

  it('only cancels child via session/cancel when capabilities.cancel === true; parent cancel descendants respects capability', async () => {
    let capturedCtrl: AcpSessionControlPort | null = null;
    registerAcpSessionExtension('test-ctrl-capture', {
      onSessionOpened: (_m, _r, ctrl) => { capturedCtrl = ctrl; },
    });
    const { handle, logFile } = await makeHandle();
    const table = new SubagentTable({ rootSessionId: handle.nativeSessionId });
    table.bindControlPort(capturedCtrl!);
    table.announceChild({ childSessionId: 'child_can', parentSessionId: handle.nativeSessionId, state: 'running', capabilities: { cancel: true } });
    table.announceChild({ childSessionId: 'child_nocan', parentSessionId: handle.nativeSessionId, state: 'running', capabilities: { cancel: false } });

    expect(await table.cancelChild('child_nocan', capturedCtrl!)).toBe(false);
    expect(await table.cancelChild('child_can', capturedCtrl!)).toBe(true);

    const batch = await table.cancelCancelableChildren(capturedCtrl!);
    expect(batch.cancelled).toContain('child_can');
    expect(batch.notCancelable).toContain('child_nocan');

    await sleep(60);
    const cancels = readWire(logFile).filter((r) => r.method === 'session/cancel').map((r) => (r.params as Record<string, unknown>).sessionId);
    expect(cancels).toContain('child_can');
    expect(cancels).not.toContain('child_nocan');
  });

  it('cost accounting only emits root session cost and never adds child cost', () => {
    expect(extractRootCostAmount({ costAmount: 0.05 }, false)).toBe(0.05);
    expect(extractRootCostAmount({ costAmount: 0.02 }, true)).toBeNull();

    const table = new SubagentTable({ rootSessionId: 'root_c' });
    table.announceChild({ childSessionId: 'child_cost', state: 'running' });
    const tracker = new TurnTracker();
    const emitted: RuntimeEventDraft[] = [];
    const rootCtx = ctxFor('root_c', 'b_cost', emitted);

    mapSessionUpdateToEvents({ sessionUpdate: 'usage_update', used: 100, size: 1000, costAmount: 0.05 } as unknown as SessionUpdate, rootCtx, { table, tracker });
    mapSessionUpdateToEvents({ sessionUpdate: 'usage_update', sessionId: 'child_cost', used: 40, size: 500, costAmount: 0.02 } as unknown as SessionUpdate, rootCtx, { table, tracker });
    // Also child cost inside omp task progress details
    table.applyToolCardUpdate({ sessionUpdate: 'tool_call_update', toolCallId: 'tc_task', rawOutput: { details: { progress: [{ id: 'child_cost', status: 'running', cost: 0.03 }] } } }, false);

    const costEvents = emitted.filter((d) => d.type === 'cost_updated');
    expect(costEvents).toHaveLength(1);
    expect(costEvents[0]).toMatchObject({ costAmount: 0.05, scopeKind: 'root' });
    const total = costEvents.reduce((acc, d) => acc + Number(d.costAmount), 0);
    expect(total).toBe(0.05);
  });
});

describe('Integration through AcpSessionHandle with installed event-map extension', () => {
  it('real handle maps omp task progress cards to subagent_announced/state/message with announce-first ordering', async () => {
    const { handle } = await makeHandle({ extraEnv: { EMIT_TASK_PROGRESS: '1' } });
    await handle.send({ text: 'run task subagent prompt' }, new AbortController().signal);
    const events: Array<{ type: string; nativeSeq: number; childSessionId?: string }> = [];
    void (async () => {
      for await (const ev of handle.subscribe()) {
        events.push({ type: ev.type, nativeSeq: ev.nativeSeq, childSessionId: (ev as unknown as { childSessionId?: string }).childSessionId });
      }
    })().catch(() => {});
    const deadline = Date.now() + 4_000;
    while (Date.now() < deadline && !events.some((e) => e.type === 'session_settled')) {
      await sleep(15);
    }
    expect(events.some((e) => e.type === 'session_settled')).toBe(true);
    const childEv = events.filter((e) => e.childSessionId === 'sub_job_99');
    const kinds = childEv.map((e) => e.type);
    expect(kinds[0]).toBe('subagent_announced');
    expect(kinds).toContain('subagent_state_changed');
    expect(kinds).toContain('subagent_message');
    const seqs = events.map((e) => e.nativeSeq);
    expect([...seqs].sort((a, b) => a - b)).toEqual(seqs);
    expect(new Set(seqs).size).toBe(seqs.length);
  });
});

const FAKE_SERVER = `
import fs from 'node:fs';
import readline from 'node:readline';
const logFile = process.env.FAKE_LOG || '/tmp/wb-fake-sub.log';
const emitTask = process.env.EMIT_TASK_PROGRESS === '1';
let curPrompt = null;
const rl = readline.createInterface({ input: process.stdin });
function send(o) { process.stdout.write(JSON.stringify(o) + '\\n'); }
function notif(update) { send({ jsonrpc: '2.0', method: 'session/update', params: { sessionId: 'root_session', update } }); }

rl.on('line', (line) => {
  if (!line.trim()) return;
  const m = JSON.parse(line);
  if (m.method === 'session/cancel') {
    if (curPrompt) { clearTimeout(curPrompt.timer); send({ jsonrpc: '2.0', id: curPrompt.id, result: { stopReason: 'cancelled' } }); curPrompt = null; }
    try { fs.appendFileSync(logFile, JSON.stringify({ method: 'session/cancel', params: m.params }) + '\\n'); } catch {}
    return;
  }
  if (m.method && m.id !== undefined) {
    try { fs.appendFileSync(logFile, JSON.stringify({ method: m.method, params: m.params }) + '\\n'); } catch {}
    if (m.method === 'initialize') {
      send({ jsonrpc: '2.0', id: m.id, result: { protocolVersion: 1, agentInfo: { name: 'fake-sub', version: '1' }, agentCapabilities: { loadSession: true, sessionCapabilities: { close: {} } } } });
    } else if (m.method === 'session/new') {
      send({ jsonrpc: '2.0', id: m.id, result: { sessionId: 'root_session' } });
    } else if (m.method === 'session/prompt') {
      if (emitTask) {
        notif({ sessionUpdate: 'tool_call', toolCallId: 'tc_task_1', title: 'task', name: 'task', kind: 'other', rawInput: { context: 'c', tasks: [{ task: 'x' }] } });
        notif({ sessionUpdate: 'tool_call_update', toolCallId: 'tc_task_1', status: 'in_progress', rawOutput: { details: { progress: [{ id: 'sub_job_99', status: 'running', agent: 'scout', recentOutput: [] }] } } });
      }
      send({ jsonrpc: '2.0', id: m.id, result: { stopReason: 'end_turn' } });
      if (emitTask) {
        setTimeout(() => {
          notif({ sessionUpdate: 'tool_call_update', toolCallId: 'tc_task_1', status: 'in_progress', rawOutput: { details: { progress: [{ id: 'sub_job_99', status: 'completed', agent: 'scout', recentOutput: ['done'] }] } } });
        }, 70);
      }
    } else if (m.method === 'session/close') {
      send({ jsonrpc: '2.0', id: m.id, result: {} });
    } else {
      send({ jsonrpc: '2.0', id: m.id, result: {} });
    }
  }
});
process.stdin.on('end', () => process.exit(0));
`;
