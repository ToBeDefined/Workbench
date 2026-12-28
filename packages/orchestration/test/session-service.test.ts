import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { CONSERVATIVE_CAPABILITIES, type AgentCapabilities } from '@wb/contracts/capabilities';
import type {
  AgentDriver,
  AgentSessionHandle,
  DriverContext,
  DriverHealth,
  OpenSessionSpec,
  PermissionOrUserResponse,
  PromptInput,
  SessionConfigPatch,
  SessionConfigState,
  SteerAck,
} from '@wb/contracts/agent';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import { SessionService } from '../src/session-service.js';

const dbs: DatabaseSync[] = [];
const dirs: string[] = [];

afterEach(() => {
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

function setupDb(): { db: DatabaseSync; dir: string } {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-ss-test-'));
  dirs.push(dir);
  const db = openDatabase(path.join(dir, 'wb.db'));
  runMigrations(db);
  dbs.push(db);
  return { db, dir };
}

interface FakeHandleOptions {
  driverKind: string;
  capabilities?: Partial<AgentCapabilities>;
  steerAck?: SteerAck;
  failSend?: boolean;
  onSendText?: (text: string, h: FakeSessionHandle) => void;
  rewindConversation?: (cursor?: unknown) => Promise<void>;
}

class FakeSessionHandle implements AgentSessionHandle {
  readonly bindingId: string;
  readonly nativeRef: { sessionId: string; sessionFile?: string };
  readonly capabilities: AgentCapabilities;
  readonly sentPrompts: string[] = [];
  readonly steerCalls: string[] = [];
  readonly interrupts: string[] = [];
  readonly sentSpecs: OpenSessionSpec[] = [];
  closedWith: { park?: boolean } | null = null;
  backgroundWriterActive = false;
  canYield = true;
  failNextSend = false;
  history: Array<{ role: string; text: string; content: string; nativeSeq: number }> = [];
  private seq = 0;
  private closed = false;
  private listeners = new Set<(ev: RuntimeEvent) => void>();
  private buf: RuntimeEvent[] = [];
  private wake: (() => void) | null = null;
  readonly rewindFn?: (cursor?: unknown) => Promise<void>;

  constructor(private readonly opts: FakeHandleOptions, idSuffix: string, bindingId: string) {
    this.bindingId = bindingId;
    this.nativeRef = { sessionId: `nat_${opts.driverKind}_${idSuffix}` };
    this.capabilities = {
      ...CONSERVATIVE_CAPABILITIES,
      persistence: 'session_id',
      activeSteering: 'native',
      interrupt: 'immediate',
      nativeFork: 'whole',
      nativeConversationRewind: false,
      ...opts.capabilities,
    };
    if (opts.rewindConversation) this.rewindFn = opts.rewindConversation;
  }

  recordSpec(s: OpenSessionSpec) {
    this.sentSpecs.push(s);
  }

  private push(type: string, fields: Record<string, unknown> = {}) {
    const ev = {
      type,
      eventId: `ev_${this.nativeRef.sessionId}_${++this.seq}`,
      bindingId: this.bindingId,
      nativeSeq: this.seq,
      occurredAt: Date.now(),
      nativeSessionId: this.nativeRef.sessionId,
      ...fields,
    } as unknown as RuntimeEvent;
    for (const l of this.listeners) l(ev);
    this.buf.push(ev);
    const w = this.wake;
    this.wake = null;
    if (w) w();
  }

  async send(input: PromptInput, _signal: AbortSignal) {
    if (this.closed) throw new Error('handle closed');
    if (this.failNextSend) { this.failNextSend = false; throw new Error('injected send failure once'); }
    if (this.opts.failSend) throw new Error('injected send failure');
    const text = input.text ?? input.prompt ?? '';
    this.sentPrompts.push(text);
    this.history.push({ role: 'user', text, content: text, nativeSeq: this.seq + 1 });
    if (this.opts.onSendText) this.opts.onSendText(text, this);
    this.push('turn_started', { inputPreview: text.slice(0, 80) });
    this.push('message_delta', { messageId: 'm1', contentIndex: 0, channel: 'text', delta: 'hello ' });
    this.push('message_delta', { messageId: 'm1', contentIndex: 0, channel: 'text', delta: 'world' });
    this.push('message_completed', { messageId: 'm1', role: 'assistant', blocks: [{ type: 'text', text: 'done: ' + text.slice(0, 40) }] });
    this.push('tool_completed', { toolCallId: 't1', toolName: 'Bash', isError: false });
    this.push('plan_updated', { entries: [{ id: 's1', content: 'step', status: 'in_progress' }] });
    this.push('context_usage', { usedTokens: 1234, maxTokens: 200_000 });
    this.push('turn_completed', { stopReason: 'end_turn' });
    this.push('session_settled', { reason: 'turn_end' });
    return { localPromptId: input.localPromptId ?? 'lp1' };
  }

  async steer(input: PromptInput, _signal: AbortSignal): Promise<SteerAck> {
    if (this.opts.steerAck) return this.opts.steerAck;
    this.steerCalls.push(input.text ?? '');
    return { kind: 'injected' };
  }

  async interrupt(reason: string): Promise<void> {
    this.interrupts.push(reason);
    this.push('session_settled', { reason: 'interrupted' });
  }

  async configure(patch: SessionConfigPatch): Promise<SessionConfigState> {
    return { ...patch, updatedAt: Date.now() };
  }

  async respondToRequest(_requestId: string, _response: PermissionOrUserResponse): Promise<void> {}

  async readMessages(_cursor?: string, _limit?: number) {
    return { messages: this.history.map((m) => ({ role: m.role, content: m.content, text: m.text, nativeSeq: m.nativeSeq })), hasMore: false };
  }

  async close(opts: { park?: boolean }): Promise<void> {
    this.closedWith = opts;
    this.closed = true;
    const w = this.wake;
    this.wake = null;
    if (w) w();
  }

  async *subscribe(_afterNativeSeq?: number): AsyncIterable<RuntimeEvent> {
    let cursor = 0;
    for (;;) {
      while (cursor < this.buf.length) {
        yield this.buf[cursor++]!;
      }
      if (this.closed) return;
      await new Promise<void>((resolve) => { this.wake = resolve; });
      if (this.closed && cursor >= this.buf.length) return;
    }
  }

  async rewindConversation(cursor?: unknown): Promise<void> {
    if (this.rewindFn) await this.rewindFn(cursor);
  }
}

class FakeAgentDriver implements AgentDriver {
  readonly kind = 'omp-rpc';
  readonly handles: FakeSessionHandle[] = [];
  readonly openedSpecs: OpenSessionSpec[] = [];
  openCount = 0;

  constructor(
    private readonly kindName: string,
    private readonly opts: Omit<FakeHandleOptions, 'driverKind'> & { onHandleCreated?: (h: FakeSessionHandle) => void } = {},
  ) {}

  async probe(_instance: never): Promise<DriverHealth> {
    return { ok: true, status: 'healthy', checkedAt: Date.now() };
  }

  async open(spec: OpenSessionSpec, _ctx: DriverContext): Promise<AgentSessionHandle> {
    this.openCount += 1;
    this.openedSpecs.push(structuredClone(spec));
    const h = new FakeSessionHandle({ ...this.opts, driverKind: this.kindName }, String(this.handles.length + 1), spec.bindingId ?? `b_${this.handles.length}`);
    h.recordSpec(spec);
    this.handles.push(h);
    this.opts.onHandleCreated?.(h);
    return h;
  }
}

describe('SessionService core lifecycle', () => {
  it('open→prompt→settled persists canonical events, routes message_delta only to live stream, and keeps seq continuous', async () => {
    const { db } = setupDb();
    const dOmp = new FakeAgentDriver('omp-rpc');
    const service = new SessionService({ db, drivers: { 'omp-rpc': dOmp } });

    const opened = await service.openOrAttach({ threadId: 'th1', taskId: 'task1', cwd: '/tmp', driverKind: 'omp-rpc', mode: 'managed' });
    expect(opened.bindingId).toBeTruthy();
    expect(opened.activeWriter).toBe(true);
    const writerRow = db.prepare('SELECT active_writer_key, status FROM session_bindings WHERE id = ?').get(opened.bindingId) as { active_writer_key: string | null; status: string };
    expect(writerRow.active_writer_key).toBe('wb_thread_writer:th1');

    // Idempotent re-attach same driver returns existing binding without opening second session
    const attached = await service.openOrAttach({ threadId: 'th1', taskId: 'task1', cwd: '/tmp', driverKind: 'omp-rpc', mode: 'managed' });
    expect(attached.bindingId).toBe(opened.bindingId);
    expect(attached.attached).toBe(true);
    expect(dOmp.openCount).toBe(1);

    const collected: Array<{ seq: number; type: string; eventId: string }> = [];
    const abort = new AbortController();
    const consumer = (async () => {
      for await (const ev of service.subscribeThreadEvents({ threadId: 'th1', signal: abort.signal })) {
        const e = ev as unknown as { seq: number; type: string; eventId: string };
        collected.push({ seq: e.seq, type: e.type, eventId: e.eventId });
        if (collected.filter((x) => x.type === 'session_settled').length >= 2) break;
      }
    })();

    const liveDeltas: string[] = [];
    const liveAbort = new AbortController();
    const liveConsumer = (async () => {
      for await (const f of service.subscribeLive({ threadId: 'th1', signal: liveAbort.signal })) {
        if (f.kind === 'message_delta') liveDeltas.push(f.delta);
        if (liveDeltas.join('').includes('hello world')) break;
      }
    })();

    const p1 = await service.prompt({ threadId: 'th1', text: 'first task prompt' });
    expect(p1.status).toBe('sent');
    await service.waitForSettled({ threadId: 'th1', timeoutMs: 2_000 });

    const p2 = await service.prompt({ threadId: 'th1', text: 'second turn' });
    expect(p2.status).toBe('sent');
    await service.waitForSettled({ threadId: 'th1', timeoutMs: 2_000 });

    await new Promise((r) => setTimeout(r, 30));
    abort.abort();
    liveAbort.abort();
    await consumer;
    await liveConsumer;

    expect(liveDeltas.join('')).toContain('hello world');
    const deltaInDb = db.prepare("SELECT COUNT(*) AS c FROM events WHERE thread_id = 'th1' AND type = 'message_delta'").get() as { c: number };
    expect(deltaInDb.c).toBe(0);

    const types = collected.map((c) => c.type);
    expect(types).toContain('binding_opened');
    expect(types).toContain('prompt_sent');
    expect(types).toContain('message_completed');
    expect(types).toContain('tool_completed');
    expect(types).toContain('plan_updated');
    expect(types).toContain('budget_spent');
    expect(types).toContain('session_settled');
    for (let i = 1; i < collected.length; i++) {
      expect(collected[i]!.seq).toBeGreaterThan(collected[i - 1]!.seq);
    }

    // Steer + interrupt
    const s1 = await service.steer({ threadId: 'th1', text: 'steer hint' });
    expect(s1.status).toBe('steered');
    const i1 = await service.interrupt({ threadId: 'th1', reason: 'test cancel' });
    expect(i1.interrupted).toBe(true);
    expect(dOmp.handles[0]!.interrupts).toContain('test cancel');

    await service.closeAll();
    expect(service.activeManagedBindingCount).toBe(0);
    const afterClose = db.prepare('SELECT COUNT(*) AS c FROM session_bindings WHERE active_writer_key IS NOT NULL').get() as { c: number };
    expect(afterClose.c).toBe(0);
  });

  it('two controllers compete for interactive lease: exactly one wins, explicit takeover audits, observer still gets live delta', async () => {
    const { db } = setupDb();
    const dOmp = new FakeAgentDriver('omp-rpc');
    const service = new SessionService({ db, drivers: { 'omp-rpc': dOmp } });
    await service.openOrAttach({ threadId: 'th_lease', taskId: 't', cwd: '/tmp', driverKind: 'omp-rpc', mode: 'managed' });

    const [rA, rB] = await Promise.all([
      Promise.resolve().then(() => service.acquireInteractiveLease({ threadId: 'th_lease', controllerId: 'ctrlA' })),
      Promise.resolve().then(() => service.acquireInteractiveLease({ threadId: 'th_lease', controllerId: 'ctrlB' })),
    ]);
    expect([rA.ok, rB.ok].filter(Boolean)).toHaveLength(1);
    const loser = rA.ok ? 'ctrlB' : 'ctrlA';

    // Non-holder cannot prompt when interactive lease held
    await expect(service.prompt({ threadId: 'th_lease', text: 'from loser', controllerId: loser })).rejects.toMatchObject({ code: 'SESSION_LEASED' });

    // Explicit takeover records audit event
    const tk = service.acquireInteractiveLease({ threadId: 'th_lease', controllerId: loser, takeover: true, reason: 'manual takeover' });
    expect(tk.ok).toBe(true);
    const auditEv = db.prepare("SELECT payload_json FROM events WHERE thread_id = 'th_lease' AND payload_json LIKE '%controller_takeover%'").get() as { payload_json: string } | undefined;
    expect(auditEv).toBeDefined();

    // Observer receives live delta without holding controller lease
    const liveSeen: string[] = [];
    const ac = new AbortController();
    const obs = (async () => {
      for await (const f of service.subscribeLive({ threadId: 'th_lease', signal: ac.signal })) {
        if (f.kind === 'message_delta') {
          liveSeen.push(f.delta);
          if (liveSeen.join('').includes('hello world')) break;
        }
      }
    })();

    const p = await service.prompt({ threadId: 'th_lease', text: 'hello from new holder', controllerId: loser });
    expect(p.status).toBe('sent');
    await obs;
    ac.abort();
    expect(liveSeen.join('')).toContain('hello world');
  });

  it('does not confirm an uncertain failed-send delivery on an unrelated later session_settled', async () => {
    const { db } = setupDb();
    const dOmp = new FakeAgentDriver('omp-rpc');
    const service = new SessionService({ db, drivers: { 'omp-rpc': dOmp } });
    await service.openOrAttach({ threadId: 'th_unc', cwd: '/tmp', driverKind: 'omp-rpc', mode: 'managed' });
    await service.prompt({ threadId: 'th_unc', text: 'turn 1' });
    await service.waitForSettled({ threadId: 'th_unc', timeoutMs: 2_000 });

    const h = dOmp.handles[0]!;
    h.failNextSend = true;
    const r2 = await service.prompt({ threadId: 'th_unc', text: 'turn 2 fails to send' });
    expect(r2.status).toBe('uncertain');
    const dId = String(r2.deliveryId);

    // Trigger an unrelated session_settled via interrupt on idle handle
    await service.interrupt({ threadId: 'th_unc' });
    await new Promise((r) => setTimeout(r, 50));
    const row = db.prepare('SELECT status FROM prompt_deliveries WHERE delivery_id = ?').get(dId) as { status: string };
    expect(row.status).toBe('uncertain');
    await service.closeAll();
  });

  it('rollbackConversationAndFiles refuses before touching files when rewind unsupported, honors explicit file_only fallback', async () => {
    const { db } = setupDb();
    const restoreCalls: string[] = [];
    const dOmp = new FakeAgentDriver('omp-rpc', { capabilities: { nativeConversationRewind: false } });
    const service = new SessionService({
      db,
      drivers: { 'omp-rpc': dOmp },
      restoreFilesToTree: async (cwd, tree) => { restoreCalls.push(`${cwd}:${tree}`); },
    });
    await service.openOrAttach({ threadId: 'th_rb', cwd: '/tmp/rb', driverKind: 'omp-rpc', mode: 'managed' });

    await expect(service.rollbackConversationAndFiles({ threadId: 'th_rb', targetTreeHash: 'abc123' })).rejects.toMatchObject({
      code: 'UNSUPPORTED_CAPABILITY',
      reasonCode: 'conversation_rollback_unsupported',
    });
    expect(restoreCalls).toHaveLength(0);

    const okFb = await service.rollbackConversationAndFiles({ threadId: 'th_rb', targetTreeHash: 'abc123', fallback: 'file_only' });
    expect(okFb.ok).toBe(true);
    expect(restoreCalls).toHaveLength(1);

    // Now native rewind supported
    const rewindCalls: unknown[] = [];
    const d2 = new FakeAgentDriver('acp-v1', {
      capabilities: { nativeConversationRewind: true },
      rewindConversation: async (c) => { rewindCalls.push(c); },
    });
    const service2 = new SessionService({
      db,
      drivers: { 'acp-v1': d2 },
      restoreFilesToTree: async (cwd, tree) => { restoreCalls.push(`${cwd}:${tree}`); },
    });
    await service2.openOrAttach({ threadId: 'th_rb2', cwd: '/tmp/rb2', driverKind: 'acp-v1', mode: 'managed' });
    const okBoth = await service2.rollbackConversationAndFiles({ threadId: 'th_rb2', targetTreeHash: 'def456', nativeCursor: { turnId: 't1' } });
    expect(okBoth.ok).toBe(true);
    expect(okBoth.conversationRewound).toBe(true);
    expect(okBoth.filesRestored).toBe(true);
    expect(rewindCalls).toHaveLength(1);
    expect(restoreCalls).toHaveLength(2);
    await service2.closeAll();
  });

  it('openOrAttach observed mode never takes writer lease, confines roots, and refuses prompt', async () => {
    const { db, dir } = setupDb();
    const sessionsDir = path.join(dir, 'sessions');
    fs.mkdirSync(sessionsDir, { recursive: true });
    const file = path.join(sessionsDir, '2026_sess-o.jsonl');
    fs.writeFileSync(
      file,
      JSON.stringify({ type: 'title', title: 'External Tern omp' }) + '\n' +
        JSON.stringify({ type: 'session', version: 3, id: 'sess-o', cwd: '/work' }) + '\n' +
        JSON.stringify({ type: 'message', id: 'm-ext', message: { role: 'user', content: 'external msg' } }) + '\n',
    );
    const outside = path.join(dir, 'outside.jsonl');
    fs.writeFileSync(outside, '{"type":"session","id":"bad"}\n');

    const service = new SessionService({ db, allowedObservedRoots: [sessionsDir] });
    const obs = await service.openOrAttach({ driverKind: 'omp-rpc', cwd: '/work', mode: 'observed', sourceFile: file });
    expect(obs.mode).toBe('observed');
    expect(obs.activeWriter).toBe(false);
    const wr = db.prepare('SELECT active_writer_key FROM session_bindings WHERE id = ?').get(obs.bindingId) as { active_writer_key: string | null };
    expect(wr.active_writer_key).toBeNull();

    await expect(service.prompt({ threadId: obs.threadId, text: 'should fail' })).rejects.toMatchObject({ code: 'SESSION_LEASED' });

    await expect(service.attachObserved({ path: outside })).rejects.toMatchObject({ code: 'POLICY_DENIED' });

    const evCount = db.prepare("SELECT COUNT(*) AS c FROM events WHERE thread_id = ? AND type = 'observed_message'").get(obs.threadId) as { c: number };
    expect(evCount.c).toBe(1);
  });
});
