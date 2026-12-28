import { Worker } from 'node:worker_threads';
import type { WalCheckpointMode, WalCheckpointResult } from './wal-checkpointer.js';
import { runStandaloneWalCheckpoint } from './wal-checkpointer.js';

const WORKER_ENTRY_SOURCE = String.raw`
'use strict';
const { parentPort, workerData } = require('node:worker_threads');
const { DatabaseSync } = require('node:sqlite');

let db = null;
let timer = null;
let stopping = false;

function openConn() {
  if (!db) {
    db = new DatabaseSync(workerData.dbPath);
    db.exec('PRAGMA busy_timeout = 100;');
    db.exec('PRAGMA synchronous = NORMAL;');
  }
  return db;
}

function runTick(source) {
  if (stopping) return;
  const t0 = Date.now();
  let c = openConn();
  try {
    const rows = c.prepare('PRAGMA wal_checkpoint(' + (workerData.mode || 'PASSIVE') + ');').all();
    const r = rows[0] || { busy: 0, log: 0, checkpointed: 0 };
    parentPort.postMessage({
      type: 'checkpoint',
      source,
      busy: Number(r.busy || 0),
      log: Number(r.log || 0),
      checkpointed: Number(r.checkpointed || 0),
      durationMs: Date.now() - t0,
      at: Date.now(),
    });
  } catch (err) {
    parentPort.postMessage({
      type: 'checkpoint_error',
      message: err && err.message ? String(err.message) : String(err),
      at: Date.now(),
    });
  }
}

parentPort.on('message', (msg) => {
  if (!msg) return;
  if (msg.type === 'checkpoint') runTick('manual');
  else if (msg.type === 'stop') {
    stopping = true;
    if (timer) clearInterval(timer);
    try { if (db) db.close(); } catch {}
    parentPort.postMessage({ type: 'stopped' });
    parentPort.close();
  }
});

openConn();
timer = setInterval(() => runTick('timer'), workerData.intervalMs || 2000);
if (timer && typeof timer.unref === 'function') timer.unref();
`;

export interface CheckpointWorkerMetrics {
  checkpoints: number;
  failures: number;
  restarts: number;
  lastCheckpointAt: number | null;
  lastResult: WalCheckpointResult | null;
  running: boolean;
}

export interface WalCheckpointWorkerOptions {
  dbPath: string;
  intervalMs?: number;
  mode?: WalCheckpointMode;
  maxRestarts?: number;
  onWarning?: (message: string, meta?: unknown) => void;
}

export class WalCheckpointWorker {
  private readonly opts: Required<Pick<WalCheckpointWorkerOptions, 'intervalMs' | 'mode' | 'maxRestarts'>> & WalCheckpointWorkerOptions;
  private worker: Worker | null = null;
  private stopping = false;
  private restartTimestamps: number[] = [];
  private readonly metricsState: CheckpointWorkerMetrics = {
    checkpoints: 0,
    failures: 0,
    restarts: 0,
    lastCheckpointAt: null,
    lastResult: null,
    running: false,
  };

  constructor(opts: WalCheckpointWorkerOptions) {
    this.opts = {
      ...opts,
      intervalMs: opts.intervalMs ?? 2000,
      mode: opts.mode ?? 'PASSIVE',
      maxRestarts: opts.maxRestarts ?? 5,
    };
  }

  get metrics(): Readonly<CheckpointWorkerMetrics> {
    return this.metricsState;
  }

  start(): void {
    if (this.worker || this.stopping) return;
    this.spawnWorker();
  }

  private spawnWorker(): void {
    const w = new Worker(WORKER_ENTRY_SOURCE, {
      eval: true,
      workerData: { dbPath: this.opts.dbPath, intervalMs: this.opts.intervalMs, mode: this.opts.mode },
    });
    this.worker = w;
    this.metricsState.running = true;

    w.on('message', (msg: Record<string, unknown>) => {
      if (!msg || typeof msg !== 'object') return;
      if (msg.type === 'checkpoint') {
        this.metricsState.checkpoints++;
        this.metricsState.lastCheckpointAt = typeof msg.at === 'number' ? msg.at : Date.now();
        this.metricsState.lastResult = {
          busy: Number(msg.busy ?? 0),
          log: Number(msg.log ?? 0),
          checkpointed: Number(msg.checkpointed ?? 0),
        };
      } else if (msg.type === 'checkpoint_error') {
        this.metricsState.failures++;
        this.opts.onWarning?.('WAL checkpoint worker reported error', msg.message);
      }
    });

    w.on('error', (err) => {
      this.metricsState.failures++;
      this.opts.onWarning?.(`WAL checkpoint worker error: ${err.message}`);
    });

    w.on('exit', (code) => {
      if (this.worker === w) this.worker = null;
      if (this.stopping) {
        this.metricsState.running = false;
        return;
      }
      // Unexpected exit: warn and restart bounded so WAL never grows silently unbounded
      const now = Date.now();
      this.restartTimestamps = this.restartTimestamps.filter((t) => now - t < 60_000);
      if (this.restartTimestamps.length < this.opts.maxRestarts) {
        this.restartTimestamps.push(now);
        this.metricsState.restarts++;
        this.opts.onWarning?.(`WAL checkpoint worker exited unexpectedly (code=${code}); restarting #${this.metricsState.restarts}`);
        this.spawnWorker();
      } else {
        this.metricsState.running = false;
        this.opts.onWarning?.('WAL checkpoint worker exceeded restart budget; falling back to main-thread passive checkpointing');
      }
    });
  }

  requestCheckpoint(): void {
    if (this.worker && this.metricsState.running) {
      this.worker.postMessage({ type: 'checkpoint' });
    }
  }

  async stop(): Promise<void> {
    if (this.stopping) return;
    this.stopping = true;
    const w = this.worker;
    if (!w) {
      this.metricsState.running = false;
      return;
    }
    await new Promise<void>((resolve) => {
      const timer = setTimeout(() => {
        void w.terminate().then(() => resolve());
      }, 3000);
      timer.unref?.();
      w.once('exit', () => {
        clearTimeout(timer);
        resolve();
      });
      try {
        w.postMessage({ type: 'stop' });
      } catch {
        clearTimeout(timer);
        void w.terminate().then(() => resolve());
      }
    });
    this.worker = null;
    this.metricsState.running = false;
  }
}

export { runStandaloneWalCheckpoint };
