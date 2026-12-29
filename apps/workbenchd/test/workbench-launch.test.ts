import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { CONSERVATIVE_CAPABILITIES } from '@wb/contracts/capabilities';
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
import { UdsClient } from '@wb/protocol/uds-client';
import { closeAllHostLockConnections } from '@wb/workspace/pool/host-lock';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';

const tmpDirs: string[] = [];
const runtimes: DaemonRuntime[] = [];
const clients: UdsClient[] = [];

afterEach(async () => {
  while (clients.length) {
    try { await clients.pop()!.close(); } catch {}
  }
  while (runtimes.length) {
    try { await runtimes.pop()!.stop({ graceMs: 3_000 }); } catch {}
  }
  closeAllHostLockConnections();
  while (tmpDirs.length) {
    try { fs.rmSync(tmpDirs.pop()!, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 }); } catch {}
  }
});

function makeTmp(prefix = 'wb-wbl-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tmpDirs.push(d);
  return d;
}

async function waitUntil(pred: () => boolean, timeoutMs = 5_000, label = 'condition'): Promise<void> {
  const t0 = Date.now();
  for (;;) {
    if (pred()) return;
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitUntil timeout: ${label}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

function writeFakeOmp(dir: string): string {
  const bin = path.join(dir, 'fake-omp');
  fs.writeFileSync(
    bin,
    `#!/usr/bin/env node
if (process.argv.includes('--version')) { process.stdout.write('omp/19.8.15\\n'); process.exit(0); }
process.stdout.write(JSON.stringify({ type: 'ready', protocolVersion: 1 }) + '\\n');
process.stdin.on('end', () => process.exit(0));
process.on('SIGTERM', () => process.exit(0));
`,
    { mode: 0o755 },
  );
  return bin;
}

class StubHandle implements AgentSessionHandle {
  readonly bindingId: string;
  readonly nativeRef: { sessionId: string };
  readonly capabilities = { ...CONSERVATIVE_CAPABILITIES, persistence: 'session_id' as const, nativeFork: 'whole' as const };
  readonly received: string[] = [];
  closedFlag = false;
  private buf: RuntimeEvent[] = [];
  private wake: (() => void) | null = null;
  private seq = 0;

  constructor(bindingId: string, nativeId: string) {
    this.bindingId = bindingId;
    this.nativeRef = { sessionId: nativeId };
  }

  private push(type: string, fields: Record<string, unknown> = {}) {
    const ev = { type, eventId: `ev_${this.nativeRef.sessionId}_${++this.seq}`, bindingId: this.bindingId, nativeSeq: this.seq, occurredAt: Date.now(), ...fields } as unknown as RuntimeEvent;
    this.buf.push(ev);
    const w = this.wake;
    this.wake = null;
    if (w) w();
  }

  async send(input: PromptInput): Promise<{ localPromptId: string }> {
    const text = input.text ?? '';
    this.received.push(text);
    this.push('turn_started');
    this.push('message_completed', { messageId: 'm1', role: 'assistant', text: `reply:${text}` });
    this.push('turn_completed', { stopReason: 'end_turn' });
    this.push('session_settled', { reason: 'done' });
    return { localPromptId: input.localPromptId ?? 'lp' };
  }

  async steer(): Promise<SteerAck> { return { kind: 'injected' }; }
  async interrupt(): Promise<void> { this.push('session_settled', { reason: 'interrupt' }); }
  async configure(p: SessionConfigPatch): Promise<SessionConfigState> { return { ...p, updatedAt: Date.now() }; }
  async respondToRequest(_id: string, _r: PermissionOrUserResponse): Promise<void> {}
  async readMessages() {
    return { messages: this.received.map((t, i) => ({ role: 'user', content: t, nativeSeq: i + 1 })), hasMore: false };
  }
  async close(): Promise<void> {
    this.closedFlag = true;
    const w = this.wake;
    this.wake = null;
    if (w) w();
  }
  async *subscribe(): AsyncIterable<RuntimeEvent> {
    let i = 0;
    for (;;) {
      while (i < this.buf.length) yield this.buf[i++]!;
      if (this.closedFlag) return;
      await new Promise<void>((r) => { this.wake = r; });
    }
  }
}

class StubDriver implements AgentDriver {
  readonly kind = 'omp-rpc' as const;
  readonly handles: StubHandle[] = [];
  async probe(): Promise<DriverHealth> { return { ok: true, status: 'healthy', checkedAt: Date.now() }; }
  async open(spec: OpenSessionSpec, _ctx: DriverContext): Promise<AgentSessionHandle> {
    const h = new StubHandle(spec.bindingId ?? 'b', `nat_${this.handles.length + 1}`);
    this.handles.push(h);
    return h;
  }
}

describe('workbench.launch unified task launch RPC', () => {
  it('launches a session task end-to-end with idempotency and supports autoStart=false, task reuse and workflow routing', async () => {
    const home = makeTmp();
    const cwd = makeTmp();
    const ompBin = writeFakeOmp(home);
    const driver = new StubDriver();
    const rt = await startDaemon({
      workbenchHome: home,
      socketPath: path.join(home, 'd.sock'),
      ompBinaryPath: ompBin,
      sessionServiceDrivers: { 'omp-rpc': driver },
      m2: { disablePolicyHook: true },
    });
    runtimes.push(rt);

    const c = new UdsClient({ socketPath: rt.socketPath, requestTimeoutMs: 15_000 });
    clients.push(c);
    await c.connect(5_000);

    const r1 = await c.request<{ taskId: string; threadId: string; bindingId: string; mode: string; status: string; reused: boolean }>(
      'workbench.launch',
      {
        goal: '实现一个演示功能（测试桩）',
        cwd,
        mode: 'session',
        driverKind: 'omp-rpc',
        idempotencyKey: 'launch-idem-001',
      },
    );
    expect(r1.taskId).toBeTruthy();
    expect(r1.threadId).toBeTruthy();
    expect(r1.mode).toBe('session');
    expect(r1.reused).toBe(false);
    await waitUntil(() => driver.handles.some((h) => h.received.length === 1), 5_000, 'driver received prompt');
    const handle = driver.handles[0]!;
    expect(handle.received[0]).toContain('实现一个演示功能（测试桩）');

    const r1Dup = await c.request<{ taskId: string; threadId: string; reused: boolean }>('workbench.launch', {
      goal: '实现一个演示功能（测试桩）',
      cwd,
      mode: 'session',
      driverKind: 'omp-rpc',
      idempotencyKey: 'launch-idem-001',
    });
    expect(r1Dup.taskId).toBe(r1.taskId);
    expect(r1Dup.threadId).toBe(r1.threadId);
    expect(r1Dup.reused).toBe(true);
    expect(driver.handles).toHaveLength(1);
    expect(handle.received).toHaveLength(1);

    const got = await c.request<{ task: { id: string; objective: string } }>('task.get', { taskId: r1.taskId });
    expect(got.task.id).toBe(r1.taskId);
    expect(got.task.objective).toBe('实现一个演示功能（测试桩）');

    const noAuto = await c.request<{ taskId: string; status: string; threadId?: string }>('workbench.launch', {
      goal: '只建任务不执行',
      cwd,
      mode: 'session',
      autoStart: false,
      idempotencyKey: 'launch-idem-noauto',
    });
    expect(noAuto.taskId).toBeTruthy();
    expect(noAuto.status).toBe('ready');
    expect(noAuto.threadId).toBeUndefined();
    expect(driver.handles).toHaveLength(1);

    const reusedTaskLaunch = await c.request<{ taskId: string; threadId: string }>('workbench.launch', {
      goal: '在已有任务上追加执行',
      taskId: noAuto.taskId,
      cwd,
      mode: 'session',
      driverKind: 'omp-rpc',
    });
    expect(reusedTaskLaunch.taskId).toBe(noAuto.taskId);
    expect(reusedTaskLaunch.threadId).toBeTruthy();
    await waitUntil(() => driver.handles.reduce((acc, h) => acc + h.received.length, 0) === 2, 5_000, 'second prompt delivered');

    const wfCalls: Array<Record<string, unknown>> = [];
    const m3 = rt.m3Services!;
    const origStart = m3.workflowManager.start.bind(m3.workflowManager);
    m3.workflowManager.start = (async (input: Record<string, unknown>) => {
      wfCalls.push(input);
      return { runId: 'wfr_test_launch_1', status: 'running' };
    }) as typeof m3.workflowManager.start;
    try {
      const wf = await c.request<{ taskId: string; workflowRunId?: string; mode: string; status: string }>('workbench.launch', {
        goal: '走端到端工作流',
        cwd,
        mode: 'workflow',
        driverKind: 'omp-rpc',
        isolationMode: 'pool',
        commands: { unit: ['pnpm', 'test'] },
      });
      expect(wf.mode).toBe('workflow');
      expect(wf.workflowRunId).toBe('wfr_test_launch_1');
      expect(wf.status).toBe('running');
      expect(wfCalls).toHaveLength(1);
      expect(wfCalls[0]).toMatchObject({
        template: 'end-to-end',
        task: '走端到端工作流',
        taskId: wf.taskId,
        cwd,
        driverKind: 'omp-rpc',
        commands: { unit: ['pnpm', 'test'] },
      });
      expect((wfCalls[0]!.inputs as Record<string, unknown>).isolationMode).toBe('pool');
    } finally {
      m3.workflowManager.start = origStart;
    }
  }, 30_000);
});
