import fs from 'node:fs';
import path from 'node:path';
import { PassThrough } from 'node:stream';
import { describe, expect, it } from 'vitest';
import { OmpRpcClient, type ResponseFrame } from '@wb/runtime-omp/client';
import { OmpModelRestoreError, OmpRpcError } from '@wb/runtime-omp/errors';
import { OMP_CHUNK_BYTES } from '@wb/runtime-omp/chunks';

const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..', '..');
const FIXTURE_DIR = path.join(REPO_ROOT, 'packages', 'testkit', 'fixtures', 'omp-19.8.15');

function loadEntries(name: string): Array<{ dir: string; frame: Record<string, unknown> }> {
  return fs.readFileSync(path.join(FIXTURE_DIR, name), 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l) as { dir: string; frame: Record<string, unknown> });
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function waitUntil(pred: () => boolean, ms = 2000): Promise<void> {
  const t0 = Date.now();
  while (!pred()) {
    if (Date.now() - t0 > ms) throw new Error('waitUntil timeout');
    await sleep(5);
  }
}

class FakePeer {
  stdout = new PassThrough();
  stdin = new PassThrough();
  stderr = new PassThrough();
  sent: Record<string, unknown>[] = [];
  autoNegotiate = true;
  private lineBuf = '';

  constructor() {
    this.stdin.on('data', (d) => {
      this.lineBuf += d.toString('utf8');
      let idx;
      while ((idx = this.lineBuf.indexOf('\n')) >= 0) {
        const line = this.lineBuf.slice(0, idx);
        this.lineBuf = this.lineBuf.slice(idx + 1);
        if (!line.trim()) continue;
        const cmd = JSON.parse(line) as Record<string, unknown>;
        this.sent.push(cmd);
        if (this.autoNegotiate && cmd.type === 'negotiate_protocol') {
          setTimeout(() => {
            this.send({ id: cmd.id, type: 'response', command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } });
          }, 2);
        }
      }
    });
    this.stdin.resume();
  }

  send(obj: Record<string, unknown>): void {
    this.stdout.write(JSON.stringify(obj) + '\n');
  }

  streams(exited?: Promise<{ code: number | null; signal?: string | null }>) {
    return { stdout: this.stdout, stdin: this.stdin, stderr: this.stderr, ...(exited ? { exited } : {}) };
  }

  readyFrame(extra: Record<string, unknown> = {}): Record<string, unknown> {
    return {
      type: 'ready',
      protocolVersion: 1,
      supportedProtocolVersions: [1, 2],
      maxFrameBytes: 1024 * 1024,
      maxReassembledFrameBytes: 64 * 1024 * 1024,
      supportsBashExcludeFromContext: true,
      ...extra,
    };
  }

  async connect(opts = {}): Promise<OmpRpcClient> {
    setTimeout(() => this.send(this.readyFrame()), 2);
    return OmpRpcClient.connect(this.streams(), { handshakeTimeoutMs: 2000, defaultRequestTimeoutMs: 1000, ...opts });
  }

  cleanup(): void {
    this.stdout.destroy();
    this.stdin.destroy();
    this.stderr.destroy();
  }
}

describe('OmpRpcClient request correlation and concurrent event streaming', () => {
  it('auto-injects unique ids, matches out-of-order responses by id, and never blocks responses on stream listeners', async () => {
    const peer = new FakePeer();
    const client = await peer.connect();
    const receivedEvents: Record<string, unknown>[] = [];
    // First listener is slow-async and second throws: neither may block command response resolution.
    client.onFrame((f) => {
      void new Promise((r) => setTimeout(r, 200));
      void f;
    });
    client.onFrame(() => { throw new Error('subscriber bug'); });
    client.onFrame((f) => { receivedEvents.push(f); });

    const p1 = client.request({ type: 'get_state' });
    const p2 = client.request({ type: 'get_session_stats' });
    const p3 = client.request({ type: 'get_available_models' });
    await waitUntil(() => peer.sent.filter((c) => c.type !== 'negotiate_protocol').length === 3);

    const cmds = peer.sent.filter((c) => c.type !== 'negotiate_protocol');
    const ids = cmds.map((c) => c.id as string);
    expect(ids.every((id) => typeof id === 'string' && id.length > 0)).toBe(true);
    expect(new Set(ids).size).toBe(3);
    expect(client.pendingRequestCount).toBe(3);

    // Emit events between responses, resolving in order [3, 1, 2].
    peer.send({ type: 'message_update', marker: 'ev-before-r3' });
    peer.send({ id: ids[2], type: 'response', command: 'get_available_models', success: true, data: { tag: 'third' } });
    peer.send({ type: 'tool_execution_start', toolCallId: 'tc1', toolName: 'read' });
    peer.send({ id: ids[0], type: 'response', command: 'get_state', success: true, data: { tag: 'first' } });
    peer.send({ type: 'prompt_result', id: 'x', agentInvoked: true, status: 'completed', sessionSettled: true });
    peer.send({ id: ids[1], type: 'response', command: 'get_session_stats', success: true, data: { tag: 'second' } });

    const [r1, r2, r3] = await Promise.all([p1, p2, p3]);
    expect(r1.id).toBe(ids[0]);
    expect(r1.data).toEqual({ tag: 'first' });
    expect(r2.id).toBe(ids[1]);
    expect(r2.data).toEqual({ tag: 'second' });
    expect(r3.id).toBe(ids[2]);
    expect(r3.data).toEqual({ tag: 'third' });
    expect(client.pendingRequestCount).toBe(0);

    // Allow microtasks from emitFrame to settle (synchronous dispatch anyway)
    expect(receivedEvents.map((f) => f.type)).toEqual(['message_update', 'tool_execution_start', 'prompt_result']);
    expect(receivedEvents.every((f) => f.type !== 'response')).toBe(true);

    await client.close();
    expect(client.activeTimerCount).toBe(0);
    peer.cleanup();
  });

  it('preserves explicit caller id and rejects duplicate in-flight ids with IDEMPOTENCY_CONFLICT', async () => {
    const peer = new FakePeer();
    const client = await peer.connect();
    const p1 = client.request({ type: 'get_state', id: 'explicit-fixed-1' });
    await waitUntil(() => peer.sent.some((c) => c.id === 'explicit-fixed-1'));
    await expect(client.request({ type: 'get_state', id: 'explicit-fixed-1' })).rejects.toMatchObject({ domainCode: 'IDEMPOTENCY_CONFLICT' });
    peer.send({ id: 'explicit-fixed-1', type: 'response', command: 'get_state', success: true, data: { ok: 1 } });
    const r = await p1;
    expect(r.id).toBe('explicit-fixed-1');
    await client.close();
    peer.cleanup();
  });

  it('handles command response with success:false as resolved ResponseFrame (caller inspects error/code)', async () => {
    const peer = new FakePeer();
    const client = await peer.connect();
    const p = client.request({ type: 'get_state', id: 'fail-1' });
    await waitUntil(() => peer.sent.some((c) => c.id === 'fail-1'));
    peer.send({ id: 'fail-1', type: 'response', command: 'get_state', success: false, error: 'session_busy', code: 'session_busy' });
    const resp: ResponseFrame = await p;
    expect(resp.success).toBe(false);
    expect(resp.error).toBe('session_busy');
    expect(client.pendingRequestCount).toBe(0);
    await client.close();
    peer.cleanup();
  });
});

describe('OmpRpcClient disconnect, timeout, and abort recovery', () => {
  it('rejects all pending requests and cleans all timers/chunk state when stdout closes', async () => {
    const peer = new FakePeer();
    const client = await peer.connect();
    const closeEvents: string[] = [];
    client.onClose((info) => closeEvents.push(info.reason));

    const promises = [
      client.request({ type: 'get_state' }, { timeoutMs: 60_000 }),
      client.request({ type: 'prompt', message: 'hi' }, { timeoutMs: 60_000 }),
      client.request({ type: 'steer', message: 's' }, { timeoutMs: 60_000 }),
      client.request({ type: 'get_messages' }, { timeoutMs: 60_000 }),
    ];
    const settled = promises.map((p) => p.catch((e: unknown) => e));
    await waitUntil(() => client.pendingRequestCount === 4);

    // Feed one incomplete rpc_chunk fragment so reassembler has pending state too
    const totalBytes = 5 * 1024 * 1024;
    const slice = Buffer.alloc(OMP_CHUNK_BYTES, 120);
    peer.send({ type: 'rpc_chunk', chunkId: 'half', index: 0, count: 20, byteLength: totalBytes, data: slice.toString('base64') });
    expect(client.hasPendingChunks).toBe(true);

    peer.stdout.end();
    const errs = await Promise.all(settled);
    for (const e of errs) {
      expect(e).toBeInstanceOf(OmpRpcError);
      expect(['omp_stdout_closed', 'omp_closed_before_ready']).toContain((e as OmpRpcError).reasonCode);
    }
    expect(client.pendingRequestCount).toBe(0);
    expect(client.activeTimerCount).toBe(0);
    expect(client.hasPendingChunks).toBe(false);
    expect(client.state).toBe('closed');
    expect(closeEvents.length).toBe(1);

    await expect(client.request({ type: 'get_state' })).rejects.toBeInstanceOf(OmpRpcError);
    await client.close(); // idempotent close
    peer.cleanup();
  });

  it('rejects pending requests on process exit with exitCode/stderrTail details and closes handle state', async () => {
    const peer = new FakePeer();
    let resolveExit!: (v: { code: number | null; signal?: string | null }) => void;
    const exited = new Promise<{ code: number | null; signal?: string | null }>((r) => { resolveExit = r; });
    const p = OmpRpcClient.connect(peer.streams(exited), { handshakeTimeoutMs: 2000 });
    setTimeout(() => peer.send(peer.readyFrame()), 2);
    const client = await p;
    expect(client.isReady).toBe(true);

    const pendingP = client.request({ type: 'get_state' }, { timeoutMs: 60_000 });
    const guarded = pendingP.catch((e: unknown) => e);
    await waitUntil(() => client.pendingRequestCount === 1);
    peer.stderr.write('fatal runtime crash detail\n');
    await sleep(10);
    resolveExit({ code: 1, signal: null });

    const err = await guarded;
    expect(err).toBeInstanceOf(OmpRpcError);
    expect((err as OmpRpcError).reasonCode).toBe('process_exited');
    expect((err as OmpRpcError).details?.exitCode).toBe(1);
    expect(String((err as OmpRpcError).details?.stderrTail)).toContain('fatal runtime crash detail');
    expect(client.state).toBe('closed');
    expect(client.pendingRequestCount).toBe(0);
    expect(client.activeTimerCount).toBe(0);
    await client.close();
    peer.cleanup();
  });

  it('request timeout and AbortSignal both reject and clean up pending map/timers', async () => {
    const peer = new FakePeer();
    const client = await peer.connect();

    let timeoutErr: unknown;
    try { await client.request({ type: 'get_state' }, { timeoutMs: 40 }); } catch (e) { timeoutErr = e; }
    expect(timeoutErr).toBeInstanceOf(OmpRpcError);
    expect((timeoutErr as OmpRpcError).domainCode).toBe('TIMEOUT');
    expect((timeoutErr as OmpRpcError).reasonCode).toBe('request_timeout');
    expect(client.pendingRequestCount).toBe(0);

    const ac = new AbortController();
    const pAbort = client.request({ type: 'steer', message: 'x' }, { signal: ac.signal });
    await waitUntil(() => client.pendingRequestCount === 1);
    ac.abort();
    await expect(pAbort).rejects.toMatchObject({ domainCode: 'CANCELLED', reasonCode: 'request_aborted' });
    expect(client.pendingRequestCount).toBe(0);

    await client.close();
    expect(client.activeTimerCount).toBe(0);
    peer.cleanup();
  });
});

describe('OmpRpcClient.connect handshake edge cases', () => {
  it('rejects ready timeout with TIMEOUT and includes stderrTail', async () => {
    const peer = new FakePeer();
    const p = OmpRpcClient.connect(peer.streams(), { handshakeTimeoutMs: 80 });
    peer.stderr.write('diagnostic: no model provider configured\n');
    let err: unknown;
    try { await p; } catch (e) { err = e; }
    expect(err).toBeInstanceOf(OmpRpcError);
    expect((err as OmpRpcError).domainCode).toBe('TIMEOUT');
    expect((err as OmpRpcError).reasonCode).toBe('ready_timeout');
    expect(String((err as OmpRpcError).details?.stderrTail)).toContain('no model provider configured');
    peer.cleanup();
  });

  it('rejects exit code 1 before ready with OmpModelRestoreError and stderrTail', async () => {
    const peer = new FakePeer();
    let resolveExit!: (v: { code: number | null; signal?: string | null }) => void;
    const exited = new Promise<{ code: number | null; signal?: string | null }>((r) => { resolveExit = r; });
    const p = OmpRpcClient.connect(peer.streams(exited), { handshakeTimeoutMs: 1000 });
    peer.stderr.write('ModelRestore failed: configured model demo/gone could not be restored\n');
    await sleep(15);
    resolveExit({ code: 1, signal: null });

    let err: unknown;
    try { await p; } catch (e) { err = e; }
    expect(err).toBeInstanceOf(OmpModelRestoreError);
    expect((err as OmpModelRestoreError).domainCode).toBe('INFRA_ERROR');
    expect((err as OmpModelRestoreError).reasonCode).toBe('model_restore_failed');
    expect((err as Error).message).toContain('ModelRestore');
    expect(String((err as OmpModelRestoreError).details?.stderrTail)).toContain('demo/gone');
    peer.cleanup();
  });

  it('rejects when stdout closes before ready and caches pre-ready frames for later subscribers', async () => {
    const peerA = new FakePeer();
    peerA.send({ type: 'notice', level: 'warning', message: 'early notice' });
    setTimeout(() => peerA.stdout.end(), 10);
    let errA: unknown;
    try { await OmpRpcClient.connect(peerA.streams(), { handshakeTimeoutMs: 500 }); } catch (e) { errA = e; }
    expect(errA).toBeInstanceOf(OmpRpcError);
    expect(String((errA as OmpRpcError).details?.preReadyFrameTypes)).toContain('notice');
    peerA.cleanup();

    const peerB = new FakePeer();
    peerB.send({ type: 'notice', level: 'info', message: 'pre-ready notice delivered later' });
    const clientB = await peerB.connect();
    const seen: string[] = [];
    clientB.onFrame((f) => seen.push(String(f.type) + (f.message ? ':' + String(f.message) : '')));
    expect(seen.some((s) => s.includes('notice') && s.includes('pre-ready notice delivered later'))).toBe(true);
    expect(seen.some((s) => s.startsWith('ready'))).toBe(true);
    await clientB.close();
    peerB.cleanup();
  });

  it('rejects negotiate_protocol failure with UNSUPPORTED_CAPABILITY', async () => {
    const peer = new FakePeer();
    peer.autoNegotiate = false;
    const p = OmpRpcClient.connect(peer.streams(), { handshakeTimeoutMs: 500 });
    setTimeout(() => {
      peer.send(peer.readyFrame());
      setTimeout(() => {
        const neg = peer.sent.find((c) => c.type === 'negotiate_protocol')!;
        peer.send({ id: neg.id, type: 'response', command: 'negotiate_protocol', success: true, data: { protocolVersion: 1 } });
      }, 5);
    }, 5);
    let err: unknown;
    try { await p; } catch (e) { err = e; }
    expect(err).toBeInstanceOf(OmpRpcError);
    expect((err as OmpRpcError).domainCode).toBe('UNSUPPORTED_CAPABILITY');
    peer.cleanup();
  });
});

describe('Replay real Spike fixtures through OmpRpcClient', () => {
  it('replays fixture 02 normal prompt frames and matches prompt response + prompt_result + session_settled', async () => {
    const entries = loadEntries('02-prompt-settled.jsonl');
    const inFrames = entries.filter((e) => e.dir === 'in').map((e) => e.frame);
    const outPrompt = entries.find((e) => e.dir === 'out' && e.frame.type === 'prompt')!.frame;

    const peer = new FakePeer();
    peer.autoNegotiate = false;
    const p = OmpRpcClient.connect(peer.streams(), { handshakeTimeoutMs: 2000, defaultRequestTimeoutMs: 2000 });
    // Replay all `in` frames up to the negotiate_protocol response from the real fixture.
    const negRespIdx = inFrames.findIndex((f) => f.type === 'response' && f.command === 'negotiate_protocol');
    for (const f of inFrames.slice(0, negRespIdx)) {
      peer.send(f);
      await sleep(1);
    }
    await waitUntil(() => peer.sent.some((c) => c.type === 'negotiate_protocol'));
    const clientNegId = peer.sent.find((c) => c.type === 'negotiate_protocol')!.id as string;
    const realNegResp = inFrames[negRespIdx]!;
    peer.send({ ...realNegResp, id: clientNegId });
    const client = await p;
    expect(client.protocolVersion).toBe(2);
    expect(client.maxFrameBytes).toBe(1024 * 1024);

    const events: Record<string, unknown>[] = [];
    client.onFrame((f) => events.push(f));

    // Issue prompt using the exact id from fixture's `dir: out` prompt so the fixture's real `response` matches.
    const req = client.request({ type: 'prompt', id: outPrompt.id, message: outPrompt.message });
    const afterNeg = inFrames.slice(negRespIdx + 1);
    for (const f of afterNeg) {
      // Deliver in random-sized byte slices
      const line = Buffer.from(JSON.stringify(f) + '\n', 'utf8');
      peer.stdout.write(line.subarray(0, Math.min(37, line.length)));
      if (line.length > 37) peer.stdout.write(line.subarray(37));
      await sleep(1);
    }

    const resp = await req;
    expect(resp.type).toBe('response');
    expect(resp.id).toBe(outPrompt.id);
    expect(resp.command).toBe('prompt');
    expect(resp.success).toBe(true);

    const prIdx = events.findIndex((f) => f.type === 'prompt_result');
    const ssIdx = events.findIndex((f) => f.type === 'session_settled');
    expect(prIdx).toBeGreaterThanOrEqual(0);
    expect(ssIdx).toBeGreaterThan(prIdx);
    expect(events[prIdx]?.sessionSettled).toBe(true);
    expect(events.some((f) => f.type === 'message_end' && (f.message as Record<string, unknown>)?.role === 'assistant')).toBe(true);

    await client.close();
    peer.cleanup();
  });

  it('replays fixture 04 real event frames interleaved with shuffled command responses for 4 concurrent requests', async () => {
    const entries = loadEntries('04-host-tools.jsonl');
    const realNonResponse = entries.filter((e) => e.dir === 'in' && e.frame.type !== 'response' && e.frame.type !== 'rpc_chunk').map((e) => e.frame);

    const peer = new FakePeer();
    peer.autoNegotiate = false;
    const readyFrame = loadEntries('01-ready-handshake.jsonl').find((e) => e.frame.type === 'ready')!.frame;
    const p = OmpRpcClient.connect(peer.streams(), { handshakeTimeoutMs: 2000, defaultRequestTimeoutMs: 2000 });
    const readyBytes = Buffer.from(JSON.stringify(readyFrame) + '\n', 'utf8');
    for (let i = 0; i < readyBytes.length; i += 7) peer.stdout.write(readyBytes.subarray(i, i + 7));
    await waitUntil(() => peer.sent.some((c) => c.type === 'negotiate_protocol'));
    const negId = peer.sent.find((c) => c.type === 'negotiate_protocol')!.id;
    peer.send({ id: negId, type: 'response', command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } });
    const c = await p;

    const ids = ['req-alpha', 'req-beta', 'req-gamma', 'req-delta'];
    const reqs = ids.map((id) => c.request({ type: 'get_state', id }));
    await waitUntil(() => peer.sent.filter((x) => typeof x.id === 'string' && x.id.startsWith('req-')).length === 4);

    const order = [2, 0, 3, 1]; // gamma, alpha, delta, beta
    // Drain handshake early-frame buffer (`ready` etc.) first, then collect scenario events.
    const offDrain = c.onFrame(() => {});
    offDrain();
    const eventsSeen: string[] = [];
    c.onFrame((f) => eventsSeen.push(String(f.type)));

    for (let step = 0; step < 8; step++) {
      if (step % 2 === 0 && realNonResponse.length > 0) {
        const sample = realNonResponse[(step / 2) % realNonResponse.length]!;
        peer.send(sample);
      } else {
        const idx = order[step >> 1]!;
        peer.send({ id: ids[idx], type: 'response', command: 'get_state', success: true, data: { slot: idx, tag: ids[idx] } });
      }
    }

    const results = await Promise.all(reqs);
    results.forEach((r, i) => {
      expect(r.id).toBe(ids[i]);
      expect((r.data as { tag: string }).tag).toBe(ids[i]);
      expect((r.data as { slot: number }).slot).toBe(i);
    });
    expect(c.pendingRequestCount).toBe(0);
    expect(eventsSeen.length).toBe(4);

    await c.close();
    peer.cleanup();
  });
});
