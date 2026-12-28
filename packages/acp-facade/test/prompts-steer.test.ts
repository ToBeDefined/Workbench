import { PassThrough, Readable, Writable } from 'node:stream';
import { afterEach, describe, expect, it } from 'vitest';
import { client, ndJsonStream } from '@agentclientprotocol/sdk';
import { PromptTurnEngine } from '../src/prompts.js';
import type { FacadePromptInput, PermissionCancelPort } from '../src/prompts.js';
import { EchoSuppressionRegistry, SteeringEngine } from '../src/steering.js';
import { FacadeSessionsManager } from '../src/sessions.js';
import type { DomainEventLike } from '../src/session-map.js';
import { AcpFacadeStdioServer } from '../src/stdio-server.js';

class FakePromptCore {
  ledger: DomainEventLike[] = [];
  private seq = 0;
  private listeners = new Map<string, Set<(ev: DomainEventLike) => void>>();
  promptCalls: FacadePromptInput[] = [];
  steerCalls: Array<{ threadId: string; text: string; fallbackToPrompt?: boolean }> = [];
  interruptCalls: Array<{ threadId: string; reason?: string }> = [];
  steerMode: 'inject' | 'idle_result' | 'throw' = 'inject';
  private threadSeq = 0;
  private leases = new Map<string, string>();

  controllerLeases = {
    release: (threadId: string, controllerId?: string): boolean => {
      const cur = this.leases.get(threadId);
      if (!cur) return false;
      if (controllerId !== undefined && cur !== controllerId) return false;
      this.leases.delete(threadId);
      return true;
    },
  };

  async openOrAttach(input: { threadId?: string; cwd: string; driverKind: string }) {
    this.threadSeq += 1;
    const threadId = input.threadId ?? `thr_f_${this.threadSeq}`;
    return { threadId, bindingId: `bind_${threadId}`, driverKind: input.driverKind, status: 'active' };
  }

  acquireInteractiveLease(input: { threadId: string; controllerId: string }) {
    const cur = this.leases.get(input.threadId);
    if (!cur || cur === input.controllerId) {
      this.leases.set(input.threadId, input.controllerId);
      return { ok: true, lease: { fencingToken: 1 } };
    }
    return { ok: false, code: 'SESSION_LEASED' };
  }

  emit(threadId: string, type: string, payload: Record<string, unknown> = {}): DomainEventLike {
    this.seq += 1;
    const ev: DomainEventLike = { eventId: `pe-${this.seq}`, seq: this.seq, threadId, type, payload, occurredAt: Date.now() };
    this.ledger.push(ev);
    for (const fn of this.listeners.get(threadId) ?? []) fn(ev);
    return ev;
  }

  async prompt(input: FacadePromptInput): Promise<Record<string, unknown>> {
    this.promptCalls.push(input);
    this.emit(input.threadId, 'prompt_sent', {
      text: input.text,
      logicalTurnKey: input.logicalTurnKey,
      localPromptId: input.localPromptId,
      deliveryId: 'del-' + (input.localPromptId ?? ''),
    });
    return { status: 'sent', localPromptId: input.localPromptId, threadId: input.threadId };
  }

  async steer(input: { threadId: string; text: string; fallbackToPrompt?: boolean }): Promise<unknown> {
    this.steerCalls.push(input);
    if (this.steerMode === 'throw') throw new Error('no active turn');
    if (this.steerMode === 'idle_result') return { kind: 'no_active_turn' };
    this.emit(input.threadId, 'prompt_sent', { text: input.text, mode: 'steer', steerOutcome: 'injected' });
    return { status: 'steered', kind: 'injected' };
  }

  async interrupt(input: { threadId: string; reason?: string }): Promise<unknown> {
    this.interruptCalls.push(input);
    return { ok: true, interrupted: true };
  }

  getThreadEvents(input: { threadId: string; afterSeq?: number; beforeSeq?: number; limit?: number }) {
    const after = input.afterSeq ?? 0;
    const before = input.beforeSeq;
    const limit = input.limit ?? 500;
    const filtered = this.ledger.filter((e) => e.threadId === input.threadId && (e.seq ?? 0) > after && (before === undefined || (e.seq ?? 0) < before));
    const evs = filtered.slice(0, limit);
    return { events: evs, nextAfterSeq: evs.length ? evs[evs.length - 1]!.seq ?? after : after, hasMore: filtered.length > limit };
  }

  getThreadHeadSeq(threadId: string): number {
    return this.ledger.filter((e) => e.threadId === threadId).reduce((m, e) => Math.max(m, e.seq ?? 0), 0);
  }

  subscribeThreadEvents(input: { threadId: string; afterSeq?: number; signal?: AbortSignal }): AsyncIterable<DomainEventLike> {
    const tid = input.threadId;
    const afterSeq = input.afterSeq ?? 0;
    const listeners = this.listeners;
    return {
      [Symbol.asyncIterator]() {
        const queue: DomainEventLike[] = [];
        let wake: (() => void) | null = null;
        let done = false;
        const listener = (ev: DomainEventLike) => {
          if ((ev.seq ?? 0) <= afterSeq) return;
          queue.push(ev);
          if (wake) { const w = wake; wake = null; w(); }
        };
        const set = listeners.get(tid) ?? new Set<(ev: DomainEventLike) => void>();
        set.add(listener);
        listeners.set(tid, set);
        const cleanup = () => {
          if (done) return;
          done = true;
          set.delete(listener);
          if (wake) { const w = wake; wake = null; w(); }
        };
        if (input.signal) {
          if (input.signal.aborted) cleanup();
          else input.signal.addEventListener('abort', cleanup, { once: true });
        }
        return {
          async next(): Promise<IteratorResult<DomainEventLike>> {
            while (queue.length === 0) {
              if (done) return { done: true, value: undefined };
              await new Promise<void>((r) => { wake = r; });
            }
            return { done: false, value: queue.shift()! };
          },
          async return(): Promise<IteratorResult<DomainEventLike>> {
            cleanup();
            return { done: true, value: undefined };
          },
        };
      },
    };
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

const cleanups: Array<() => void | Promise<void>> = [];
afterEach(async () => {
  while (cleanups.length) await cleanups.pop()!();
});

function chunkTexts(notifs: Array<{ sessionId: string; update: Record<string, unknown> }>, kind: string): string[] {
  return notifs
    .filter((n) => n.update.sessionUpdate === kind)
    .map((n) => (n.update.content as { text: string }).text);
}

describe('M2-FAC-03 prompt turn lifecycle & steering', () => {
  it('prompt sets suppressUserEcho, filters its prompt_sent chunk, streams agent chunks through subagent wakeups and only resolves on session_settled', async () => {
    const core = new FakePromptCore();
    const suppression = new EchoSuppressionRegistry();
    const promptEngine = new PromptTurnEngine({ core, suppression });
    cleanups.push(() => promptEngine.dispose());

    const frames: Array<{ method: string; params: Record<string, unknown> }> = [];
    const sessions = new FacadeSessionsManager({
      core: core as unknown as ConstructorParameters<typeof FacadeSessionsManager>[0]['core'],
      shouldSuppressEvent: promptEngine.shouldSuppressEvent,
      emitNotification: (_c, method, params) => frames.push({ method, params: params as Record<string, unknown> }),
    });
    cleanups.push(() => sessions.dispose());

    const newOut = await sessions.handleSessionRpc('conn1', 'session/new', { cwd: '/repo/a', mcpServers: [] });
    await newOut.afterResponseSent();
    const sessionId = (newOut.response as { sessionId: string }).sessionId;
    frames.length = 0;

    let promptDone = false;
    const p = promptEngine.handlePrompt('conn1', { sessionId, prompt: [{ type: 'text', text: 'Build login page' }] }).then((r) => {
      promptDone = true;
      return r;
    });

    await sleep(30);
    expect(core.promptCalls).toHaveLength(1);
    expect(core.promptCalls[0]!.suppressUserEcho).toBe(true);
    expect(promptDone).toBe(false);

    core.emit(sessionId, 'message_completed', { role: 'assistant', text: 'thinking step 1' });
    await sleep(20);
    expect(promptDone).toBe(false);

    // turn_completed / prompt_result arrives early but session not settled
    core.emit(sessionId, 'turn_completed', { stopReason: 'end_turn' });
    await sleep(20);
    expect(promptDone).toBe(false);

    // Subagent wakeup continues producing message chunks in same logical prompt
    core.emit(sessionId, 'message_completed', { role: 'assistant', text: 'subagent wakeup chunk 2' });
    await sleep(20);
    expect(promptDone).toBe(false);

    core.emit(sessionId, 'session_settled', { runtimeType: 'session_settled' });
    const res = await p;
    expect(res).toEqual({ stopReason: 'end_turn' });

    const notifs = frames.map((f) => f.params as unknown as { sessionId: string; update: Record<string, unknown> });
    expect(chunkTexts(notifs, 'user_message_chunk')).not.toContain('Build login page');
    expect(chunkTexts(notifs, 'user_message_chunk')).toHaveLength(0);
    expect(chunkTexts(notifs, 'agent_message_chunk')).toEqual(['thinking step 1', 'subagent wakeup chunk 2']);
  });

  it('concurrent prompts on different threads track independently and session/cancel replies cancelled immediately', async () => {
    const core = new FakePromptCore();
    const permCancelSpy = { calls: [] as string[], async cancelForThread(t: string) { this.calls.push(t); return 1; } } satisfies PermissionCancelPort & { calls: string[] };
    const engine = new PromptTurnEngine({ core, permissions: permCancelSpy });
    cleanups.push(() => engine.dispose());

    const p1 = engine.handlePrompt('c1', { sessionId: 'T1', prompt: [{ type: 'text', text: 'task one' }] });
    const p2 = engine.handlePrompt('c1', { sessionId: 'T2', prompt: [{ type: 'text', text: 'task two' }] });
    await sleep(20);
    expect(engine.pendingCount).toBe(2);

    core.emit('T1', 'session_settled', {});
    expect(await p1).toEqual({ stopReason: 'end_turn' });
    expect(engine.pendingCount).toBe(1);

    const cancelRet = await engine.handleSessionCancel({ sessionId: 'T2' });
    expect(cancelRet.cancelled).toBe(1);
    expect(await p2).toEqual({ stopReason: 'cancelled' });
    expect(core.interruptCalls.map((i) => i.threadId)).toEqual(['T2']);
    expect(permCancelSpy.calls).toEqual(['T2']);
    expect(engine.pendingCount).toBe(0);

    // Second cancel idempotent
    expect((await engine.handleSessionCancel({ sessionId: 'T2' })).cancelled).toBe(0);
  });

  it('steering injects cleanly without duplicate user chunk and keeps prompt open; idle/followUp returns exact promptRequired and Tern retry via session/prompt works', async () => {
    const core = new FakePromptCore();
    const suppression = new EchoSuppressionRegistry();
    const engine = new PromptTurnEngine({ core, suppression });
    cleanups.push(() => engine.dispose());
    const steering = new SteeringEngine({
      core,
      suppression,
      resolveControllerId: (_c, _t) => 'ctrl-1',
    });

    const frames: Array<{ sessionId: string; update: Record<string, unknown> }> = [];
    const sessions = new FacadeSessionsManager({
      core: core as unknown as ConstructorParameters<typeof FacadeSessionsManager>[0]['core'],
      shouldSuppressEvent: engine.shouldSuppressEvent,
      emitNotification: (_c, _m, p) => frames.push(p as { sessionId: string; update: Record<string, unknown> }),
    });
    cleanups.push(() => sessions.dispose());

    const n = await sessions.handleSessionRpc('connS', 'session/new', { cwd: '/repo/s', mcpServers: [] });
    await n.afterResponseSent();
    const threadId = (n.response as { sessionId: string }).sessionId;
    frames.length = 0;

    const promptP = engine.handlePrompt('connS', { sessionId: threadId, prompt: 'original prompt' });
    await sleep(20);
    expect(engine.pendingCount).toBe(1);

    // Inject steering while running
    core.steerMode = 'inject';
    const sRes = await steering.handleSteering('connS', { sessionId: threadId, prompt: 'Also add tests', _meta: { steering: { queue: 'steer' } } });
    expect(sRes).toEqual({ outcome: 'injected' });
    await sleep(30);
    expect(chunkTexts(frames, 'user_message_chunk')).not.toContain('Also add tests');
    expect(engine.pendingCount).toBe(1); // original prompt still in same turn

    core.emit(threadId, 'session_settled', {});
    expect(await promptP).toEqual({ stopReason: 'end_turn' });

    // followUp queue immediately promptRequired without calling core.steer
    const steerCountBefore = core.steerCalls.length;
    const fu = await steering.handleSteering('connS', { sessionId: threadId, prompt: 'Follow up queued', _meta: { steering: { queue: 'followUp' } } });
    expect(fu).toEqual({ outcome: 'promptRequired', reason: 'noRunningTurn' });
    expect(core.steerCalls.length).toBe(steerCountBefore);

    // Idle steer -> promptRequired -> Tern resends session/prompt -> executes
    core.steerMode = 'idle_result';
    const idleRes = await steering.handleSteering('connS', { sessionId: threadId, prompt: 'Do idle thing' });
    expect(idleRes).toEqual({ outcome: 'promptRequired', reason: 'noRunningTurn' });

    const retryP = engine.handlePrompt('connS', { sessionId: threadId, prompt: 'Do idle thing' });
    await sleep(20);
    expect(core.promptCalls.some((c) => c.text === 'Do idle thing')).toBe(true);
    core.emit(threadId, 'session_settled', {});
    expect(await retryP).toEqual({ stopReason: 'end_turn' });

    // throw mode -> promptRequired exact shape
    core.steerMode = 'throw';
    expect(await steering.handleSteering('connS', { sessionId: threadId, prompt: 'x' })).toEqual({ outcome: 'promptRequired', reason: 'noRunningTurn' });
  });

  it('real stdio wire: pending session/prompt does not block session/cancel notification and resolves cancelled over ACP client()', async () => {
    const core = new FakePromptCore();
    const permRouter = { cancelCalls: 0, async cancelForThread() { this.cancelCalls += 1; return 0; } };
    const engine = new PromptTurnEngine({ core, permissions: permRouter });
    cleanups.push(() => engine.dispose());

    const c2s = new PassThrough();
    const s2c = new PassThrough();
    cleanups.push(() => { c2s.destroy(); s2c.destroy(); });

    const connId = 'stdio-p';
    const handlers: Record<string, (p: unknown) => Promise<unknown>> = {
      ...engine.createHandlers(connId),
    };
    const stdio = new AcpFacadeStdioServer({ input: c2s, output: s2c, handlers });
    stdio.start();
    cleanups.push(() => stdio.close());

    const cApp = client();
    const conn = cApp.connect(ndJsonStream(
      Writable.toWeb(c2s) as unknown as import('node:stream/web').WritableStream<Uint8Array>,
      Readable.toWeb(s2c) as unknown as import('node:stream/web').ReadableStream<Uint8Array>
    ));
    cleanups.push(() => conn.close());
    await conn.agent.request('initialize', { protocolVersion: 1, clientCapabilities: {} });

    const promptPromise = conn.agent.request('session/prompt', { sessionId: 'wire-thread', prompt: [{ type: 'text', text: 'long running task' }] });
    await sleep(30);
    expect(engine.pendingCount).toBe(1);

    await conn.agent.notify('session/cancel', { sessionId: 'wire-thread' });
    const res = await Promise.race([
      promptPromise,
      new Promise<never>((_, rej) => setTimeout(() => rej(new Error('session/prompt did not cancel within 2s')), 2000)),
    ]);
    expect(res.stopReason).toBe('cancelled');
    expect(core.interruptCalls.map((x) => x.threadId)).toContain('wire-thread');
    expect(permRouter.cancelCalls).toBe(1);

    conn.close();
    await stdio.close();
  });
});
