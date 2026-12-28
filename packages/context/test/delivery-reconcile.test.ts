import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { openArtifactStore } from '@wb/artifacts/cas';
import { DeliveryRepo } from '../src/delivery-repo.js';
import { DeliveryMachine } from '../src/delivery-machine.js';
import { reconcilePendingDeliveries, startDeliveryEventSubscription, type DriverMessagePageLike, type ReconcileDriverHandleLike } from '../src/delivery-reconcile.js';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

afterEach(() => {
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

async function setupDb() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-recon-test-'));
  dirs.push(dir);
  const dbPath = path.join(dir, 'wb.db');
  const db = openDatabase(dbPath);
  runMigrations(db);
  dbs.push(db);
  const cas = await openArtifactStore({ casRoot: path.join(dir, 'cas'), db });
  return { dir, db, dbPath, cas };
}

function seedThreadBinding(db: DatabaseSync, threadId: string, bindingId: string, driverKind = 'omp-rpc'): void {
  db.prepare('INSERT OR IGNORE INTO threads (id, task_id, created_at, updated_at) VALUES (?, NULL, 1, 1)').run(threadId);
  db.prepare(
    `INSERT OR IGNORE INTO session_bindings (id, thread_id, driver_kind, driver_instance_id, runner_id, native_session_id, status, capabilities_json, config_json, last_native_seq, last_delivered_event_seq, created_at, updated_at)
     VALUES (?, ?, ?, 'inst_1', 'runner_1', ?, 'active', '{}', '{}', 0, 0, 1, 1)`,
  ).run(bindingId, threadId, driverKind, `native_${bindingId}`);
}

function paginatedReadMessages(store: Array<Record<string, unknown>>) {
  return async (cursor?: string, limit = 50): Promise<DriverMessagePageLike> => {
    const start = cursor ? Number.parseInt(cursor, 10) : 0;
    const size = limit > 0 ? limit : 50;
    const slice = store.slice(start, start + size);
    const next = start + slice.length;
    const hasMore = next < store.length;
    return {
      messages: slice,
      hasMore,
      ...(hasMore ? { nextCursor: String(next) } : {}),
    };
  };
}

describe('reconcilePendingDeliveries crash recovery and anti-duplication', () => {
  it('omp received marker prompt but Core crashed before ack -> reconcile finds marker in paginated readMessages, never resends, resumes subscription', async () => {
    const e = await setupDb();
    seedThreadBinding(e.db, 'th_r1', 'bind_r1', 'omp-rpc');
    const repo1 = new DeliveryRepo(e.db, { artifactStore: e.cas });
    const m1 = new DeliveryMachine(repo1);
    const prep = await m1.prepareDelivery({
      threadId: 'th_r1', bindingId: 'bind_r1', logicalTurnKey: 'r1_turn',
      payloadText: '# Handoff\nImportant task capsule',
      eventFromSeq: 1, eventToSeq: 10,
    });
    m1.markSentAwaitingAck(prep.deliveryId);

    // Native harness ALREADY received prompt with marker, but Core crashed before recording confirmation
    const harnessHistory: Array<Record<string, unknown>> = [
      { role: 'assistant', content: 'earlier assistant msg', nativeSeq: 1 },
      { role: 'tool', content: 'tool output', nativeSeq: 2 },
      { role: 'user', content: prep.textWithMarker, messageId: 'native_user_1', nativeSeq: 9 },
      { role: 'assistant', content: 'partial response before crash', nativeSeq: 10 },
    ];

    const sendCalls: unknown[] = [];
    const fakeDh: ReconcileDriverHandleLike = {
      readMessages: paginatedReadMessages(harnessHistory),
      send: async (input) => { sendCalls.push(input); return { localPromptId: input.localPromptId }; },
      subscribe: async function* () {
        yield { type: 'session_settled', nativeSeq: 11 };
      },
      isIdle: () => false, // session may still be finishing native turn -> resume subscription
    };

    // Simulate Core process restart: brand-new DB connection + new CAS store + fresh repo (empty memory)
    const db2 = openDatabase(e.dbPath);
    dbs.push(db2);
    const cas2 = await openArtifactStore({ casRoot: path.join(e.dir, 'cas'), db: db2 });

    const res = await reconcilePendingDeliveries({
      bindingId: 'bind_r1',
      driverHandle: fakeDh,
      db: db2,
      artifactStore: cas2,
      pageSize: 2, // force pagination across multiple pages
    });

    expect(res.action).toBe('resume_subscription');
    expect(res.resentCount).toBe(0);
    expect(res.confirmedCount).toBe(1);
    expect(sendCalls).toHaveLength(0); // never resent!
    expect(res.perDelivery[0]).toMatchObject({ deliveryId: prep.deliveryId, action: 'already_delivered', status: 'delivered', foundMarker: true, resent: false });

    const row = db2.prepare('SELECT status FROM prompt_deliveries WHERE delivery_id = ?').get(prep.deliveryId) as { status: string };
    expect(row.status).toBe('delivered');
    expect(repo1.getLastDeliveredEventSeq('bind_r1')).toBe(10); // advanced to max nativeSeq

    // Event subscription helper runs cleanly and confirms no further prompt sends
    const sub = startDeliveryEventSubscription({
      driverHandle: fakeDh,
      machine: new DeliveryMachine(new DeliveryRepo(db2, { artifactStore: cas2 })),
      bindingId: 'bind_r1',
    });
    await sub.done;
    sub.stop();
    expect(sendCalls).toHaveLength(0);
  });

  it('marker absent in history AND session idle -> reconcile resends exactly once with same deliveryId, then confirms on next check', async () => {
    const e = await setupDb();
    seedThreadBinding(e.db, 'th_r2', 'bind_r2');
    const repo = new DeliveryRepo(e.db, { artifactStore: e.cas });
    const m = new DeliveryMachine(repo);
    const prep = await m.prepareDelivery({ threadId: 'th_r2', bindingId: 'bind_r2', logicalTurnKey: 'r2_turn', payloadText: 'capsule body to resend' });
    m.markSentAwaitingAck(prep.deliveryId);

    const history: Array<Record<string, unknown>> = [{ role: 'assistant', content: 'unrelated history', nativeSeq: 2 }];
    const sentInputs: Array<{ text: string; localPromptId?: string }> = [];
    const fakeDh: ReconcileDriverHandleLike = {
      readMessages: paginatedReadMessages(history),
      isIdle: () => true,
      send: async (input) => {
        sentInputs.push(input);
        history.push({ role: 'user', content: input.text, nativeSeq: 3 });
        return { localPromptId: input.localPromptId };
      },
    };

    const r1 = await reconcilePendingDeliveries({ bindingId: 'bind_r2', driverHandle: fakeDh, db: e.db, artifactStore: e.cas });
    expect(r1.action).toBe('resend');
    expect(r1.resentCount).toBe(1);
    expect(sentInputs).toHaveLength(1);
    expect(sentInputs[0]!.localPromptId).toBe(prep.deliveryId);
    expect(sentInputs[0]!.text).toContain(prep.marker);
    expect(repo.getById(prep.deliveryId)!.status).toBe('sent_awaiting_ack');

    // Second reconcile sees marker now in history -> confirms and never sends a second time
    const r2 = await reconcilePendingDeliveries({ bindingId: 'bind_r2', driverHandle: fakeDh, db: e.db, artifactStore: e.cas });
    expect(r2.resentCount).toBe(0);
    expect(r2.confirmedCount).toBe(1);
    expect(sentInputs).toHaveLength(1);
    expect(repo.getById(prep.deliveryId)!.status).toBe('delivered');
  });

  it('marker absent but session NOT idle -> does NOT resend into busy session', async () => {
    const e = await setupDb();
    seedThreadBinding(e.db, 'th_busy', 'bind_busy');
    const repo = new DeliveryRepo(e.db, { artifactStore: e.cas });
    const prep = await new DeliveryMachine(repo).prepareDelivery({ threadId: 'th_busy', bindingId: 'bind_busy', logicalTurnKey: 'busy_t', payloadText: 'busy prompt' });
    repo.updateStatusCas(prep.deliveryId, 'sent_awaiting_ack', { allowedFrom: ['prepared'] });

    let sentCount = 0;
    const res = await reconcilePendingDeliveries({
      bindingId: 'bind_busy',
      driverHandle: { readMessages: paginatedReadMessages([]), isIdle: () => false, send: async () => { sentCount += 1; } },
      db: e.db,
      artifactStore: e.cas,
    });
    expect(res.resentCount).toBe(0);
    expect(sentCount).toBe(0);
    expect(res.action).toBe('resume_subscription');
    expect(res.perDelivery[0]!.action).toBe('resume_subscription');
  });

  it('ACP without readMessages and unverifiable marker -> marks uncertain and returns recreate_native_session without sending on old binding', async () => {
    const e = await setupDb();
    seedThreadBinding(e.db, 'th_acp', 'bind_acp', 'acp-v1');
    const repo = new DeliveryRepo(e.db, { artifactStore: e.cas });
    const m = new DeliveryMachine(repo);
    const prep = await m.prepareDelivery({ threadId: 'th_acp', bindingId: 'bind_acp', logicalTurnKey: 'acp_turn', payloadText: 'ACP handoff capsule' });
    m.markSentAwaitingAck(prep.deliveryId);

    let sentCount = 0;
    const acpHandle: ReconcileDriverHandleLike = {
      // readMessages intentionally absent (ACP handle without reliable readMessages)
      isIdle: () => true,
      send: async () => { sentCount += 1; },
    };

    const res = await reconcilePendingDeliveries({ bindingId: 'bind_acp', driverHandle: acpHandle, db: e.db, artifactStore: e.cas });
    expect(res.action).toBe('recreate_native_session');
    expect(res.recreateCount).toBe(1);
    expect(res.resentCount).toBe(0);
    expect(sentCount).toBe(0);
    expect(res.perDelivery[0]).toMatchObject({ deliveryId: prep.deliveryId, action: 'recreate_native_session', status: 'uncertain', resent: false });
    expect(repo.getById(prep.deliveryId)!.status).toBe('uncertain');
  });

  it('ACP with controlled load probe can verify marker -> confirms without recreating; unverified probe result recreates safely', async () => {
    const e = await setupDb();
    seedThreadBinding(e.db, 'th_acp2', 'bind_acp2', 'acp-v1');
    const repo = new DeliveryRepo(e.db, { artifactStore: e.cas });
    const m = new DeliveryMachine(repo);
    const prep = await m.prepareDelivery({ threadId: 'th_acp2', bindingId: 'bind_acp2', logicalTurnKey: 'acp_turn_2', payloadText: 'ACP probe capsule' });
    m.markSentAwaitingAck(prep.deliveryId);

    let sends = 0;
    const acpHandle: ReconcileDriverHandleLike = { send: async () => { sends += 1; } };

    const found = await reconcilePendingDeliveries({
      bindingId: 'bind_acp2', driverHandle: acpHandle, db: e.db, artifactStore: e.cas,
      controlledLoadProbe: async ({ marker }) => ({ found: marker === prep.marker, eventSeq: 15 }),
    });
    expect(found.action).toBe('resume_subscription');
    expect(found.confirmedCount).toBe(1);
    expect(repo.getById(prep.deliveryId)!.status).toBe('delivered');
    expect(sends).toBe(0);

    // Uncertain result (probe returns null) -> recreate_native_session without send
    const p2 = await m.prepareDelivery({ threadId: 'th_acp2', bindingId: 'bind_acp2', logicalTurnKey: 'acp_turn_3', payloadText: 'another ACP capsule' });
    m.markSentAwaitingAck(p2.deliveryId);
    const unknown = await reconcilePendingDeliveries({
      bindingId: 'bind_acp2', driverHandle: acpHandle, db: e.db, artifactStore: e.cas,
      controlledLoadProbe: async () => null,
    });
    expect(unknown.action).toBe('recreate_native_session');
    expect(sends).toBe(0);
  });

  it('incomplete or failing readMessages never counts as proof of absence (never blind-resend)', async () => {
    const e = await setupDb();
    seedThreadBinding(e.db, 'th_inc', 'bind_inc');
    const repo = new DeliveryRepo(e.db, { artifactStore: e.cas });
    const m = new DeliveryMachine(repo);
    const p = await m.prepareDelivery({ threadId: 'th_inc', bindingId: 'bind_inc', logicalTurnKey: 'inc_t', payloadText: 'inc body' });
    m.markSentAwaitingAck(p.deliveryId);

    // Broken pagination (hasMore=true but same cursor)
    let sendCount = 0;
    const r1 = await reconcilePendingDeliveries({
      bindingId: 'bind_inc',
      driverHandle: {
        readMessages: async () => ({ messages: [], hasMore: true, nextCursor: 'stuck' }),
        send: async () => { sendCount += 1; },
      },
      db: e.db, artifactStore: e.cas,
      isIdle: () => true,
    });
    // First call passes because cursor 'stuck' !== undefined initial -> second page nextCursor 'stuck' === cursor -> incomplete
    expect(r1.resentCount).toBe(0);
    expect(sendCount).toBe(0);

    const p2 = await m.prepareDelivery({ threadId: 'th_inc', bindingId: 'bind_inc', logicalTurnKey: 'inc_t2', payloadText: 'inc body 2' });
    m.markSentAwaitingAck(p2.deliveryId);
    const r2 = await reconcilePendingDeliveries({
      bindingId: 'bind_inc',
      driverHandle: {
        readMessages: async () => { throw new Error('omp get_messages_page failed'); },
        send: async () => { sendCount += 1; },
      },
      db: e.db, artifactStore: e.cas,
    });
    expect(r2.action).toBe('recreate_native_session');
    expect(sendCount).toBe(0);
  });

  it('fault-injection matrix across interruption points: same session receives Capsule prompt at most once', async () => {
    // Simulate harness receiving prompts: marker never arrives more than once inside one native session
    for (const point of ['before_send', 'after_sent_awaiting_ack_before_native', 'after_native_before_core_ack', 'after_native_ack_delivered'] as const) {
      const e = await setupDb();
      const threadId = `th_${point}`;
      const bindingId = `bind_${point}`;
      seedThreadBinding(e.db, threadId, bindingId, 'omp-rpc');

      const repo = new DeliveryRepo(e.db, { artifactStore: e.cas });
      const machine = new DeliveryMachine(repo);
      const prep = await machine.prepareDelivery({ threadId, bindingId, logicalTurnKey: `lk_${point}`, payloadText: `Capsule payload for ${point}`, eventToSeq: 20 });
      const marker = prep.marker;

      const nativeUserMessages: string[] = [];
      const fakeSend = async (input: { text: string; localPromptId?: string }) => {
        // At-least-once network simulation: input may arrive at native harness (unless dropped)
        nativeUserMessages.push(input.text);
        return { localPromptId: input.localPromptId };
      };

      if (point === 'before_send') {
        // Crash before markSentAwaitingAck: status is prepared
      } else if (point === 'after_sent_awaiting_ack_before_native') {
        machine.markSentAwaitingAck(prep.deliveryId);
        // send never arrived at native harness -> nativeUserMessages empty
      } else if (point === 'after_native_before_core_ack') {
        machine.markSentAwaitingAck(prep.deliveryId);
        await fakeSend({ text: prep.textWithMarker, localPromptId: prep.deliveryId });
      } else {
        machine.markSentAwaitingAck(prep.deliveryId);
        await fakeSend({ text: prep.textWithMarker, localPromptId: prep.deliveryId });
        machine.confirmDelivery(prep.deliveryId);
      }

      // Reconcile run 1 + run 2 (with confirm between if resent) on restarted machine
      for (let round = 0; round < 3; round++) {
        await reconcilePendingDeliveries({
          bindingId,
          driverHandle: {
            readMessages: async (cursor?: string, limit?: number) => paginatedReadMessages(nativeUserMessages.map((t, i) => ({ role: 'user', content: t, nativeSeq: i + 1 })))(cursor, limit),
            send: async (input) => fakeSend(input as { text: string; localPromptId?: string }),
            isIdle: () => true,
          },
          db: e.db, artifactStore: e.cas,
        });
      }

      // Count prompts that actually arrived at native harness containing marker (must be <= 1)
      const arrivedCount = nativeUserMessages.filter((t) => t.includes(marker)).length;
      expect(arrivedCount).toBeLessThanOrEqual(1);
      expect(arrivedCount).toBe(1); // delivery eventually reached harness exactly once
      expect(repo.getById(prep.deliveryId)!.status).toBe('delivered');
    }
  });
});
