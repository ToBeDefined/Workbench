import { createHash } from 'node:crypto';
import type { RunnerInventory } from './runner-inventory.js';

export type ReconcileActionType =
  | 'adopt_session'
  | 'close_orphan_session'
  | 'mark_attempt_lost'
  | 'resend_spooled_events'
  | 'reconcile_receipt';

export interface ReconcileAction {
  type: ReconcileActionType;
  actionId: string;
  reason: string;
  bindingId?: string;
  sessionId?: string;
  attemptId?: string;
  commandId?: string;
  receiptState?: string;
  targetStatus?: string;
  minSeq?: number;
  maxSeq?: number;
  count?: number;
  [key: string]: unknown;
}

export interface ControlRunRecord {
  bindingId?: string;
  sessionId?: string;
  taskId?: string;
  attemptId?: string;
  commandId?: string;
  status?: string;
  state?: string;
  runnerGeneration?: number;
  holderGeneration?: number;
  outcome?: unknown;
  [key: string]: unknown;
}

export interface ControlReconcileView {
  activeTasks?: ControlRunRecord[];
  activeRuns?: ControlRunRecord[];
  runningAttempts?: ControlRunRecord[];
  cancelledTaskIds?: string[];
  knownCommandIds?: string[];
  knownCommands?: Array<string | { commandId: string; status?: string; state?: string }>;
  expectedRunnerGeneration?: number;
  runnerPrincipalId?: string;
}

export interface LeaseCheckInput {
  bindingId: string;
  holderGeneration?: number | undefined;
  runnerGeneration: number;
  task?: ControlRunRecord | undefined;
}

export interface ReconcileInput {
  controlView: ControlReconcileView;
  inventory: RunnerInventory;
  leaseCheck?: ((input: LeaseCheckInput) => boolean) | undefined;
  appliedActionIds?: Iterable<string> | undefined;
}

const READ_ONLY_ACTION_TYPES = new Set<ReconcileActionType>(['adopt_session']);

export function isSideEffectReconcileAction(action: ReconcileAction): boolean {
  return !READ_ONLY_ACTION_TYPES.has(action.type);
}

function actionHash(parts: Array<string | number>): string {
  return createHash('sha256').update(parts.join(':')).digest('hex').slice(0, 32);
}

function isRunActive(run: ControlRunRecord, cancelledSet: Set<string>): boolean {
  const st = String(run.status ?? run.state ?? 'running').toLowerCase();
  if (st === 'cancelled' || st === 'canceled' || st === 'completed' || st === 'done' || st === 'failed' || st === 'lost' || st === 'interrupted') return false;
  if (run.taskId && cancelledSet.has(String(run.taskId))) return false;
  return true;
}

export function reconcileRunnerState(input: ReconcileInput): ReconcileAction[] {
  const { controlView, inventory } = input;
  const applied = new Set<string>(input.appliedActionIds ? Array.from(input.appliedActionIds) : []);
  const principalId = inventory.runnerPrincipalId || controlView.runnerPrincipalId || 'runner';
  const generation = inventory.runnerGeneration;

  const mkId = (type: ReconcileActionType, key: string) =>
    actionHash([principalId, generation, type, key, 'v1']);

  const cancelledSet = new Set((controlView.cancelledTaskIds ?? []).map(String));
  const allRuns = [
    ...(controlView.activeTasks ?? []),
    ...(controlView.activeRuns ?? []),
    ...(controlView.runningAttempts ?? []),
  ];
  const activeRuns = allRuns.filter((r) => isRunActive(r, cancelledSet));

  const runsByBinding = new Map<string, ControlRunRecord>();
  for (const r of allRuns) if (r.bindingId) runsByBinding.set(String(r.bindingId), r);
  for (const r of activeRuns) if (r.bindingId) runsByBinding.set(String(r.bindingId), r);

  const knownCommands = new Set<string>([
    ...(controlView.knownCommandIds ?? []).map(String),
    ...(controlView.knownCommands ?? []).map((c) => (typeof c === 'string' ? c : String(c.commandId))),
  ]);

  const receiptsById = new Map(inventory.receiptsHighWater.map((r) => [r.commandId, r.state]));
  const inventoryByBinding = new Map(inventory.activeBindings.map((b) => [b.bindingId, b]));

  const rawActions: ReconcileAction[] = [];

  // 1. Runner-side active bindings: adopt valid ones, close orphans / stale-generation ones.
  for (const binding of inventory.activeBindings) {
    const controlRun = runsByBinding.get(binding.bindingId);
    const taskCancelled = Boolean(controlRun?.taskId && cancelledSet.has(String(controlRun.taskId)));
    const leaseOk = input.leaseCheck
      ? input.leaseCheck({ bindingId: binding.bindingId, holderGeneration: controlRun?.holderGeneration ?? controlRun?.runnerGeneration, runnerGeneration: generation, task: controlRun })
      : true;

    const generationMismatch = controlRun?.runnerGeneration !== undefined && Number(controlRun.runnerGeneration) !== Number(generation);

    if (!controlRun || taskCancelled || !isRunActive(controlRun, cancelledSet) || !leaseOk || generationMismatch) {
      const reason = !controlRun
        ? 'control_has_no_active_task_for_binding'
        : taskCancelled || !isRunActive(controlRun, cancelledSet)
          ? 'control_task_cancelled_or_inactive'
          : generationMismatch ? 'runner_generation_mismatch' : 'lease_no_longer_valid_for_runner';
      rawActions.push({
        type: 'close_orphan_session',
        actionId: mkId('close_orphan_session', binding.bindingId),
        bindingId: binding.bindingId,
        sessionId: binding.sessionId,
        reason,
      });
      continue;
    }

    rawActions.push({
      type: 'adopt_session',
      actionId: mkId('adopt_session', binding.bindingId),
      bindingId: binding.bindingId,
      sessionId: binding.sessionId,
      reason: 'control_active_and_lease_valid_on_runner',
    });
  }

  // 2. Control running attempts whose binding is absent on Runner.
  const seenAttemptBindings = new Set<string>();
  for (const run of activeRuns) {
    const bindingId = run.bindingId ? String(run.bindingId) : '';
    if (!bindingId || seenAttemptBindings.has(bindingId)) continue;
    seenAttemptBindings.add(bindingId);
    if (inventoryByBinding.has(bindingId)) continue;

    const commandId = run.commandId ? String(run.commandId) : undefined;
    const receiptState = commandId ? receiptsById.get(commandId) : undefined;
    const receiptDone = receiptState === 'done';

    if (receiptDone && commandId && !knownCommands.has(commandId)) {
      rawActions.push({
        type: 'reconcile_receipt',
        actionId: mkId('reconcile_receipt', commandId),
        commandId,
        receiptState,
        reason: 'runner_receipt_done_but_control_missing_command_result',
      });
    }

    rawActions.push({
      type: 'mark_attempt_lost',
      actionId: mkId('mark_attempt_lost', run.attemptId ? String(run.attemptId) : bindingId),
      ...(run.attemptId ? { attemptId: String(run.attemptId) } : {}),
      bindingId,
      ...(commandId ? { commandId } : {}),
      targetStatus: receiptDone ? 'completed_via_receipt' : 'interrupted_unknown',
      receiptState: receiptState ?? 'none',
      reason: receiptDone
        ? 'binding_gone_but_receipt_done_outcome_known_never_rerun_prompt'
        : 'binding_missing_and_no_done_receipt_mark_interrupted_for_policy_decision',
    });
  }

  // 3. Unacked spooled events range.
  if (inventory.unackedEventRange && inventory.unackedEventRange.count > 0) {
    const { minSeq, maxSeq, count } = inventory.unackedEventRange;
    rawActions.push({
      type: 'resend_spooled_events',
      actionId: mkId('resend_spooled_events', `${minSeq}-${maxSeq}-${count}`),
      minSeq,
      maxSeq,
      count,
      reason: 'runner_has_unacknowledged_spool_events_to_replay',
    });
  }

  if (applied.size === 0) return rawActions;
  return rawActions.filter((a) => !applied.has(a.actionId));
}

export interface ReconcileExecutorContext {
  appliedActionIds?: Set<string>;
  audit?: (entry: Record<string, unknown>) => void;
  closeSession?: ((action: ReconcileAction, deterministicCommandId: string) => Promise<unknown> | unknown) | undefined;
  resendEvents?: ((action: ReconcileAction) => Promise<unknown> | unknown) | undefined;
  reconcileReceipt?: ((action: ReconcileAction) => Promise<unknown> | unknown) | undefined;
  markAttemptLost?: ((action: ReconcileAction) => Promise<unknown> | unknown) | undefined;
  adoptSession?: ((action: ReconcileAction) => Promise<unknown> | unknown) | undefined;
}

export interface ReconcileApplySummary {
  appliedCount: number;
  skippedCount: number;
  executedActionIds: string[];
  appliedActionIds: Set<string>;
}

/**
 * Deterministic executor: fixed commandId derived from actionId so replaying the same action batch
 * hits Runner receipts deduplication and produces zero extra side effects.
 */
export async function applyReconcileActions(
  actions: ReadonlyArray<ReconcileAction>,
  ctx: ReconcileExecutorContext,
): Promise<ReconcileApplySummary> {
  const appliedSet = ctx.appliedActionIds ?? new Set<string>();
  const executedActionIds: string[] = [];
  let skippedCount = 0;

  for (const action of actions) {
    if (appliedSet.has(action.actionId)) {
      skippedCount += 1;
      continue;
    }
    const commandId = `reconcile-cmd-${action.actionId}`;
    ctx.audit?.({ type: 'reconcile_action_apply', actionType: action.type, actionId: action.actionId, bindingId: action.bindingId, reason: action.reason });

    if (action.type === 'close_orphan_session') {
      if (ctx.closeSession) await ctx.closeSession(action, commandId);
    } else if (action.type === 'resend_spooled_events') {
      if (ctx.resendEvents) await ctx.resendEvents(action);
    } else if (action.type === 'reconcile_receipt') {
      if (ctx.reconcileReceipt) await ctx.reconcileReceipt(action);
    } else if (action.type === 'mark_attempt_lost') {
      if (ctx.markAttemptLost) await ctx.markAttemptLost(action);
    } else if (action.type === 'adopt_session') {
      if (ctx.adoptSession) await ctx.adoptSession(action);
    }

    appliedSet.add(action.actionId);
    executedActionIds.push(action.actionId);
  }

  return { appliedCount: executedActionIds.length, skippedCount, executedActionIds, appliedActionIds: appliedSet };
}

export async function runReconcileCycle(input: ReconcileInput & {
  registry?: { setStatus: (runnerId: string, status: 'reconciling' | 'online') => unknown } | undefined;
  runnerId?: string | undefined;
  executorCtx?: ReconcileExecutorContext | undefined;
}): Promise<{ actions: ReconcileAction[]; summary: ReconcileApplySummary | null }> {
  const registry = input.registry;
  const runnerId = input.runnerId ?? input.inventory.runnerPrincipalId;
  registry?.setStatus(runnerId, 'reconciling');
  try {
    const actions = reconcileRunnerState(input);
    const summary = input.executorCtx ? await applyReconcileActions(actions, input.executorCtx) : null;
    return { actions, summary };
  } finally {
    registry?.setStatus(runnerId, 'online');
  }
}
