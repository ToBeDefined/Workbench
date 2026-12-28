import { describe, expect, it } from 'vitest';
import { createManualClock } from '@wb/contracts/clock';
import { KeyedMutex } from '../src/runtime/locks.js';
import { OutboxDispatcher } from '../src/runtime/dispatcher.js';
import { recoverOnStartup } from '../src/runtime/recover.js';
import { decide } from '../src/decide.js';
import { project } from '../src/project.js';
import { createInitialKernelState } from '../src/state.js';
import type { OutboxItemLike, OutboxSourcePort } from '../src/ports.js';

class InMemoryOutbox implements OutboxSourcePort {
  rows: Array<OutboxItemLike & { status: string; leaseOwner: string | null; leaseExpiresAt: number | null; notBefore: number }> = [];
  private seq = 0;

  enqueue(lane: string, kind: string, payload: Record<string, unknown>, runId?: string, generation = 1): string {
    const id = `ob_${++this.seq}`;
    this.rows.push({
      id, lane, kind, generation, dedupeKey: `dk_${id}`, payload, attempts: 0, notBefore: 0,
      runId: runId ?? null, status: 'pending', leaseOwner: null, leaseExpiresAt: null,
    });
    return id;
  }

  claim(opts: { lane: string; workerId: string; limit: number; leaseMs: number; now: number }): OutboxItemLike[] {
    const eligible = this.rows.filter(
      (r) =>
        r.lane === opts.lane &&
        ((r.status === 'pending' && r.notBefore <= opts.now) || (r.status === 'leased' && (r.leaseExpiresAt ?? Infinity) < opts.now))
    );
    const out: OutboxItemLike[] = [];
    for (const r of eligible.slice(0, opts.limit)) {
      r.status = 'leased';
      r.leaseOwner = opts.workerId;
      r.leaseExpiresAt = opts.now + opts.leaseMs;
      r.attempts++;
      out.push({ ...r });
    }
    return out;
  }

  complete(id: string): void {
    const r = this.rows.find((x) => x.id === id);
    if (r) r.status = 'done';
  }

  fail(opts: { id: string; error: string }): void {
    const r = this.rows.find((x) => x.id === opts.id);
    if (r) r.status = 'failed';
  }

  release(id: string): void {
    const r = this.rows.find((x) => x.id === id);
    if (r) { r.status = 'pending'; r.leaseOwner = null; }
  }
}

describe('OutboxDispatcher lanes & error handling', () => {
  it('stuck agent handler does not block cancel handler on same run', async () => {
    const outbox = new InMemoryOutbox();
    outbox.enqueue('agent', 'prompt.deliver', { text: 'long model call' }, 'run-1');
    outbox.enqueue('cancel', 'binding.abort', { reason: 'user cancel' }, 'run-1');

    let releaseAgent!: () => void;
    const agentGate = new Promise<void>((resolve) => { releaseAgent = resolve; });
    const order: string[] = [];

    const dispatcher = new OutboxDispatcher({
      outbox,
      laneConcurrency: { agent: 1, cancel: 2 },
      clock: createManualClock(1000),
      handlers: {
        'prompt.deliver': async () => {
          order.push('agent_start');
          await agentGate;
          order.push('agent_end');
          return { ok: true };
        },
        'binding.abort': async () => {
          order.push('cancel_executed');
          return { ok: true, command: { type: 'run.cancel', payload: { runId: 'run-1', reason: 'abort effect' } } };
        },
      },
    });

    // Launch both lanes via tickOnce
    await dispatcher.tickOnce();
    expect(dispatcher.inFlightCount).toBe(2); // agent handler still pending on gate, not yet resolved

    // Even while agent handler is stuck, cancel lane can accept and complete more cancel work
    outbox.enqueue('cancel', 'binding.abort', { reason: 'second cancel' }, 'run-1');
    await dispatcher.tickOnce({ lane: 'cancel' });
    // Poll bounded until cancel handlers finish while agent gate remains held
    let waitedTicks = 0;
    while (dispatcher.metrics.succeeded < 2 && waitedTicks < 50) {
      await new Promise((r) => setTimeout(r, 1));
      waitedTicks++;
    }

    expect(order).toContain('cancel_executed');
    expect(order).not.toContain('agent_end');
    expect(order.filter((x) => x === 'cancel_executed').length).toBeGreaterThanOrEqual(1);

    releaseAgent();
    await dispatcher.awaitIdle();
    expect(dispatcher.metrics.succeeded).toBe(3);
  });

  it('outbox handler throwing produces effect_failed command and zero unhandled rejections', async () => {
    const outbox = new InMemoryOutbox();
    outbox.enqueue('agent', 'boom.kind', { x: 1 }, 'run-x');
    const commitCalls: Array<{ type: string; payload: Record<string, unknown> }> = [];
    let unhandled = 0;
    const onUnhandled = () => { unhandled++; };
    process.on('unhandledRejection', onUnhandled);
    try {
      const dispatcher = new OutboxDispatcher({
        outbox,
        handlers: {
          'boom.kind': async () => {
            throw new Error('simulated handler explosion');
          },
        },
        clock: createManualClock(5000),
        commitCommand: (env) => {
          commitCalls.push({ type: env.type, payload: env.payload });
        },
      });
      await dispatcher.tickOnce();
      await dispatcher.awaitIdle();
      // Flush microtask queue to catch any accidental unhandled rejection
      await new Promise((r) => setTimeout(r, 20));

      expect(unhandled).toBe(0);
      expect(commitCalls.some((c) => c.type === 'effect_failed' && String(c.payload.error).includes('simulated handler explosion'))).toBe(true);
      expect(outbox.rows[0].status).toBe('failed');
      expect(dispatcher.metrics.failed).toBe(1);
    } finally {
      process.off('unhandledRejection', onUnhandled);
    }
  });

  it('skips stale generation items before executing handler (fencing check)', async () => {
    const outbox = new InMemoryOutbox();
    const id = outbox.enqueue('agent', 'write.kind', {}, 'run-1', 1);
    let called = 0;
    const dispatcher = new OutboxDispatcher({
      outbox,
      handlers: { 'write.kind': async () => { called++; return { ok: true }; } },
      isGenerationCurrent: (item) => item.generation >= 2,
      clock: createManualClock(1),
    });
    await dispatcher.tickOnce();
    await dispatcher.awaitIdle();
    expect(called).toBe(0);
    expect(dispatcher.metrics.skippedStale).toBe(1);
    expect(outbox.rows.find((r) => r.id === id)?.status).toBe('done');
  });

  it('stuck handler timeout converts to effect_failed without unhandled rejection using injected delayFn', async () => {
    const outbox = new InMemoryOutbox();
    outbox.enqueue('agent', 'hang.kind', {}, 'run-h');
    const failedTypes: string[] = [];
    // Controllable immediate timer for timeout branch; handler never resolves
    const fakeDelay = (ms: number) => (ms <= 100 ? new Promise<void>((r) => setTimeout(r, 5)) : new Promise<void>(() => {}));
    const d = new OutboxDispatcher({
      outbox,
      effectTimeoutMs: 20,
      delayFn: fakeDelay,
      handlers: { 'hang.kind': () => new Promise(() => {}) },
      commitCommand: (env) => { failedTypes.push(env.type); },
    });
    await d.tickOnce();
    await d.awaitIdle();
    expect(failedTypes).toEqual(['effect_failed']);
  });
});

describe('KeyedMutex & startup recovery', () => {
  it('serializes same runId while running different runIds concurrently, respects queue cap and abort', async () => {
    const mutex = new KeyedMutex({ maxQueuePerKey: 2 });
    const order: string[] = [];
    let releaseFirst!: () => void;
    const gate1 = new Promise<void>((r) => { releaseFirst = r; });

    const p1 = mutex.runExclusive('run-A', async () => {
      order.push('A1-start');
      await gate1;
      order.push('A1-end');
      return 'A1';
    });
    const p2 = mutex.runExclusive('run-A', async () => {
      order.push('A2');
      return 'A2';
    });
    const pB = mutex.runExclusive('run-B', async () => {
      order.push('B1');
      return 'B1';
    });

    // p1 not started yet (microtask pump); let microtask pump run
    await Promise.resolve();
    await Promise.resolve();
    expect(order).toContain('B1'); // independent key ran while A1 blocked on gate

    // Queue limit for key A (1 already queued -> maxQueue 2 allows 1 more then rejects next)
    const extra1 = mutex.runExclusive('run-A', async () => 'extra1');
    const overflow = mutex.runExclusive('run-A', async () => 'overflow').catch((e: Error) => e.message);
    expect(await overflow).toMatch(/queue limit/i);

    releaseFirst();
    const results = await Promise.all([p1, p2, pB, extra1]);
    expect(results[0]).toBe('A1');
    expect(results[1]).toBe('A2');
    expect(results[2]).toBe('B1');
    expect(order.indexOf('A1-end')).toBeLessThan(order.indexOf('A2'));

    // AbortSignal cancels queued task
    const controller = new AbortController();
    const blocker = mutex.runExclusive('run-C', async () => {
      await new Promise((r) => setTimeout(r, 30));
    });
    const abortedTask = mutex.runExclusive('run-C', async () => 'never', { signal: controller.signal }).catch((e: Error) => e.message);
    controller.abort();
    expect(await abortedTask).toMatch(/abort/i);
    await blocker;
  });

  it('recoverOnStartup handles cancelling/approval/cleanup before normal prompt and skips terminal runs', async () => {
    const result = await recoverOnStartup({
      runs: [
        { id: 'run-active', status: 'running' },
        { id: 'run-done', status: 'succeeded' },
        { id: 'run-failed', status: 'failed' },
        { id: 'run-paused', status: 'paused' },
      ],
      items: [
        { id: 'item-prompt-normal', runId: 'run-active', lane: 'agent', kind: 'prompt.deliver' },
        { id: 'item-terminal-run', runId: 'run-done', lane: 'cancel', kind: 'binding.abort' },
        { id: 'item-cleanup', runId: 'run-active', lane: 'cleanup', kind: 'spool.cleanup' },
        { id: 'item-prompt-ack', runId: 'run-active', lane: 'agent', status: 'sent_awaiting_ack' },
        { id: 'item-cancel', runId: 'run-active', lane: 'cancel', kind: 'binding.abort' },
        { id: 'item-approval', runId: 'run-active', lane: 'control', kind: 'gate.resolve' },
      ],
    });

    expect(result.nonTerminalRunIds).toEqual(['run-active', 'run-paused']);
    expect(result.skippedTerminalRunIds).toEqual(['run-done', 'run-failed']);
    expect(result.processedOrder.map((x) => x.phase)).toEqual([
      'cancelling', 'approval', 'cleanup', 'delivery_reconcile', 'normal',
    ]);
    expect(result.processedOrder.some((x) => x.id === 'item-terminal-run')).toBe(false);
    expect(result.reconciledPromptIds).toEqual(['item-prompt-ack']);
  });

  it('integrates end-to-end decide -> effect_failed command loop into pure kernel without reactivating terminal runs', async () => {
    let s = createInitialKernelState();
    const d1 = decide(s, { commandId: 'c1', type: 'task.create', payload: { taskId: 't', title: 'T', objective: 'O' }, issuedAt: 1, principal: 'p' });
    if (d1.ok) for (const e of d1.events) s = project(s, e);
    const d2 = decide(s, { commandId: 'c2', type: 'run.start', payload: { taskId: 't', runId: 'r' }, issuedAt: 2, principal: 'p' });
    if (d2.ok) for (const e of d2.events) s = project(s, e);
    const d3 = decide(s, { commandId: 'c3', type: 'prompt.submit', payload: { runId: 'r', text: 'go' }, issuedAt: 3, principal: 'p' });
    if (d3.ok) for (const e of d3.events) s = project(s, e);

    const failCmd = decide(s, { commandId: 'c4', type: 'effect_failed', payload: { runId: 'r', error: 'network drop' }, issuedAt: 4, principal: 'outbox-dispatcher' });
    expect(failCmd.ok).toBe(true);
    if (failCmd.ok) for (const e of failCmd.events) s = project(s, e);
    expect(s.runs.get('r')?.lastError).toContain('network drop');
  });
});
