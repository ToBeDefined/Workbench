import { describe, expect, it } from 'vitest';
import type { AgentSessionHandle } from '@wb/contracts/agent';
import {
  runAgentDriverContract,
  ContractViolationError,
  type ContractVitestLikeApi,
} from '../src/adapter-contract.js';
import { ScriptedDriver, ScriptedSessionHandle, type ScriptedStep } from '../src/scripted-driver.js';
import { WireReplayer, parseWireJsonl, replayResponsesToClient } from '../src/wire-replay.js';

function vitestAdapter(): ContractVitestLikeApi {
  return {
    describe: (name, fn) => describe(name, fn),
    it: (name, fn, timeoutMs) => it(name, fn, timeoutMs),
  };
}

describe('adapterContract self-check with ScriptedDriver', () => {
  runAgentDriverContract({
    name: 'ScriptedDriver default',
    makeDriver: () => new ScriptedDriver(),
  }).register(vitestAdapter());

  runAgentDriverContract({
    name: 'ScriptedDriver activeSteering=none',
    makeDriver: () => new ScriptedDriver({ capabilities: { activeSteering: 'none' } }),
    capabilities: { activeSteering: 'none' },
  }).register(vitestAdapter());

  runAgentDriverContract({
    name: 'ScriptedDriver with subagent trigger and child_sessions observation',
    makeDriver: () => new ScriptedDriver({ capabilities: { subagentObservation: 'child_sessions' } }),
    triggerSubagent: (handle) => {
      const sh = handle as unknown as ScriptedSessionHandle;
      sh.emit('subagent_announced', { childSessionId: 'child_1', parentSessionId: handle.nativeRef.sessionId ?? 'root', title: 'scout' });
      sh.emit('subagent_state_changed', { childSessionId: 'child_1', state: 'running' });
      sh.emit('subagent_message', { childSessionId: 'child_1', message: { text: 'scout working' } });
      sh.emit('subagent_state_changed', { childSessionId: 'child_1', state: 'idle' });
    },
  }).register(vitestAdapter());

  it('steer active path returns injected when holdTurns keeps turn active', async () => {
    const d = new ScriptedDriver({ holdTurns: true, capabilities: { activeSteering: 'native' } });
    const suite = runAgentDriverContract({
      name: 'held steer',
      makeDriver: () => d,
      capabilities: { activeSteering: 'native' },
      tags: ['steer'],
    });
    await suite.runAll();
    const steeredHandle = d.handles[1];
    expect(steeredHandle?.steeredMessages).toContain('active steer input');
  });
});

describe('adapterContract catches non-conforming drivers (negative self-tests)', () => {
  it('flags interrupt that never settles', async () => {
    const suite = runAgentDriverContract({
      name: 'bad interrupt never settles',
      makeDriver: () => new ScriptedDriver({ interruptNeverSettles: true, holdTurns: true }),
      timeoutMs: 250,
      turnTimeoutMs: 400,
    });
    await expect(suite.findTest('interrupt is idempotent').run()).rejects.toThrow(/INTERRUPT|timed out/);
  });

  it('flags interrupt that resolves without emitting session_settled', async () => {
    const suite = runAgentDriverContract({
      name: 'bad interrupt without settle',
      makeDriver: () => new ScriptedDriver({ interruptWithoutSettle: true, holdTurns: true }),
      timeoutMs: 400,
      turnTimeoutMs: 500,
    });
    await expect(suite.findTest('interrupt is idempotent').run()).rejects.toBeInstanceOf(ContractViolationError);
    await expect(suite.findTest('interrupt is idempotent').run()).rejects.toThrow(/session_settled|INTERRUPT/);
  });

  it('flags non-monotonic nativeSeq stream', async () => {
    const base = new ScriptedDriver();
    const wrapped = {
      kind: base.kind,
      probe: (i: Parameters<typeof base.probe>[0]) => base.probe(i),
      async open(spec: Parameters<typeof base.open>[0], ctx: Parameters<typeof base.open>[1]): Promise<AgentSessionHandle> {
        const h = await base.open(spec, ctx);
        const delegate: AgentSessionHandle = {
          get bindingId() { return h.bindingId; },
          get nativeRef() { return h.nativeRef; },
          get capabilities() { return h.capabilities; },
          send: (inp, sig) => h.send(inp, sig),
          steer: (inp, sig) => h.steer(inp, sig),
          interrupt: (r) => h.interrupt(r),
          configure: (p) => h.configure(p),
          respondToRequest: (id, r) => h.respondToRequest(id, r),
          close: (o) => h.close(o),
          subscribe: () => ({
            async *[Symbol.asyncIterator]() {
              for await (const ev of h.subscribe()) {
                yield { ...ev, nativeSeq: 1 };
              }
            },
          }),
        };
        return delegate;
      },
    };
    const suite = runAgentDriverContract({
      name: 'bad nativeSeq',
      makeDriver: () => wrapped,
      timeoutMs: 500,
      turnTimeoutMs: 800,
    });
    await expect(suite.findTest('open exposes capabilities').run()).rejects.toThrow(/EVENT_SEQ/);
  });

  it('flags subagent_message arriving before subagent_announced', async () => {
    const suite = runAgentDriverContract({
      name: 'bad subagent order',
      makeDriver: () => new ScriptedDriver(),
      timeoutMs: 500,
      triggerSubagent: (handle) => {
        const sh = handle as unknown as ScriptedSessionHandle;
        sh.emit('subagent_message', { childSessionId: 'unannounced_child', message: { text: 'too early' } });
      },
    });
    await expect(suite.findTest('subagent events').run()).rejects.toThrow(/SUBAGENT/);
  });
});

describe('ScriptedDriver scripted steps and lifecycle cleanup', () => {
  it('executes failNextPrompt, waitForCommand and delayResponse in deterministic order', async () => {
    const steps: ScriptedStep[] = [
      { type: 'failNextPrompt', message: 'scripted boom', code: 'BUDGET_EXCEEDED' },
      { type: 'waitForCommand', command: 'send' },
      { type: 'delayResponse', ms: 20 },
      { type: 'emit', event: { type: 'extension_notice', method: 'after_delay' } },
    ];
    const d = new ScriptedDriver({ steps });
    const h = await d.open({ cwd: process.cwd() }, { principalId: 'p' });
    await expect(h.send({ text: 'first prompt' }, new AbortController().signal)).rejects.toThrow('scripted boom');
    const ack = await h.send({ text: 'second prompt' }, new AbortController().signal);
    expect(ack.localPromptId).toBeTruthy();
    await new Promise((r) => setTimeout(r, 60));
    expect(d.scriptErrors).toEqual([]);
    const all: string[] = [];
    for await (const ev of h.subscribe()) {
      all.push(ev.type);
      if (ev.type === 'extension_notice' || all.length >= 50) break;
    }
    expect(all).toContain('extension_notice');
    await h.close({});
    await h.close({});
    expect(d.liveSessionCount).toBe(0);
  });

  it('supports emit, crashProcess, failNextPrompt method and timer cleanup on close', async () => {
    const d = new ScriptedDriver({
      steps: [
        { type: 'emit', event: { type: 'plan_updated', entries: [{ content: 'step a' }], version: 1 } },
      ],
    });
    const h = await d.open({ cwd: process.cwd() }, { principalId: 'p' });
    const types: string[] = [];
    for await (const ev of h.subscribe()) {
      types.push(ev.type);
      if (types.length >= 2) break;
    }
    expect(types).toContain('runtime_ready');
    expect(types).toContain('plan_updated');

    const d2 = new ScriptedDriver();
    const h2 = await d2.open({ cwd: process.cwd() }, { principalId: 'p' });
    d2.failNextPrompt('immediate fail');
    await expect(h2.send({ text: 'will fail' }, new AbortController().signal)).rejects.toThrow('immediate fail');

    d2.crashProcess(9, 'SIGKILL');
    await new Promise((r) => setTimeout(r, 10));
    await expect(h2.send({ text: 'after crash' }, new AbortController().signal)).rejects.toThrow(/exited|crash|closed/i);

    const d3 = new ScriptedDriver({ steps: [{ type: 'delayResponse', ms: 60_000 }, { type: 'waitForCommand', command: 'never' }] });
    const h3 = await d3.open({ cwd: process.cwd() }, { principalId: 'p' });
    await h3.close({});
    expect(h3.isClosed).toBe(true);
    expect(d3.liveSessionCount).toBe(0);
  });
});

describe('wire-replay JSONL matching and breakpoint delay', () => {
  const jsonl = [
    JSON.stringify({ dir: 'out', t: 100, frame: { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: 1 } } }),
    JSON.stringify({ dir: 'in', t: 105, frame: { jsonrpc: '2.0', id: 1, result: { protocolVersion: 1 } } }),
    JSON.stringify({ dir: 'out', t: 110, frame: { jsonrpc: '2.0', id: 2, method: 'session/new', params: {} } }),
    JSON.stringify({ dir: 'in', t: 120, frame: { jsonrpc: '2.0', method: 'session/update', params: { sessionId: 's1' } } }),
    JSON.stringify({ dir: 'in', t: 130, frame: { jsonrpc: '2.0', id: 2, result: { sessionId: 's1' } } }),
    JSON.stringify({ dir: 'out', t: 140, frame: { jsonrpc: '2.0', id: 3, method: 'session/prompt', params: {} } }),
    JSON.stringify({ dir: 'in', t: 150, frame: { jsonrpc: '2.0', id: 3, result: { stopReason: 'end_turn' } } }),
  ].join('\n');

  it('parses wrapped and raw NDJSON lines with pairedRequestMethod', () => {
    const recs = parseWireJsonl(jsonl);
    expect(recs).toHaveLength(7);
    expect(recs[1]!.pairedRequestMethod).toBe('initialize');
    expect(recs[4]!.pairedRequestMethod).toBe('session/new');
    const rawRecs = parseWireJsonl('{"jsonrpc":"2.0","id":"a","method":"ping"}\n{"jsonrpc":"2.0","id":"a","result":{"pong":true}}', { defaultDirForRaw: 'out' });
    expect(rawRecs).toHaveLength(2);
  });

  it('verifies id vs method matching and breakpoint sums precisely', async () => {
    const sleeps: number[] = [];
    const rp = new WireReplayer(jsonl, {
      sleep: async (ms) => { sleeps.push(ms); },
      breakpoints: [{ method: 'session/new', delayMs: 40 }],
    });

    const byId = await rp.handleOutgoing({ jsonrpc: '2.0', id: 1, method: 'initialize' });
    expect(byId.matchedBy).toBe('id');
    expect(byId.response).toMatchObject({ result: { protocolVersion: 1 } });
    expect(byId.delayMsApplied).toBe(0);

    const byMethod = await rp.handleOutgoing({ jsonrpc: '2.0', id: 999, method: 'session/new' });
    expect(byMethod.matchedBy).toBe('method');
    expect(byMethod.response).toMatchObject({ result: { sessionId: 's1' } });
    expect(byMethod.delayMsApplied).toBe(40);

    const noMatch = await rp.handleOutgoing({ jsonrpc: '2.0', id: 999, method: 'session/nonexistent' });
    expect(noMatch.matchedBy).toBe('none');
    expect(noMatch.response).toBeUndefined();

    // Incoming breakpoint on notification during pump
    const delays2: number[] = [];
    const rp2 = new WireReplayer(jsonl, {
      sleep: async (ms) => { delays2.push(ms); },
      breakpoints: [{ method: 'session/update', delayMs: 25 }],
    });
    const got: unknown[] = [];
    const n = await rp2.pumpIncomingTo({ onMessage: (m) => { got.push(m); } }, { maxMessages: 2 });
    expect(n).toBe(2);
    expect(got).toHaveLength(2);
    expect(delays2).toEqual([25]);
  });

  it('replayResponsesToClient feeds matched responses into parser callback', async () => {
    const received: unknown[] = [];
    const res = await replayResponsesToClient(jsonl, (m) => { received.push(m); }, [
      { id: 1, method: 'initialize' },
      { id: 50, method: 'session/new' },
      { id: 3, method: 'session/prompt' },
    ]);
    expect(res.map((r) => r.matchedBy)).toEqual(['id', 'method', 'id']);
    expect(received).toHaveLength(3);
  });
});
