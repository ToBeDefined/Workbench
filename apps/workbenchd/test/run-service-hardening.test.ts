import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { LiveStreamFrameSchema, type LiveStreamFrame } from '@wb/contracts/control/core';
import { UdsClient } from '@wb/protocol/uds-client';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';
import { LiveStreamHub } from '../src/services/live-stream-hub.js';

const tmpDirs: string[] = [];
const runtimes: DaemonRuntime[] = [];
const clients: UdsClient[] = [];

afterEach(async () => {
  while (clients.length) {
    const c = clients.pop()!;
    try { await c.close(); } catch {}
  }
  while (runtimes.length) {
    const rt = runtimes.pop()!;
    try { await rt.stop({ graceMs: 2_000 }); } catch {}
  }
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    try { fs.rmSync(d, { recursive: true, force: true, maxRetries: 3, retryDelay: 50 }); } catch {}
  }
});

function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-hard-'));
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

const STREAM_PIECES = ['Hello', ' ', 'streaming', ' ', 'world', '!'];

function writeStreamFakeOmp(dir: string): string {
  const bin = path.join(dir, 'fake-omp-stream');
  const piecesJson = JSON.stringify(STREAM_PIECES);
  const script = `#!/usr/bin/env node
const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');
const argv = process.argv.slice(2);
if (argv.includes('--version')) { process.stdout.write('omp/19.8.15\\n'); process.exit(0); }
if (argv[0] === 'session' && argv[1] === 'lease') { process.stdout.write(JSON.stringify({ held: [], unknown: [] }) + '\\n'); process.exit(0); }
const getIdx = (flag) => { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; };
const sessionDir = getIdx('--session-dir');
const sessionId = getIdx('--session-id') || 'sess-hard-0001';
const sessionFile = sessionDir ? path.join(sessionDir, sessionId + '.jsonl') : undefined;
if (sessionFile) { try { fs.mkdirSync(sessionDir, { recursive: true }); fs.writeFileSync(sessionFile, '', { flag: 'a' }); } catch {} }
const PIECES = ${piecesJson};
let streaming = false;
const send = (o) => { try { process.stdout.write(JSON.stringify(o) + '\\n'); } catch {} };
send({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1, 2], maxFrameBytes: 1048576, maxReassembledFrameBytes: 67108864 });
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  let f; try { f = JSON.parse(line); } catch { return; }
  if (f.type === 'negotiate_protocol') { send({ type: 'response', id: f.id, command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } }); return; }
  if (f.type === 'get_state') {
    send({ type: 'response', id: f.id, command: 'get_state', success: true, data: {
      sessionId, sessionFile, model: { id: 'demo', provider: 'demo' }, thinkingLevel: 'medium',
      isStreaming: streaming, isSettled: !streaming, hasPendingAsyncWork: false, isCompacting: false, queuedMessageCount: 0,
    } });
    return;
  }
  if (f.type === 'prompt') {
    const msg = String(f.message || '');
    send({ type: 'response', id: f.id, command: 'prompt', success: true });
    const msgId = 'msg_' + String(f.id);
    streaming = true;
    send({ type: 'agent_start' });
    if (msg.includes('stream-delta')) {
      let acc = '';
      for (const piece of PIECES) {
        acc += piece;
        send({
          type: 'message_update',
          messageId: msgId,
          assistantMessageEvent: {
            type: 'text_delta', contentIndex: 0, delta: piece,
            partial: { role: 'assistant', content: [{ type: 'text', text: acc }] },
          },
        });
      }
      send({ type: 'message_end', messageId: msgId, message: { role: 'assistant', content: [{ type: 'text', text: acc }], stopReason: 'stop' } });
    } else {
      try { fs.writeFileSync(path.join(process.cwd(), 'plain.txt'), 'ok\\n'); } catch {}
      send({ type: 'message_end', messageId: msgId, message: { role: 'assistant', content: [{ type: 'text', text: 'plain done' }], stopReason: 'stop' } });
    }
    streaming = false;
    send({ type: 'agent_end', messages: [], isTerminal: true, yielded: true });
    send({ type: 'prompt_result', id: f.id, agentInvoked: true, status: 'completed', sessionSettled: true });
    send({ type: 'session_settled' });
    return;
  }
  send({ type: 'response', id: f.id, command: String(f.type), success: true, data: {} });
});
process.stdin.on('end', () => process.exit(0));
process.stdin.on('close', () => process.exit(0));
process.on('SIGTERM', () => process.exit(0));
`;
  fs.writeFileSync(bin, script, { mode: 0o755 });
  fs.chmodSync(bin, 0o755);
  return bin;
}

async function connectClient(socketPath: string): Promise<UdsClient> {
  const c = new UdsClient({ socketPath });
  clients.push(c);
  await c.connect(5_000);
  return c;
}

describe('live.subscribe ephemeral stream channel', () => {
  it('streams coalesced message_delta frames over UDS without persisting deltas to events table, filters correctly, and cleans up on disconnect', async () => {
    const home = makeTmp();
    const fakeOmp = writeStreamFakeOmp(makeTmp());
    const rt = await startDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp });
    runtimes.push(rt);

    const c1 = await connectClient(rt.socketPath);
    const c2 = await connectClient(rt.socketPath);

    const tA = await c1.request<{ taskId: string }>('task.create', { spec: { title: 'stream A', objective: 'stream' } });
    const tB = await c1.request<{ taskId: string }>('task.create', { spec: { title: 'stream B', objective: 'other' } });

    const framesA: LiveStreamFrame[] = [];
    const framesOther: LiveStreamFrame[] = [];
    await c1.subscribe<LiveStreamFrame>('live.subscribe', { taskId: tA.taskId }, (f) => framesA.push(f));
    await c2.subscribe<LiveStreamFrame>('live.subscribe', { taskId: tB.taskId }, (f) => framesOther.push(f));

    await waitUntil(() => rt.router.activeSubscriptions === 2 && rt.runService.activeLiveSubscriptionCount === 2, 5_000, 'two live subscriptions active');

    await c1.request('prompt.submit', { taskId: tA.taskId, text: 'stream-delta please' });
    await waitUntil(async () => {
      const r = await c1.request<{ task: { status: string } }>('task.get', { taskId: tA.taskId });
      return r.task.status === 'done';
    }, 10_000, 'stream task done');
    await sleepSmall(100);

    const deltas = framesA.filter((f) => f.kind === 'message_delta');
    expect(deltas.length).toBeGreaterThanOrEqual(1);
    expect(deltas.length).toBeLessThanOrEqual(STREAM_PIECES.length);
    const joined = deltas.map((f) => (f.kind === 'message_delta' ? f.delta : '')).join('');
    expect(joined).toBe(STREAM_PIECES.join(''));
    expect(deltas.reduce((acc, f) => acc + (f.kind === 'message_delta' ? f.coalescedCount : 0), 0)).toBe(STREAM_PIECES.length);
    for (const f of framesA) expect(LiveStreamFrameSchema.safeParse(f).success).toBe(true);

    // Ephemeral deltas NEVER persisted to durable events table (durable stream only gets message_completed).
    const deltaDbCount = Number((rt.db.prepare("SELECT COUNT(*) AS c FROM events WHERE type = 'message_delta'").get() as { c: number }).c);
    expect(deltaDbCount).toBe(0);
    expect(framesOther).toHaveLength(0);

    // Disconnecting one client disposes its LiveSubscription on server without affecting the other client.
    await c1.close();
    await waitUntil(() => rt.runService.activeLiveSubscriptionCount === 1 && rt.router.activeSubscriptions === 1, 5_000, 'closed client live subscription disposed');
    expect(rt.runService.localSessionHost.activeCount).toBeGreaterThanOrEqual(1); // session binding still alive
    await c2.close();
    await waitUntil(() => rt.runService.activeLiveSubscriptionCount === 0, 5_000, 'all live subscriptions disposed');
  }, 30_000);

  it('LiveStreamHub coalesces tail merges, enforces count/byte bounds with gap frames, and releases memory on return/closeAll', async () => {
    const hub = new LiveStreamHub({ windowMs: 60_000, maxBufferedFrames: 3, maxBufferedBytes: 4096 });
    const sub = hub.subscribe({});
    expect(hub.activeCount).toBe(1);

    const mkMsg = (bindingId: string, messageId: string, delta: string) =>
      ({
        type: 'message_delta',
        eventId: `ev_${messageId}_${Math.random()}`,
        bindingId,
        nativeSeq: 1,
        occurredAt: Date.now(),
        messageId,
        contentIndex: 0,
        delta,
        channel: 'text',
      }) as const;

    // Tail merge within same window: 2 offers for same key merge into 1 coalesced frame after flush
    hub.offer({ bindingId: 'b1', taskId: 't1', runId: 'r1', threadId: 'th1' }, mkMsg('b1', 'm-same', 'foo'));
    hub.offer({ bindingId: 'b1', taskId: 't1', runId: 'r1', threadId: 'th1' }, mkMsg('b1', 'm-same', 'bar'));
    hub.flush();
    const merged = await sub.next();
    expect(merged.done).toBe(false);
    expect(merged.value).toMatchObject({ kind: 'message_delta', delta: 'foobar', coalescedCount: 2 });
    expect(LiveStreamFrameSchema.safeParse(merged.value).success).toBe(true);

    // tool_progress support
    hub.offer(
      { bindingId: 'b1', taskId: 't1', runId: 'r1', threadId: 'th1' },
      { type: 'tool_progress', eventId: 'ev_tp', bindingId: 'b1', nativeSeq: 2, occurredAt: Date.now(), toolCallId: 'tc1', toolName: 'bash', outputDelta: '50%' } as never,
    );
    hub.flush();
    const tp = await sub.next();
    expect(tp.value).toMatchObject({ kind: 'tool_progress', toolCallId: 'tc1', delta: '50%' });

    // Overflow: push 10 distinct message keys without reading -> queue bounded to 3, gap frame first on drain
    for (let i = 0; i < 10; i++) {
      hub.offer({ bindingId: 'b1', taskId: 't1', runId: 'r1', threadId: 'th1' }, mkMsg('b1', `m-distinct-${i}`, `chunk-${i}`));
    }
    hub.flush();
    expect(sub.bufferedCount).toBeLessThanOrEqual(3);
    expect(sub.bufferedBytes).toBeLessThanOrEqual(4096);

    const drained: LiveStreamFrame[] = [];
    for (let i = 0; i < 4; i++) drained.push((await sub.next()).value as LiveStreamFrame);
    expect(drained[0]!.kind).toBe('gap');
    if (drained[0]!.kind === 'gap') expect(drained[0]!.droppedFrames).toBe(7);
    const surviving = drained.slice(1).map((f) => (f.kind === 'message_delta' ? f.delta : ''));
    expect(surviving).toEqual(['chunk-7', 'chunk-8', 'chunk-9']);
    expect(sub.bufferedCount).toBe(0);
    expect(sub.bufferedBytes).toBe(0);
    for (const f of drained) expect(LiveStreamFrameSchema.safeParse(f).success).toBe(true);

    await sub.return!();
    expect(hub.activeCount).toBe(0);
    expect(sub.bufferedCount).toBe(0);
    expect(sub.bufferedBytes).toBe(0);

    // Byte cap enforced even when tail-merging keeps queue item count at 1
    const smallHub = new LiveStreamHub({ windowMs: 60_000, maxBufferedFrames: 100, maxBufferedBytes: 300 });
    const sub2 = smallHub.subscribe({});
    for (let i = 0; i < 50; i++) {
      smallHub.offer({ bindingId: 'b2', taskId: 't2', runId: 'r2', threadId: 'th2' }, mkMsg('b2', 'm-big', 'x'.repeat(20)));
    }
    smallHub.flush();
    expect(sub2.bufferedBytes).toBeLessThanOrEqual(300);
    const first = await sub2.next();
    expect(first.value!.kind).toBe('gap');
    await sub2.return!();
    smallHub.closeAll();
  });

  it('daemon stop closes live subscribers and clears pending window timer', async () => {
    const home = makeTmp();
    const fakeOmp = writeStreamFakeOmp(makeTmp());
    const rt = await startDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp });
    runtimes.push(rt);
    const c = await connectClient(rt.socketPath);
    const got: LiveStreamFrame[] = [];
    await c.subscribe<LiveStreamFrame>('live.subscribe', {}, (f) => got.push(f));
    await waitUntil(() => rt.runService.activeLiveSubscriptionCount === 1, 3_000);
    await rt.stop({ graceMs: 1_000 });
    expect(rt.runService.activeLiveSubscriptionCount).toBe(0);
    expect(rt.runService.liveStreamHub.pendingDeltaKeys).toBe(0);
  });
});

function sleepSmall(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

describe('dirty-only task SQL projection', () => {
  it('updates ONLY the affected task row instead of upserting all tasks in DB on each event', async () => {
    const home = makeTmp();
    const fakeOmp = writeStreamFakeOmp(makeTmp());
    const rt = await startDaemon({ workbenchHome: home, ompBinaryPath: fakeOmp });
    runtimes.push(rt);
    const client = await connectClient(rt.socketPath);

    const taskIds: string[] = [];
    for (let i = 0; i < 25; i++) {
      const r = await client.request<{ taskId: string }>('task.create', {
        spec: { title: `task-${i}`, objective: `objective ${i}` },
      });
      taskIds.push(r.taskId);
    }

    // Install TEMP trigger to record exactly which task rows SQLite updates from here on.
    rt.db.exec('CREATE TEMP TABLE task_update_log (id TEXT)');
    rt.db.exec('CREATE TEMP TRIGGER trg_task_update_log AFTER UPDATE ON tasks BEGIN INSERT INTO temp.task_update_log (id) VALUES (old.id); END');

    const targetId = taskIds[7]!;
    const cancelRes = await client.request<{ status: string }>('task.cancel', { taskId: targetId });
    expect(cancelRes.status).toBe('cancelled');

    const updatedRows = rt.db.prepare('SELECT DISTINCT id FROM temp.task_update_log').all() as Array<{ id: string }>;
    expect(updatedRows.map((r) => r.id)).toEqual([targetId]);

    // Also verify gate/status standalone events on one task don't rewrite other tasks
    rt.db.exec('DELETE FROM temp.task_update_log');
    const secondCancel = await client.request<{ status: string }>('task.cancel', { taskId: taskIds[9]! });
    expect(secondCancel.status).toBe('cancelled');
    const updatedRows2 = rt.db.prepare('SELECT DISTINCT id FROM temp.task_update_log').all() as Array<{ id: string }>;
    expect(updatedRows2.map((r) => r.id)).toEqual([taskIds[9]!]);

    const list = await client.request<{ tasks: Array<{ id: string; status: string }> }>('task.list', { limit: 50 });
    expect(list.tasks.filter((t) => t.status === 'cancelled')).toHaveLength(2);
    expect(list.tasks.filter((t) => t.status === 'ready')).toHaveLength(23);

    rt.db.exec('DROP TRIGGER temp.trg_task_update_log');
    rt.db.exec('DROP TABLE temp.task_update_log');
  }, 20_000);
});
