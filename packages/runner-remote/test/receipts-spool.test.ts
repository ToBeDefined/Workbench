import { afterEach, describe, expect, it } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { RunnerReceiptStore, RunnerReceiptError } from '../src/receipts.js';
import { EventSpool } from '../src/event-spool.js';
import { GenerationFence, openRunnerLocalDatabase } from '../src/fence.js';
import { RunnerRemoteService } from '../src/service.js';

const PREFIX = 'wb-runner-receipts-';
const dirs: string[] = [];

function makeDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), PREFIX));
  dirs.push(d);
  return d;
}

afterEach(() => {
  const root = fs.realpathSync(os.tmpdir());
  while (dirs.length > 0) {
    const d = dirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (path.dirname(real) === root && path.basename(real).startsWith(PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch { /* ignore */ }
  }
});

describe('runner-remote receipts, fence, spool and command service', () => {
  it('coalesces 50 concurrent calls of same commandId into exactly 1 handler execution', async () => {
    const dir = makeDir();
    const dbPath = path.join(dir, 'runner.db');
    const db = openRunnerLocalDatabase(dbPath);
    const receipts = new RunnerReceiptStore(db);
    const spool = new EventSpool(db);
    const fence = new GenerationFence(db);

    let handlerCalls = 0;
    let release!: () => void;
    const gate = new Promise<void>((resolve) => { release = resolve; });

    const service = new RunnerRemoteService({
      receipts,
      spool,
      fence,
      handlers: new Map([
        ['demo.slow', async (params) => {
          handlerCalls += 1;
          await gate;
          return { echoed: params, seq: handlerCalls };
        }],
      ]),
    });

    const env = { commandId: 'cmd-50', method: 'demo.slow', params: { x: 1 }, payloadHash: 'h50', fencingToken: 5 };
    const promises = Array.from({ length: 50 }, () => service.handleCommand(env));
    expect(handlerCalls).toBe(1);
    release();

    const results = await Promise.all(promises);
    expect(handlerCalls).toBe(1);
    for (const r of results) {
      expect(r.ok).toBe(true);
      expect(r.result).toEqual({ echoed: { x: 1 }, seq: 1 });
    }
    expect(results.every((r) => r === results[0])).toBe(true);

    // After completion, a new retry is deduped from receipt without invoking handler again.
    const after = await service.handleCommand(env);
    expect(after.deduped).toBe(true);
    expect(after.result).toEqual({ echoed: { x: 1 }, seq: 1 });
    expect(handlerCalls).toBe(1);

    db.close();
  });

  it('returns cached result on retry after response send failed due to disconnect (no re-execution)', async () => {
    const dir = makeDir();
    const dbPath = path.join(dir, 'runner.db');

    let handlerCalls = 0;
    let online = true;
    const sentFrames: unknown[] = [];

    const makeService = () => {
      const db = openRunnerLocalDatabase(dbPath);
      const service = new RunnerRemoteService({
        receipts: new RunnerReceiptStore(db),
        spool: new EventSpool(db),
        handlers: {
          'fs.write': async (params) => {
            handlerCalls += 1;
            return { written: true, params };
          },
        },
        send: (msg) => {
          if (!online) throw new Error('ECONNRESET socket closed');
          sentFrames.push(msg);
          return true;
        },
      });
      return { db, service };
    };

    const s1 = makeService();
    online = false; // connection drops right before response can be delivered
    const first = await s1.service.handleCommand({ commandId: 'c-write-1', method: 'fs.write', params: { file: 'a.txt' }, payloadHash: 'ph1', fencingToken: 3 });
    expect(first.ok).toBe(true);
    expect(handlerCalls).toBe(1);
    expect(sentFrames).toHaveLength(0);
    s1.db.close(); // runner process restart / reconnect

    online = true;
    const s2 = makeService();
    const retry = await s2.service.handleCommand({ commandId: 'c-write-1', method: 'fs.write', params: { file: 'a.txt' }, payloadHash: 'ph1', fencingToken: 3 });
    expect(retry.ok).toBe(true);
    expect(retry.deduped).toBe(true);
    expect(retry.result).toEqual({ written: true, params: { file: 'a.txt' } });
    expect(handlerCalls).toBe(1);
    s2.db.close();
  });

  it('rejects stale fencingToken < maxSeen immediately and persists fence across DB reopen', async () => {
    const dir = makeDir();
    const dbPath = path.join(dir, 'runner.db');

    const db1 = openRunnerLocalDatabase(dbPath);
    const service1 = new RunnerRemoteService({
      receipts: new RunnerReceiptStore(db1),
      spool: new EventSpool(db1),
    });
    let calls = 0;
    service1.registerHandler('ping', () => { calls += 1; return 'pong'; });

    const r10 = await service1.handleCommand({ commandId: 'gen-10-cmd', method: 'ping', params: {}, fencingToken: 10 });
    expect(r10.ok).toBe(true);
    expect(calls).toBe(1);

    const r9 = await service1.handleCommand({ commandId: 'stale-cmd', method: 'ping', params: {}, fencingToken: 9 });
    expect(r9.ok).toBe(false);
    expect(r9.error?.code).toBe('STALE_GENERATION');
    expect(calls).toBe(1);
    db1.close();

    // Reopen database (simulating Runner process restart).
    const db2 = openRunnerLocalDatabase(dbPath);
    const receipts2 = new RunnerReceiptStore(db2);
    expect(receipts2.getMaxFencingToken()).toBe(10);
    const service2 = new RunnerRemoteService({ receipts: receipts2, spool: new EventSpool(db2) });
    service2.registerHandler('ping', () => { calls += 1; return 'pong'; });
    const r9AfterRestart = await service2.handleCommand({ commandId: 'stale-cmd-2', method: 'ping', params: {}, fencingToken: 9 });
    expect(r9AfterRestart.ok).toBe(false);
    expect(r9AfterRestart.error?.code).toBe('STALE_GENERATION');
    expect(calls).toBe(1);

    // Same id with different hash throws IDEMPOTENCY_CONFLICT at store level.
    expect(() => receipts2.claimOrGet('gen-10-cmd', 'different-hash', 10)).toThrowError(RunnerReceiptError);
    try {
      receipts2.claimOrGet('gen-10-cmd', 'different-hash', 10);
      expect.unreachable();
    } catch (err) {
      expect((err as RunnerReceiptError).code).toBe('IDEMPOTENCY_CONFLICT');
    }
    db2.close();
  });

  it('persists 100 unacked EventSpool rows across close/reopen in ascending seq order', () => {
    const dir = makeDir();
    const dbPath = path.join(dir, 'spool.db');

    const spool1 = new EventSpool(dbPath);
    for (let i = 1; i <= 100; i += 1) {
      const r = spool1.append({ eventId: `ev-${i}`, channel: 'runner.log', payload: { i } });
      expect(r.accepted).toBe(true);
    }
    spool1.close();

    const spool2 = new EventSpool(dbPath);
    const batch = spool2.pendingAfter(0, 500);
    expect(batch).toHaveLength(100);
    expect(batch.map((b) => b.seq)).toEqual(Array.from({ length: 100 }, (_, i) => i + 1));
    expect(batch.map((b) => (b.payload as { i: number }).i)).toEqual(Array.from({ length: 100 }, (_, i) => i + 1));

    // ack + 24h prune semantics.
    spool2.ack(40);
    expect(spool2.pendingAfter(0, 500)[0].seq).toBe(41);
    expect(spool2.pruneAcked(Date.now() + 25 * 3600 * 1000)).toBe(40);
    expect(spool2.listAll()).toHaveLength(60);
    spool2.close();
  });

  it('blocks non-critical telemetry at quota while critical state events use isolated reserve quota', () => {
    const dir = makeDir();
    const alerts: string[] = [];
    const spool = new EventSpool(path.join(dir, 'quota.db'), {
      maxRows: 5,
      maxBytes: 100_000,
      maxCriticalBytes: 100_000,
      onQuotaExceeded: (i) => alerts.push(i.reason),
    });

    for (let i = 0; i < 5; i += 1) {
      expect(spool.append({ channel: 'telemetry', payload: { i } }).accepted).toBe(true);
    }
    const blocked = spool.append({ channel: 'telemetry', payload: { i: 99 } });
    expect(blocked.accepted).toBe(false);
    expect(blocked.reason).toBe('SPOOL_TELEMETRY_QUOTA_EXCEEDED');
    expect(alerts).toEqual(['SPOOL_TELEMETRY_QUOTA_EXCEEDED']);

    // Critical state transitions still persist and are never dropped by telemetry quota.
    for (let i = 0; i < 3; i += 1) {
      expect(spool.append({ channel: 'state', critical: true, payload: { state: i } }).accepted).toBe(true);
    }
    expect(spool.pendingAfter(0, 100).filter((e) => e.channel === 'state')).toHaveLength(3);
    spool.close();
  });

  it('returns standard UNKNOWN_METHOD error and dedupes failed result receipts', async () => {
    const db = openRunnerLocalDatabase(':memory:');
    const receipts = new RunnerReceiptStore(db);
    const spool = new EventSpool(db);
    const service = new RunnerRemoteService({ receipts, spool });
    const r = await service.handleCommand({ commandId: 'u1', method: 'does.not.exist', params: {}, payloadHash: 'uh' });
    expect(r.ok).toBe(false);
    expect(r.error?.code).toBe('UNKNOWN_METHOD');
    const retry = await service.handleCommand({ commandId: 'u1', method: 'does.not.exist', params: {}, payloadHash: 'uh' });
    expect(retry.deduped).toBe(true);
    expect(retry.ok).toBe(false);
    db.close();
  });
});
