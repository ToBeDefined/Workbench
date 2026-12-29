import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';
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
import { closeAllHostLockConnections } from '@wb/workspace/pool/host-lock';
import { runFacadeOnStdio } from '@wb/acp-facade/uds-runtime';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';

const tmpDirs: string[] = [];
const runtimes: DaemonRuntime[] = [];
const cleanups: Array<() => Promise<void>> = [];

afterEach(async () => {
  while (runtimes.length) {
    try {
      await Promise.race([
        runtimes.pop()!.stop({ graceMs: 3_000 }),
        new Promise<void>((resolve) => setTimeout(resolve, 6_000)),
      ]);
    } catch {}
  }
  while (cleanups.length) {
    try {
      await Promise.race([
        cleanups.pop()!(),
        new Promise<void>((resolve) => setTimeout(resolve, 3_000)),
      ]);
    } catch {}
  }
  closeAllHostLockConnections();
  while (tmpDirs.length) {
    try { fs.rmSync(tmpDirs.pop()!, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 }); } catch {}
  }
});

function makeTmp(prefix = 'wb-acpuds-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tmpDirs.push(d);
  return d;
}

async function waitFor<T>(fn: () => T | undefined, timeoutMs = 10_000, label = 'condition'): Promise<T> {
  const t0 = Date.now();
  for (;;) {
    const v = fn();
    if (v !== undefined) return v;
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitFor timeout: ${label}`);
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

class PermStubHandle implements AgentSessionHandle {
  readonly bindingId: string;
  readonly nativeRef: { sessionId: string };
  readonly capabilities = { ...CONSERVATIVE_CAPABILITIES, persistence: 'session_id' as const, nativeFork: 'whole' as const };
  permOutcome: PermissionOrUserResponse | null = null;
  onDriverRequest?: DriverContext['onRequest'];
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
    this.push('turn_started');
    if (text.startsWith('__NEED_PERMISSION__') && this.onDriverRequest) {
      const outcome = await this.onDriverRequest({
        kind: 'permission',
        request: {
          requestId: `req_${this.nativeRef.sessionId}_perm`,
          title: 'git push --force',
          riskClass: 'high',
          options: [
            { optionId: 'allow_once', name: 'Allow once', kind: 'allow_once' },
            { optionId: 'reject_once', name: 'Reject', kind: 'reject_once' },
          ],
          raw: { toolKind: 'git_push', command: 'git push --force origin wb/x', autonomyProfile: 'A4' },
        },
      });
      this.permOutcome = outcome;
      this.push('message_completed', { messageId: 'm_perm', role: 'assistant', text: `perm=${outcome.outcome}${outcome.outcome === 'selected' ? ':' + outcome.optionId : ''}` });
    } else {
      this.push('message_completed', { messageId: 'm1', role: 'assistant', text: `answer:${text}` });
    }
    this.push('turn_completed', { stopReason: 'end_turn' });
    this.push('session_settled', { reason: 'done' });
    return { localPromptId: input.localPromptId ?? 'lp' };
  }

  async steer(): Promise<SteerAck> { return { kind: 'injected' }; }
  async interrupt(): Promise<void> { this.push('session_settled', { reason: 'interrupt' }); }
  async configure(p: SessionConfigPatch): Promise<SessionConfigState> { return { ...p, updatedAt: Date.now() }; }
  async respondToRequest(_id: string, _r: PermissionOrUserResponse): Promise<void> {}
  async readMessages() { return { messages: [], hasMore: false }; }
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

class PermStubDriver implements AgentDriver {
  readonly kind = 'omp-rpc' as const;
  readonly handles: PermStubHandle[] = [];
  async probe(): Promise<DriverHealth> { return { ok: true, status: 'healthy', checkedAt: Date.now() }; }
  async open(spec: OpenSessionSpec, ctx: DriverContext): Promise<AgentSessionHandle> {
    const h = new PermStubHandle(spec.bindingId ?? 'b', `nat_${this.handles.length + 1}`);
    h.onDriverRequest = ctx.onRequest;
    this.handles.push(h);
    return h;
  }
}

describe('production ACP Facade over Core UDS (in-memory ACP stdio + real Core daemon)', () => {
  it('handles initialize, session/new, session/prompt streaming settlement and permission Gate roundtrip', async () => {
    const home = makeTmp();
    const cwd = makeTmp();
    const driver = new PermStubDriver();
    const rt = await startDaemon({
      workbenchHome: home,
      socketPath: path.join(home, 'd.sock'),
      ompBinaryPath: writeFakeOmp(home),
      sessionServiceDrivers: { 'omp-rpc': driver },
      m2: { disablePolicyHook: true },
    });
    runtimes.push(rt);

    const input = new PassThrough();
    const output = new PassThrough();
    const messages: Array<Record<string, unknown>> = [];
    let buf = '';
    output.on('data', (chunk: Buffer) => {
      buf += chunk.toString('utf8');
      let idx: number;
      while ((idx = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, idx).trim();
        buf = buf.slice(idx + 1);
        if (!line) continue;
        try { messages.push(JSON.parse(line) as Record<string, unknown>); } catch { /* ignore non-json */ }
      }
    });

    const facade = await runFacadeOnStdio({
      input,
      output,
      socketPath: rt.socketPath,
      driver: 'omp-rpc',
      permissionPollMs: 100,
    });
    cleanups.push(async () => { await facade.close(); });

    const send = (obj: Record<string, unknown>) => input.write(JSON.stringify(obj) + '\n');

    send({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: 1, clientCapabilities: {} } });
    const initRes = await waitFor(() => messages.find((m) => m.id === 1 && m.result) as { result?: { protocolVersion?: number } } | undefined, 5_000, 'initialize response');
    expect(initRes.result?.protocolVersion).toBe(1);

    send({ jsonrpc: '2.0', id: 2, method: 'session/new', params: { cwd, mcpServers: [] } });
    const newRes = await waitFor(() => messages.find((m) => m.id === 2 && m.result) as { result?: { sessionId?: string } } | undefined, 8_000, 'session/new response');
    const sessionId = newRes.result?.sessionId ?? '';
    expect(sessionId).toBeTruthy();

    send({ jsonrpc: '2.0', id: 3, method: 'session/prompt', params: { sessionId, prompt: [{ type: 'text', text: '你好 Core ACP' }] } });
    const p1 = await waitFor(() => messages.find((m) => m.id === 3 && m.result) as { result?: { stopReason?: string } } | undefined, 10_000, 'session/prompt response');
    expect(p1.result?.stopReason).toBe('end_turn');

    const updates = messages.filter((m) => m.method === 'session/update').map((m) => JSON.stringify(m.params));
    expect(updates.some((u) => u.includes('answer:你好 Core ACP'))).toBe(true);

    send({ jsonrpc: '2.0', id: 4, method: 'session/prompt', params: { sessionId, prompt: [{ type: 'text', text: '__NEED_PERMISSION__' }] } });
    const permReq = await waitFor(
      () => messages.find((m) => m.method === 'session/request_permission' && typeof m.id === 'string') as Record<string, unknown> | undefined,
      10_000,
      'ACP session/request_permission request',
    );
    const permParams = permReq.params as { sessionId?: string; options?: Array<{ optionId: string }> };
    expect(permParams.sessionId).toBe(sessionId);
    expect((permParams.options ?? []).map((o) => o.optionId)).toEqual(expect.arrayContaining(['allow_once', 'reject_once']));

    send({
      jsonrpc: '2.0',
      id: permReq.id,
      result: { outcome: { outcome: 'selected', optionId: 'allow_once' } },
    });

    const p2 = await waitFor(() => messages.find((m) => m.id === 4 && m.result) as { result?: { stopReason?: string } } | undefined, 10_000, 'permission-gated prompt response');
    expect(p2.result?.stopReason).toBe('end_turn');
    expect(driver.handles[0]?.permOutcome).toEqual({ outcome: 'selected', optionId: 'allow_once' });

    await facade.close();
    const remainingOpen = rt.m2Services.gatesService.listGatesSync({ status: 'open', limit: 100 }).filter((g) => g.kind === 'permission');
    expect(remainingOpen).toHaveLength(0);

    const input2 = new PassThrough();
    const output2 = new PassThrough();
    const messages2: Array<Record<string, unknown>> = [];
    let buf2 = '';
    output2.on('data', (chunk: Buffer) => {
      buf2 += chunk.toString('utf8');
      let idx: number;
      while ((idx = buf2.indexOf('\n')) >= 0) {
        const line = buf2.slice(0, idx).trim();
        buf2 = buf2.slice(idx + 1);
        if (!line) continue;
        try { messages2.push(JSON.parse(line) as Record<string, unknown>); } catch { /* ignore */ }
      }
    });
    const facade2 = await runFacadeOnStdio({
      input: input2,
      output: output2,
      socketPath: rt.socketPath,
      driver: 'omp-rpc',
      permissionPollMs: 100,
    });
    cleanups.push(async () => {
      input2.destroy();
      output2.destroy();
      await Promise.race([facade2.close(), new Promise<void>((r) => setTimeout(r, 2_000))]);
    });
    input2.write(JSON.stringify({ jsonrpc: '2.0', id: 'b1', method: 'initialize', params: { protocolVersion: 1, clientCapabilities: {} } }) + '\n');
    await waitFor(() => messages2.find((m) => m.id === 'b1' && m.result), 5_000, 'second facade initialize');
    input2.write(JSON.stringify({ jsonrpc: '2.0', id: 'b2', method: 'session/load', params: { sessionId, cwd, mcpServers: [] } }) + '\n');
    const loadRes = await waitFor(() => messages2.find((m) => m.id === 'b2' && (m.result !== undefined || m.error !== undefined)), 10_000, 'session/load response');
    expect(loadRes.error, JSON.stringify(loadRes.error)).toBeUndefined();
    const replayed = messages2.filter((m) => m.method === 'session/update').map((m) => JSON.stringify(m.params));
    expect(replayed.some((u) => u.includes('answer:你好 Core ACP'))).toBe(true);
    input2.destroy();
    await Promise.race([facade2.close(), new Promise<void>((r) => setTimeout(r, 3_000))]);
  }, 45_000);

  it('wb acp-facade CLI uses built-in UDS runtime by default and exits cleanly on stdin EOF', async () => {
    const { spawn } = await import('node:child_process');
    const home = makeTmp();
    const rt = await startDaemon({
      workbenchHome: home,
      socketPath: path.join(home, 'd.sock'),
      ompBinaryPath: writeFakeOmp(home),
      m2: { disablePolicyHook: true },
    });
    runtimes.push(rt);

    const wbBin = path.resolve(import.meta.dirname, '../../wb/dist/bin.js');
    const child = spawn(process.execPath, [wbBin, 'acp-facade', '--driver', 'omp-rpc', '--core-socket', rt.socketPath, '--no-spawn'], {
      stdio: ['pipe', 'pipe', 'pipe'],
      env: { ...process.env, WORKBENCH_HOME: home },
    });
    let outBuf = '';
    const lines: Array<Record<string, unknown>> = [];
    child.stdout!.on('data', (d: Buffer) => {
      outBuf += d.toString('utf8');
      let idx: number;
      while ((idx = outBuf.indexOf('\n')) >= 0) {
        const l = outBuf.slice(0, idx).trim();
        outBuf = outBuf.slice(idx + 1);
        if (l) lines.push(JSON.parse(l) as Record<string, unknown>);
      }
    });
    let stderr = '';
    child.stderr!.on('data', (d: Buffer) => { stderr = (stderr + d.toString('utf8')).slice(-2000); });

    const exited = new Promise<number | null>((resolve) => child.once('exit', (code) => resolve(code)));
    child.stdin!.write(JSON.stringify({ jsonrpc: '2.0', id: 99, method: 'initialize', params: { protocolVersion: 1, clientCapabilities: {} } }) + '\n');
    await waitFor(() => lines.find((m) => m.id === 99 && m.result), 8_000, 'CLI acp-facade initialize response');
    expect((lines[0]!.result as { agentInfo?: { name?: string } }).agentInfo?.name).toBe('workbench-core-facade');

    child.stdin!.end();
    const code = await Promise.race([
      exited,
      new Promise<number>((_, rej) => setTimeout(() => rej(new Error(`CLI facade did not exit on EOF; stderr=${stderr}`)), 8_000)),
    ]);
    expect(code).toBe(0);
  }, 30_000);
});
