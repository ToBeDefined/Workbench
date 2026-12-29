import type { DatabaseSync } from 'node:sqlite';
import { GenerationFence, ensureRunnerMetaTable, openRunnerLocalDatabase } from './fence.js';

export type ReceiptState = 'accepted' | 'running' | 'done' | 'failed';

export class RunnerReceiptError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(`${code}: ${message}`);
    this.name = 'RunnerReceiptError';
    this.code = code;
  }
}

export interface ReceiptClaimResult {
  status: 'claimed' | 'in_flight' | 'deduped';
  claimed: boolean;
  deduped: boolean;
  inFlight: boolean;
  state: ReceiptState;
  result?: unknown;
  resultJson?: string | null;
}

export interface ReceiptRow {
  commandId: string;
  payloadHash: string;
  state: ReceiptState;
  resultJson: string | null;
  fencingToken: number;
  createdAt: number;
  updatedAt: number;
}

export function ensureReceiptsTable(db: DatabaseSync): void {
  db.exec(`
    CREATE TABLE IF NOT EXISTS runner_command_receipts (
      command_id TEXT PRIMARY KEY,
      payload_hash TEXT NOT NULL,
      state TEXT CHECK(state IN('accepted','running','done','failed')),
      result_json TEXT,
      fencing_token INTEGER NOT NULL,
      created_at INTEGER,
      updated_at INTEGER
    );
  `);
  ensureRunnerMetaTable(db);
}

function parseResult(raw: string | null | undefined): unknown {
  if (raw === null || raw === undefined) return undefined;
  try { return JSON.parse(raw); } catch { return raw; }
}

export class RunnerReceiptStore {
  readonly db: DatabaseSync;
  private readonly ownsDb: boolean;
  readonly fence: GenerationFence;

  constructor(dbOrPath: DatabaseSync | string) {
    if (typeof dbOrPath === 'string') {
      this.db = openRunnerLocalDatabase(dbOrPath);
      this.ownsDb = true;
    } else {
      this.db = dbOrPath;
      this.ownsDb = false;
    }
    ensureReceiptsTable(this.db);
    this.fence = new GenerationFence(this.db);
  }

  getMaxFencingToken(): number {
    return this.fence.getMaxFencingToken();
  }

  private mapRow(r: Record<string, unknown>): ReceiptRow {
    return {
      commandId: String(r.command_id),
      payloadHash: String(r.payload_hash),
      state: r.state as ReceiptState,
      resultJson: r.result_json === null || r.result_json === undefined ? null : String(r.result_json),
      fencingToken: Number(r.fencing_token),
      createdAt: Number(r.created_at ?? 0),
      updatedAt: Number(r.updated_at ?? 0),
    };
  }

  get(commandId: string): ReceiptRow | undefined {
    const row = this.db.prepare('SELECT * FROM runner_command_receipts WHERE command_id = ?').get(commandId) as Record<string, unknown> | undefined;
    return row ? this.mapRow(row) : undefined;
  }

  claimOrGet(commandIdOrInput: string | { commandId: string; payloadHash: string; fencingToken: number }, payloadHashArg?: string, fencingTokenArg?: number): ReceiptClaimResult {
    const commandId = typeof commandIdOrInput === 'string' ? commandIdOrInput : commandIdOrInput.commandId;
    const payloadHash = typeof commandIdOrInput === 'string' ? String(payloadHashArg) : commandIdOrInput.payloadHash;
    const fencingToken = typeof commandIdOrInput === 'string' ? Number(fencingTokenArg) : Number(commandIdOrInput.fencingToken);

    if (!commandId || typeof payloadHash !== 'string') {
      throw new RunnerReceiptError('INVALID_COMMAND', 'commandId and payloadHash are required');
    }

    this.db.exec('BEGIN IMMEDIATE;');
    try {
      const maxSeenRow = this.db.prepare("SELECT value FROM runner_local_meta WHERE key = 'max_fencing_token'").get() as { value?: string } | undefined;
      const maxSeen = maxSeenRow?.value !== undefined ? Number(maxSeenRow.value) : 0;
      if (Number.isFinite(fencingToken) && fencingToken < maxSeen) {
        throw new RunnerReceiptError('STALE_GENERATION', `fencingToken ${fencingToken} < maxSeen ${maxSeen}`);
      }
      if (Number.isFinite(fencingToken) && fencingToken > maxSeen) {
        this.db.prepare(`
          INSERT INTO runner_local_meta (key, value) VALUES ('max_fencing_token', ?)
          ON CONFLICT(key) DO UPDATE SET value = excluded.value
        `).run(String(Math.floor(fencingToken)));
      }

      const existing = this.db.prepare('SELECT * FROM runner_command_receipts WHERE command_id = ?').get(commandId) as Record<string, unknown> | undefined;
      if (existing) {
        const row = this.mapRow(existing);
        if (row.payloadHash !== payloadHash) {
          throw new RunnerReceiptError('IDEMPOTENCY_CONFLICT', `commandId ${commandId} already used with a different payloadHash`);
        }
        if (row.state === 'done' || row.state === 'failed') {
          this.db.exec('COMMIT;');
          return {
            status: 'deduped',
            claimed: false,
            deduped: true,
            inFlight: false,
            state: row.state,
            result: parseResult(row.resultJson),
            resultJson: row.resultJson,
          };
        }
        this.db.exec('COMMIT;');
        return {
          status: 'in_flight',
          claimed: false,
          deduped: false,
          inFlight: true,
          state: row.state,
        };
      }

      const now = Date.now();
      const token = Number.isFinite(fencingToken) ? Math.floor(fencingToken) : maxSeen;
      this.db.prepare(`
        INSERT INTO runner_command_receipts (command_id, payload_hash, state, result_json, fencing_token, created_at, updated_at)
        VALUES (?, ?, 'running', NULL, ?, ?, ?)
      `).run(commandId, payloadHash, token, now, now);
      this.db.exec('COMMIT;');
      return { status: 'claimed', claimed: true, deduped: false, inFlight: false, state: 'running' };
    } catch (err) {
      try { this.db.exec('ROLLBACK;'); } catch { /* ignore rollback if already rolled back */ }
      throw err;
    }
  }

  complete(commandId: string, result: unknown, state: 'done' | 'failed' = 'done'): ReceiptRow {
    const json = typeof result === 'string' ? result : JSON.stringify(result ?? null);
    const now = Date.now();
    this.db.prepare(`
      UPDATE runner_command_receipts SET state = ?, result_json = ?, updated_at = ? WHERE command_id = ?
    `).run(state, json, now, commandId);
    const row = this.get(commandId);
    if (!row) throw new RunnerReceiptError('RECEIPT_NOT_FOUND', `receipt ${commandId} missing on complete`);
    return row;
  }

  close(): void {
    this.fence.close();
    if (this.ownsDb) this.db.close();
  }
}

export function openRunnerReceiptStore(dbPath: string): RunnerReceiptStore {
  return new RunnerReceiptStore(dbPath);
}
