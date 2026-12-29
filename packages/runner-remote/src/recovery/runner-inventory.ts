import type { RunnerSessionHost, ActiveBindingSummary } from '../session-host.js';

export interface InventoryReceiptEntry {
  commandId: string;
  state: string;
}

export interface UnackedEventRange {
  minSeq: number;
  maxSeq: number;
  count: number;
}

export interface RunnerInventory {
  runnerPrincipalId: string;
  runnerGeneration: number;
  activeBindings: Array<Pick<ActiveBindingSummary, 'bindingId' | 'sessionId' | 'state' | 'currentTurnId' | 'lastBindingSeq'>>;
  receiptsHighWater: InventoryReceiptEntry[];
  unackedEventRange: UnackedEventRange;
  collectedAt: number;
}

interface ReceiptStoreLike {
  db: { prepare(sql: string): { all(...args: unknown[]): unknown[] } };
}

interface EventSpoolLike {
  db?: { prepare(sql: string): { get(...args: unknown[]): unknown } };
  pendingAfter?: (afterSeq: number, limit?: number) => Array<{ seq: number }>;
}

export function collectRunnerInventory(
  sessionHost: RunnerSessionHost,
  receiptStore?: ReceiptStoreLike | null,
  eventSpool?: EventSpoolLike | null,
  meta?: { runnerPrincipalId?: string; runnerGeneration?: number } | undefined,
): RunnerInventory {
  const activeBindings = sessionHost.listBindings().map((b) => ({
    bindingId: b.bindingId,
    sessionId: b.sessionId,
    state: b.state,
    ...(b.currentTurnId !== undefined ? { currentTurnId: b.currentTurnId } : {}),
    lastBindingSeq: b.lastBindingSeq,
  }));

  let receiptsHighWater: InventoryReceiptEntry[] = [];
  if (receiptStore?.db) {
    const rows = receiptStore.db.prepare('SELECT command_id, state FROM runner_command_receipts ORDER BY updated_at DESC, rowid DESC LIMIT 2000').all() as Array<{ command_id?: string; state?: string }>;
    receiptsHighWater = rows.map((r) => ({ commandId: String(r.command_id), state: String(r.state) }));
  }

  let unackedEventRange: UnackedEventRange = { minSeq: 0, maxSeq: 0, count: 0 };
  if (eventSpool?.db) {
    const row = eventSpool.db.prepare('SELECT MIN(seq) AS minSeq, MAX(seq) AS maxSeq, COUNT(*) AS count FROM runner_event_spool WHERE acked_at IS NULL').get() as { minSeq?: number | null; maxSeq?: number | null; count?: number } | undefined;
    unackedEventRange = {
      minSeq: Number(row?.minSeq ?? 0),
      maxSeq: Number(row?.maxSeq ?? 0),
      count: Number(row?.count ?? 0),
    };
  } else if (eventSpool?.pendingAfter) {
    const pending = eventSpool.pendingAfter(0, 100_000);
    if (pending.length > 0) {
      unackedEventRange = { minSeq: pending[0].seq, maxSeq: pending[pending.length - 1].seq, count: pending.length };
    }
  }

  return {
    runnerPrincipalId: meta?.runnerPrincipalId ?? sessionHost.getRunnerPrincipalId(),
    runnerGeneration: meta?.runnerGeneration ?? sessionHost.getRunnerGeneration(),
    activeBindings,
    receiptsHighWater,
    unackedEventRange,
    collectedAt: Date.now(),
  };
}
