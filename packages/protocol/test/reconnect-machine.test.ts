import { describe, expect, it, vi } from 'vitest';
import {
  createReconnectMachine,
  computeReconnectDelay,
} from '../src/reconnect-machine.js';
import { SyncClient, type SyncJsonChannel } from '../src/sync-client.js';

describe('reconnect state machine', () => {
  it('grows backoff monotonically up to maxDelayMs and resets to connectable state', () => {
    const machine = createReconnectMachine({ baseDelayMs: 250, maxDelayMs: 4_000, jitterRatio: 0 });
    let state = machine.initialState();
    expect(state.status).toBe('idle');
    expect(state.canConnect).toBe(true);

    const delays: number[] = [];
    let t = machine.reduce(state, { type: 'connect_requested' });
    expect(t.state.status).toBe('connecting');
    expect(t.effects.some((e) => e.type === 'connect')).toBe(true);
    state = t.state;

    for (let i = 0; i < 8; i += 1) {
      t = machine.reduce(state, { type: 'attempt_failed' });
      state = t.state;
      expect(state.status).toBe('backing_off');
      const sched = t.effects.find((e) => e.type === 'schedule_connect');
      expect(sched).toBeDefined();
      delays.push(Number(sched?.afterMs));
      if (i < 7) {
        t = machine.reduce(state, { type: 'connect_requested' });
        state = t.state;
        expect(state.status).toBe('connecting');
      }
    }

    expect(delays).toEqual([250, 500, 1000, 2000, 4000, 4000, 4000, 4000]);
    for (let i = 1; i < 4; i += 1) expect(delays[i]).toBeGreaterThan(delays[i - 1]);
    for (let i = 4; i < delays.length; i += 1) expect(delays[i]).toBeLessThanOrEqual(4_000);

    // Manual reset immediately restores connectable idle state and cancels scheduled work.
    const reset = machine.reduce(state, { type: 'reset' });
    expect(reset.state.status).toBe('idle');
    expect(reset.state.failures).toBe(0);
    expect(reset.state.canConnect).toBe(true);
    expect(reset.state.nextDelayMs).toBeNull();
    expect(reset.effects.some((e) => e.type === 'cancel_scheduled_connect')).toBe(true);

    const afterResetConnect = machine.reduce(reset.state, { type: 'connect_requested' });
    expect(afterResetConnect.state.status).toBe('connecting');
    const failAfterReset = machine.reduce(afterResetConnect.state, { type: 'attempt_failed' });
    expect(failAfterReset.effects.find((e) => e.type === 'schedule_connect')?.afterMs).toBe(250);
  });

  it('applies bounded jitter within configured ratio and caps at maxDelayMs', () => {
    const raws = [250, 500, 1000, 2000, 4000, 8000, 16000];
    for (let i = 1; i <= raws.length; i += 1) {
      const raw = Math.min(15_000, 250 * Math.pow(2, i - 1));
      for (const r of [0, 0.25, 0.5, 0.75, 1]) {
        const d = computeReconnectDelay(i, { baseDelayMs: 250, maxDelayMs: 15_000, jitterRatio: 0.2, randomFn: () => r });
        expect(d).toBeGreaterThanOrEqual(Math.floor(raw * 0.8) - 1);
        expect(d).toBeLessThanOrEqual(Math.min(15_000, Math.ceil(raw * 1.2) + 1));
        expect(d).toBeLessThanOrEqual(15_000);
      }
    }

    // Jitter actually varies the schedule for identical failure numbers with different random draws.
    const machineA = createReconnectMachine({ baseDelayMs: 1000, jitterRatio: 0.2, randomFn: () => 0 });
    const machineB = createReconnectMachine({ baseDelayMs: 1000, jitterRatio: 0.2, randomFn: () => 1 });
    expect(machineA.computeDelay(2)).toBeLessThan(machineB.computeDelay(2));
  });

  it('distinguishes expected disconnect from failure and honors maxAttempts exhaustion', () => {
    const machine = createReconnectMachine({ baseDelayMs: 100, maxDelayMs: 1000, jitterRatio: 0, maxAttempts: 3 });
    let s = machine.initialState();
    s = machine.reduce(s, { type: 'connect_requested' }).state;
    s = machine.reduce(s, { type: 'connected' }).state;
    expect(s.status).toBe('connected');

    const expected = machine.reduce(s, { type: 'disconnected', expected: true });
    expect(expected.state.status).toBe('disconnected');
    expect(expected.state.canConnect).toBe(true);
    expect(expected.effects.some((e) => e.type === 'schedule_connect')).toBe(false);

    // Unexpected disconnect triggers failure schedule; exceeding maxAttempts exhausts.
    let cur = machine.reduce(machine.initialState(), { type: 'connect_requested' }).state;
    cur = machine.reduce(cur, { type: 'connected' }).state;
    const d1 = machine.reduce(cur, { type: 'disconnected' });
    expect(d1.state.failures).toBe(1);
    expect(d1.effects[0]).toMatchObject({ type: 'schedule_connect', afterMs: 100 });

    const f2 = machine.reduce(d1.state, { type: 'attempt_failed' });
    const f3 = machine.reduce(f2.state, { type: 'attempt_failed' });
    expect(f3.state.status).toBe('backing_off');
    const f4 = machine.reduce(f3.state, { type: 'attempt_failed' });
    expect(f4.state.status).toBe('exhausted');
    expect(f4.state.canConnect).toBe(false);
    expect(f4.effects.some((e) => e.type === 'exhausted')).toBe(true);

    const reset = machine.reduce(f4.state, { type: 'reset' });
    expect(reset.state.canConnect).toBe(true);
    expect(reset.state.failures).toBe(0);
  });

  it('supports tuple destructuring and immutable input state', () => {
    const machine = createReconnectMachine({ jitterRatio: 0 });
    const initial = machine.initialState();
    const [next, effects] = machine.reduce(initial, { type: 'connect_requested' });
    expect(next.status).toBe('connecting');
    expect(effects.length).toBeGreaterThan(0);
    expect(initial.status).toBe('idle');
  });

  it('drives SyncClient reconnect with virtual clock, resubscribing with last confirmed cursor', async () => {
    const scheduled: Array<{ fn: () => void; afterMs: number; cancelled: boolean }> = [];
    const makeChannel = (sink: (msg: Record<string, unknown>) => void) => {
      const sent: Record<string, unknown>[] = [];
      const ch: SyncJsonChannel = {
        send(msg) { sent.push(msg); sink(msg); return true; },
        onMessage() { return () => undefined; },
      };
      return { ch, sent };
    };

    let attempt = 0;
    const secondSink = vi.fn();
    const first = makeChannel(() => undefined);

    const client = new SyncClient({
      transport: first.ch,
      channel: 'events',
      subscriptionId: 'reconnect-sub',
      cursor: { epoch: 4, seq: 77 },
      reconnect: { baseDelayMs: 100, maxDelayMs: 1000, jitterRatio: 0 },
      scheduleFn: (fn, afterMs) => {
        const entry = { fn, afterMs, cancelled: false };
        scheduled.push(entry);
        return entry;
      },
      clearScheduleFn: (handle) => {
        const entry = handle as { cancelled: boolean };
        entry.cancelled = true;
      },
      connectTransport: () => {
        attempt += 1;
        if (attempt === 1) return Promise.reject(new Error('network down'));
        const second = makeChannel(secondSink);
        return Promise.resolve(second.ch);
      },
    });

    // Simulate established session at seq 77, then transport drops unexpectedly.
    client.notifyDisconnected();
    expect(client.reconnectState?.status).toBe('backing_off');
    expect(scheduled).toHaveLength(1);
    expect(scheduled[0].afterMs).toBe(100);

    // Virtual clock fires first reconnect attempt -> fails -> schedules next with doubled delay.
    scheduled[0].fn();
    for (let i = 0; i < 20 && scheduled.length < 2; i += 1) await Promise.resolve();
    expect(attempt).toBe(1);
    expect(scheduled.length).toBe(2);
    expect(scheduled[1].afterMs).toBe(200);

    // Second attempt succeeds and resubscribes carrying last cursor.
    scheduled[1].fn();
    for (let i = 0; i < 20 && secondSink.mock.calls.length === 0; i += 1) await Promise.resolve();

    expect(attempt).toBe(2);
    expect(client.reconnectState?.status).toBe('connected');
    expect(secondSink).toHaveBeenCalledTimes(1);
    const subMsg = secondSink.mock.calls[0][0] as { kind: string; cursor?: { epoch: number; seq: number } };
    expect(subMsg.kind).toBe('subscribe');
    expect(subMsg.cursor).toEqual({ epoch: 4, seq: 77 });

    client.close();
    scheduled[1].fn();
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
    expect(attempt).toBe(2);
    expect(scheduled[1].cancelled).toBe(false);
  });
});
