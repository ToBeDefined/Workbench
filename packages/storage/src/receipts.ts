import type { DatabaseSync } from 'node:sqlite';
import { parseJson, stringifyJson } from './json.js';
import { prepared } from './projections.js';
import { runInTxOrJoin } from './projections.js';

export interface CommandReceiptRow {
  commandId: string;
  principalId: string;
  payloadHash: string;
  status: 'received' | 'committed' | 'failed';
  resultJson: string | null;
  createdAt: number;
  updatedAt: number;
}

interface RawReceiptRow {
  command_id: string;
  principal_id: string;
  payload_hash: string;
  status: string;
  result_json: string | null;
  created_at: number;
  updated_at: number;
}

function mapReceipt(r: RawReceiptRow): CommandReceiptRow {
  return {
    commandId: r.command_id,
    principalId: r.principal_id,
    payloadHash: r.payload_hash,
    status: r.status as CommandReceiptRow['status'],
    resultJson: r.result_json,
    createdAt: r.created_at,
    updatedAt: r.updated_at,
  };
}

export function getReceipt(db: DatabaseSync, commandId: string): CommandReceiptRow | null {
  const r = prepared(
    db,
    'SELECT command_id, principal_id, payload_hash, status, result_json, created_at, updated_at FROM command_receipts WHERE command_id = ?'
  ).get(commandId) as RawReceiptRow | undefined;
  return r ? mapReceipt(r) : null;
}

export function insertReceivedReceiptInTx(db: DatabaseSync, input: { commandId: string; principalId: string; payloadHash: string; now: number }): void {
  prepared(
    db,
    'INSERT INTO command_receipts (command_id, principal_id, payload_hash, status, result_json, created_at, updated_at) VALUES (?, ?, ?, ?, NULL, ?, ?)'
  ).run(input.commandId, input.principalId, input.payloadHash, 'received', input.now, input.now);
}

export function markReceiptCommittedInTx<T>(db: DatabaseSync, commandId: string, result: T, now: number): void {
  prepared(
    db,
    "UPDATE command_receipts SET status = 'committed', result_json = ?, updated_at = ? WHERE command_id = ?"
  ).run(stringifyJson(result ?? null), now, commandId);
}

export function markReceiptFailedInTx(db: DatabaseSync, commandId: string, now: number): void {
  prepared(db, "UPDATE command_receipts SET status = 'failed', updated_at = ? WHERE command_id = ?").run(now, commandId);
}

export function readReceiptResult<T = unknown>(row: CommandReceiptRow): T | undefined {
  if (row.resultJson === null || row.resultJson === undefined) return undefined;
  return parseJson<T>(row.resultJson);
}

export function deleteOldReceiptsForTest(db: DatabaseSync, beforeMs: number): number {
  return runInTxOrJoin(db, () => {
    const info = db.prepare("DELETE FROM command_receipts WHERE status IN ('committed', 'failed') AND updated_at < ?").run(beforeMs);
    return Number(info.changes);
  });
}
