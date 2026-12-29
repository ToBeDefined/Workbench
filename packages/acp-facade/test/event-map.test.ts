import { createRequire } from 'node:module';
import { PassThrough, Readable, Writable } from 'node:stream';
import { afterEach, describe, expect, it } from 'vitest';
import { client, ndJsonStream } from '@agentclientprotocol/sdk';
import { CanonicalEventMapper, mapRuntimeEventToAcp, routeSubagentAwareSessionCancel } from '../src/event-map.js';
import { SubagentCardTracker } from '../src/subagent-cards.js';
import { buildConfigOptionUpdateNotification, buildSessionConfigOptions } from '../src/config-options.js';

const require = createRequire(import.meta.url);
const acpSchema = require('@agentclientprotocol/sdk/schema/v1/schema.json') as { $defs: Record<string, unknown> };

function isObj(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function validateSchema(node: unknown, schema: unknown): string[] {
  if (!schema || typeof schema !== 'object') return [];
  const s = schema as Record<string, unknown>;
  if (typeof s.$ref === 'string' && s.$ref.startsWith('#/$defs/')) {
    return validateSchema(node, acpSchema.$defs[s.$ref.slice(8)]);
  }
  const errs: string[] = [];
  if (Array.isArray(s.allOf)) for (const sub of s.allOf) errs.push(...validateSchema(node, sub));
  if (Array.isArray(s.anyOf) && !s.anyOf.some((sub) => validateSchema(node, sub).length === 0)) errs.push('anyOf failed');
  if (Array.isArray(s.oneOf)) {
    const okCount = s.oneOf.filter((sub) => validateSchema(node, sub).length === 0).length;
    if (okCount < 1) errs.push('oneOf had 0 matches');
  }
  if (s.not && validateSchema(node, s.not).length === 0) errs.push('not schema matched');
  if (s.const !== undefined && JSON.stringify(node) !== JSON.stringify(s.const)) errs.push('const mismatch');
  if (s.type !== undefined) {
    const types = (Array.isArray(s.type) ? s.type : [s.type]) as string[];
    const ok = types.some((t) => {
      if (t === 'object') return isObj(node);
      if (t === 'array') return Array.isArray(node);
      if (t === 'string') return typeof node === 'string';
      if (t === 'integer') return typeof node === 'number' && Number.isInteger(node);
      if (t === 'number') return typeof node === 'number';
      if (t === 'boolean') return typeof node === 'boolean';
      if (t === 'null') return node === null;
      return false;
    });
    if (!ok) return [`type mismatch expected ${types.join('|')} got ${typeof node}`];
  }
  if (typeof node === 'string' && typeof s.minLength === 'number' && node.length < s.minLength) errs.push('minLength violated');
  if (typeof node === 'number') {
    if (typeof s.minimum === 'number' && node < s.minimum) errs.push('minimum violated');
    if (typeof s.maximum === 'number' && node > s.maximum) errs.push('maximum violated');
  }
  if (isObj(node)) {
    for (const r of (s.required as string[] | undefined) ?? []) {
      if (!(r in node)) errs.push(`missing required '${r}'`);
    }
    if (s.additionalProperties === false && s.properties) {
      for (const k of Object.keys(node)) {
        if (!(k in (s.properties as Record<string, unknown>))) errs.push(`unexpected additional prop '${k}'`);
      }
    }
    if (s.properties && isObj(s.properties)) {
      for (const [k, sub] of Object.entries(s.properties)) {
        if (k in node) errs.push(...validateSchema(node[k], sub).map((e) => `${k}.${e}`));
      }
    }
  }
  if (Array.isArray(node) && s.items) {
    node.forEach((item, idx) => errs.push(...validateSchema(item, s.items).map((e) => `[${idx}]${e}`)));
  }
  return errs;
}

function expectSchemaValid(frames: Array<{ sessionId: string; update: Record<string, unknown>; _meta?: Record<string, unknown> }>): void {
  expect(frames.length).toBeGreaterThan(0);
  for (const f of frames) {
    const errs = validateSchema(f, acpSchema.$defs.SessionNotification);
    expect(errs, `SessionNotification invalid for ${f.update.sessionUpdate}: ${errs.join('; ')}`).toEqual([]);
  }
}

const cleanups: Array<() => void | Promise<void>> = [];
afterEach(async () => {
  while (cleanups.length) await cleanups.pop()!();
});

describe('M2-FAC-04 Canonical -> ACP event map & subagent cards', () => {
  it('maps full tool flow (start->progress->diff/terminal->completed) to schema-valid bounded tool_call updates', () => {
    const mapper = new CanonicalEventMapper({ maxTextBytes: 16_384, maxDiffBytes: 8_192, maxRawJsonBytes: 4_096 });
    const events = [
      { type: 'tool_started', toolCallId: 'tc-1', toolName: 'edit', input: { path: 'src/a.ts', blob: 'x'.repeat(200_000) } },
      { type: 'tool_progress', toolCallId: 'tc-1', delta: 'working...' },
      { type: 'tool_completed', toolCallId: 'tc-1', status: 'completed', content: [{ type: 'diff', path: 'src/a.ts', oldText: 'a'.repeat(100_000), newText: 'b'.repeat(100_000) }] },
      { type: 'tool_progress', toolCallId: 'tc-1', content: [{ type: 'terminal', terminalId: 'term-1' }] },
      { type: 'tool_completed', toolCallId: 'tc-2', isError: true, outputSummary: 'Error: compile failed' },
    ];
    const frames = events.flatMap((e) => mapper.map(e, { threadId: 't1' }));
    expect(frames).toHaveLength(5);
    expect(frames[0]!.update.sessionUpdate).toBe('tool_call');
    expect(frames[1]!.update.sessionUpdate).toBe('tool_call_update');
    expect(frames[4]!.update.status).toBe('failed');
    expectSchemaValid(frames);

    const diffBlock = (frames[2]!.update.content as Array<Record<string, unknown>>).find((b) => b.type === 'diff')!;
    expect(diffBlock.path).toBe('src/a.ts');
    expect(Buffer.byteLength(String(diffBlock.oldText))).toBeLessThan(9_000);
    expect(String(diffBlock.oldText)).toContain('[truncated]');
    expect(Buffer.byteLength(JSON.stringify(frames[0]))).toBeLessThan(16_000);

    const m = mapper.map({ type: 'message_completed', role: 'assistant', text: 'hello' }, { threadId: 't1' });
    expectSchemaValid(m);
    const plan = mapper.map({ type: 'plan_updated', entries: [{ content: 's1', priority: 'high', status: 'in_progress' }] }, { threadId: 't1' });
    expectSchemaValid(plan);
    const cmp = mapper.map({ type: 'context_compaction', summary: 'summary text' }, { threadId: 't1' });
    expectSchemaValid(cmp);
    expect(cmp[0]!.update.sessionUpdate).toBe('compaction_update');
    const notice = mapper.map({ type: 'extension_notice', method: 'ext/hello' }, { threadId: 't1' });
    expectSchemaValid(notice);

    const cfgOpts = buildSessionConfigOptions({ model: 'm1', availableModels: [{ id: 'm1', name: 'M1' }], mode: 'auto', availableModes: ['auto', 'plan'] });
    const cfgFrame = [buildConfigOptionUpdateNotification('t1', cfgOpts)];
    expectSchemaValid(cfgFrame);
  });

  it('keeps messageId stable across message_delta chunks and groups thought separately', () => {
    const mapper = new CanonicalEventMapper();
    const f1 = mapper.map({ type: 'message_delta', delta: 'Hello ' }, { threadId: 't1' });
    const f2 = mapper.map({ type: 'message_delta', delta: 'world' }, { threadId: 't1' });
    expect(f1[0]!.update.messageId).toBeDefined();
    expect(f1[0]!.update.messageId).toBe(f2[0]!.update.messageId);
    const th = mapper.map({ type: 'message_delta', channel: 'thinking', delta: 'think...' }, { threadId: 't1' });
    expect(th[0]!.update.sessionUpdate).toBe('agent_thought_chunk');
    expectSchemaValid([...f1, ...f2, ...th]);
  });

  it('subagent announce always precedes child outer sessionId updates, maps session_message, and never double-counts parent/child cost', async () => {
    const tracker = new SubagentCardTracker();
    const mapper = new CanonicalEventMapper({ subagentTracker: tracker });
    const rootThread = 'thr-root';

    const seq = [
      ...mapper.map({ type: 'subagent_announced', childSessionId: 'omp-sub-A', title: 'Reviewer', description: 'Review code', cancelable: true }, { threadId: rootThread }),
      ...mapper.map({ type: 'subagent_state_changed', childSessionId: 'omp-sub-A', state: 'running', cancelable: true }, { threadId: rootThread }),
      ...mapper.map({ type: 'message_delta', childSessionId: 'omp-sub-A', delta: 'child part 1' }, { threadId: rootThread }),
      ...mapper.map({ type: 'subagent_message', childSessionId: 'omp-sub-A', message: { text: 'child report summary' } }, { threadId: rootThread }),
      ...mapper.map({ type: 'subagent_message', childSessionId: 'omp-sub-A', direction: 'parent_to_child', message: { text: 'parent followup to child' } }, { threadId: rootThread }),
      ...mapper.map({ type: 'message_completed', childSessionId: 'omp-sub-A', role: 'assistant', text: 'child done text' }, { threadId: rootThread }),
      ...mapper.map({ type: 'subagent_state_changed', childSessionId: 'omp-sub-A', state: 'idle', stopReason: 'end_turn' }, { threadId: rootThread }),
      ...mapper.map({ type: 'cost_updated', costAmount: 0.5, currency: 'USD', scopeKind: 'root' }, { threadId: rootThread }),
      ...mapper.map({ type: 'cost_updated', costAmount: 0.2, currency: 'USD', scopeKind: 'child', childSessionId: 'omp-sub-A' }, { threadId: rootThread }),
    ];

    expectSchemaValid(seq);

    const virtualCard = seq.filter((f) => f.update.sessionUpdate === 'subagent_update')[0]!.update.sessionId as string;
    expect(virtualCard).toBeTruthy();
    expect(virtualCard).not.toBe('omp-sub-A');

    const announceIdx = seq.findIndex((f) => f.sessionId === rootThread && f.update.sessionUpdate === 'subagent_update' && f.update.sessionId === virtualCard);
    const firstChildOuterIdx = seq.findIndex((f) => f.sessionId === virtualCard);
    expect(announceIdx).toBe(0);
    expect(firstChildOuterIdx).toBeGreaterThan(announceIdx);

    // Capabilities cancel object and state update shape verified
    const annUpdate = seq[announceIdx]!.update;
    expect((annUpdate.capabilities as Record<string, unknown>).cancel).toEqual({});

    // session_message present with participants
    const sms = seq.filter((f) => f.update.sessionUpdate === 'session_message');
    expect(sms.length).toBe(2);
    expect(sms[0]!.sessionId).toBe(rootThread);
    expect(typeof sms[0]!.update.messageId).toBe('string');
    expect(sms[0]!.update.senderSessionId).toBe(virtualCard);
    expect(sms[0]!.update.recipientSessionId).toBe(rootThread);
    expect(sms[1]!.update.recipientSessionId).toBe(virtualCard);

    // Child cost never appears on parent outer session and never added to root cost
    const rootCosts = seq
      .filter((f) => f.sessionId === rootThread && f.update.sessionUpdate === 'usage_update' && isObj(f.update.cost))
      .map((f) => (f.update.cost as { amount: number }).amount);
    expect(rootCosts.length).toBeGreaterThanOrEqual(1);
    for (const c of rootCosts) expect(c).toBe(0.5);
    expect(rootCosts).not.toContain(0.7);
    expect(rootCosts).not.toContain(0.2);

    const childCosts = seq
      .filter((f) => f.sessionId === virtualCard && f.update.sessionUpdate === 'usage_update' && isObj(f.update.cost))
      .map((f) => (f.update.cost as { amount: number }).amount);
    expect(childCosts).toEqual([0.2]);

    // Case B: child content arrives before explicit announce -> mapper prepends announce first
    const tracker2 = new SubagentCardTracker();
    const mapper2 = new CanonicalEventMapper({ subagentTracker: tracker2 });
    const early = mapper2.map({ type: 'message_delta', childSessionId: 'omp-sub-B', delta: 'early child delta' }, { threadId: rootThread });
    expectSchemaValid(early);
    expect(early[0]!.update.sessionUpdate).toBe('subagent_update');
    expect(early[0]!.sessionId).toBe(rootThread);
    const vidB = early[0]!.update.sessionId as string;
    expect(early[1]!.sessionId).toBe(vidB);
    expect(early[1]!.update.sessionUpdate).toBe('agent_message_chunk');

    // Official ACP client() over NDJSON accepts every emitted session/update without schema rejection
    const c2s = new PassThrough();
    const s2c = new PassThrough();
    cleanups.push(() => { c2s.destroy(); s2c.destroy(); });
    const got: unknown[] = [];
    const cApp = client().onNotification('session/update', (ctx) => { got.push(ctx.params); });
    const conn = cApp.connect(ndJsonStream(
      Writable.toWeb(c2s) as unknown as import('node:stream/web').WritableStream<Uint8Array>,
      Readable.toWeb(s2c) as unknown as import('node:stream/web').ReadableStream<Uint8Array>
    ));
    cleanups.push(() => conn.close());
    for (const f of seq) {
      s2c.write(JSON.stringify({ jsonrpc: '2.0', method: 'session/update', params: f }) + '\n');
    }
    const deadline = Date.now() + 2000;
    while (got.length < seq.length && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 10));
    }
    expect(got).toHaveLength(seq.length);
    conn.close();
  });

  it('session/cancel(childUuid) routes to omp cancel_subagent without interrupting main thread, while root sessionId interrupts main', async () => {
    const tracker = new SubagentCardTracker();
    mapperAnnounce(tracker);
    const virtualId = (tracker.lookupByVirtualChildId ? findVirtualId(tracker) : '')!;

    const rpcCalls: unknown[] = [];
    const mainInterrupts: string[] = [];
    const deps = {
      tracker,
      cancelSubagentRpc: async (payload: { type: 'cancel_subagent'; subagentId: string }) => {
        rpcCalls.push(payload);
        return { cancelled: true };
      },
      interruptMainThread: async (threadId: string) => {
        mainInterrupts.push(threadId);
      },
    };

    const rSub = await routeSubagentAwareSessionCancel({ sessionId: virtualId }, deps);
    expect(rSub.kind).toBe('subagent');
    expect(rSub.threadId).toBe('thr-main-1');
    expect(rpcCalls).toEqual([{ type: 'cancel_subagent', subagentId: 'native-sub-99' }]);
    expect(mainInterrupts).toEqual([]);
    expectSchemaValid(rSub.updates);
    expect(rSub.updates[0]!.update.state).toEqual({ state: 'idle', stopReason: 'cancelled' });

    const rMain = await routeSubagentAwareSessionCancel({ sessionId: 'thr-main-1' }, deps);
    expect(rMain.kind).toBe('main');
    expect(mainInterrupts).toEqual(['thr-main-1']);
    expect(rpcCalls).toHaveLength(1);
  });

  it('pure mapRuntimeEventToAcp helper works standalone', () => {
    const out = mapRuntimeEventToAcp({ type: 'message_delta', delta: 'hi' }, { threadId: 'tx' });
    expect(out).toHaveLength(1);
    expectSchemaValid(out);
  });
});

function mapperAnnounce(tracker: SubagentCardTracker): void {
  const mapper = new CanonicalEventMapper({ subagentTracker: tracker });
  mapper.map({ type: 'subagent_announced', childSessionId: 'native-sub-99', title: 'Sub', cancelable: true }, { threadId: 'thr-main-1' });
}

function findVirtualId(tracker: SubagentCardTracker): string {
  const m = new CanonicalEventMapper({ subagentTracker: tracker });
  const frames = m.map({ type: 'subagent_state_changed', childSessionId: 'native-sub-99', state: 'running' }, { threadId: 'thr-main-1' });
  return frames[0]!.update.sessionId as string;
}
