import { describe, expect, it, vi } from 'vitest';
import {
  SyncServer,
  type EventLogReader,
  type SyncReadResult,
  type ServerSyncTransport,
} from '../src/sync-server.js';
import {
  SyncClient,
  createInitialSyncState,
  reduceSyncState,
  type SyncCursor,
  type SyncEvent,
  type SyncJsonChannel,
} from '../src/sync-client.js';

class InMemoryEventLog implements EventLogReader {
  epoch = 1;
  events: SyncEvent[] = [];
  oldestSeq = 1;

  constructor(epoch = 1, initialMaxSeq = 0) {
    this.epoch = epoch;
    for (let seq = 1; seq <= initialMaxSeq; seq += 1) {
      this.events.push({ seq, id: `e${epoch}-${seq}`, epoch });
    }
  }

  getHeadEpoch(): number {
    return this.epoch;
  }

  getHeadSeq(): number {
    return this.events.length > 0 ? Number(this.events[this.events.length - 1].seq) : 0;
  }

  getOldestAvailableSeq(epoch: number): number {
    if (epoch !== this.epoch) return 1;
    return this.events.length > 0 ? Number(this.events[0].seq) : this.oldestSeq;
  }

  readAfter(cursor: SyncCursor, limit: number): SyncReadResult {
    if (cursor.epoch !== this.epoch) return { events: [], hasMore: false, nextCursor: cursor };
    const matching = this.events.filter((e) => Number(e.seq) > cursor.seq).sort((a, b) => Number(a.seq) - Number(b.seq));
    const page = matching.slice(0, limit).map((e) => ({ ...e }));
    const last = page.length > 0 ? Number(page[page.length - 1].seq) : cursor.seq;
    return { events: page, hasMore: matching.length > page.length, nextCursor: { epoch: this.epoch, seq: last } };
  }

  getSnapshot(): unknown {
    return {
      epoch: this.epoch,
      seq: this.getHeadSeq(),
      items: this.events.map((e) => ({ ...e })),
    };
  }

  append(extra: Record<string, unknown> = {}): SyncEvent {
    const seq = this.getHeadSeq() + 1;
    const ev: SyncEvent = { seq, id: `e${this.epoch}-${seq}`, epoch: this.epoch, ...extra };
    this.events.push(ev);
    return ev;
  }

  resetEpoch(epoch: number, maxSeq: number): void {
    this.epoch = epoch;
    this.events = [];
    for (let seq = 1; seq <= maxSeq; seq += 1) {
      this.events.push({ seq, id: `e${epoch}-${seq}`, epoch });
    }
  }
}

function createLoopbackHarness(serverOptions?: Partial<ConstructorParameters<typeof SyncServer>[0]>) {
  const log = new InMemoryEventLog(1, 0);
  const sockets = new Map<string, (msg: Record<string, unknown>) => void>();
  const closed: Array<{ connectionId: string; code?: number; reason?: string }> = [];
  const closeSubscription = vi.fn();
  const transport: ServerSyncTransport = {
    send(connectionId, msg) {
      const deliver = sockets.get(connectionId);
      if (!deliver) return false;
      deliver(msg);
      return true;
    },
    close(connectionId, code, reason) {
      closed.push({ connectionId, code, reason });
    },
    closeSubscription,
  };
  const server = new SyncServer({ reader: log, transport, ...serverOptions });

  const connectClient = (connId: string, clientOptions?: Partial<ConstructorParameters<typeof SyncClient>[0]>) => {
    const inbox: Record<string, unknown>[] = [];
    const clientSent: Record<string, unknown>[] = [];
    const msgHandlers = new Set<(msg: unknown) => void>();
    let online = true;

    const channel: SyncJsonChannel = {
      send(msg) {
        clientSent.push(msg);
        return true;
      },
      onMessage(cb) {
        msgHandlers.add(cb);
        return () => msgHandlers.delete(cb);
      },
      onClose() {
        return () => undefined;
      },
    };

    sockets.set(connId, (msg) => {
      if (!online) return;
      inbox.push(msg);
      for (const cb of msgHandlers) cb(msg);
    });

    const client = new SyncClient({ channel: 'events', subscriptionId: `sub-${connId}`, transport: channel, ...clientOptions });
    return {
      client,
      channel,
      inbox,
      clientSent,
      setOnline(value: boolean) { online = value; },
      takeSent() { return clientSent.splice(0, clientSent.length); },
      disconnect() {
        online = false;
        sockets.delete(connId);
        server.handleDisconnect(connId);
      },
    };
  };

  return { log, server, sockets, closed, closeSubscription, connectClient };
}

describe('sync cursor & ordered delivery', () => {
  it('delivers exactly 37 missed events in order after reconnect with cursor, once per event', async () => {
    const h = createLoopbackHarness();
    for (let i = 0; i < 5; i += 1) h.log.append();

    const receivedSeqs: number[] = [];
    const snapshots: unknown[] = [];
    const c = h.connectClient('conn-1', {
      onEvent: (ev) => receivedSeqs.push(Number((ev as SyncEvent).seq)),
      onSnapshot: (snap) => snapshots.push(snap),
    });

    c.client.subscribe();
    for (const msg of c.takeSent()) await h.server.handleClientMessage('conn-1', msg);

    expect(snapshots).toHaveLength(1);
    expect(c.client.lastAppliedSeq).toBe(5);

    const live6 = h.log.append();
    await h.server.publishEvent(live6, 'events');
    expect(receivedSeqs).toEqual([6]);
    expect(c.client.cursor).toEqual({ epoch: 1, seq: 6 });

    // Disconnect while 37 new events are published on the server.
    c.disconnect();
    for (let i = 0; i < 37; i += 1) {
      const ev = h.log.append({ duringDisconnect: true });
      await h.server.publishEvent(ev, 'events');
    }
    expect(receivedSeqs).toEqual([6]);

    // Reconnect with a clean SyncClient on conn-1 carrying the last confirmed cursor.
    const reconnectedEvents: number[] = [];
    const handlers = new Set<(m: unknown) => void>();
    const outbound: Record<string, unknown>[] = [];
    h.sockets.set('conn-1', (msg) => {
      for (const fn of handlers) fn(msg);
    });
    const ch2: SyncJsonChannel = {
      send(msg) { outbound.push(msg); return true; },
      onMessage(cb) { handlers.add(cb); return () => handlers.delete(cb); },
    };
    const client2 = new SyncClient({
      transport: ch2,
      channel: 'events',
      subscriptionId: 'sub-conn-1',
      cursor: c.client.cursor,
      onEvent: (ev) => reconnectedEvents.push(Number((ev as SyncEvent).seq)),
    });
    client2.subscribe(client2.cursor);
    for (const msg of outbound.splice(0)) await h.server.handleClientMessage('conn-1', msg);

    expect(reconnectedEvents).toHaveLength(37);
    expect(reconnectedEvents).toEqual(Array.from({ length: 37 }, (_, i) => 7 + i));
    expect(client2.lastAppliedSeq).toBe(h.log.getHeadSeq());
    expect(client2.lastAppliedSeq).toBe(43);

    const more = h.log.append();
    await h.server.publishEvent(more, 'events');
    expect(reconnectedEvents).toHaveLength(38);
    expect(reconnectedEvents[37]).toBe(44);
  });

  it('emits snapshot_required with fresh snapshot on epoch change and continues without holes', async () => {
    const h = createLoopbackHarness();
    for (let i = 0; i < 10; i += 1) h.log.append();

    const seqs: number[] = [];
    let snapshotCount = 0;
    const snapshotRequiredMsgs: Array<Record<string, unknown>> = [];
    const c = h.connectClient('conn-epoch', {
      cursor: { epoch: 1, seq: 10 },
      onEvent: (ev) => seqs.push(Number((ev as SyncEvent).seq)),
      onSnapshot: () => { snapshotCount += 1; },
      onSnapshotRequired: (msg) => snapshotRequiredMsgs.push(msg),
    });

    c.client.subscribe();
    for (const msg of c.takeSent()) await h.server.handleClientMessage('conn-epoch', msg);
    expect(seqs).toEqual([]);
    expect(c.client.lastAppliedSeq).toBe(10);

    // Simulate Control restart: epoch flips from 1 to 2 and log restarts from seq 1.
    h.log.resetEpoch(2, 4);

    c.client.subscribe({ epoch: 1, seq: 10 });
    for (const msg of c.takeSent()) await h.server.handleClientMessage('conn-epoch', msg);

    expect(snapshotRequiredMsgs.length).toBeGreaterThanOrEqual(1);
    expect(snapshotRequiredMsgs[0].reason).toBe('epoch_changed');
    expect(Number(snapshotRequiredMsgs[0].currentEpoch)).toBe(2);
    expect(snapshotCount).toBe(1);
    expect(c.client.cursor.epoch).toBe(2);
    expect(c.client.lastAppliedSeq).toBe(4);

    const afterSeqs: number[] = [];
    const unsub = c.client.onEvent((ev) => afterSeqs.push(Number((ev as SyncEvent).seq)));
    for (let i = 0; i < 5; i += 1) {
      const ev = h.log.append();
      await h.server.publishEvent(ev, 'events');
    }
    unsub();

    expect(afterSeqs).toEqual([5, 6, 7, 8, 9]);
    expect(c.client.lastAppliedSeq).toBe(9);
    expect(snapshotRequiredMsgs).toHaveLength(1);
  });

  it('dedupes duplicate seq and requests gap fill for out-of-order frames, delivering in order', () => {
    let s = createInitialSyncState({ epoch: 1, lastAppliedSeq: 1 });

    const dup = reduceSyncState(s, { type: 'event', epoch: 1, seq: 1, event: { seq: 1 } });
    expect(dup.action).toBe('ignore_duplicate');
    expect(dup.delivered).toHaveLength(0);
    expect(dup.lastAppliedSeq).toBe(1);

    s = reduceSyncState(s, { type: 'event', epoch: 1, seq: 3, event: { seq: 3 } });
    expect(s.lastAppliedSeq).toBe(1);
    expect(s.buffered.map((b) => b.seq)).toEqual([3]);
    expect(s.needsGapFill).toBe(true);
    const gapEff = s.effects.find((e) => e.type === 'request_gap_fill');
    expect(gapEff).toBeDefined();
    expect(gapEff?.afterSeq).toBe(1);

    // Duplicate of an already-buffered seq does not grow buffer or spam gap fill.
    const dupBuffered = reduceSyncState(s, { type: 'event', epoch: 1, seq: 3, event: { seq: 3 } });
    expect(dupBuffered.buffered).toHaveLength(1);
    expect(dupBuffered.effects.filter((e) => e.type === 'request_gap_fill')).toHaveLength(0);
    s = dupBuffered;

    s = reduceSyncState(s, { type: 'event', epoch: 1, seq: 5, event: { seq: 5 } });
    expect(s.buffered.map((b) => b.seq)).toEqual([3, 5]);

    s = reduceSyncState(s, { type: 'event', epoch: 1, seq: 2, event: { seq: 2 } });
    expect((s.delivered as SyncEvent[]).map((e) => e.seq)).toEqual([2, 3]);
    expect(s.lastAppliedSeq).toBe(3);
    expect(s.buffered.map((b) => b.seq)).toEqual([5]);

    s = reduceSyncState(s, { type: 'event', epoch: 1, seq: 4, event: { seq: 4 } });
    expect((s.delivered as SyncEvent[]).map((e) => e.seq)).toEqual([4, 5]);
    expect(s.lastAppliedSeq).toBe(5);
    expect(s.buffered).toHaveLength(0);
    expect(s.needsGapFill).toBe(false);
  });

  it('escalates to snapshot request when bounded reorder buffer overflows (count and bytes)', () => {
    let byCount = createInitialSyncState({ epoch: 1, lastAppliedSeq: 0, maxBufferedEvents: 500 });
    for (let i = 1; i <= 500; i += 1) {
      byCount = reduceSyncState(byCount, { type: 'event', epoch: 1, seq: i * 2, event: { seq: i * 2 } });
    }
    expect(byCount.snapshotRequired).toBe(false);
    byCount = reduceSyncState(byCount, { type: 'event', epoch: 1, seq: 1002, event: { seq: 1002 } });
    expect(byCount.snapshotRequired).toBe(true);
    expect(byCount.needsSnapshot).toBe(true);
    expect(byCount.buffered).toHaveLength(0);
    expect(byCount.effects.some((e) => e.type === 'request_snapshot')).toBe(true);

    let byBytes = createInitialSyncState({ epoch: 1, lastAppliedSeq: 0, maxBufferedBytes: 1024 });
    byBytes = reduceSyncState(byBytes, { type: 'event', epoch: 1, seq: 10, event: { seq: 10, blob: 'x'.repeat(2048) } });
    expect(byBytes.snapshotRequired).toBe(true);
    expect(byBytes.buffered).toHaveLength(0);
  });

  it('recovers end-to-end via gap fill under shuffled, duplicated and missing frame delivery', async () => {
    const log = new InMemoryEventLog(1, 20);
    const serverFrames: Record<string, unknown>[] = [];
    const clientFrames: Record<string, unknown>[] = [];
    const server = new SyncServer({
      reader: log,
      transport: {
        send(_connId, msg) {
          serverFrames.push(msg);
          return true;
        },
      },
    });

    const channel: SyncJsonChannel = {
      send(msg) {
        clientFrames.push(msg);
        return true;
      },
      onMessage() {
        return () => undefined;
      },
    };
    const client = new SyncClient({ transport: channel, channel: 'events', subscriptionId: 'gap-sub', cursor: { epoch: 1, seq: 1 } });
    client.subscribe();
    for (const m of clientFrames.splice(0)) await server.handleClientMessage('c-gap', m);

    // Server replayed 2..20 into serverFrames; deliver only seq 5 and seq 8 first to force out-of-order gaps.
    const initialBatch = serverFrames.splice(0);
    const pick = (seq: number) => initialBatch.filter((m) => Number(m.seq) === seq);
    for (const f of [...pick(5), ...pick(8), ...pick(8)]) client.receive(f);

    // Flush client-initiated gap_fill requests to the real server.
    for (const m of clientFrames.splice(0)) await server.handleClientMessage('c-gap', m);
    const gapResponses = serverFrames.splice(0);

    // Deliver remaining original frames + gap responses + duplicates in reversed (non-FIFO) order.
    const combined = [...gapResponses, ...initialBatch.filter((m) => Number(m.seq) !== 5 && Number(m.seq) !== 8)];
    const shuffled = combined.slice().reverse();
    for (let i = 0; i < shuffled.length; i += 1) {
      client.receive(shuffled[i]);
      if (i % 7 === 0) client.receive(shuffled[i]); // duplicate injection
    }

    const deliveredSeqs = client.appliedEvents.map((e) => Number((e as SyncEvent).seq));
    expect(deliveredSeqs).toEqual(Array.from({ length: 19 }, (_, i) => i + 2));
    expect(client.lastAppliedSeq).toBe(20);
    expect(client.lastAppliedSeq).toBe(log.getHeadSeq());
  });

  it('closes slow consumer over 2000 queued events without affecting healthy subscriber', async () => {
    const h = createLoopbackHarness();
    const slowEvents: number[] = [];
    const goodEvents: number[] = [];
    const slowRaw: Record<string, unknown>[] = [];

    const slowC = h.connectClient('conn-slow');
    const goodC = h.connectClient('conn-good');
    slowC.setOnline(true);
    goodC.setOnline(true);

    // Tap raw inbox to verify final snapshot_required control frame on slow consumer.
    h.sockets.set('conn-slow', (msg) => {
      slowRaw.push(msg);
      slowC.client.receive(msg);
    });
    h.sockets.set('conn-good', (msg) => {
      goodC.client.receive(msg);
    });
    void slowEvents;

    slowC.client.subscribe();
    goodC.client.subscribe();
    for (const m of slowC.takeSent()) await h.server.handleClientMessage('conn-slow', m);
    for (const m of goodC.takeSent()) await h.server.handleClientMessage('conn-good', m);

    goodC.client.onEvent((ev) => goodEvents.push(Number((ev as SyncEvent).seq)));
    expect(h.server.subscriptionCount).toBe(2);

    // Simulate client not reading socket for 5 minutes -> transport backpressure pause.
    expect(h.server.pauseSubscription('conn-slow')).toBe(true);
    expect(h.server.getSubscriptionStats('conn-slow')?.paused).toBe(true);

    const batch: SyncEvent[] = [];
    for (let i = 0; i < 2010; i += 1) {
      batch.push(h.log.append({ payload: 'x'.repeat(64) }));
    }
    await h.server.publishMany(batch, 'events');

    const slowStats = h.server.getSubscriptionStats('conn-slow');
    expect(slowStats === undefined || (slowStats.closed && slowStats.pendingCount === 0)).toBe(true);
    const overflowNotice = slowRaw.filter((m) => m.type === 'snapshot_required' && m.reason === 'slow_consumer_buffer_overflow');
    expect(overflowNotice.length).toBeGreaterThanOrEqual(1);
    expect(h.closed.some((c) => c.connectionId === 'conn-slow' && c.code === 4009)).toBe(true);
    expect(h.closed.some((c) => c.connectionId === 'conn-good')).toBe(false);

    expect(goodEvents).toHaveLength(2010);
    expect(goodEvents[0]).toBe(1);
    expect(goodEvents[goodEvents.length - 1]).toBe(2010);
    expect(new Set(goodEvents).size).toBe(2010);
    expect(h.server.subscriptionCount).toBe(1);
  });

  it('resumes paused subscription cleanly when buffer stays within limits, and honors byte cap', async () => {
    const h = createLoopbackHarness({ maxBufferedBytes: 16 * 1024 });
    const received: number[] = [];
    const c = h.connectClient('conn-bp');
    h.sockets.set('conn-bp', (msg) => c.client.receive(msg));
    c.client.subscribe();
    for (const m of c.takeSent()) await h.server.handleClientMessage('conn-bp', m);
    c.client.onEvent((ev) => received.push(Number((ev as SyncEvent).seq)));

    h.server.pauseSubscription('conn-bp');
    const small: SyncEvent[] = [];
    for (let i = 0; i < 20; i += 1) small.push(h.log.append({ payload: 'ok' }));
    await h.server.publishMany(small, 'events');
    expect(received).toEqual([]);
    expect(h.server.getSubscriptionStats('conn-bp')?.pendingCount).toBe(20);

    h.server.resumeSubscription('conn-bp');
    expect(received).toEqual(Array.from({ length: 20 }, (_, i) => i + 1));
    expect(h.server.getSubscriptionStats('conn-bp')?.pendingCount).toBe(0);

    // Now push large payloads while paused to exceed maxBufferedBytes before maxBufferedEvents.
    h.server.pauseSubscription('conn-bp');
    const big: SyncEvent[] = [];
    for (let i = 0; i < 30; i += 1) big.push(h.log.append({ payload: 'y'.repeat(4096) }));
    await h.server.publishMany(big, 'events');
    expect(h.server.getSubscriptionStats('conn-bp')).toBeUndefined();
    expect(h.closed.some((x) => x.connectionId === 'conn-bp')).toBe(true);
  });
});
