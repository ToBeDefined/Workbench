import { TERMINAL_RUN_STATUSES } from '../state.js';

export const RECOVERY_PHASE_ORDER = ['cancelling', 'approval', 'cleanup', 'delivery_reconcile', 'normal'] as const;
export type RecoveryPhase = (typeof RECOVERY_PHASE_ORDER)[number];

export interface RecoverRunLike {
  id: string;
  status: string;
}

export interface RecoverItemLike {
  id: string;
  runId?: string | null;
  lane?: string;
  kind?: string;
  status?: string;
  payload?: unknown;
  category?: RecoveryPhase;
}

export interface RecoverOnStartupOptions {
  runs: Iterable<RecoverRunLike> | ReadonlyMap<string, RecoverRunLike> | Record<string, RecoverRunLike>;
  items?: RecoverItemLike[];
  onPhaseItem?: (item: RecoverItemLike, phase: RecoveryPhase) => Promise<void> | void;
  reconcilePromptDelivery?: (item: RecoverItemLike) => Promise<'resent' | 'already_delivered' | 'deferred'> | 'resent' | 'already_delivered' | 'deferred';
}

export interface RecoverOnStartupResult {
  nonTerminalRunIds: string[];
  skippedTerminalRunIds: string[];
  processedOrder: Array<{ id: string; phase: RecoveryPhase }>;
  reconciledPromptIds: string[];
}

function normalizeRuns(input: RecoverOnStartupOptions['runs']): RecoverRunLike[] {
  if (typeof (input as Record<string, RecoverRunLike>) !== 'undefined') {
    if (typeof (input as Iterable<RecoverRunLike>)[Symbol.iterator] === 'function') {
      const it = input as Iterable<RecoverRunLike> | Iterable<[string, RecoverRunLike]>;
      const arr = [...it];
      if (arr.length > 0 && Array.isArray(arr[0])) {
        return (arr as Array<[string, RecoverRunLike]>).map(([k, r]) => ({ ...r, id: r.id || k }));
      }
      return arr as RecoverRunLike[];
    }
    return Object.values(input as Record<string, RecoverRunLike>);
  }
  return [];
}

export function classifyRecoveryPhase(item: RecoverItemLike): RecoveryPhase {
  if (item.category) return item.category;
  if (item.lane === 'cancel' || item.kind === 'binding.abort' || item.kind === 'cancel') return 'cancelling';
  if (item.lane === 'control' || item.kind?.startsWith('gate.') || item.kind?.includes('permission')) return 'approval';
  if (item.lane === 'cleanup' || item.kind?.includes('cleanup') || item.kind?.includes('reap')) return 'cleanup';
  if (item.status === 'sent_awaiting_ack' || item.kind === 'prompt.deliver.reconcile') return 'delivery_reconcile';
  return 'normal';
}

export async function recoverOnStartup(opts: RecoverOnStartupOptions): Promise<RecoverOnStartupResult> {
  const runs = normalizeRuns(opts.runs);
  const nonTerminalRunIds: string[] = [];
  const skippedTerminalRunIds: string[] = [];
  for (const r of runs) {
    if ((TERMINAL_RUN_STATUSES as readonly string[]).includes(r.status)) skippedTerminalRunIds.push(r.id);
    else nonTerminalRunIds.push(r.id);
  }
  nonTerminalRunIds.sort();
  skippedTerminalRunIds.sort();
  const nonTerminalSet = new Set(nonTerminalRunIds);

  const buckets: Record<RecoveryPhase, RecoverItemLike[]> = {
    cancelling: [],
    approval: [],
    cleanup: [],
    delivery_reconcile: [],
    normal: [],
  };

  for (const item of opts.items ?? []) {
    // Never recover work belonging to terminal runs
    if (item.runId && !nonTerminalSet.has(item.runId)) continue;
    const phase = classifyRecoveryPhase(item);
    buckets[phase].push(item);
  }

  for (const phase of RECOVERY_PHASE_ORDER) {
    buckets[phase].sort((a, b) => a.id.localeCompare(b.id));
  }

  const processedOrder: Array<{ id: string; phase: RecoveryPhase }> = [];
  const reconciledPromptIds: string[] = [];

  for (const phase of RECOVERY_PHASE_ORDER) {
    for (const item of buckets[phase]) {
      if (phase === 'delivery_reconcile') {
        if (opts.reconcilePromptDelivery) {
          await opts.reconcilePromptDelivery(item);
        }
        reconciledPromptIds.push(item.id);
      } else if (opts.onPhaseItem) {
        await opts.onPhaseItem(item, phase);
      }
      processedOrder.push({ id: item.id, phase });
    }
  }

  return { nonTerminalRunIds, skippedTerminalRunIds, processedOrder, reconciledPromptIds };
}
