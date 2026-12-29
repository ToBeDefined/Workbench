import { PassThrough, Readable, Writable } from 'node:stream';
import { afterEach, describe, expect, it } from 'vitest';
import { client, ndJsonStream } from '@agentclientprotocol/sdk';
import { ReplayBuffer } from '../src/replay-buffer.js';
import { FacadeSessionsManager, createStdioNotificationSink } from '../src/sessions.js';
import type { FacadeCorePort, OpenOrAttachInputLike, OpenOrAttachResultLike } from '../src/sessions.js';
import type { DomainEventLike } from '../src/session-map.js';
import { AcpFacadeStdioServer } from '../src/stdio-server.js';

interface FakeThread {
  id: string;
  title: string | null;
  parentThreadId: string | null;
  cwd: string;
  driverKind: string;
  createdAt: number;
  updatedAt: number;
}

class FakeCore implements FacadeCorePort {
  threads: FakeThread[] = [];
  bindings: Array<{ id: string; threadId: string; driverKind: string; config: { cwd: string } }> = [];
  ledger: DomainEventLike[] = [];
  private seqCounter = 0;
  private threadCounter = 0;
  private listeners = new Map<string, Set<(ev: DomainEventLike) => void>>();
  leases = new Map<string, { controllerId: string; fencingToken: number }>();
  openCalls: OpenOrAttachInputLike[] = [];
  closeCalls: unknown[] = [];
  nowMs = 1_700_000_000_000;
  onGetThreadEventsHook?: (callIndex: number) => void;
  forcePageSize?: number;
  private getEventsCalls = 0;
  onOpenOrAttachHook?: (res: OpenOrAttachResultLike) => void;

  controllerLeases = {
    release: (threadId: string, controllerId?: string): boolean => {
      const cur = this.leases.get(threadId);
      if (!cur) return false;
      if (controllerId !== undefined && cur.controllerId !== controllerId) return false;
      this.leases.delete(threadId);
      return true;
    },
  };

  openOrAttach(input: OpenOrAttachInputLike): Promise<OpenOrAttachResultLike> {
    this.openCalls.push(input);
    let t = input.threadId ? this.threads.find((x) => x.id === input.threadId) : undefined;
    if (!t) {
      this.threadCounter += 1;
      t = {
        id: input.threadId ?? `thr_fake_${this.threadCounter}`,
        title: null,
        parentThreadId: null,
        cwd: input.cwd,
        driverKind: input.driverKind,
        createdAt: this.nowMs++,
        updatedAt: this.nowMs++,
      };
      this.threads.push(t);
    }
    const bId = `bind_${t.id}_${input.driverKind}`;
    let b = this.bindings.find((x) => x.id === bId);
    if (!b) {
      b = { id: bId, threadId: t.id, driverKind: input.driverKind, config: { cwd: input.cwd } };
      this.bindings.push(b);
    }
    const res: OpenOrAttachResultLike = {
      threadId: t.id,
      bindingId: bId,
      driverKind: input.driverKind,
      status: 'active',
    };
    this.onOpenOrAttachHook?.(res);
    return Promise.resolve(res);
  }

  acquireInteractiveLease(input: { threadId: string; controllerId: string; ttlMs?: number; takeover?: boolean }) {
    const cur = this.leases.get(input.threadId);
    if (!cur || input.takeover || cur.controllerId === input.controllerId) {
      const fencingToken = (cur?.fencingToken ?? 0) + 1;
      this.leases.set(input.threadId, { controllerId: input.controllerId, fencingToken });
      return { ok: true, lease: { threadId: input.threadId, controllerId: input.controllerId, fencingToken }, takeover: Boolean(cur && cur.controllerId !== input.controllerId) };
    }
    return { ok: false, code: 'SESSION_LEASED', reasonCode: 'interactive_lease_held', holderControllerId: cur.controllerId };
  }

  getThreadEvents(input: { threadId: string; afterSeq?: number; beforeSeq?: number; limit?: number }) {
    const callIdx = this.getEventsCalls++;
    this.onGetThreadEventsHook?.(callIdx);
    const afterSeq = input.afterSeq ?? 0;
    const beforeSeq = input.beforeSeq;
    const limit = this.forcePageSize ?? input.limit ?? 100;
    const filtered = this.ledger
      .filter((e) => e.threadId === input.threadId && (e.seq ?? 0) > afterSeq && (beforeSeq === undefined || (e.seq ?? 0) < beforeSeq))
      .sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0));
    const events = filtered.slice(0, limit);
    const lastSeq = events.length ? (events[events.length - 1]!.seq ?? afterSeq) : afterSeq;
    return { events, nextAfterSeq: lastSeq, hasMore: filtered.length > limit };
  }

  getThreadHeadSeq(threadId: string): number {
    return this.ledger.filter((e) => e.threadId === threadId).reduce((m, e) => Math.max(m, e.seq ?? 0), 0);
  }

  subscribeThreadEvents(input: { threadId: string; afterSeq?: number; signal?: AbortSignal }): AsyncIterable<DomainEventLike> {
    const threadId = input.threadId;
    const listeners = this.listeners;
    const ledger = this.ledger;
    return {
      [Symbol.asyncIterator]() {
        let lastSentSeq = input.afterSeq ?? 0;
        const liveBuffer: DomainEventLike[] = [];
        let liveMode = false;
        let wake: (() => void) | null = null;
        let done = false;
        const queue: DomainEventLike[] = [];
        const existing = listeners.get(threadId) ?? new Set<(ev: DomainEventLike) => void>();
        const listener = (ev: DomainEventLike) => {
          if (!liveMode) liveBuffer.push(ev);
          else queue.push(ev);
          if (wake) {
            const w = wake;
            wake = null;
            w();
          }
        };
        existing.add(listener);
        listeners.set(threadId, existing);
        const maxSeqAtStart = ledger.filter((e) => e.threadId === threadId).reduce((m, e) => Math.max(m, e.seq ?? 0), 0);
        const initialCatchUp = ledger
          .filter((e) => e.threadId === threadId && (e.seq ?? 0) > lastSentSeq && (e.seq ?? 0) <= maxSeqAtStart)
          .sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0));
        liveMode = true;
        const orderedInit = [...initialCatchUp, ...liveBuffer.filter((e) => (e.seq ?? 0) > maxSeqAtStart)].sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0));
        for (const ev of orderedInit) queue.push(ev);
        liveBuffer.length = 0;
        const cleanup = () => {
          done = true;
          existing.delete(listener);
          if (wake) {
            const w = wake;
            wake = null;
            w();
          }
        };
        if (input.signal) {
          if (input.signal.aborted) cleanup();
          else input.signal.addEventListener('abort', cleanup, { once: true });
        }
        return {
          async next(): Promise<IteratorResult<DomainEventLike>> {
            for (;;) {
              while (queue.length === 0) {
                if (done) return { done: true, value: undefined };
                await new Promise<void>((resolve) => {
                  wake = resolve;
                });
              }
              const item = queue.shift()!;
              const s = item.seq ?? 0;
              if (s > lastSentSeq) {
                lastSentSeq = s;
                return { done: false, value: item };
              }
            }
          },
          async return(): Promise<IteratorResult<DomainEventLike>> {
            cleanup();
            return { done: true, value: undefined };
          },
        };
      },
    };
  }

  emitDomain(threadId: string, type: string, payload: Record<string, unknown>): DomainEventLike {
    this.seqCounter += 1;
    const ev: DomainEventLike = {
      eventId: `ev-${this.seqCounter}`,
      seq: this.seqCounter,
      threadId,
      type,
      payload,
      occurredAt: this.nowMs++,
    };
    this.ledger.push(ev);
    for (const fn of this.listeners.get(threadId) ?? []) fn(ev);
    return ev;
  }

  listThreadsInfo(opts?: { limit?: number }) {
    return {
      threads: this.threads.slice(0, opts?.limit ?? 100).map((t) => ({
        id: t.id,
        title: t.title,
        parentThreadId: t.parentThreadId,
        createdAt: t.createdAt,
        updatedAt: t.updatedAt,
      })) as Array<Record<string, unknown>>,
      bindings: this.bindings as unknown as Array<Record<string, unknown>>,
    };
  }

  async close(input?: unknown): Promise<unknown> {
    this.closeCalls.push(input);
    return { closed: true };
  }

  async prompt(): Promise<Record<string, unknown>> {
    return { ok: true };
  }

  seedThread(id: string, cwd: string, parentThreadId: string | null = null, title?: string): void {
    this.threads.push({
      id,
      title: title ?? null,
      parentThreadId,
      cwd,
      driverKind: 'omp-rpc',
      createdAt: this.nowMs,
      updatedAt: this.nowMs++,
    });
    this.bindings.push({ id: `bind_${id}`, threadId: id, driverKind: 'omp-rpc', config: { cwd } });
  }
}

interface FrameRecord {
  kind: 'notification' | 'response';
  method?: string;
  params?: unknown;
  response?: unknown;
}

const cleanups: Array<() => void | Promise<void>> = [];
afterEach(async () => {
  while (cleanups.length) await cleanups.pop()!();
});

function makeManager(core: FakeCore, frames: FrameRecord[], extraOpts: Partial<ConstructorParameters<typeof FacadeSessionsManager>[0]> = {}) {
  const logs: Array<{ message: string; meta?: Record<string, unknown> }> = [];
  const mgr = new FacadeSessionsManager({
    core,
    emitNotification: (_connId, method, params) => {
      frames.push({ kind: 'notification', method, params });
    },
    logger: {
      debug: (message, meta) => logs.push({ message, ...(meta !== undefined ? { meta } : {}) }),
      warn: (message, meta) => logs.push({ message, ...(meta !== undefined ? { meta } : {}) }),
    },
    ...extraOpts,
  });
  cleanups.push(() => mgr.dispose());
  return { mgr, logs };
}

describe('M2-FAC-02 Facade sessions lifecycle, replay & controller lease', () => {
  it('ReplayBuffer enforces item and byte caps and switches atomically to live', () => {
    const b = new ReplayBuffer<{ n: number }>({ maxItems: 3, maxBytes: 100 });
    b.startBuffering();
    expect(b.push({ n: 1 }, 10)).toBe(true);
    expect(b.push({ n: 2 }, 10)).toBe(true);
    expect(b.push({ n: 3 }, 10)).toBe(true);
    expect(b.push({ n: 4 }, 10)).toBe(false);
    expect(b.overflowed).toBe(true);
    expect(b.dropped).toBe(1);

    const delivered: number[] = [];
    const items = b.switchToLive((it) => delivered.push(it.n));
    expect(items.map((x) => x.n)).toEqual([1, 2, 3]);
    expect(b.mode).toBe('live');
    const r = b.pushOrDeliver({ n: 4 });
    expect(r.deliveredLive).toBe(true);
    expect(delivered).toEqual([4]);

    const byteCap = new ReplayBuffer<string>({ maxItems: 100, maxBytes: 1024, sizeEstimator: (s) => String(s).length });
    byteCap.startBuffering();
    expect(byteCap.push('x'.repeat(600))).toBe(true);
    expect(byteCap.push('y'.repeat(600))).toBe(false);
    expect(byteCap.overflowed).toBe(true);
  });

  it('session/load order is strictly history (with user_message_chunk) -> response -> 50 concurrent live events without loss or duplicates, and mcpServers redacted in logs', async () => {
    const core = new FakeCore();
    const frames: FrameRecord[] = [];
    const { mgr, logs } = makeManager(core, frames, { replayMaxItems: 5000 });

    core.seedThread('thr-load-1', '/repo/work', null, 'Load thread');
    core.emitDomain('thr-load-1', 'prompt_sent', { text: 'user first prompt' });
    core.emitDomain('thr-load-1', 'message_completed', { role: 'assistant', text: 'assistant reply 1' });
    core.emitDomain('thr-load-1', 'tool_started', { toolCallId: 'tc-1', toolName: 'bash', input: { command: 'ls' } });
    core.emitDomain('thr-load-1', 'tool_completed', { toolCallId: 'tc-1', isError: false, outputSummary: 'file.txt' });
    for (let i = 2; i <= 6; i++) {
      core.emitDomain('thr-load-1', 'message_completed', { role: 'assistant', text: `assistant reply ${i}` });
    }
    const histCount = core.ledger.length;
    expect(histCount).toBe(9);

    let firedLive = false;
    core.onGetThreadEventsHook = (callIndex) => {
      if (callIndex === 0 && !firedLive) {
        firedLive = true;
        for (let i = 0; i < 50; i++) {
          core.emitDomain('thr-load-1', 'message_completed', { role: 'assistant', text: `live-stream-${i}`, seqTag: i });
        }
      }
    };

    const mcpEnvSecret = 'super-secret-mcp-token-98765';
    const loadOutcome = await mgr.handleSessionRpc('conn-A', 'session/load', {
      sessionId: 'thr-load-1',
      cwd: '/repo/work',
      mcpServers: [
        {
          name: 'secret-server',
          command: '/usr/local/bin/mcp',
          args: [],
          env: [{ name: 'API_TOKEN', value: mcpEnvSecret }],
        },
      ],
    });

    expect(loadOutcome.response).toEqual({});

    frames.push({ kind: 'response', response: loadOutcome.response });
    await loadOutcome.afterResponseSent();

    const respIdx = frames.findIndex((f) => f.kind === 'response');
    expect(respIdx).toBeGreaterThanOrEqual(histCount);
    const before = frames.slice(0, respIdx);
    const after = frames.slice(respIdx + 1);

    expect(before.every((f) => f.kind === 'notification' && f.method === 'session/update')).toBe(true);
    expect(after.every((f) => f.kind === 'notification' && f.method === 'session/update')).toBe(true);

    const textOfFrame = (f: FrameRecord): string | undefined => {
      const u = (f.params as { update: Record<string, unknown> }).update;
      const c = u.content as { text?: string } | Array<{ content?: { text?: string } }> | undefined;
      if (c && !Array.isArray(c) && typeof c.text === 'string') return c.text;
      if (Array.isArray(c) && c[0]?.content?.text) return c[0]!.content!.text;
      if (typeof u.toolCallId === 'string') return u.toolCallId;
      return undefined;
    };
    const beforeTexts = before.map(textOfFrame);
    expect(beforeTexts[0]).toBe('user first prompt');
    expect(beforeTexts[1]).toBe('assistant reply 1');
    expect(beforeTexts).toContain('assistant reply 6');

    const userChunksBefore = before.filter((f) => {
      const u = (f.params as { update: Record<string, unknown> }).update;
      return u.sessionUpdate === 'user_message_chunk';
    });
    expect(userChunksBefore.length).toBeGreaterThanOrEqual(1);
    expect(((userChunksBefore[0]!.params as { update: { content: { text: string } } }).update.content.text)).toBe('user first prompt');

    expect(after).toHaveLength(50);
    const afterTexts = after.map((f) => ((f.params as { update: { content: { text: string } } }).update.content.text));
    expect(afterTexts).toEqual(Array.from({ length: 50 }, (_, i) => `live-stream-${i}`));

    const allTexts = [...beforeTexts, ...afterTexts].filter((x): x is string => typeof x === 'string');
    expect(new Set(afterTexts).size).toBe(50);
    for (let i = 0; i < 50; i++) {
      expect(afterTexts).toContain(`live-stream-${i}`);
    }
    expect(allTexts.filter((t) => t === 'user first prompt')).toHaveLength(1);

    expect(core.openCalls.at(-1)?.mcpServers?.[0]?.env?.API_TOKEN).toBe(mcpEnvSecret);
    expect(JSON.stringify(logs)).not.toContain(mcpEnvSecret);
    expect(JSON.stringify(logs)).toContain('secret-server');
  });

  it('session/new pushes live only after session/new response on real NDJSON wire with official ACP client()', async () => {
    const core = new FakeCore();
    const c2s = new PassThrough();
    const s2c = new PassThrough();
    cleanups.push(() => { c2s.destroy(); s2c.destroy(); });

    const mgr = new FacadeSessionsManager({
      core,
      notificationSink: createStdioNotificationSink(s2c),
      defaultDriverKind: 'omp-rpc',
    });
    cleanups.push(() => mgr.dispose());

    core.onOpenOrAttachHook = (res) => {
      // Emit background live events before open handler returns; must still appear after session/new response on wire
      core.emitDomain(res.threadId, 'message_completed', { role: 'assistant', text: 'early-bg-1' });
      core.emitDomain(res.threadId, 'message_completed', { role: 'assistant', text: 'early-bg-2' });
    };

    const connId = 'wire-conn-1';
    const handlers = mgr.createHandlers(connId);
    const stdio = new AcpFacadeStdioServer({ input: c2s, output: s2c, handlers });
    stdio.start();
    cleanups.push(() => stdio.close());

    const wireLines: Array<{ raw: Record<string, unknown>; isNotif: boolean }> = [];
    let pendingRaw = '';
    s2c.on('data', (chunk: Buffer) => {
      pendingRaw += chunk.toString('utf8');
      let nl = pendingRaw.indexOf('\n');
      while (nl !== -1) {
        const line = pendingRaw.slice(0, nl);
        pendingRaw = pendingRaw.slice(nl + 1);
        nl = pendingRaw.indexOf('\n');
        if (!line.trim()) continue;
        const parsed = JSON.parse(line) as Record<string, unknown>;
        wireLines.push({ raw: parsed, isNotif: parsed.method === 'session/update' });
      }
    });

    const cApp = client().onNotification('session/update', () => undefined);
    const stream = ndJsonStream(
      Writable.toWeb(c2s) as unknown as import('node:stream/web').WritableStream<Uint8Array>,
      Readable.toWeb(s2c) as unknown as import('node:stream/web').ReadableStream<Uint8Array>
    );
    const conn = cApp.connect(stream);
    cleanups.push(() => conn.close());

    await conn.agent.request('initialize', { protocolVersion: 1, clientCapabilities: {} });
    const newRes = await conn.agent.request('session/new', { cwd: '/repo/new-wire', mcpServers: [] });
    const sid = newRes.sessionId;
    expect(typeof sid).toBe('string');

    await new Promise((r) => setTimeout(r, 80));

    const sessionFrames = wireLines.filter((w) => {
      const p = w.raw.params as { sessionId?: string } | undefined;
      return w.raw.id !== undefined ? (w.raw.result as { sessionId?: string } | undefined)?.sessionId === sid : p?.sessionId === sid;
    });
    expect(sessionFrames.length).toBeGreaterThanOrEqual(3);
    expect(sessionFrames[0]!.isNotif).toBe(false);
    expect(sessionFrames[1]!.isNotif).toBe(true);
    expect(sessionFrames[2]!.isNotif).toBe(true);

    conn.close();
    await stdio.close();
  });

  it('two Facade connections on same thread: only one holds interactive controller lease, observer receives same live updates', async () => {
    const core = new FakeCore();
    const framesA: FrameRecord[] = [];
    const framesB: FrameRecord[] = [];
    const emitFor = (target: FrameRecord[]) => (_c: string, method: string, params: unknown) => {
      target.push({ kind: 'notification', method, params });
    };
    const mgrA = new FacadeSessionsManager({ core, emitNotification: emitFor(framesA) });
    const mgrB = new FacadeSessionsManager({ core, emitNotification: emitFor(framesB) });
    cleanups.push(() => { mgrA.dispose(); mgrB.dispose(); });

    const aNew = await mgrA.handleSessionRpc('connA', 'session/new', { cwd: '/repo/shared', mcpServers: [] });
    await aNew.afterResponseSent();
    const threadId = (aNew.response as { sessionId: string }).sessionId;

    expect(mgrA.getSessionInfo('connA', threadId)!.role).toBe('controller');

    const bLoad = await mgrB.handleSessionRpc('connB', 'session/load', { sessionId: threadId, cwd: '/repo/shared', mcpServers: [] });
    await bLoad.afterResponseSent();

    const infoA = mgrA.getSessionInfo('connA', threadId)!;
    const infoB = mgrB.getSessionInfo('connB', threadId)!;
    expect(infoA.role).toBe('controller');
    expect(infoB.role).toBe('observer');
    expect(infoA.controllerId).not.toBe(infoB.controllerId);
    expect(core.leases.get(threadId)!.controllerId).toBe(infoA.controllerId);
    expect(mgrA.canPrompt('connA', threadId).allowed).toBe(true);
    expect(mgrB.canPrompt('connB', threadId).allowed).toBe(false);

    framesA.length = 0;
    framesB.length = 0;
    for (let i = 0; i < 5; i++) {
      core.emitDomain(threadId, 'message_completed', { role: 'assistant', text: `shared-live-${i}` });
    }
    await new Promise((r) => setTimeout(r, 40));

    const textOf = (f: FrameRecord) => ((f.params as { update: { content: { text: string } } }).update.content.text);
    expect(framesA.map(textOf)).toEqual(['shared-live-0', 'shared-live-1', 'shared-live-2', 'shared-live-3', 'shared-live-4']);
    expect(framesB.map(textOf)).toEqual(['shared-live-0', 'shared-live-1', 'shared-live-2', 'shared-live-3', 'shared-live-4']);
  });

  it('session/list filters non-child threads by cwd with cursor pagination', async () => {
    const core = new FakeCore();
    core.seedThread('t-root-1', '/repo/a', null, 'Root 1');
    core.seedThread('t-child', '/repo/a', 't-root-1', 'Child excluded');
    core.seedThread('t-other-cwd', '/repo/b', null, 'Other');
    core.seedThread('t-root-2', '/repo/a', null, 'Root 2');
    core.seedThread('t-root-3', '/repo/a', null, 'Root 3');
    core.seedThread('t-root-4', '/repo/a', null, 'Root 4');

    const mgr = new FacadeSessionsManager({ core });
    cleanups.push(() => mgr.dispose());

    const page1Out = await mgr.handleSessionRpc('conn-list', 'session/list', { cwd: '/repo/a', _meta: { limit: 2 } });
    const page1 = page1Out.response as { sessions: Array<{ sessionId: string; cwd: string; updatedAt: string }>; nextCursor?: string };
    expect(page1.sessions).toHaveLength(2);
    expect(page1.nextCursor).toBeDefined();

    const page2Out = await mgr.handleSessionRpc('conn-list', 'session/list', { cwd: '/repo/a', _meta: { limit: 2 }, cursor: page1.nextCursor });
    const page2 = page2Out.response as { sessions: Array<{ sessionId: string; cwd: string; updatedAt: string }>; nextCursor?: string };
    expect(page2.sessions).toHaveLength(2);
    expect('nextCursor' in page2).toBe(false);

    const allIds = [...page1.sessions, ...page2.sessions].map((s) => s.sessionId).sort();
    expect(allIds).toEqual(['t-root-1', 't-root-2', 't-root-3', 't-root-4'].sort());
    expect([...page1.sessions, ...page2.sessions].every((s) => s.cwd === '/repo/a')).toBe(true);
    expect(() => new Date(page1.sessions[0]!.updatedAt).toISOString()).not.toThrow();
  });

  it('session/resume emits no history and pushes live only after response; session/close default detaches without terminating backend and is idempotent', async () => {
    const core = new FakeCore();
    core.seedThread('thr-res', '/repo/r', null, 'Resume me');
    core.emitDomain('thr-res', 'message_completed', { role: 'assistant', text: 'old history msg' });

    const frames: FrameRecord[] = [];
    const { mgr } = makeManager(core, frames);
    const resOut = await mgr.handleSessionRpc('conn-r', 'session/resume', { sessionId: 'thr-res', cwd: '/repo/r', mcpServers: [] });
    expect(resOut.response).toEqual({});
    frames.push({ kind: 'response' });
    await resOut.afterResponseSent();

    const notifBeforeLive = frames.filter((f) => f.kind === 'notification');
    expect(notifBeforeLive).toHaveLength(0);

    core.emitDomain('thr-res', 'message_completed', { role: 'assistant', text: 'after resume live' });
    await new Promise((r) => setTimeout(r, 30));
    expect(frames.filter((f) => f.kind === 'notification')).toHaveLength(1);

    expect(core.leases.get('thr-res')!.controllerId).toBe(mgr.getControllerId('conn-r'));
    await mgr.handleSessionRpc('conn-r', 'session/close', { sessionId: 'thr-res' });
    await mgr.handleSessionRpc('conn-r', 'session/close', { sessionId: 'thr-res' });
    expect(core.closeCalls).toHaveLength(0);
    expect(core.leases.has('thr-res')).toBe(false);
    expect(mgr.getSessionInfo('conn-r', 'thr-res')).toBeUndefined();

    frames.length = 0;
    core.emitDomain('thr-res', 'message_completed', { role: 'assistant', text: 'should not arrive after close' });
    await new Promise((r) => setTimeout(r, 30));
    expect(frames).toHaveLength(0);

    const closeTerm = await mgr.handleSessionRpc('conn-r', 'session/close', { sessionId: 'thr-res', terminate: true });
    await closeTerm.afterResponseSent();
    expect(core.closeCalls).toHaveLength(1);
  });

  it('replay overflow drops slow view, invokes resync hooks and rejects load instead of partial-corrupt stream', async () => {
    const core = new FakeCore();
    core.seedThread('thr-ovf', '/repo/o');
    for (let i = 0; i < 20; i++) core.emitDomain('thr-ovf', 'message_completed', { role: 'assistant', text: `old-${i}` });

    const overflowInfos: unknown[] = [];
    const dropInfos: unknown[] = [];
    const frames: FrameRecord[] = [];
    const mgr = new FacadeSessionsManager({
      core,
      emitNotification: (_c, m, p) => frames.push({ kind: 'notification', method: m, params: p }),
      replayMaxItems: 5,
      onReplayOverflow: (i) => overflowInfos.push(i),
      onSlowConsumerDrop: (d) => dropInfos.push(d),
    });
    cleanups.push(() => mgr.dispose());

    core.forcePageSize = 1;
    let emitted = false;
    core.onGetThreadEventsHook = () => {
      if (!emitted) {
        emitted = true;
        for (let i = 0; i < 12; i++) core.emitDomain('thr-ovf', 'message_completed', { role: 'assistant', text: `burst-live-${i}` });
      }
    };
    await expect(mgr.handleSessionRpc('conn-ovf', 'session/load', { sessionId: 'thr-ovf', cwd: '/repo/o', mcpServers: [] })).rejects.toThrow(/overflow|session\/load/i);
    expect(overflowInfos.length).toBeGreaterThanOrEqual(1);
    expect(dropInfos.length).toBe(1);
    expect(mgr.getSessionInfo('conn-ovf', 'thr-ovf')).toBeUndefined();
  });
});
