import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import type { DatabaseSync } from 'node:sqlite';
import { openDatabase, closeDatabase } from '../src/db.js';
import { runMigrations } from '../src/migrate.js';
import { EventStore } from '../src/event-store.js';
import { checkpointNow, getWalSizeBytes, runStandaloneWalCheckpoint } from '../src/wal-checkpointer.js';
import { WalCheckpointWorker } from '../src/checkpoint-worker.js';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];
const workers: WalCheckpointWorker[] = [];

function setupDb() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-wal-test-'));
  dirs.push(dir);
  const dbPath = path.join(dir, 'wal.db');
  const db = openDatabase(dbPath);
  dbs.push(db);
  runMigrations(db, { upToVersion: 1 });
  return { dbPath, db };
}

async function sleep(ms: number) {
  await new Promise((r) => setTimeout(r, ms));
}

afterEach(async () => {
  while (workers.length) {
    try {
      await workers.pop()!.stop();
    } catch {}
  }
  while (dbs.length) {
    try {
      closeDatabase(dbs.pop()!);
    } catch {}
  }
  while (dirs.length) {
    const d = dirs.pop()!;
    if (d.startsWith(os.tmpdir())) fs.rmSync(d, { recursive: true, force: true });
  }
});

describe('worker_thread WAL checkpointer', () => {
  it('runs PASSIVE checkpoints on its own worker connection during writes and shuts down gracefully', async () => {
    const { dbPath, db } = setupDb();
    const warnings: string[] = [];
    const worker = new WalCheckpointWorker({
      dbPath,
      intervalMs: 40,
      mode: 'PASSIVE',
      onWarning: (m) => warnings.push(m),
    });
    workers.push(worker);
    worker.start();

    for (let i = 0; i < 200; i++) {
      db.prepare('INSERT INTO meta (key, value_json) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json').run(`key_${i}`, String(i));
      await sleep(2);
    }
    worker.requestCheckpoint();
    const deadline = Date.now() + 4000;
    while (worker.metrics.checkpoints < 2 && Date.now() < deadline) {
      await sleep(20);
    }

    expect(worker.metrics.checkpoints).toBeGreaterThanOrEqual(2);
    expect(worker.metrics.failures).toBe(0);
    expect(warnings).toEqual([]);
    expect(worker.metrics.running).toBe(true);

    await worker.stop();
    expect(worker.metrics.running).toBe(false);

    // Main DB still writable & checkpointable after worker closed its own connection
    db.prepare("INSERT INTO meta (key, value_json) VALUES ('after_stop', '1') ON CONFLICT(key) DO UPDATE SET value_json='1'").run();
    const tr = checkpointNow(db, 'TRUNCATE');
    expect(tr.busy).toBe(0);
    expect(getWalSizeBytes(dbPath)).toBeLessThan(1024 * 1024);

    const single = runStandaloneWalCheckpoint(dbPath, 'PASSIVE');
    expect(single.busy).toBe(0);
  });

  it('5万事件写入期间主线程单命令事务 p95 ≤ 5ms / p99 ≤ 10ms 硬门禁且 WAL 有界', { timeout: 120_000 }, async () => {
    const { dbPath, db } = setupDb();
    const store = new EventStore(db, { epoch: 'bench-epoch' });

    const worker = new WalCheckpointWorker({ dbPath, intervalMs: 100, mode: 'PASSIVE' });
    workers.push(worker);
    worker.start();

    const N = 50_000;
    const latencies = new Float64Array(N);
    let maxWalBytes = 0;
    const tStart = performance.now();

    for (let i = 0; i < N; i++) {
      const t0 = performance.now();
      store.commitCommand({
        commandId: `bench_cmd_${i}`,
        principalId: 'bench',
        payloadHash: `ph_${i}`,
        events: [{ type: 'task_created', threadId: 'bench_thread', payload: { i } }],
        now: 1_700_000_000_000 + i,
      });
      latencies[i] = performance.now() - t0;
      if (i % 5000 === 0) {
        const wal = getWalSizeBytes(dbPath);
        if (wal > maxWalBytes) maxWalBytes = wal;
      }
    }

    const elapsedTotal = performance.now() - tStart;
    const sorted = Array.from(latencies).sort((a, b) => a - b);
    const p50 = sorted[Math.floor(N * 0.5)];
    const p95 = sorted[Math.floor(N * 0.95)];
    const p99 = sorted[Math.floor(N * 0.99)];

    console.log(
      `[wal-bench] 50k commitCommand in ${elapsedTotal.toFixed(0)}ms: p50=${p50.toFixed(3)}ms p95=${p95.toFixed(3)}ms p99=${p99.toFixed(3)}ms maxWal=${(maxWalBytes / 1024 / 1024).toFixed(2)}MB`
    );

    expect(p95).toBeLessThanOrEqual(5);
    expect(p99).toBeLessThanOrEqual(10);
    expect(maxWalBytes).toBeLessThan(128 * 1024 * 1024);

    await worker.stop();
    expect(worker.metrics.checkpoints).toBeGreaterThan(0);
    checkpointNow(db, 'TRUNCATE');
    expect(getWalSizeBytes(dbPath)).toBeLessThan(1024 * 1024);
    expect(db.prepare("SELECT count(*) AS c FROM events WHERE thread_id='bench_thread'").get()).toEqual({ c: N });
    expect(db.prepare('PRAGMA quick_check;').get()).toEqual({ quick_check: 'ok' });
  });
});
