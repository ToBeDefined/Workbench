import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { openArtifactStore, type ArtifactStore } from '@wb/artifacts/cas';
import {
  DeliveryRepo,
  appendDeliveryMarker,
  extractDeliveryMarkerTokens,
  markerTokenForDeliveryId,
} from '../src/delivery-repo.js';
import { DeliveryMachine, DeliveryStateError, prepareDelivery } from '../src/delivery-machine.js';

interface Env {
  dir: string;
  dbPath: string;
  db: DatabaseSync;
  casRoot: string;
  cas: ArtifactStore;
}

const envs: Env[] = [];
const extraDbs: DatabaseSync[] = [];

afterEach(() => {
  while (extraDbs.length) {
    try { closeDatabase(extraDbs.pop()!); } catch {}
  }
  while (envs.length) {
    const e = envs.pop()!;
    try { closeDatabase(e.db); } catch {}
    try { fs.rmSync(e.dir, { recursive: true, force: true }); } catch {}
  }
});

async function makeEnv(): Promise<Env> {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-deliv-test-'));
  const dbPath = path.join(dir, 'wb.db');
  const db = openDatabase(dbPath);
  runMigrations(db);
  const casRoot = path.join(dir, 'cas');
  const cas = await openArtifactStore({ casRoot, db });
  const e = { dir, dbPath, db, casRoot, cas };
  envs.push(e);
  return e;
}

function seedThreadBinding(db: DatabaseSync, threadId: string, bindingId: string, driverKind = 'omp-rpc'): void {
  db.prepare('INSERT OR IGNORE INTO threads (id, task_id, created_at, updated_at) VALUES (?, NULL, 1, 1)').run(threadId);
  db.prepare(
    `INSERT OR IGNORE INTO session_bindings (id, thread_id, driver_kind, driver_instance_id, runner_id, native_session_id, status, capabilities_json, config_json, last_native_seq, last_delivered_event_seq, created_at, updated_at)
     VALUES (?, ?, ?, 'inst_1', 'runner_1', ?, 'active', '{}', '{}', 0, 0, 1, 1)`,
  ).run(bindingId, threadId, driverKind, `native_${bindingId}`);
}

describe('delivery-repo and delivery-machine state machine', () => {
  it('prepareDelivery is idempotent on logicalTurnKey, computes unique marker and appends invisible HTML comment, persists CAS text', async () => {
    const e = await makeEnv();
    seedThreadBinding(e.db, 'th_1', 'bind_1');
    const repo = new DeliveryRepo(e.db, { artifactStore: e.cas });
    const machine = new DeliveryMachine(repo);

    const p1 = await machine.prepareDelivery({
      threadId: 'th_1', bindingId: 'bind_1', logicalTurnKey: 'thread_th_1_turn_1',
      payloadText: '# Handoff Capsule\nGoal: implement X',
      capsuleMeta: { capsuleHash: 'cap_hash_1', eventFromSeq: 2, eventToSeq: 10, constraintVersion: 4 },
    });
    expect(p1.delivery.status).toBe('prepared');
    expect(p1.marker).toBe(`wb-delivery:${p1.deliveryId}`);
    expect(p1.textWithMarker).toContain(`<!-- wb-delivery:${p1.deliveryId} -->`);
    expect(extractDeliveryMarkerTokens(p1.textWithMarker)).toEqual([p1.marker]);
    expect(p1.delivery.constraintVersion).toBe(4);
    expect(p1.delivery.eventToSeq).toBe(10);

    // CAS stores exact full text with marker and payload_hash matches its sha256
    const slice = e.cas.readSlice({ sha256: p1.delivery.payloadHash, byteLength: 4096 });
    expect(slice.text).toBe(p1.textWithMarker);

    // Same logicalTurnKey second call is idempotent and does not overwrite or reset status
    machine.markSentAwaitingAck(p1.deliveryId);
    const p2 = await machine.prepareDelivery({
      threadId: 'th_1', bindingId: 'bind_1', logicalTurnKey: 'thread_th_1_turn_1',
      payloadText: 'DIFFERENT SECOND PAYLOAD',
    });
    expect(p2.deliveryId).toBe(p1.deliveryId);
    expect(p2.created).toBe(false);
    expect(p2.textWithMarker).toBe(p1.textWithMarker); // original payload preserved
    expect(repo.getById(p1.deliveryId)!.status).toBe('sent_awaiting_ack');
    expect(repo.listByBinding('bind_1')).toHaveLength(1);

    // Standalone helper also works
    const standalone = await prepareDelivery({ threadId: 'th_1', bindingId: 'bind_1', logicalTurnKey: 'turn_standalone', payloadText: 'hello' }, { db: e.db });
    expect(standalone.delivery.status).toBe('prepared');
    expect(appendDeliveryMarker('x', markerTokenForDeliveryId('dlv_z'))).toBe('x\n\n<!-- wb-delivery:dlv_z -->');
  });

  it('persists state transitions atomically before send, marks uncertain on send failure, never resurrects terminal statuses', async () => {
    const e = await makeEnv();
    seedThreadBinding(e.db, 'th_2', 'bind_2');
    const repo = new DeliveryRepo(e.db, { artifactStore: e.cas });
    const machine = new DeliveryMachine(repo);

    const p = await machine.prepareDelivery({ threadId: 'th_2', bindingId: 'bind_2', logicalTurnKey: 't_2', payloadText: 'payload A', eventToSeq: 7 });
    let statusSeenDuringSend = '';
    const fakeDh = {
      async send(input: { text: string }) {
        const row = e.db.prepare('SELECT status FROM prompt_deliveries WHERE delivery_id = ?').get(p.deliveryId) as { status: string };
        statusSeenDuringSend = row.status;
        return { localPromptId: input.text.slice(0, 3) };
      },
    };
    const sent = await machine.sendPreparedDelivery({ deliveryId: p.deliveryId, driverHandle: fakeDh });
    expect(statusSeenDuringSend).toBe('sent_awaiting_ack'); // persisted BEFORE send() invoked
    expect(sent.status).toBe('sent_awaiting_ack');

    const confirmed = machine.confirmDelivery(p.deliveryId, { eventSeq: 12 });
    expect(confirmed.status).toBe('delivered');
    expect(repo.getLastDeliveredEventSeq('bind_2')).toBe(12); // max(7, 12)

    // Repeated confirm with lower seq never regresses cursor
    machine.confirmDelivery(p.deliveryId, { eventSeq: 3 });
    expect(repo.getLastDeliveredEventSeq('bind_2')).toBe(12);

    // Cannot move delivered back to sent_awaiting_ack
    expect(() => machine.markSentAwaitingAck(p.deliveryId)).toThrowError(DeliveryStateError);
    expect(repo.getById(p.deliveryId)!.status).toBe('delivered');

    // Superseded terminal cannot be resurrected by stale ack
    const p2 = await machine.prepareDelivery({ threadId: 'th_2', bindingId: 'bind_2', logicalTurnKey: 't_sup', payloadText: 'sup payload' });
    machine.supersedeDelivery(p2.deliveryId, 'replaced by newer capsule');
    expect(machine.confirmDelivery(p2.deliveryId).status).toBe('superseded');

    // send failure -> status uncertain persisted with last_error
    const p3 = await machine.prepareDelivery({ threadId: 'th_2', bindingId: 'bind_2', logicalTurnKey: 't_err', payloadText: 'will fail send' });
    const rFail = await machine.sendPreparedDelivery({
      deliveryId: p3.deliveryId,
      driverHandle: { send: async () => { throw new Error('transport dropped before ack'); } },
    });
    expect(rFail.status).toBe('uncertain');
    const row = e.db.prepare('SELECT status, last_error FROM prompt_deliveries WHERE delivery_id = ?').get(p3.deliveryId) as { status: string; last_error: string };
    expect(row.status).toBe('uncertain');
    expect(row.last_error).toContain('transport dropped');
  });

  it('lastDeliveredEventSeq never regresses under concurrent writes from two SQLite connections and duplicate callbacks', async () => {
    const e = await makeEnv();
    seedThreadBinding(e.db, 'th_3', 'bind_3');
    const db2 = openDatabase(e.dbPath);
    extraDbs.push(db2);

    const repo1 = new DeliveryRepo(e.db);
    const repo2 = new DeliveryRepo(db2);

    const sequences = [100, 5, 200, 42, 500, 120, 499, 1, 800, 300];
    await Promise.all(sequences.map(async (seq, i) => {
      const r = i % 2 === 0 ? repo1 : repo2;
      r.advanceLastDeliveredEventSeq('bind_3', seq);
    }));
    expect(repo1.getLastDeliveredEventSeq('bind_3')).toBe(800);

    // Also concurrent markDeliveredAtomic with varying eventSeq on same delivery -> delivered and cursor == max
    const machine1 = new DeliveryMachine(repo1);
    const p = await machine1.prepareDelivery({ threadId: 'th_3', bindingId: 'bind_3', logicalTurnKey: 'concur_turn', payloadText: 'concurrent payload', eventToSeq: 50 });
    await Promise.all([10, 90, 60, 120, 75].map(async (s, idx) => {
      const m = new DeliveryMachine(idx % 2 === 0 ? repo1 : repo2);
      m.confirmDelivery(p.deliveryId, { eventSeq: s });
    }));
    expect(repo1.getById(p.deliveryId)!.status).toBe('delivered');
    expect(repo1.getLastDeliveredEventSeq('bind_3')).toBe(800); // MAX(800, 120)
  });

  it('payload text persisted in CAS survives process-restart simulation (brand-new repo without memory cache)', async () => {
    const e = await makeEnv();
    seedThreadBinding(e.db, 'th_4', 'bind_4');
    const repo1 = new DeliveryRepo(e.db, { artifactStore: e.cas });
    const m1 = new DeliveryMachine(repo1);
    const p = await m1.prepareDelivery({ threadId: 'th_4', bindingId: 'bind_4', logicalTurnKey: 'restart_t', payloadText: '重要 Capsule 文本 UTF-8 🚀 '.repeat(20) });

    // Simulate restart: open fresh DB handle & fresh ArtifactStore object, fresh DeliveryRepo (empty cache)
    const db2 = openDatabase(e.dbPath);
    extraDbs.push(db2);
    const cas2 = await openArtifactStore({ casRoot: e.casRoot, db: db2 });
    const repoAfterCrash = new DeliveryRepo(db2, { artifactStore: cas2 });

    const loaded = await repoAfterCrash.loadPayloadText(repoAfterCrash.getById(p.deliveryId)!);
    expect(loaded).toBe(p.textWithMarker);
    expect(loaded).toContain('重要 Capsule 文本 UTF-8');
    expect(loaded).toContain(p.marker);
  });
});
