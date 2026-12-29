import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, type ChildProcess } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { coreControlSpecs } from '@wb/contracts/control/core';
import { sessionControlSpecs } from '@wb/contracts/control/session';
import { gateControlSpecs } from '@wb/contracts/control/gates';
import { composeControlSpecs, registry, workflowControlSpecs, capabilityLifecycleControlSpecs, workbenchControlSpecs } from '@wb/contracts/control/registry';
import { forgeControlSpecs } from '@wb/contracts/control/forge';
import { remoteControlSpecs } from '@wb/contracts/control/remote';
import { verifyControlSpecs } from '@wb/contracts/control/verify';
import { poolControlSpecs } from '@wb/contracts/control/pool';
import { dataControlSpecs } from '@wb/contracts/control/data';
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
import { RpcRemoteError, UdsClient } from '@wb/protocol/uds-client';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { closeAllHostLockConnections } from '@wb/workspace/pool/host-lock';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';

const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..', '..');
const tsxLoaderUrl = import.meta.resolve('tsx');

const tmpDirs: string[] = [];
const runtimes: DaemonRuntime[] = [];
const clients: UdsClient[] = [];
const children: ChildProcess[] = [];

const realWbHome = path.join(os.homedir(), '.workbench');
function snapshotMeta(dir: string): string {
  try {
    const st = fs.statSync(dir);
    if (!st.isDirectory()) return 'not-a-dir';
    const entries = fs.readdirSync(dir).sort().map((n) => {
      const s = fs.lstatSync(path.join(dir, n));
      return `${n}:${s.mtimeMs}:${s.size}`;
    });
    return JSON.stringify({ m: st.mtimeMs, entries });
  } catch {
    return 'missing';
  }
}
const realWbSnapshot = snapshotMeta(realWbHome);

afterEach(async () => {
  while (clients.length) {
    try { await clients.pop()!.close(); } catch {}
  }
  while (runtimes.length) {
    try { await runtimes.pop()!.stop({ graceMs: 3_000 }); } catch {}
  }
  for (const ch of children.splice(0)) {
    if (ch.exitCode === null && ch.signalCode === null) {
      try { ch.kill('SIGKILL'); } catch {}
    }
  }
  closeAllHostLockConnections();
  while (tmpDirs.length) {
    try { fs.rmSync(tmpDirs.pop()!, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 }); } catch {}
  }
  expect(snapshotMeta(realWbHome)).toBe(realWbSnapshot);
});

function makeTmp(prefix = 'wb-m1rt-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tmpDirs.push(d);
  return d;
}

async function waitUntil(pred: () => boolean | Promise<boolean>, timeoutMs = 8_000, label = 'condition'): Promise<void> {
  const t0 = Date.now();
  for (;;) {
    if (await pred()) return;
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitUntil timeout: ${label}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

function writeFakeOmp(dir: string): string {
  fs.mkdirSync(dir, { recursive: true });
  const bin = path.join(dir, 'fake-omp');
  const script = `#!/usr/bin/env node
const argv = process.argv.slice(2);
if (argv.includes('--version')) { process.stdout.write('omp/19.8.15\\n'); process.exit(0); }
if (argv[0] === 'session' && argv[1] === 'lease') { process.stdout.write(JSON.stringify({ held: [], unknown: [] }) + '\\n'); process.exit(0); }
process.stdout.write(JSON.stringify({ type: 'ready', protocolVersion: 1 }) + '\\n');
process.stdin.on('end', () => process.exit(0));
process.on('SIGTERM', () => process.exit(0));
`;
  fs.writeFileSync(bin, script, { mode: 0o755 });
  fs.chmodSync(bin, 0o755);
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
  private readonly closeMarkerPath?: string;

  constructor(bindingId: string, nativeId: string, closeMarkerPath?: string) {
    this.bindingId = bindingId;
    this.nativeRef = { sessionId: nativeId };
    if (closeMarkerPath) this.closeMarkerPath = closeMarkerPath;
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
    this.push('message_delta', { messageId: 'm1', contentIndex: 0, channel: 'text', delta: 'partial-' });
    this.push('message_delta', { messageId: 'm1', contentIndex: 0, channel: 'text', delta: 'done' });
    this.push('message_completed', { messageId: 'm1', role: 'assistant', blocks: [{ type: 'text', text: 'answer: ' + text.slice(0, 30) }] });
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
  async close(_opts: { park?: boolean }): Promise<void> {
    if (this.closedFlag) return;
    this.closedFlag = true;
    if (this.closeMarkerPath) {
      try { fs.writeFileSync(this.closeMarkerPath, 'closed\n'); } catch {}
    }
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
      if (this.closedFlag && i >= this.buf.length) return;
    }
  }
}

class StubDriver implements AgentDriver {
  readonly kind: AgentDriver['kind'] = 'omp-rpc';
  readonly handles: StubHandle[] = [];
  constructor(readonly kindName: string, private readonly closeMarkerDir?: string) {
    (this as { kind: AgentDriver['kind'] }).kind = kindName === 'omp-rpc' ? 'omp-rpc' : 'acp-v1';
  }
  async probe(): Promise<DriverHealth> { return { ok: true, status: 'healthy', checkedAt: Date.now() }; }
  async open(spec: OpenSessionSpec, _ctx: DriverContext): Promise<AgentSessionHandle> {
    const marker = this.closeMarkerDir ? path.join(this.closeMarkerDir, `closed-${this.handles.length}.txt`) : undefined;
    const h = new StubHandle(spec.bindingId ?? 'b', `${this.kindName}_nat_${this.handles.length + 1}`, marker);
    this.handles.push(h);
    return h;
  }
}

async function connectClient(socketPath: string): Promise<UdsClient> {
  const c = new UdsClient({ socketPath, requestTimeoutMs: 15_000 });
  clients.push(c);
  await c.connect(5_000);
  return c;
}

describe('M1 control registry and session routes', () => {
  it('merges sessionControlSpecs into registry with valid schemas, no duplicates, and complete handlers', () => {
    for (const name of Object.keys(sessionControlSpecs)) {
      expect(registry.has(name)).toBe(true);
    }
    for (const name of Object.keys(coreControlSpecs)) {
      expect(registry.has(name)).toBe(true);
    }
    expect(registry.size).toBe(
      Object.keys(coreControlSpecs).length +
        Object.keys(sessionControlSpecs).length +
        Object.keys(gateControlSpecs).length +
        Object.keys(verifyControlSpecs).length +
        Object.keys(poolControlSpecs).length +
        Object.keys(dataControlSpecs).length +
        Object.keys(workflowControlSpecs).length +
        Object.keys(forgeControlSpecs).length +
        Object.keys(capabilityLifecycleControlSpecs).length +
        Object.keys(workbenchControlSpecs).length +
        Object.keys(remoteControlSpecs).length,
    );
    expect(registry.has('thread.open')).toBe(true);
    expect(registry.has('thread.switchDriver')).toBe(true);
    expect(registry.has('context.preview')).toBe(true);
    for (const spec of registry.specs) {
      expect(typeof spec.request.parse).toBe('function');
      expect(typeof spec.response.parse).toBe('function');
      expect(typeof spec.requiredScope).toBe('string');
    }
    expect(() => composeControlSpecs([coreControlSpecs, { 'system.health': { ...coreControlSpecs['system.health']! } }])).toThrow(/Duplicate/);
  });

  it('routes thread.* and context.* over UDS to SessionService and gives two UDS clients identical ordered thread event streams', async () => {
    const home = makeTmp();
    const ompBin = writeFakeOmp(makeTmp());
    const cwd = makeTmp();
    const fakeOmp = new StubDriver('omp-rpc');
    const fakeAcp = new StubDriver('acp-v1');

    const sessionsRoot = path.join(home, 'obs-roots');
    fs.mkdirSync(sessionsRoot, { recursive: true });
    const obsFile = path.join(sessionsRoot, 'obs.jsonl');
    fs.writeFileSync(
      obsFile,
      '{"type":"session","version":3,"id":"obs-s1","cwd":"/tmp"}\n{"type":"message","id":"em1","message":{"role":"user","content":"external"}}\n',
    );

    const rt = await startDaemon({
      workbenchHome: home,
      ompBinaryPath: ompBin,
      sessionServiceDrivers: { 'omp-rpc': fakeOmp, 'acp-v1': fakeAcp },
      allowedObservedRoots: [sessionsRoot],
    });
    runtimes.push(rt);

    const c1 = await connectClient(rt.socketPath);
    const c2 = await connectClient(rt.socketPath);

    const opened = await c1.request<{ threadId: string; bindingId: string; mode: string }>('thread.open', {
      threadId: 'th_uds_1',
      taskId: 'task_uds_1',
      cwd,
      driverKind: 'omp-rpc',
      mode: 'managed',
    });
    expect(opened.bindingId).toBeTruthy();
    expect(fakeOmp.handles).toHaveLength(1);

    const evs1: Array<{ seq: number; eventId: string; type: string }> = [];
    const evs2: Array<{ seq: number; eventId: string; type: string }> = [];
    const sub1 = await c1.subscribe<{ seq?: number; eventId: string; type: string }>(
      'thread.events',
      { threadId: 'th_uds_1', afterSeq: 0 },
      (ev) => { if (typeof ev.seq === 'number') evs1.push({ seq: ev.seq, eventId: ev.eventId, type: ev.type }); },
    );
    const sub2 = await c2.subscribe<{ seq?: number; eventId: string; type: string }>(
      'thread.events',
      { threadId: 'th_uds_1', afterSeq: 0 },
      (ev) => { if (typeof ev.seq === 'number') evs2.push({ seq: ev.seq, eventId: ev.eventId, type: ev.type }); },
    );

    const p = await c1.request<{ status: string; bindingId: string }>('thread.prompt', { threadId: 'th_uds_1', text: 'via UDS prompt' });
    expect(p.status).toBe('sent');
    await waitUntil(() => evs1.some((e) => e.type === 'session_settled') && evs2.some((e) => e.type === 'session_settled'), 5_000, 'both subscribers see session_settled');
    await sub1.unsubscribe();
    await sub2.unsubscribe();

    // Both UDS clients observed exact same ordered sequence of events
    expect(evs1.map((e) => e.eventId)).toEqual(evs2.map((e) => e.eventId));
    for (let i = 1; i < evs1.length; i++) expect(evs1[i]!.seq).toBeGreaterThan(evs1[i - 1]!.seq);

    // Read-only context.preview over UDS creates NO session_binding and NO prompt_deliveries rows
    const bBefore = (rt.db.prepare('SELECT COUNT(*) AS c FROM session_bindings').get() as { c: number }).c;
    const dBefore = (rt.db.prepare('SELECT COUNT(*) AS c FROM prompt_deliveries').get() as { c: number }).c;
    const prev = await c2.request<{ estimatedTokens: number; omittedCount: number; renderedMarkdown: string }>('context.preview', {
      threadId: 'th_uds_1',
      targetDriverKind: 'acp-v1',
    });
    expect(prev.estimatedTokens).toBeGreaterThan(0);
    expect(typeof prev.omittedCount).toBe('number');
    expect(prev.renderedMarkdown.length).toBeGreaterThan(0);
    expect((rt.db.prepare('SELECT COUNT(*) AS c FROM session_bindings').get() as { c: number }).c).toBe(bBefore);
    expect((rt.db.prepare('SELECT COUNT(*) AS c FROM prompt_deliveries').get() as { c: number }).c).toBe(dBefore);

    // Switch driver via UDS to acp-v1
    const sw = await c2.request<{ ok: boolean; newBindingId: string; strategy: string }>('thread.switchDriver', {
      threadId: 'th_uds_1',
      targetDriverKind: 'acp-v1',
    });
    expect(sw.ok).toBe(true);
    expect(sw.newBindingId).not.toBe(opened.bindingId);
    expect(fakeAcp.handles.length).toBe(1);
    expect(fakeAcp.handles[0]!.received).toHaveLength(1); // Capsule delivered once

    // Observed attach inside allowed root works; outside root is rejected with POLICY_DENIED
    const obs = await c1.request<{ mode: string; activeWriter: boolean }>('thread.attachObserved', { path: obsFile });
    expect(obs.mode).toBe('observed');
    expect(obs.activeWriter).toBe(false);
    const outsideFile = path.join(makeTmp(), 'outside.jsonl');
    fs.writeFileSync(outsideFile, '{"type":"session","id":"evil"}\n');
    await expect(c1.request('thread.attachObserved', { path: outsideFile })).rejects.toSatisfy((err: unknown) => {
      return err instanceof RpcRemoteError && err.domainCode === 'POLICY_DENIED';
    });

    const listRes = await c2.request<{ threads: unknown[] }>('thread.list', { limit: 50 });
    expect(listRes.threads.length).toBeGreaterThanOrEqual(1);

    await rt.stop({ graceMs: 3_000 });
    const rIdx = runtimes.indexOf(rt);
    if (rIdx >= 0) runtimes.splice(rIdx, 1);

    const dbAfter = openDatabase(rt.config.dbPath);
    try {
      const openHandles = (dbAfter.prepare('SELECT COUNT(*) AS c FROM session_bindings WHERE active_writer_key IS NOT NULL').get() as { c: number }).c;
      expect(openHandles).toBe(0);
    } finally {
      closeDatabase(dbAfter);
    }
    expect(fakeOmp.handles.every((h) => h.closedFlag)).toBe(true);
    expect(fakeAcp.handles.every((h) => h.closedFlag)).toBe(true);
  });

  it('SIGTERM to daemon child disposes SessionService handles and leaves zero active_writer_key in DB', async () => {
    const home = makeTmp('wb-sig-home-');
    const dir = makeTmp('wb-sig-dir-');
    const ompBin = writeFakeOmp(dir);
    const entryPath = path.join(dir, 'sig-entry.mjs');
    fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({ type: 'module' }));

    const compositionUrl = pathToFileURL(path.join(REPO_ROOT, 'apps', 'workbenchd', 'src', 'composition.ts')).href;
    const entrySource = `
import fs from 'node:fs';
import path from 'node:path';
import { startDaemon } from ${JSON.stringify(compositionUrl)};

const caps = { modelSelection:false, thinkingSelection:false, modes:false, activeSteering:'native', steeringAcceptsImages:false, queuedFollowUp:false, interrupt:'immediate', queuedMessagesNative:false, nativeFork:'none', nativeConversationRewind:false, fileOnlyCheckpointRevertSafeAlone:false, persistence:'session_id', loadWithReplay:false, resumeWithoutReplay:true, hostFsTerminal:false, mcpTransports:[], hostTools:false, hostUriSchemes:false, subagentObservation:'none', activeChildCancel:false, goalNativeContinuation:false, costReporting:'none', usageTokensReporting:false, imagePrompt:false, embeddedContextPrompt:false, systemPromptAppend:false };

function makeHandle(spec) {
  const buf = [];
  let wake = null;
  let closed = false;
  let seq = 0;
  const push = (type, extra = {}) => {
    buf.push({ type, eventId: 'e_' + (++seq), bindingId: spec.bindingId, nativeSeq: seq, occurredAt: Date.now(), ...extra });
    if (wake) { const w = wake; wake = null; w(); }
  };
  return {
    bindingId: spec.bindingId,
    nativeRef: { sessionId: 'sig_nat_' + spec.bindingId },
    capabilities: caps,
    async send(input) {
      push('turn_started');
      push('message_completed', { messageId: 'm1', role: 'assistant', blocks: [{ type: 'text', text: 'ok' }] });
      push('turn_completed');
      push('session_settled');
      return { localPromptId: input.localPromptId || 'l1' };
    },
    async steer() { return { kind: 'injected' }; },
    async interrupt() { push('session_settled'); },
    async configure(p) { return { ...p, updatedAt: Date.now() }; },
    async respondToRequest() {},
    async close() {
      if (closed) return;
      closed = true;
      fs.writeFileSync(${JSON.stringify(path.join(dir, 'handle-closed.flag'))}, 'closed');
      if (wake) { const w = wake; wake = null; w(); }
    },
    async *subscribe() {
      let i = 0;
      for (;;) {
        while (i < buf.length) yield buf[i++];
        if (closed) return;
        await new Promise(r => { wake = r; });
        if (closed && i >= buf.length) return;
      }
    },
  };
}

const fakeDriver = {
  kind: 'omp-rpc',
  async probe() { return { ok: true, status: 'healthy', checkedAt: Date.now() }; },
  async open(spec) { return makeHandle(spec); },
};

const rt = await startDaemon({
  workbenchHome: ${JSON.stringify(home)},
  ompBinaryPath: ${JSON.stringify(ompBin)},
  sessionServiceDrivers: { 'omp-rpc': fakeDriver },
});

let stopping = false;
async function onSig() {
  if (stopping) return;
  stopping = true;
  try { await rt.stop({ graceMs: 4_000 }); } catch {}
  process.exit(0);
}
process.on('SIGTERM', onSig);
process.on('SIGINT', onSig);
process.stdout.write(JSON.stringify({ ready: true, socketPath: rt.socketPath, dbPath: rt.config.dbPath }) + '\\n');
`;
    fs.writeFileSync(entryPath, entrySource);

    const ch = spawn(process.execPath, ['--conditions=source', '--import', tsxLoaderUrl, entryPath], {
      env: { ...process.env, WORKBENCH_HOME: home },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    children.push(ch);
    let stderrTail = '';
    ch.stderr?.on('data', (d) => { stderrTail = (stderrTail + String(d)).slice(-4_000); });
    ch.stdout?.on('data', () => {});

    let readyInfo: { socketPath: string; dbPath: string } | null = null;
    const readyPromise = new Promise<void>((resolve, reject) => {
      let outBuf = '';
      ch.stdout?.on('data', (d) => {
        outBuf += String(d);
        const idx = outBuf.indexOf('\n');
        if (idx >= 0 && !readyInfo) {
          const firstLine = outBuf.slice(0, idx);
          try {
            readyInfo = JSON.parse(firstLine) as { socketPath: string; dbPath: string };
            resolve();
          } catch { /* ignore partial */ }
        }
      });
      ch.once('exit', (code, sig) => reject(new Error(`child exited early (${code}/${sig}): ${stderrTail}`)));
    });
    await readyPromise;

    const client = await connectClient(readyInfo!.socketPath);
    const opened = await client.request<{ threadId: string; bindingId: string }>('thread.open', {
      cwd: dir,
      driverKind: 'omp-rpc',
      mode: 'managed',
    });
    expect(opened.bindingId).toBeTruthy();

    const exitPromise = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((resolve) => {
      ch.once('exit', (code, signal) => resolve({ code, signal }));
    });
    ch.kill('SIGTERM');
    const res = await Promise.race([
      exitPromise,
      new Promise<never>((_, reject) => setTimeout(() => reject(new Error(`SIGTERM child timeout: ${stderrTail}`)), 15_000)),
    ]);
    expect(res.code).toBe(0);
    expect(fs.existsSync(path.join(dir, 'handle-closed.flag'))).toBe(true);

    const db = openDatabase(readyInfo!.dbPath);
    try {
      const c = (db.prepare('SELECT COUNT(*) AS c FROM session_bindings WHERE active_writer_key IS NOT NULL').get() as { c: number }).c;
      expect(c).toBe(0);
    } finally {
      closeDatabase(db);
    }
  }, 30_000);
});
