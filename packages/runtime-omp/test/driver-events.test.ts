import fs from 'node:fs';
import path from 'node:path';
import { PassThrough } from 'node:stream';
import type { ChildProcess } from 'node:child_process';
import { describe, expect, it } from 'vitest';
import type { DriverContext, PermissionOrUserResponse } from '@wb/contracts/agent';
import { RuntimeEventSchema, type RuntimeEvent } from '@wb/contracts/runtime-event';
import type { PolicyDecision } from '@wb/contracts/policy';
import { OmpRpcClient } from '@wb/runtime-omp/client';
import { OmpSessionHandle } from '@wb/runtime-omp/session';
import type { OmpManagedProcess } from '@wb/runtime-omp/launch';
import { OMP_RPC_CAPABILITIES } from '@wb/runtime-omp/driver';
import {
  createDefaultHostBridge,
  type HostToolBridge,
  type HostToolCallContext,
  type HostToolCallInput,
  type HostToolResult,
} from '@wb/runtime-omp/host-port';
import { buildExtensionUiResponsePayload } from '@wb/runtime-omp/host-calls';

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

function loadEntries(name: string): Array<{ dir: string; frame: Record<string, unknown> }> {
  return fs.readFileSync(path.join(FIXTURE_DIR, name), 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l) as { dir: string; frame: Record<string, unknown> });
}

class WireHarness {
  stdout = new PassThrough();
  stdin = new PassThrough();
  stderr = new PassThrough();
  sentToOmp: Record<string, unknown>[] = [];
  terminateCalls = 0;
  getStateCalls = 0;
  autoRespondCommands = true;
  policyDecision?: PolicyDecision;
  getStateOverrides: Record<string, unknown> = {};
  private lineBuf = '';
  private exitResolved = false;
  private resolveExit!: (v: { code: number | null; signal: NodeJS.Signals | null }) => void;
  readonly exitedPromise: Promise<{ code: number | null; signal: NodeJS.Signals | null }>;
  fakeProc: OmpManagedProcess;
  bridge: HostToolBridge;
  ctxOverrides: Partial<DriverContext> = {};
  handleOpts: Record<string, unknown> = {};

  constructor(bridge?: HostToolBridge) {
    this.bridge = bridge ?? createDefaultHostBridge();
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
        this.handleAutoRespond(f);
      }
    });
    this.stdin.on('end', () => {
      this.pushExit({ code: 0, signal: null });
    });
    this.stdin.resume();

    this.fakeProc = {
      child: {} as ChildProcess,
      pid: 424242,
      pgid: 424242,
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

  private handleAutoRespond(f: Record<string, unknown>): void {
    if (!this.autoRespondCommands) return;
    if (f.type === 'response' || f.type === 'extension_ui_response' || f.type === 'host_tool_result' || f.type === 'host_tool_update' || f.type === 'host_uri_result') return;
    const id = f.id as string;
    switch (f.type) {
      case 'negotiate_protocol':
        this.send({ type: 'response', id, command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } });
        return;
      case 'get_state': {
        this.getStateCalls += 1;
        this.send({
          type: 'response', id, command: 'get_state', success: true,
          data: {
            sessionId: 'sess-wire-1', sessionFile: '/tmp/sess-wire-1.jsonl',
            model: { provider: 'demo', id: 'demo' }, thinkingLevel: 'off',
            isStreaming: false, isSettled: true, hasPendingAsyncWork: false, isCompacting: false, queuedMessageCount: 0,
            ...this.getStateOverrides,
          },
        });
        return;
      }
      case 'set_model':
        this.send({ type: 'response', id, command: 'set_model', success: true, data: {} });
        return;
      case 'set_thinking_level':
        this.send({ type: 'response', id, command: 'set_thinking_level', success: true, data: { level: f.level } });
        return;
      case 'get_messages_page':
        if (f.cursor === 'stale-token') {
          this.send({ type: 'response', id, command: 'get_messages_page', success: false, code: 'stale_cursor', error: 'stale cursor token' });
        } else {
          this.send({ type: 'response', id, command: 'get_messages_page', success: true, data: {
            messages: [{ role: 'assistant', content: [{ type: 'text', text: 'fresh message' }], messageId: 'm-fresh' }],
            nextCursor: 'cursor-page-2', hasMore: true,
          } });
        }
        return;
      case 'abort':
        // Default minimal abort response (tests needing prompt_result frame feed it explicitly)
        this.send({ type: 'response', id, command: 'abort', success: true });
        return;
      default:
        this.send({ type: 'response', id, command: String(f.type), success: true, data: f.type === 'set_host_tools' ? { toolNames: ((f.tools as Array<{ name: string }>) || []).map((t) => t.name) } : f.type === 'set_host_uri_schemes' ? { schemes: ((f.schemes as Array<{ scheme: string }>) || []).map((s) => s.scheme) } : f.type === 'set_ask_dialog' ? { enabled: true } : {} });
    }
  }

  send(frame: Record<string, unknown>): void {
    this.stdout.write(JSON.stringify(frame) + '\n');
  }

  sendNdjson(frames: Record<string, unknown>[], sliceSize?: number): void {
    const buf = Buffer.from(frames.map((f) => JSON.stringify(f) + '\n').join(''), 'utf8');
    if (!sliceSize) {
      this.stdout.write(buf);
      return;
    }
    for (let off = 0; off < buf.length; off += sliceSize) {
      this.stdout.write(buf.subarray(off, Math.min(buf.length, off + sliceSize)));
    }
  }

  async connectAndCreate(opts: { bridge?: HostToolBridge; ctxOverrides?: Partial<DriverContext>; handleOpts?: Record<string, unknown> } = {}): Promise<{ client: OmpRpcClient; handle: OmpSessionHandle; emitted: RuntimeEvent[]; errors: string[] }> {
    if (opts.bridge) this.bridge = opts.bridge;
    if (opts.ctxOverrides) this.ctxOverrides = { ...this.ctxOverrides, ...opts.ctxOverrides };
    if (opts.handleOpts) this.handleOpts = { ...this.handleOpts, ...opts.handleOpts };

    this.send({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1, 2], maxFrameBytes: 1024 * 1024, maxReassembledFrameBytes: 64 * 1024 * 1024 });
    const client = await OmpRpcClient.connect({
      stdout: this.stdout,
      stdin: this.stdin,
      stderr: this.stderr,
      exited: this.exitedPromise.then((e) => ({ code: e.code, ...(e.signal ? { signal: e.signal } : {}) })),
    }, { handshakeTimeoutMs: 2000 });

    const errors: string[] = [];
    const ctx: DriverContext = {
      principalId: 'test-principal',
      logger: {
        debug() {}, info() {},
        warn(msg: string) { errors.push(msg); },
        error(msg: string) { errors.push(msg); },
      },
      ...this.ctxOverrides,
    };

    const handle = new OmpSessionHandle({
      bindingId: 'bind-test-1',
      spec: { cwd: '/tmp/fake-repo' },
      ctx,
      client,
      proc: this.fakeProc,
      bridge: this.bridge,
      capabilities: OMP_RPC_CAPABILITIES,
      ...this.handleOpts,
    });

    const emitted: RuntimeEvent[] = [];
    const collect = (async () => {
      for await (const ev of handle.subscribe()) {
        // Assert every emitted RuntimeEvent conforms to the canonical frozen Zod schema
        const check = RuntimeEventSchema.safeParse(ev);
        if (!check.success) throw new Error(`Invalid RuntimeEvent emitted: ${check.error.message} for ${JSON.stringify(ev).slice(0, 300)}`);
        emitted.push(ev);
      }
    })();
    void collect.catch(() => {});

    await handle.initialize();
    await handle.whenFramesDrained();
    return { client, handle, emitted, errors };
  }

  async drain(handle: OmpSessionHandle): Promise<void> {
    await handle.whenFramesDrained();
    await sleep(20);
  }

  cleanup(): void {
    this.pushExit({ code: 0, signal: null });
    this.stdout.destroy();
    this.stdin.destroy();
    this.stderr.destroy();
  }
}

function isScenarioFixtureFrame(f: Record<string, unknown>): boolean {
  // Skip startup-only frames already produced by harness handshake and non-scenario command responses
  if (f.type === 'ready') return false;
  if (f.type === 'response') return f.command === 'prompt';
  return true;
}

describe('OmpSessionHandle fixture replay (real Spike fixtures through real client + session)', () => {
  it('replays 8 Spike scenario fixtures producing schema-valid canonical RuntimeEvents', async () => {
    const fixtureFiles = [
      '01-ready-handshake.jsonl',
      '02-prompt-settled.jsonl',
      '03-background-wake.jsonl',
      '04-host-tools.jsonl',
      '05-host-uri.jsonl',
      '06-ask-dialog.jsonl',
      '07-approval-select.jsonl',
      '08-large-frame-chunk.jsonl',
    ];

    for (const file of fixtureFiles) {
      const entries = loadEntries(file);
      const h = new WireHarness();

      if (file === '04-host-tools.jsonl') {
        h.bridge = createDefaultHostBridge({
          listDefinitions: () => [{ name: 'host_probe_echo', description: 'echo', loadMode: 'essential', parameters: { type: 'object', properties: { text: { type: 'string' } } } }],
          call: async (input: HostToolCallInput) => {
            if (input.arguments.text === 'slow-call') return new Promise<HostToolResult>(() => {});
            return { content: [{ type: 'text', text: `pong:${String(input.arguments.text)}` }], details: { echoedBy: 'wb-spike' } };
          },
        });
      }
      if (file === '05-host-uri.jsonl') {
        h.bridge = createDefaultHostBridge({
          readUri: async () => ({ content: '# WB Probe Doc\nContext supplied by workbench host URI bridge.', contentType: 'text/markdown' }),
        });
      }
      if (file === '07-approval-select.jsonl') {
        h.ctxOverrides.onPolicyCheck = async (req) => {
          const cmd = req.command || '';
          return cmd.includes('should-not-run')
            ? { decision: 'deny', reasonCode: 'test_deny', ruleId: 'r-deny', matchedSummary: 'test deny' }
            : { decision: 'allow', reasonCode: 'test_allow', ruleId: 'r-allow', matchedSummary: 'test allow' };
        };
      }

      const ctxExtras: Partial<DriverContext> = {};
      if (file === '06-ask-dialog.jsonl') {
        ctxExtras.onRequest = async (req): Promise<PermissionOrUserResponse> => {
          if (req.request.kind === 'ask') return { outcome: 'answered', value: { q1: 'Chocolate' } };
          return { outcome: 'answered', value: { q1: 'A' } };
        };
      }

      const { handle, emitted } = await h.connectAndCreate({ ctxOverrides: ctxExtras });
      const inScenario = entries.filter((e) => e.dir === 'in' && isScenarioFixtureFrame(e.frame)).map((e) => e.frame);
      const outPrompts = entries.filter((e) => e.dir === 'out' && e.frame.type === 'prompt').map((e) => e.frame);

      if (file === '01-ready-handshake.jsonl') {
        await handle.close({ park: false });
        h.cleanup();
        continue;
      }

      if (file === '04-host-tools.jsonl') {
        // Split at the second prompt response so we send prompt 2 after prompt 1 settled.
        const p2RespIdx = inScenario.findIndex((f) => f.type === 'response' && f.id === outPrompts[1]!.id);
        h.sendNdjson(inScenario.slice(0, p2RespIdx), 13);
        const s1 = handle.send({ text: String(outPrompts[0]!.message), localPromptId: String(outPrompts[0]!.id) }, new AbortController().signal);
        await s1;
        await h.drain(handle);
        await waitUntil(() => emitted.some((e) => e.type === 'session_settled'), 3000, 'turn1 settled');

        const before2 = emitted.length;
        h.sendNdjson(inScenario.slice(p2RespIdx), 29);
        const s2 = handle.send({ text: String(outPrompts[1]!.message), localPromptId: String(outPrompts[1]!.id) }, new AbortController().signal);
        await s2;
        await h.drain(handle);
        await waitUntil(() => emitted.slice(before2).some((e) => e.type === 'session_settled'), 3000, 'turn2 settled');
      } else if (file === '06-ask-dialog.jsonl') {
        // Two prompts in sequence
        const p2RespIdx = inScenario.findIndex((f) => f.type === 'response' && f.id === outPrompts[1]!.id);
        const send1P = handle.send({ text: String(outPrompts[0]!.message), localPromptId: String(outPrompts[0]!.id) }, new AbortController().signal);
        h.sendNdjson(inScenario.slice(0, p2RespIdx), 23);
        await send1P;
        await h.drain(handle);
        await waitUntil(() => emitted.some((e) => e.type === 'session_settled'), 3000, 'ext ask settled');

        const before2 = emitted.length;
        const send2P = handle.send({ text: String(outPrompts[1]!.message), localPromptId: String(outPrompts[1]!.id) }, new AbortController().signal);
        h.sendNdjson(inScenario.slice(p2RespIdx), 31);
        await send2P;
        await h.drain(handle);
        await waitUntil(() => emitted.slice(before2).some((e) => e.type === 'session_settled'), 3000, 'ask tool settled');
      } else {
        // Single-prompt scenarios (02, 03, 05, 07, 08)
        const sendP = handle.send({ text: String(outPrompts[0]!.message), localPromptId: String(outPrompts[0]!.id) }, new AbortController().signal);
        if (file === '07-approval-select.jsonl') {
          // Two prompts in 07
          const p2Idx = inScenario.findIndex((f) => f.type === 'response' && f.id === outPrompts[1]!.id);
          h.sendNdjson(inScenario.slice(0, p2Idx), 17);
          await sendP;
          await h.drain(handle);
          await waitUntil(() => emitted.some((e) => e.type === 'session_settled'), 3000, 'ap1 settled');
          const before2 = emitted.length;
          const send2P = handle.send({ text: String(outPrompts[1]!.message), localPromptId: String(outPrompts[1]!.id) }, new AbortController().signal);
          h.sendNdjson(inScenario.slice(p2Idx), 19);
          await send2P;
          await h.drain(handle);
          await waitUntil(() => emitted.slice(before2).some((e) => e.type === 'session_settled'), 3000, 'ap2 settled');
        } else {
          h.sendNdjson(inScenario, file.includes('08') ? 4097 : 53);
          await sendP;
          await h.drain(handle);
          await waitUntil(() => emitted.some((e) => e.type === 'session_settled'), 5000, `settled for ${file}`);
        }
      }

      // All emitted events already validated with RuntimeEventSchema.safeParse inside collector; check key types per scenario
      const types = new Set(emitted.map((e) => e.type));
      expect(types.has('runtime_ready')).toBe(true);

      if (file === '02-prompt-settled.jsonl') {
        expect(types.has('message_delta')).toBe(true);
        expect(types.has('message_completed')).toBe(true);
        expect(types.has('turn_completed')).toBe(true);
        const ss = emitted.filter((e) => e.type === 'session_settled');
        expect(ss.length).toBe(1); // prompt_result + session_settled frame coalesced into one logical_idle event
      }
      if (file === '05-host-uri.jsonl') {
        const hur = h.sentToOmp.find((f) => f.type === 'host_uri_result');
        expect(hur).toBeDefined();
        expect(hur!.contentType).toBe('text/markdown');
        expect(String(hur!.content)).toContain('WB Probe Doc');
      }
      if (file === '04-host-tools.jsonl') {
        const results = h.sentToOmp.filter((f) => f.type === 'host_tool_result');
        const firstCall = entries.find((e) => e.frame.type === 'host_tool_call')!.frame;
        expect(results.length).toBe(1); // cancelled second call does NOT emit duplicate host_tool_result
        expect(results[0]!.id).toBe(firstCall.id);
        expect(results[0]!.id).not.toBe(firstCall.toolCallId);
      }
      if (file === '06-ask-dialog.jsonl') {
        const uiResponses = h.sentToOmp.filter((f) => f.type === 'extension_ui_response');
        expect(uiResponses.some((r) => Array.isArray(r.answers))).toBe(true);
        expect(uiResponses.some((r) => typeof r.data === 'object' && r.data !== null)).toBe(true);
      }
      if (file === '07-approval-select.jsonl') {
        const vals = h.sentToOmp.filter((f) => f.type === 'extension_ui_response').map((f) => f.value);
        expect(vals).toEqual(['Approve', 'Deny']);
      }
      if (file === '08-large-frame-chunk.jsonl') {
        const completed = emitted.find((e) => e.type === 'message_completed' && e.role === 'assistant');
        expect(completed).toBeDefined();
        const blocks = (completed as unknown as { blocks: Array<{ text?: string }> }).blocks;
        expect(blocks[0]?.text?.length).toBe(1_060_018);
        // Exactly 5 rpc_chunk lines reassembled via real OmpRpcClient
      }

      await handle.close({ park: false });
      h.cleanup();
    }
  }, 60_000);
});



describe('OmpSessionHandle host bridge and UI edge behaviors', () => {
  it('converts HostToolBridge thrown error into host_tool_result isError:true with redacted secret and keeps session alive', async () => {
    const bridge = createDefaultHostBridge({
      call: async () => { throw new Error('host crashed with sk-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456'); },
    });
    const h = new WireHarness(bridge);
    const { handle } = await h.connectAndCreate();
    h.send({ type: 'host_tool_call', id: 'bridge-call-9', toolCallId: 'model-call-9', toolName: 'explode', arguments: { a: 1 } });
    await waitUntil(() => h.sentToOmp.some((f) => f.type === 'host_tool_result' && f.id === 'bridge-call-9'), 2000, 'error host_tool_result');
    const resp = h.sentToOmp.find((f) => f.type === 'host_tool_result' && f.id === 'bridge-call-9')!;
    expect(resp.isError).toBe(true);
    expect((resp.result as { isError?: boolean }).isError).toBe(true);
    const txt = String((resp.result as { content: Array<{ text: string }> }).content[0]!.text);
    expect(txt).not.toContain('sk-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456');
    expect(txt).toContain('<redacted>');
    expect(handle.state).toBe('open');
    await handle.close({ park: false });
    h.cleanup();
  });

  it('normalizes non-enum host_uri contentType to valid enum and returns isError:true on bridge URI throw', async () => {
    const bridge = createDefaultHostBridge({
      readUri: async (url) => {
        if (url.includes('badtype')) return { content: '<p>hi</p>', contentType: 'text/html' as unknown as 'text/plain' };
        throw new Error('uri read denied');
      },
    });
    const h = new WireHarness(bridge);
    const { handle } = await h.connectAndCreate();
    h.send({ type: 'host_uri_request', id: 'uri-1', operation: 'read', url: 'wb://probe/badtype' });
    h.send({ type: 'host_uri_request', id: 'uri-2', operation: 'read', url: 'wb://probe/fail' });
    await waitUntil(() => h.sentToOmp.filter((f) => f.type === 'host_uri_result').length === 2, 2000, '2 uri results');
    const r1 = h.sentToOmp.find((f) => f.id === 'uri-1')!;
    const r2 = h.sentToOmp.find((f) => f.id === 'uri-2')!;
    expect(r1.contentType).toBe('text/plain');
    expect(r2.isError).toBe(true);
    expect(typeof r2.error).toBe('string');
    await handle.close({ park: false });
    h.cleanup();
  });

  it('handles abort of pending host tool via host_tool_cancel (aborts signal, calls bridge.cancel, suppresses late result)', async () => {
    let capturedSignal: AbortSignal | null = null;
    let cancelCalledWith: string | null = null;
    let resolveLate: ((r: HostToolResult) => void) | null = null;
    const bridge = createDefaultHostBridge({
      call: (_input: HostToolCallInput, ctx: HostToolCallContext) => {
        capturedSignal = ctx.signal;
        return new Promise<HostToolResult>((r) => { resolveLate = r; });
      },
      cancel: (id) => { cancelCalledWith = id; },
    });
    const h = new WireHarness(bridge);
    const { handle } = await h.connectAndCreate();
    h.send({ type: 'host_tool_call', id: 'bridge-slow-1', toolCallId: 'tc-slow', toolName: 'slow_tool', arguments: {} });
    await waitUntil(() => capturedSignal !== null, 1000, 'call started');
    expect(handle.hostCallRouter.pendingToolCount).toBe(1);
    h.send({ type: 'host_tool_cancel', id: 'cancel-frame-1', targetId: 'bridge-slow-1' });
    await waitUntil(() => handle.hostCallRouter.pendingToolCount === 0, 1000, 'pending tool removed');
    expect((capturedSignal as unknown as AbortSignal).aborted).toBe(true);
    expect(cancelCalledWith).toBe('bridge-slow-1');

    // Late bridge resolution must be suppressed (omp already synthesized abort result)
    resolveLate?.({ content: [{ type: 'text', text: 'late result' }] });
    await sleep(30);
    expect(h.sentToOmp.some((f) => f.type === 'host_tool_result' && f.id === 'bridge-slow-1')).toBe(false);
    await handle.close({ park: false });
    h.cleanup();
  });

  it('never replies to one-way extension UI notifications, replies cancelled to unknown dialog methods, and cancels on omp cancel frame', async () => {
    const h = new WireHarness();
    const { handle, emitted } = await h.connectAndCreate();
    h.send({ type: 'extension_ui_request', id: 'n1', method: 'notify', message: 'hello', notifyType: 'info' });
    h.send({ type: 'extension_ui_request', id: 'n2', method: 'setWidget', widgetKey: 'w' });
    h.send({ type: 'extension_ui_request', id: 'n3', method: 'setStatus', statusKey: 's', statusText: 't' });
    await handle.whenFramesDrained();
    expect(h.sentToOmp.filter((f) => f.type === 'extension_ui_response')).toHaveLength(0);
    expect(emitted.some((e) => e.type === 'extension_notice')).toBe(true);

    h.send({ type: 'extension_ui_request', id: 'unknown-1', method: 'brand_new_dialog_2099', title: 'x' });
    await waitUntil(() => h.sentToOmp.some((f) => f.type === 'extension_ui_response' && f.id === 'unknown-1'), 1000, 'unknown method cancelled');
    const unk = h.sentToOmp.find((f) => f.id === 'unknown-1')!;
    expect(unk.cancelled).toBe(true);

    // Permission select without ctx.onRequest / onPolicyCheck waits for external respondToRequest,
    // and a subsequent agent `cancel` frame closes it so external late respondToRequest is a safe no-op.
    const h2 = new WireHarness();
    const { handle: handle2, emitted: ev2 } = await h2.connectAndCreate();
    h2.send({ type: 'extension_ui_request', id: 'perm-1', method: 'select', title: 'Allow tool: bash\nCommand: ls', options: ['Approve', 'Deny'], approval: true, toolCallId: 'tc-p1' });
    await waitUntil(() => ev2.some((e) => e.type === 'permission_requested' && (e as { requestId: string }).requestId === 'perm-1'), 1000, 'permission_requested emitted');
    expect(handle2.hostCallRouter.pendingUiCount).toBe(1);
    h2.send({ type: 'extension_ui_request', id: 'cancel-notify-1', method: 'cancel', targetId: 'perm-1' });
    await waitUntil(() => handle2.hostCallRouter.pendingUiCount === 0, 1000, 'cancel removed pendingUi');
    await handle2.respondToRequest('perm-1', { outcome: 'selected', optionId: 'Approve' }); // late reply -> ignored
    expect(h2.sentToOmp.filter((f) => f.type === 'extension_ui_response' && f.id === 'perm-1')).toHaveLength(0);
    expect(ev2.some((e) => e.type === 'request_resolved')).toBe(true);

    await handle.close({ park: false });
    await handle2.close({ park: false });
    h.cleanup();
    h2.cleanup();
  });

  it('buildExtensionUiResponsePayload produces valid select/confirm/ask/form envelopes and safe cancelled fallback on invalid option', () => {
    expect(buildExtensionUiResponsePayload({ id: 's', method: 'select', options: ['Approve', 'Deny'] }, { outcome: 'selected', optionId: 'Deny' }))
      .toEqual({ type: 'extension_ui_response', id: 's', value: 'Deny' });
    expect(buildExtensionUiResponsePayload({ id: 's', method: 'select', options: ['Approve', 'Deny'] }, { outcome: 'selected', optionId: 'HACK' }))
      .toEqual({ type: 'extension_ui_response', id: 's', cancelled: true });
    expect(buildExtensionUiResponsePayload({ id: 'c', method: 'confirm' }, { outcome: 'answered', value: true }))
      .toEqual({ type: 'extension_ui_response', id: 'c', confirmed: true });
    expect(buildExtensionUiResponsePayload(
      { id: 'a', method: 'ask', questions: [{ id: 'q1', question: 'Q?', options: [{ label: 'A' }, { label: 'B' }], multi: false }] },
      { outcome: 'answered', value: { q1: 'custom text answer' } },
    )).toEqual({
      type: 'extension_ui_response', id: 'a',
      answers: [{ id: 'q1', selectedOptions: [], customInput: 'custom text answer' }],
    });
    // form filters unknown field names so omp Ft validator never rejects data object
    expect(buildExtensionUiResponsePayload(
      { id: 'f', method: 'form', html: '<form><input type="text" name="user"><input type="radio" name="opt" value="1"></form>' },
      { outcome: 'answered', value: { user: 'alice', bogusField: 'should be dropped', opt: '1' } },
    )).toEqual({ type: 'extension_ui_response', id: 'f', data: { user: 'alice', opt: '1' } });
  });

  it('readMessages refetches from head on stale_cursor and configure serializes set_model/set_thinking_level', async () => {
    const h = new WireHarness();
    const { handle } = await h.connectAndCreate();
    const page = await handle.readMessages('stale-token', 2);
    expect(page.messages).toHaveLength(1);
    expect(page.hasMore).toBe(true);
    expect(page.nextCursor).toBe('cursor-page-2');
    const gmps = h.sentToOmp.filter((f) => f.type === 'get_messages_page');
    expect(gmps.length).toBe(2);
    expect(gmps[0]!.cursor).toBe('stale-token');
    expect('cursor' in gmps[1]!).toBe(false);

    const s1 = handle.configure({ model: 'openai/gpt-x', thinkingLevel: 'high' });
    const s2 = handle.configure({ thinkingLevel: 'low', mode: 'plan' });
    const [st1, st2] = await Promise.all([s1, s2]);
    expect(st1.model).toBe('openai/gpt-x');
    expect(st2.model).toBe('openai/gpt-x');
    expect(st2.thinkingLevel).toBe('low');
    expect(st2.mode).toBe('plan');

    const cfgCmds = h.sentToOmp.filter((f) => f.type === 'set_model' || f.type === 'set_thinking_level');
    expect(cfgCmds.map((c) => c.type)).toEqual(['set_model', 'set_thinking_level']);
    expect(cfgCmds[0]).toMatchObject({ provider: 'openai', modelId: 'gpt-x', thinkingLevel: 'high' });

    await handle.close({ park: false });
    h.cleanup();
  });

  it('process exit mid-prompt rejects pending send and transitions handle state to exited with runtime_exited event', async () => {
    const h = new WireHarness();
    const { handle, emitted } = await h.connectAndCreate();
    const p = handle.send({ text: 'will be interrupted by crash' }, new AbortController().signal);
    // Send does not receive response:prompt -> pending client request rejects on process exit
    const pGuarded = p.catch((e: unknown) => e);
    await waitUntil(() => h.sentToOmp.some((f) => f.type === 'prompt'), 1000, 'prompt sent');

    h.stderr.write('fatal crash before response\n');
    h.pushExit({ code: 1, signal: null });
    h.stdout.end();

    const err = await pGuarded;
    expect(err).toBeDefined();
    expect((err as Error).message || String(err)).toBeTruthy();
    await waitUntil(() => handle.state === 'exited', 2000, 'handle exited');
    await handle.whenFramesDrained();
    await waitUntil(() => emitted.some((e) => e.type === 'runtime_exited'), 2000, 'runtime_exited emitted');

    const steerAfter = await handle.steer({ text: 'after crash' }, new AbortController().signal);
    expect(steerAfter.kind).toBe('prompt_required');
    await expect(handle.send({ text: 'new' }, new AbortController().signal)).rejects.toMatchObject({ reasonCode: 'session_process_exited' });
    h.cleanup();
  });
});
