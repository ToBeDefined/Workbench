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

function setupDb(): DatabaseSync {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-sw-test-'));
  dirs.push(dir);
  const db = openDatabase(path.join(dir, 'wb.db'));
  runMigrations(db);
  dbs.push(db);
  return db;
}

class SHandle implements AgentSessionHandle {
  readonly bindingId: string;
  readonly nativeRef: { sessionId: string };
  readonly capabilities: AgentCapabilities;
  readonly sent: string[] = [];
  closed = false;
  closedOpts: { park?: boolean } | null = null;
  private buf: RuntimeEvent[] = [];
  private wake: (() => void) | null = null;
  private seq = 0;
  bgWriterActive = false;
  allowYield = true;

  constructor(private readonly owner: SDriver, bindingId: string, spec: OpenSessionSpec) {
    this.bindingId = bindingId;
    this.nativeRef = { sessionId: `${owner.kindName}_nat_${owner.handles.length}` };
    this.capabilities = {
      ...CONSERVATIVE_CAPABILITIES,
      persistence: 'session_id',
      nativeFork: 'whole',
      activeSteering: 'native',
      ...owner.capOverrides,
    };
    if (spec.resumeSessionId) {
      // Simulate resumed native session identity
      (this.nativeRef as { sessionId: string }).sessionId = spec.resumeSessionId;
    }
  }

  private emit(type: string, fields: Record<string, unknown> = {}) {
    const ev = {
      type,
      eventId: `${this.nativeRef.sessionId}_e${++this.seq}`,
      bindingId: this.bindingId,
      nativeSeq: this.seq,
      occurredAt: Date.now(),
      ...fields,
    } as unknown as RuntimeEvent;
    this.buf.push(ev);
    const w = this.wake;
    this.wake = null;
    if (w) w();
  }

  async send(input: PromptInput): Promise<{ localPromptId: string }> {
    if (this.closed) throw new Error('handle closed');
    if (this.owner.failNextSend) {
      this.owner.failNextSend = false;
      throw new Error('provider crashed before ack');
    }
    const text = input.text ?? '';
    this.sent.push(text);
    this.emit('turn_started');
    this.emit('message_completed', { messageId: 'm_' + this.sent.length, role: 'assistant', blocks: [{ type: 'text', text: `reply to ${text.slice(0, 50)}` }] });
    this.emit('turn_completed', { stopReason: 'end_turn' });
    this.emit('session_settled', { reason: 'ok' });
    return { localPromptId: input.localPromptId ?? 'x' };
  }

  async steer(): Promise<SteerAck> { return { kind: 'injected' }; }
  async interrupt(): Promise<void> { this.emit('session_settled', { reason: 'interrupt' }); }
  async configure(patch: SessionConfigPatch): Promise<SessionConfigState> { return { ...patch, updatedAt: Date.now() }; }
  async respondToRequest(_id: string, _r: PermissionOrUserResponse): Promise<void> {}

  async readMessages() {
    return { messages: this.sent.map((t, i) => ({ role: 'user', content: t, text: t, nativeSeq: i + 1 })), hasMore: false };
  }

  async fork(): Promise<OpenSessionSpec> {
    return { cwd: this.owner.lastSpec?.cwd ?? '/tmp', resumeSessionId: this.nativeRef.sessionId };
  }

  async close(opts: { park?: boolean }): Promise<void> {
    this.closedOpts = opts;
    this.closed = true;
    const w = this.wake;
    this.wake = null;
    if (w) w();
  }

  async *subscribe(): AsyncIterable<RuntimeEvent> {
    let idx = 0;
    for (;;) {
      while (idx < this.buf.length) yield this.buf[idx++]!;
      if (this.closed) return;
      await new Promise<void>((r) => { this.wake = r; });
      if (this.closed && idx >= this.buf.length) return;
    }
  }
}

class SDriver implements AgentDriver {
  readonly kind: AgentDriver['kind'];
  readonly handles: SHandle[] = [];
  readonly specs: OpenSessionSpec[] = [];
  lastSpec?: OpenSessionSpec;
  failNextSend = false;
  capOverrides?: Partial<AgentCapabilities>;

  constructor(readonly kindName: string) {
    this.kind = kindName === 'omp-rpc' ? 'omp-rpc' : 'acp-v1';
  }

  async probe(): Promise<DriverHealth> { return { ok: true, status: 'healthy', checkedAt: Date.now() }; }

  async open(spec: OpenSessionSpec, _ctx: DriverContext): Promise<AgentSessionHandle> {
    this.lastSpec = structuredClone(spec);
    this.specs.push(structuredClone(spec));
    const h = new SHandle(this, spec.bindingId ?? 'b', spec);
    this.handles.push(h);
    return h;
  }
}

describe('switchDriver cross-harness context handoff', () => {
  it('omp→acp→omp injects Capsule exactly once per new native session, preserves continuous event seq, and parks old writers', async () => {
    const db = setupDb();
    const omp = new SDriver('omp-rpc');
    const acp = new SDriver('acp-v1');
    const service = new SessionService({
      db,
      drivers: { 'omp-rpc': omp, 'acp-v1': acp },
      computeTreeHash: async () => 'a'.repeat(40),
    });

    await service.openOrAttach({ threadId: 'th_sw', taskId: 'task_sw', cwd: '/tmp', driverKind: 'omp-rpc', mode: 'managed' });
    await service.prompt({ threadId: 'th_sw', text: 'Build feature X with strict acceptance' });
    await service.waitForSettled({ threadId: 'th_sw' });
    const firstOmpHandle = omp.handles[0]!;
    const beforeSwitchCount = firstOmpHandle.sent.length;

    const s1 = await service.switchDriver({ threadId: 'th_sw', targetDriverKind: 'acp-v1' });
    expect(s1.strategy).toBe('structured_capsule_delta');
    expect(s1.newBindingId).not.toBe(s1.oldBindingId);
    expect(s1.capsuleHash).toBeTruthy();

    const firstAcpHandle = acp.handles[0]!;
    // Exactly one prompt delivered to new native session (the Capsule)
    expect(firstAcpHandle.sent).toHaveLength(1);
    expect(firstAcpHandle.sent[0]).toContain('wb-delivery:');
    expect(firstAcpHandle.sent[0]).toContain('Build feature X');
    // Old handle not written to anymore
    expect(firstOmpHandle.sent.length).toBe(beforeSwitchCount);
    const oldRow1 = db.prepare('SELECT status, active_writer_key FROM session_bindings WHERE id = ?').get(s1.oldBindingId) as { status: string; active_writer_key: string | null };
    expect(oldRow1.active_writer_key).toBeNull();
    expect(oldRow1.status).toBe('parked');

    // Send a prompt on ACP then switch back to omp
    await service.prompt({ threadId: 'th_sw', text: 'halfway update from ACP' });
    await service.waitForSettled({ threadId: 'th_sw' });

    const s2 = await service.switchDriver({ threadId: 'th_sw', targetDriverKind: 'omp-rpc' });
    expect(s2.newBindingId).not.toBe(s1.newBindingId);
    expect(omp.handles).toHaveLength(2);
    const secondOmpHandle = omp.handles[1]!;
    expect(secondOmpHandle.sent).toHaveLength(1);
    expect(secondOmpHandle.sent[0]).toContain('wb-delivery:');
    expect(secondOmpHandle.sent[0]).toContain('halfway update from ACP');
    expect(acp.handles[0]!.sent.length).toBe(2); // 1 capsule + 1 explicit user prompt

    await service.waitForSettled({ threadId: 'th_sw' });
    await new Promise((r) => setTimeout(r, 20));

    // Every switch delivered exactly one Capsule (delivery_delivered/delivery_sent with capsuleHash = 2 total)
    const capDelivRows = db
      .prepare("SELECT payload_json FROM events WHERE thread_id = ? AND type = 'delivery_sent' AND payload_json LIKE '%capsuleHash%'")
      .all(s2.threadId) as Array<{ payload_json: string }>;
    expect(capDelivRows).toHaveLength(2);

    // Each new native session's binding config records 1 capsuleHistory entry
    for (const bid of [s1.newBindingId, s2.newBindingId]) {
      const r = db.prepare('SELECT config_json FROM session_bindings WHERE id = ?').get(bid) as { config_json: string };
      const cfg = JSON.parse(r.config_json) as { capsuleHistory?: unknown[] };
      expect(cfg.capsuleHistory).toHaveLength(1);
    }

    // Thread events seq strictly increasing; two subscribers reading same thread see identical ordered event sequence
    const evs1 = service.getThreadEvents({ threadId: 'th_sw', afterSeq: 0, limit: 500 }).events;
    for (let i = 1; i < evs1.length; i++) {
      expect(Number((evs1[i] as unknown as { seq: number }).seq)).toBeGreaterThan(Number((evs1[i - 1] as unknown as { seq: number }).seq));
    }
    const subA: string[] = [];
    const subB: string[] = [];
    const itA = service.subscribeThreadEvents({ threadId: 'th_sw', afterSeq: 0 })[Symbol.asyncIterator]();
    const itB = service.subscribeThreadEvents({ threadId: 'th_sw', afterSeq: 0 })[Symbol.asyncIterator]();
    for (let i = 0; i < evs1.length; i++) {
      const a = await itA.next();
      const b = await itB.next();
      subA.push(a.value!.eventId);
      subB.push(b.value!.eventId);
    }
    await itA.return?.();
    await itB.return?.();
    expect(subA).toEqual(subB);
    expect(subA).toEqual(evs1.map((e) => e.eventId));

    await service.closeAll();
  });

  it('throws WORKTREE_BUSY without double-writing when old binding holds background writer and refuses yield', async () => {
    const db = setupDb();
    const omp = new SDriver('omp-rpc');
    const acp = new SDriver('acp-v1');
    const service = new SessionService({ db, drivers: { 'omp-rpc': omp, 'acp-v1': acp }, computeTreeHash: async () => 'b'.repeat(40) });

    const opened = await service.openOrAttach({ threadId: 'th_busy', cwd: '/tmp', driverKind: 'omp-rpc', mode: 'managed' });
    const oldHandle = omp.handles[0]!;
    oldHandle.bgWriterActive = true;
    oldHandle.allowYield = false;
    // Provide explicit probe methods on handle instance
    (oldHandle as unknown as Record<string, unknown>).isBackgroundWriterActive = () => oldHandle.bgWriterActive;
    (oldHandle as unknown as Record<string, unknown>).canYieldWriter = () => oldHandle.allowYield;

    await expect(service.switchDriver({ threadId: 'th_busy', targetDriverKind: 'acp-v1' })).rejects.toMatchObject({ code: 'WORKTREE_BUSY' });
    expect(acp.handles).toHaveLength(0); // Never opened second writer on same worktree
    const row = db.prepare('SELECT active_writer_key, status FROM session_bindings WHERE id = ?').get(opened.bindingId) as { active_writer_key: string | null; status: string };
    expect(row.active_writer_key).toBe('wb_thread_writer:th_busy');
    expect(row.status).not.toBe('parked');
    expect(service.listLiveHandles().some((x) => x.bindingId === opened.bindingId)).toBe(true);
    await service.closeAll();
  });

  it('rolls back cleanly on capsule send failure: old binding active pointer and writer lease preserved and prompt still works', async () => {
    const db = setupDb();
    const omp = new SDriver('omp-rpc');
    const acp = new SDriver('acp-v1');
    const service = new SessionService({ db, drivers: { 'omp-rpc': omp, 'acp-v1': acp }, computeTreeHash: async () => 'c'.repeat(40) });

    const opened = await service.openOrAttach({ threadId: 'th_rb_sw', cwd: '/tmp', driverKind: 'omp-rpc', mode: 'managed' });
    await service.prompt({ threadId: 'th_rb_sw', text: 'original prompt' });
    await service.waitForSettled({ threadId: 'th_rb_sw' });

    acp.failNextSend = true;
    await expect(service.switchDriver({ threadId: 'th_rb_sw', targetDriverKind: 'acp-v1' })).rejects.toMatchObject({ code: 'INFRA_ERROR' });

    const oldRow = db.prepare('SELECT active_writer_key, status FROM session_bindings WHERE id = ?').get(opened.bindingId) as { active_writer_key: string | null; status: string };
    expect(oldRow.active_writer_key).toBe('wb_thread_writer:th_rb_sw');
    expect(['active', 'idle']).toContain(oldRow.status);
    expect(service.listLiveHandles().some((x) => x.bindingId === opened.bindingId)).toBe(true);

    const failNotices = db
      .prepare("SELECT COUNT(*) AS c FROM events WHERE thread_id = 'th_rb_sw' AND type = 'binding_state_changed' AND payload_json LIKE '%switch_failed%'")
      .get() as { c: number };
    expect(failNotices.c).toBeGreaterThanOrEqual(1);

    // New failed binding is closed and holds no writer lease
    const leaked = db.prepare('SELECT COUNT(*) AS c FROM session_bindings WHERE thread_id = ? AND status = ?').get('th_rb_sw', 'closed') as { c: number };
    expect(leaked.c).toBe(1);

    // Old binding still prompts fine
    const p = await service.prompt({ threadId: 'th_rb_sw', text: 'after failed switch' });
    expect(p.bindingId).toBe(opened.bindingId);
    await service.closeAll();
  });

  it('native_resume_or_load strategy resumes native session without full capsule re-injection; forkThread creates child thread', async () => {
    const db = setupDb();
    const omp = new SDriver('omp-rpc');
    const service = new SessionService({ db, drivers: { 'omp-rpc': omp }, computeTreeHash: async () => 'd'.repeat(40) });

    const o1 = await service.openOrAttach({ threadId: 'th_nat', cwd: '/tmp', driverKind: 'omp-rpc', mode: 'managed' });
    const firstNativeId = omp.handles[0]!.nativeRef.sessionId;
    await service.prompt({ threadId: 'th_nat', text: 'initial' });
    await service.waitForSettled({ threadId: 'th_nat' });

    const sw = await service.switchDriver({ threadId: 'th_nat', targetDriverKind: 'omp-rpc', strategy: 'native_resume_or_load' });
    expect(sw.strategy).toBe('native_resume_or_load');
    expect(omp.specs[omp.specs.length - 1]!.resumeSessionId).toBe(firstNativeId);
    // Native resume handle receives NO capsule prompt
    expect(omp.handles[1]!.sent).toHaveLength(0);
    void o1;

    const forked = await service.forkThread({ threadId: 'th_nat', targetDriverKind: 'omp-rpc' });
    expect(forked.parentThreadId).toBe('th_nat');
    expect(forked.threadId).not.toBe('th_nat');
    const childThread = db.prepare('SELECT parent_thread_id FROM threads WHERE id = ?').get(String(forked.threadId)) as { parent_thread_id: string };
    expect(childThread.parent_thread_id).toBe('th_nat');
    await service.closeAll();
  });
});
