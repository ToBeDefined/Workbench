import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  StatusReporter,
  mapSessionStatus,
  cleanAttentionMsg,
  toOsc7501Sequence,
} from '../src/status-reporter.js';
import {
  AttentionBridge,
  buildOsascriptNotificationArgs,
} from '../src/attention-bridge.js';
import type { AttentionBridgeOptions } from '../src/attention-bridge.js';

const cleanups: Array<() => void> = [];
afterEach(() => {
  while (cleanups.length) cleanups.pop()!();
});

function hasControlChars(s: string): boolean {
  for (const ch of s) {
    const c = ch.codePointAt(0) ?? 0;
    if (c < 32 || (c >= 127 && c <= 159)) return true;
  }
  return false;
}

function fakeTimers() {
  let id = 0;
  const callbacks = new Map<number, { cb: () => void; ms: number }>();
  return {
    callbacks,
    setTimer: (cb: () => void, ms: number) => {
      id += 1;
      callbacks.set(id, { cb, ms });
      return id;
    },
    clearTimer: (h: unknown) => {
      callbacks.delete(h as number);
    },
    runAll() {
      const entries = [...callbacks.entries()];
      callbacks.clear();
      for (const [, e] of entries) e.cb();
    },
  };
}

describe('M2-NOT-01 session status mapping, OSC 7501 and notification dedupe', () => {
  it('mapSessionStatus maps states and kinds, and msg is single-line control-free and <= 2048 bytes', () => {
    expect(mapSessionStatus({ status: 'running', turnActive: true }).state).toBe('working');
    expect(mapSessionStatus({ status: 'idle' }).state).toBe('idle');
    expect(mapSessionStatus({ status: 'completed' }).state).toBe('done');
    expect(mapSessionStatus({ status: 'failed', error: 'boom' }).state).toBe('error');

    const nasty = 'Allow edit?\nline2\x1b]7501;state=done\x07\r\t' + '中'.repeat(1500);
    const mapped = mapSessionStatus({
      status: 'blocked',
      openGates: [{ id: 'g-1', kind: 'question', title: nasty }],
    });
    expect(mapped.state).toBe('blocked');
    expect(mapped.kind).toBe('question');
    expect(mapped.msg).toBeDefined();
    expect(hasControlChars(mapped.msg!)).toBe(false);
    expect(Buffer.byteLength(mapped.msg!, 'utf8')).toBeLessThanOrEqual(2048);

    const osc = toOsc7501Sequence(mapped);
    expect(osc.startsWith('\x1b]7501;')).toBe(true);
    expect(osc.endsWith('\x07')).toBe(true);
    const body = osc.slice(6, -1);
    expect(body).not.toContain('\x1b');
    expect(body).not.toContain('\n');
    const parts = body.split(':');
    const msgPart = parts.find((p) => p.startsWith('msg='))!;
    const decoded = Buffer.from(msgPart.slice(4), 'base64').toString('utf8');
    expect(decoded.length).toBeGreaterThan(0);
    expect(hasControlChars(decoded)).toBe(false);
    expect(cleanAttentionMsg('a\nb\tc')).toBe('a b c');
  });

  it('same open gate repeated status refreshes emit only ONE external notification intent; gate resolve transitions idle/done with one cleared signal', () => {
    const intents: unknown[] = [];
    const statuses: string[] = [];
    const bridge = new AttentionBridge({
      reporterOptions: { debounceMs: 20 },
      onExternalIntent: (i) => intents.push(i),
      onReport: (r) => statuses.push(`${r.status.state}:${r.status.kind ?? ''}`),
    });
    cleanups.push(() => bridge.close());

    for (let i = 0; i < 8; i++) {
      bridge.ingestEvent({ type: 'permission_requested', threadId: 't1', payload: { requestId: 'req-dup-1', title: 'Allow edit?' } });
    }
    expect(intents).toHaveLength(1);
    expect(bridge.reporter.externalIntents).toHaveLength(1);
    expect(bridge.reporter.externalIntents[0]!.type).toBe('blocked');

    bridge.ingestEvent({ type: 'gate_opened', payload: { gateId: 'req-dup-1', kind: 'permission', title: 'Allow edit?' } });
    expect(intents).toHaveLength(1);

    bridge.ingestEvent({ type: 'gate_resolved', payload: { gateId: 'req-dup-1', choice: 'allow_once' } });
    bridge.ingestEvent({ type: 'gate_resolved', payload: { gateId: 'req-dup-1', choice: 'allow_once' } });

    const clearedIntents = bridge.reporter.externalIntents.filter((x) => x.type === 'cleared');
    expect(clearedIntents).toHaveLength(1);
    expect(bridge.reporter.lastStatus?.state).toBe('idle');
    expect(bridge.reporter.lastStatus?.kind).toBeUndefined();
    expect(statuses[statuses.length - 1]!.startsWith('idle:')).toBe(true);

    // Direct StatusReporter projection after open gate
    const r2 = new StatusReporter({ debounceMs: 10 });
    cleanups.push(() => r2.dispose());
    r2.report({ state: 'blocked', kind: 'permission', gateId: 'g9', msg: 'p' });
    r2.report({ state: 'blocked', kind: 'permission', gateId: 'g9', msg: 'p' });
    expect(r2.externalIntents).toHaveLength(1);
    r2.report({ status: 'done' });
    expect(r2.lastStatus?.state).toBe('done');
    expect(r2.externalIntents.filter((x) => x.type === 'cleared')).toHaveLength(1);
  });

  it('StatusReporter coalesces repeated working updates within 500ms window and flushes latest', () => {
    const timers = fakeTimers();
    const received: string[] = [];
    const r = new StatusReporter({
      setTimer: timers.setTimer,
      clearTimer: timers.clearTimer,
      onStatus: (ev) => received.push(ev.status.msg ?? ''),
    });
    cleanups.push(() => r.dispose());

    r.report({ status: 'working', turnActive: true, msg: 'step A' });
    r.report({ status: 'working', turnActive: true, msg: 'step AB' });
    r.report({ status: 'working', turnActive: true, msg: 'step ABC' });
    expect(received).toEqual([]);
    const msList = [...timers.callbacks.values()].map((x) => x.ms);
    expect(msList[0]).toBe(500);
    timers.runAll();
    expect(received).toEqual(['step ABC']);
  });

  it('system notifications are OFF by default (never spawn osascript), and enabled failures only debug-log without affecting tasks', () => {
    const execSpy = vi.fn(() => ({ on: () => undefined }));
    const debugs: string[] = [];
    const bridgeDefault = new AttentionBridge({
      execFileImpl: execSpy,
      debugLog: (m) => debugs.push(m),
      reporterOptions: { debounceMs: 10 },
    });
    cleanups.push(() => bridgeDefault.close());

    bridgeDefault.ingestEvent({ type: 'permission_requested', payload: { requestId: 'g-off', title: 'Need allow' } });
    bridgeDefault.ingestEvent({ type: 'gate_resolved', payload: { gateId: 'g-off' } });
    bridgeDefault.ingestEvent({ type: 'turn_started', payload: {} });
    expect(execSpy).not.toHaveBeenCalled();
    expect(bridgeDefault.reporter.externalIntents.length).toBeGreaterThanOrEqual(1);

    const throwingExec = vi.fn(() => {
      throw new Error('osascript: no GUI session');
    });
    const bridgeEnabled = new AttentionBridge({
      systemNotifyEnabled: true,
      execFileImpl: throwingExec as NonNullable<AttentionBridgeOptions['execFileImpl']>,
      debugLog: (m) => debugs.push(m),
      reporterOptions: { debounceMs: 10 },
    });
    cleanups.push(() => bridgeEnabled.close());

    expect(() => bridgeEnabled.ingestEvent({ type: 'permission_requested', payload: { requestId: 'g-on', title: 'Need "quote" \\ allow' } })).not.toThrow();
    expect(throwingExec).toHaveBeenCalledTimes(1);
    expect(debugs.some((d) => d.includes('non-fatal'))).toBe(true);
    expect(bridgeEnabled.reporter.lastStatus?.state).toBe('blocked');

    const args = buildOsascriptNotificationArgs('T "title"', 'body "q" \\ back');
    expect(args[0]).toBe('-e');
    expect(args[1]).toContain('\\"q\\"');
    expect(args[1]).not.toContain('\n');
  });
});
