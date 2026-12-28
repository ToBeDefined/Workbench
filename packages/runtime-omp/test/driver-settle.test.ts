import fs from 'node:fs';
import path from 'node:path';
import { PassThrough } from 'node:stream';
import type { ChildProcess } from 'node:child_process';
import { describe, expect, it } from 'vitest';
import type { DriverContext } from '@wb/contracts/agent';
import { RuntimeEventSchema, type RuntimeEvent } from '@wb/contracts/runtime-event';
import { OmpRpcClient } from '@wb/runtime-omp/client';
import { OmpSessionHandle } from '@wb/runtime-omp/session';
import { OmpRpcError } from '@wb/runtime-omp/errors';
import type { OmpManagedProcess } from '@wb/runtime-omp/launch';
import { OMP_RPC_CAPABILITIES } from '@wb/runtime-omp/driver';
import { createDefaultHostBridge } from '@wb/runtime-omp/host-port';
import { buildOverlayObject } from '@wb/runtime-omp/overlay';
import { OmpEventMapper } from '@wb/runtime-omp/event-map';

const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..', '..');
const FIXTURE_DIR = path.join(REPO_ROOT, 'packages', 'testkit', 'fixtures', 'omp-19.8.15');
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function waitUntil(pred: () => boolean, ms = 3000, label = 'condition'): Promise<void> {
  const t0 = Date.now();
  while (!pred()) {
    if (Date.now() - t0 > ms) throw new Error(`waitUntil timeout: ${label}`);
    await sleep(5);
  }
}

function loadInFrames(name: string): Record<string, unknown>[] {
  return fs.readFileSync(path.join(FIXTURE_DIR, name), 'utf8').split('\n').filter(Boolean)
    .map((l) => JSON.parse(l) as { dir: string; frame: Record<string, unknown> })
    .filter((e) => e.dir === 'in')
    .map((e) => e.frame);
}

class SettleWireHarness {
  stdout = new PassThrough();
  stdin = new PassThrough();
  stderr = new PassThrough();
  sentToOmp: Record<string, unknown>[] = [];
  getStateResponses: Array<Record<string, unknown>> = [];
  defaultGetState = { isSettled: true, hasPendingAsyncWork: false, isStreaming: false, isCompacting: false, queuedMessageCount: 0 };
  private lineBuf = '';
  private exitResolved = false;
  private resolveExit!: (v: { code: number | null; signal: NodeJS.Signals | null }) => void;
  private exitedPromise: Promise<{ code: number | null; signal: NodeJS.Signals | null }>;
  fakeProc: OmpManagedProcess;
  terminateCalls = 0;
  abortCalls = 0;
  onPromptCommand?: (f: Record<string, unknown>) => void;

  constructor() {
    this.exitedPromise = new Promise((r) => { this.resolveExit = r; });
    this.stdout.resume();
    this.stderr.resume();
    this.stdin.on('data', (d) => {
      this.lineBuf += d.toString('utf8');
      let idx;
      while ((idx = this.lineBuf.indexOf('\n')) >= 0) {
        const line = this.lineBuf.slice(0, idx);
        this.lineBuf = this.lineBuf.slice(idx + 1);
        if (!line.trim()) continue;
        const f = JSON.parse(line) as Record<string, unknown>;
        this.sentToOmp.push(f);
        this.respond(f);
      }
    });
    this.stdin.on('end', () => this.pushExit({ code: 0, signal: null }));
    this.stdin.resume();

    this.fakeProc = {
      child: {} as ChildProcess,
      pid: 777,
      pgid: 777,
      stdout: this.stdout,
      stderr: this.stderr,
      stdin: this.stdin,
      exited: this.exitedPromise,
      terminate: async () => {
        this.terminateCalls += 1;
        this.pushExit({ code: null, signal: 'SIGKILL' });
        return this.exitedPromise;
      },
    };
  }

  pushExit(info: { code: number | null; signal: NodeJS.Signals | null }): void {
    if (this.exitResolved) return;
    this.exitResolved = true;
    this.resolveExit(info);
  }

  send(f: Record<string, unknown>): void {
    this.stdout.write(JSON.stringify(f) + '\n');
  }

  sendAll(frames: Record<string, unknown>[]): void {
    for (const f of frames) this.send(f);
  }

  private respond(f: Record<string, unknown>): void {
    const id = f.id as string;
    if (f.type === 'negotiate_protocol') {
      this.send({ type: 'response', id, command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } });
      return;
    }
    if (f.type === 'get_state') {
      const next = this.getStateResponses.length > 0 ? this.getStateResponses.shift()! : this.defaultGetState;
      this.send({ type: 'response', id, command: 'get_state', success: true, data: { sessionId: 's1', model: { provider: 'demo', id: 'demo' }, ...next } });
      return;
    }
    if (f.type === 'abort') {
      this.abortCalls += 1;
      this.send({ type: 'response', id, command: 'abort', success: true });
      return;
    }
    if (f.type === 'prompt') {
      this.onPromptCommand?.(f);
      if (!this.onPromptCommand) this.send({ type: 'response', id, command: 'prompt', success: true });
      return;
    }
    if (f.type === 'steer') {
      this.send({ type: 'response', id, command: 'steer', success: true });
      return;
    }
    this.send({ type: 'response', id, command: String(f.type), success: true, data: {} });
  }

  async createSession(handleOpts: Record<string, unknown> = {}, ctxExtra: Partial<DriverContext> = {}): Promise<{ handle: OmpSessionHandle; emitted: RuntimeEvent[] }> {
    this.send({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1, 2], maxFrameBytes: 1048576, maxReassembledFrameBytes: 67108864 });
    const client = await OmpRpcClient.connect({ stdout: this.stdout, stdin: this.stdin, stderr: this.stderr, exited: this.exitedPromise.then((e) => ({ code: e.code, ...(e.signal ? { signal: e.signal } : {}) })) }, { handshakeTimeoutMs: 2000 });
    const handle = new OmpSessionHandle({
      bindingId: 'bind-settle-test',
      spec: { cwd: '/tmp/settle-repo' },
      ctx: { principalId: 'p1', ...ctxExtra },
      client,
      proc: this.fakeProc,
      bridge: createDefaultHostBridge(),
      capabilities: OMP_RPC_CAPABILITIES,
      ...handleOpts,
    });
    const emitted: RuntimeEvent[] = [];
    void (async () => {
      for await (const ev of handle.subscribe()) {
        RuntimeEventSchema.parse(ev);
        emitted.push(ev);
      }
    })();
    await handle.initialize();
    await handle.whenFramesDrained();
    return { handle, emitted };
  }

  cleanup(): void {
    this.pushExit({ code: 0, signal: null });
    this.stdout.destroy();
    this.stdin.destroy();
    this.stderr.destroy();
  }
}

function scenarioInNoStartup(name: string): Record<string, unknown>[] {
  return loadInFrames(name).filter((f) => {
    if (f.type === 'ready') return false;
    if (f.type === 'response') return f.command === 'prompt';
    return true;
  });
}

describe('Settle state machine with prompt_result(sessionSettled=false) and session_settled', () => {
  it('fixture 03 + interleaved subagent events: streams turn/subagent events and reports logical_idle ONLY at final session_settled', async () => {
    const h = new SettleWireHarness();
    const { handle, emitted } = await h.createSession({ getStateConfirmOnSettled: true, getStateConfirmTimeoutMs: 1000 });
    const frames = scenarioInNoStartup('03-background-wake.jsonl');
    const prIdx = frames.findIndex((f) => f.type === 'prompt_result' && f.sessionSettled === false);
    const ssIdx = frames.findIndex((f, i) => i > prIdx && f.type === 'session_settled');
    expect(prIdx).toBeGreaterThan(0);
    expect(ssIdx).toBeGreaterThan(prIdx);

    // Feed up through prompt_result(sessionSettled=false)
    h.sendAll(frames.slice(0, prIdx + 1));
    await handle.whenFramesDrained();

    const beforeCount = emitted.length;
    const typesUpToPR = emitted.map((e) => e.type);
    expect(typesUpToPR).not.toContain('session_settled');
    expect(typesUpToPR).toContain('turn_completed'); // prompt_result turn_completed is fine, NOT logical_idle session_settled
    expect(handle.settleTracker.isLogicalIdle).toBe(false);

    // Feed post-prompt_result frames BEFORE the final session_settled, plus synthetic subagent_* and wake events
    const midFrames = frames.slice(prIdx + 1, ssIdx);
    const subagentFrame = { type: 'subagent_lifecycle', payload: { id: 'child-1', agent: 'scout', agentSource: 'bundled', status: 'started', index: 0, description: 'background scout' } };
    h.sendAll([subagentFrame, ...midFrames.slice(0, 2)]);
    await handle.whenFramesDrained();

    const beforeSs = emitted.length;
    expect(beforeSs).toBeGreaterThan(beforeCount);
    const midTypes = emitted.slice(beforeCount).map((e) => e.type);
    expect(midTypes).toContain('subagent_announced');
    expect(midTypes).toContain('subagent_state_changed');
    expect(midTypes).not.toContain('session_settled'); // still not logical idle!
    expect(handle.settleTracker.isLogicalIdle).toBe(false);

    // Also stream subagent_progress (must map to subagent_message and still not settle)
    h.send({ type: 'subagent_progress', payload: { index: 0, agent: 'scout', task: 'scan', progress: { step: 1 } } });
    await handle.whenFramesDrained();
    expect(emitted.some((e) => e.type === 'subagent_message')).toBe(true);
    expect(emitted.filter((e) => e.type === 'session_settled')).toHaveLength(0);

    // Now feed the final frames including session_settled; get_state confirms isSettled && !hasPendingAsyncWork
    h.sendAll(frames.slice(ssIdx));
    await handle.whenFramesDrained();
    await waitUntil(() => emitted.filter((e) => e.type === 'session_settled').length === 1, 2000, 'final session_settled RuntimeEvent');

    expect(handle.settleTracker.isLogicalIdle).toBe(true);
    const ssIdxInEvents = emitted.findIndex((e) => e.type === 'session_settled');
    const subMsgIdx = emitted.findIndex((e) => e.type === 'subagent_message');
    expect(subMsgIdx).toBeGreaterThanOrEqual(0);
    expect(subMsgIdx).toBeLessThan(ssIdxInEvents); // subagent events arrived before logical_idle

    await handle.close({ park: false });
    h.cleanup();
  });

  it('session_settled frame is NOT trusted as idle when get_state cross-check reports pending async work', async () => {
    const h = new SettleWireHarness();
    const { handle, emitted } = await h.createSession({ getStateConfirmOnSettled: true, getStateConfirmTimeoutMs: 1000 });
    h.send({ type: 'agent_start' });
    h.send({ type: 'prompt_result', id: 'p_x', agentInvoked: true, status: 'completed', sessionSettled: false });
    await handle.whenFramesDrained();
    expect(emitted.filter((e) => e.type === 'session_settled')).toHaveLength(0);

    // First session_settled arrives prematurely while get_state says background work still pending
    h.getStateResponses.push({ isSettled: false, hasPendingAsyncWork: true, isStreaming: false });
    h.send({ type: 'session_settled' });
    await handle.whenFramesDrained();
    await sleep(30);
    expect(emitted.filter((e) => e.type === 'session_settled')).toHaveLength(0);
    expect(handle.settleTracker.isLogicalIdle).toBe(false);

    // Later genuine session_settled with clean get_state settles
    h.getStateResponses.push({ isSettled: true, hasPendingAsyncWork: false, isStreaming: false });
    h.send({ type: 'session_settled' });
    await handle.whenFramesDrained();
    await waitUntil(() => emitted.filter((e) => e.type === 'session_settled').length === 1, 2000, 'confirmed session_settled');

    await handle.close({ park: false });
    h.cleanup();
  });

  it('prompt_result(sessionSettled=true) emits session_settled even without a trailing session_settled frame (slash command semantics)', async () => {
    const h = new SettleWireHarness();
    const { handle, emitted } = await h.createSession();
    h.send({ type: 'prompt_result', id: 'cmd-local', agentInvoked: false, status: 'completed', sessionSettled: true });
    await handle.whenFramesDrained();
    expect(emitted.filter((e) => e.type === 'session_settled')).toHaveLength(1);
    await handle.close({ park: false });
    h.cleanup();
  });

  it('steer on idle returns prompt_required without losing/swallowing text, and returns injected only during active streaming', async () => {
    const h = new SettleWireHarness();
    const { handle } = await h.createSession();

    const idleAck = await handle.steer({ text: 'important steering text' }, new AbortController().signal);
    expect(idleAck.kind).toBe('prompt_required');
    if (idleAck.kind === 'prompt_required') expect(idleAck.reason).toBeTruthy();
    expect(h.sentToOmp.filter((f) => f.type === 'steer')).toHaveLength(0); // text NOT consumed or queued silently

    // Simulate active streaming turn
    h.send({ type: 'agent_start' });
    await handle.whenFramesDrained();
    const activeAck = await handle.steer({ text: 'important steering text' }, new AbortController().signal);
    expect(activeAck).toEqual({ kind: 'injected' });
    const steerSent = h.sentToOmp.find((f) => f.type === 'steer');
    expect(steerSent?.message).toBe('important steering text');

    await handle.close({ park: false });
    h.cleanup();
  });

  it('send rejects new prompts during interrupt, and interrupt resolves only after prompt_result aborted / settled confirmation', async () => {
    const h = new SettleWireHarness();
    // Custom prompt responder: send response ack only, turn stays running until abort is requested
    h.onPromptCommand = (f) => {
      h.send({ type: 'response', id: f.id, command: 'prompt', success: true });
      h.send({ type: 'agent_start' });
    };
    const { handle } = await h.createSession({ interruptTimeoutMs: 2000 });
    const ack = await handle.send({ text: 'long running work' }, new AbortController().signal);
    expect(ack.nativePromptId).toBeTruthy();
    await handle.whenFramesDrained();

    const interruptP = handle.interrupt('user_cancel');
    await sleep(30); // interrupt is awaiting abort/settle

    // While interrupting, new prompt must be blocked
    await expect(handle.send({ text: 'too early' }, new AbortController().signal)).rejects.toMatchObject({
      domainCode: 'CANCELLED',
      reasonCode: 'interrupt_in_progress',
    });

    // Simulate omp abort unwind sequence (spike-verified shape: prompt_result aborted + session_settled)
    const promptId = ack.nativePromptId!;
    h.send({ type: 'prompt_result', id: promptId, agentInvoked: true, status: 'aborted', sessionSettled: true });
    h.send({ type: 'session_settled' });
    await interruptP;

    expect(h.abortCalls).toBe(1);
    expect(handle.settleTracker.isLogicalIdle).toBe(true);
    expect((handle as unknown as { state: string }).state).toBe('open'); // interrupt completes and session remains usable

    // Session can accept a new prompt after interrupt completes
    const nextAck = await handle.send({ text: 'after interrupt' }, new AbortController().signal);
    expect(nextAck.nativePromptId).toBeTruthy();

    await handle.close({ park: false });
    h.cleanup();
  });

  it('close({park:true}) detaches handle WITHOUT killing or ending child stdin; close({park:false}) ends stdin and waits for exit', async () => {
    const h = new SettleWireHarness();
    const { handle } = await h.createSession();
    await handle.close({ park: true });
    expect(h.terminateCalls).toBe(0);
    expect(handle.state).toBe('closed');
    // Child stdin still writable (not ended)
    expect((h.stdin as unknown as { writableEnded: boolean }).writableEnded).toBe(false);
    await expect(handle.send({ text: 'x' }, new AbortController().signal)).rejects.toBeInstanceOf(OmpRpcError);
    h.pushExit({ code: 0, signal: null });
    h.cleanup();

    const h2 = new SettleWireHarness();
    const { handle: handle2 } = await h2.createSession();
    await handle2.close({ park: false });
    expect((h2.stdin as unknown as { writableEnded: boolean }).writableEnded).toBe(true);
    expect(handle2.state).toBe('closed');
    h2.cleanup();
  });

  it('capability flags respect allowNativeGoal and event-mapper covers compaction/retry/model/cost-usage mappings', async () => {
    const overlayOff = buildOverlayObject({ allowNativeGoal: false });
    expect(overlayOff.goal).toBeUndefined();
    expect(OMP_RPC_CAPABILITIES.hostTools).toBe(true);
    expect(OMP_RPC_CAPABILITIES.hostUriSchemes).toBe(true);
    expect(OMP_RPC_CAPABILITIES.goalNativeContinuation).toBe(false);

    const mapper = new OmpEventMapper();
    const comp = mapper.mapFrame({ type: 'auto_compaction_end', aborted: false, result: { summary: 'compressed summary' } });
    expect(comp.some((d) => d.type === 'context_compaction')).toBe(true);
    const retry = mapper.mapFrame({ type: 'auto_retry_start', attempt: 1, maxAttempts: 3, delayMs: 500, errorMessage: 'rate limit' });
    expect(retry.some((d) => d.type === 'extension_notice' && d.method === 'auto_retry_start')).toBe(true);
    const mc = mapper.mapFrame({ type: 'config_update', model: { provider: 'openai', id: 'gpt-5' } });
    expect(mc.some((d) => d.type === 'model_changed' && d.model === 'openai/gpt-5')).toBe(true);
    const goal = mapper.mapFrame({ type: 'goal_updated', goal: { objective: 'ship feature', status: 'active' } });
    expect(goal.some((d) => d.type === 'plan_updated')).toBe(true);
  });
});
