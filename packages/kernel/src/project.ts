import type { DomainEvent } from '@wb/contracts/events';
import {
  createBudgetAccount,
  isTerminalRunStatus,
  mapSet,
  type AttemptRecord,
  type BindingRecord,
  type BudgetAccount,
  type GateRecord,
  type KernelState,
  type RunRecord,
  type TaskRecord,
  type WorkUnitRecord,
  type HypothesisRecord,
  type DecisionRecord,
  type TaskPlanRecord,
  type PendingRequestState,
} from './state.js';

function cancelBindingPendingRequests(binding: BindingRecord, appliedIndex: number): BindingRecord {
  const nextPending: Record<string, PendingRequestState> = { ...binding.pendingRequests };
  for (const key of Object.keys(nextPending).sort()) {
    const p = nextPending[key];
    if (p.status === 'pending') {
      nextPending[key] = { ...p, status: 'cancelled', closedAtAppliedIndex: appliedIndex, outcome: 'cancelled' };
    }
  }
  return { ...binding, pendingRequests: nextPending, activeTurnId: undefined };
}

function cancelRunAttempts(attempts: ReadonlyMap<string, AttemptRecord>, runId: string, now: number, markCompleted = false): Map<string, AttemptRecord> {
  const next = new Map(attempts);
  for (const [id, a] of next.entries()) {
    if (a.runId === runId && (a.status === 'running' || a.status === 'queued')) {
      next.set(id, { ...a, status: markCompleted ? 'completed' : 'cancelled', endedAt: now });
    }
  }
  return next;
}

function findBindingId(state: KernelState, event: DomainEvent, p: Record<string, unknown>): string | undefined {
  if (typeof p.bindingId === 'string' && p.bindingId) return p.bindingId;
  if (typeof p.requestId === 'string' && p.requestId) {
    for (const b of state.bindings.values()) {
      if (b.pendingRequests[p.requestId]) return b.id;
    }
  }
  if (event.threadId) {
    for (const b of state.bindings.values()) {
      if (b.threadId === event.threadId && b.status !== 'closed') return b.id;
    }
  }
  const runId = event.runId ?? (typeof p.runId === 'string' ? p.runId : undefined);
  if (runId) {
    for (const b of state.bindings.values()) {
      if (b.runId === runId && b.status !== 'closed') return b.id;
    }
  }
  return undefined;
}

function updateBudgetForTask(
  budgets: ReadonlyMap<string, BudgetAccount>,
  taskId: string,
  fn: (b: BudgetAccount) => BudgetAccount
): Map<string, BudgetAccount> {
  const cur = budgets.get(taskId);
  const base = cur ?? createBudgetAccount(taskId);
  return mapSet(budgets, taskId, fn({ ...base }));
}

export function project(state: KernelState, event: DomainEvent): KernelState {
  if (!event || typeof event.eventId !== 'string' || !event.eventId) return state;
  // Idempotency by eventId: replaying the same eventId is a pure no-op returning identical state reference
  if (state.processedEventIds.has(event.eventId)) return state;

  const idx = state.appliedCount + 1;
  const nextAppliedIds = new Set(state.processedEventIds);
  nextAppliedIds.add(event.eventId);
  const nextMaxSeqByThread = new Map(state.maxSeqByThread);
  if (event.threadId && event.seq !== undefined) {
    nextMaxSeqByThread.set(event.threadId, Math.max(nextMaxSeqByThread.get(event.threadId) ?? 0, event.seq));
  }

  const metaOnly = (): KernelState => ({
    ...state,
    processedEventIds: nextAppliedIds,
    appliedCount: idx,
    maxSeqByThread: nextMaxSeqByThread,
  });

  const p = event.payload ?? {};
  const now = event.occurredAt;

  switch (event.type) {
    case 'task_created': {
      const rawTask = (p.task as Partial<TaskRecord> | undefined) ?? {};
      const id = rawTask.id ?? event.taskId ?? (p.taskId as string) ?? `task_from_${event.eventId}`;
      const task: TaskRecord = {
        id,
        title: rawTask.title ?? String(p.title ?? 'Untitled task'),
        objective: rawTask.objective ?? String(p.objective ?? ''),
        status: (rawTask.status ?? (p.status as TaskRecord['status']) ?? 'ready') as TaskRecord['status'],
        autonomyProfile: rawTask.autonomyProfile ?? 'A2',
        budget: rawTask.budget ?? (p.budget as TaskRecord['budget']) ?? {},
        createdAt: rawTask.createdAt ?? now,
        updatedAt: now,
      };
      let next = metaOnly();
      next = { ...next, tasks: mapSet(next.tasks, id, task) };
      if (!next.budgets.has(id)) {
        next = { ...next, budgets: mapSet(next.budgets, id, createBudgetAccount(id, task.budget)) };
      }
      return next;
    }

    case 'task_status_changed':
    case 'task_cancelled': {
      const taskId = (event.taskId ?? (p.taskId as string | undefined))!;
      if (!taskId) return metaOnly();
      const t = state.tasks.get(taskId);
      if (!t) return metaOnly();
      const status = (event.type === 'task_cancelled' ? 'cancelled' : (p.status as TaskRecord['status'] ?? p.to as TaskRecord['status'] ?? t.status));
      return { ...metaOnly(), tasks: mapSet(state.tasks, taskId, { ...t, status, updatedAt: now }) };
    }

    case 'task_reopened': {
      const taskId = (event.taskId ?? (p.taskId as string | undefined))!;
      const t = state.tasks.get(taskId);
      if (!t) return metaOnly();
      return { ...metaOnly(), tasks: mapSet(state.tasks, taskId, { ...t, status: 'ready', updatedAt: now }) };
    }

    case 'task_spec_updated': {
      const taskId = (event.taskId ?? (p.taskId as string | undefined))!;
      const t = state.tasks.get(taskId);
      if (!t) return metaOnly();
      return {
        ...metaOnly(),
        tasks: mapSet(state.tasks, taskId, {
          ...t,
          title: typeof p.title === 'string' ? p.title : t.title,
          objective: typeof p.objective === 'string' ? p.objective : t.objective,
          budget: (p.budget as TaskRecord['budget']) ?? t.budget,
          updatedAt: now,
        }),
      };
    }

    case 'run_started': {
      const rawRun = (p.run as Partial<RunRecord> | undefined) ?? {};
      const runId = rawRun.id ?? event.runId ?? String(p.runId ?? `run_${event.eventId}`);
      const taskId = rawRun.taskId ?? (p.taskId as string) ?? event.taskId ?? '';
      const run: RunRecord = {
        id: runId,
        taskId,
        workUnitId: rawRun.workUnitId ?? event.workUnitId,
        status: 'running',
        generation: rawRun.generation ?? (typeof p.generation === 'number' ? p.generation : 1),
        promptCount: 0,
        turnCount: 0,
        promptIntents: {},
        promptStates: {},
        turns: {},
        toolCalls: {},
        startedAt: rawRun.startedAt ?? now,
        updatedAt: now,
      };
      let next = metaOnly();
      next = { ...next, runs: mapSet(next.runs, runId, run) };
      const task = taskId ? next.tasks.get(taskId) : undefined;
      if (task) {
        const nextStatus = task.status === 'ready' || task.status === 'paused_human' || task.status === 'waiting_human' ? 'running' : task.status;
        next = { ...next, tasks: mapSet(next.tasks, taskId, { ...task, status: nextStatus, activeRunId: runId, updatedAt: now }) };
      }
      return next;
    }

    case 'run_paused':
    case 'run_resumed':
    case 'run_status_changed':
    case 'run_completed':
    case 'run_failed':
    case 'run_cancelled': {
      const runId = event.runId ?? String(p.runId ?? '');
      const run = state.runs.get(runId);
      if (!run) return metaOnly();
      let status = run.status;
      let endedAt = run.endedAt;
      let generation = run.generation;
      switch (event.type) {
        case 'run_paused': status = 'paused'; break;
        case 'run_resumed':
          status = 'running';
          endedAt = undefined;
          generation = run.generation + 1;
          break;
        case 'run_completed': status = 'succeeded'; endedAt = now; break;
        case 'run_failed': status = 'failed'; endedAt = now; break;
        case 'run_cancelled': status = 'cancelled'; endedAt = now; break;
        case 'run_status_changed':
          status = ((p.status ?? p.to) as RunRecord['status']) ?? run.status;
          if (isTerminalRunStatus(status)) endedAt = now;
          break;
      }
      if (event.type === 'run_cancelled' && status !== 'cancelled') status = 'cancelled';

      const base = metaOnly();
      let nextAttempts = state.attempts;
      let nextBindings = state.bindings;
      if (isTerminalRunStatus(status) || status === 'cancelling') {
        nextAttempts = cancelRunAttempts(state.attempts, runId, now, status === 'succeeded');
        for (const [bid, b] of state.bindings.entries()) {
          if (b.runId === runId || (run.taskId && b.taskId === run.taskId && b.status !== 'closed')) {
            const closedB = cancelBindingPendingRequests(b, idx);
            nextBindings = mapSet(nextBindings, bid, { ...closedB, status: status === 'cancelled' || status === 'cancelling' ? 'cancelling' : 'closed' });
          }
        }
      }
      const nextRun: RunRecord = {
        ...run,
        status,
        generation,
        updatedAt: now,
        ...(endedAt !== undefined ? { endedAt } : {}),
        ...(typeof p.outcome === 'string' ? { lastOutcome: p.outcome } : {}),
      };
      let next = { ...base, runs: mapSet(base.runs, runId, nextRun), attempts: nextAttempts, bindings: nextBindings };

      const taskId = run.taskId;
      const task = taskId ? next.tasks.get(taskId) : undefined;
      if (task) {
        const tStatusMap: Partial<Record<RunRecord['status'], TaskRecord['status']>> = {
          cancelled: 'cancelled',
          failed: 'failed',
          succeeded: 'done',
          budget_exhausted: 'budget_exhausted',
          stagnated: 'stagnated',
          paused: 'paused_human',
          waiting_human: 'waiting_human',
          running: 'running',
          cancelling: 'running',
        };
        const mapped = tStatusMap[status];
        if (mapped && !(task.status === 'done' && status !== 'running')) {
          next = { ...next, tasks: mapSet(next.tasks, taskId, { ...task, status: mapped, updatedAt: now }) };
        }
      }
      return next;
    }

    case 'work_unit_created': {
      const id = event.workUnitId ?? String(p.workUnitId ?? p.id ?? `wu_${event.eventId}`);
      const taskId = String(p.taskId ?? event.taskId ?? '');
      const wu: WorkUnitRecord = {
        id,
        taskId,
        title: p.title as string | undefined,
        status: (p.status as WorkUnitRecord['status']) ?? 'pending',
        dependsOn: Array.isArray(p.dependsOn) ? (p.dependsOn as string[]) : [],
        generation: typeof p.generation === 'number' ? p.generation : 0,
        updatedAt: now,
      };
      return { ...metaOnly(), workUnits: mapSet(state.workUnits, id, wu) };
    }

    case 'work_unit_status_changed': {
      const id = event.workUnitId ?? String(p.workUnitId ?? '');
      const wu = state.workUnits.get(id);
      if (!wu) return metaOnly();
      const status = (p.status ?? p.to) as WorkUnitRecord['status'] ?? wu.status;
      return {
        ...metaOnly(),
        workUnits: mapSet(state.workUnits, id, {
          ...wu,
          status,
          ...(typeof p.outcome === 'string' ? { outcome: p.outcome } : {}),
          updatedAt: now,
        }),
      };
    }

    case 'work_unit_treehash_recorded':
    case 'checkpoint_created': {
      const id = event.workUnitId ?? (p.workUnitId as string | undefined);
      if (id && state.workUnits.has(id)) {
        const wu = state.workUnits.get(id)!;
        const treeHash = (p.treeHash as string) ?? event.treeHash;
        if (treeHash) return { ...metaOnly(), workUnits: mapSet(state.workUnits, id, { ...wu, treeHash }) };
      }
      if (event.taskId) {
        const t = state.tasks.get(event.taskId);
        const treeHash = (p.treeHash as string) ?? event.treeHash;
        if (t && treeHash) return { ...metaOnly(), tasks: mapSet(state.tasks, event.taskId, { ...t, lastTreeHash: treeHash, updatedAt: now }) };
      }
      return metaOnly();
    }

    case 'attempt_started': {
      const raw = (p.attempt as Partial<AttemptRecord> | undefined) ?? {};
      const id = raw.id ?? String(p.attemptId ?? `att_${event.eventId}`);
      const workUnitId = raw.workUnitId ?? (p.workUnitId as string) ?? event.workUnitId ?? '';
      const runId = raw.runId ?? (p.runId as string) ?? event.runId ?? '';
      if (!workUnitId || !runId) return metaOnly();

      let nextAttempts = new Map(state.attempts);
      // Enforce single active attempt per workUnit: supersede prior running/queued attempts
      for (const [aid, a] of nextAttempts.entries()) {
        if (a.workUnitId === workUnitId && aid !== id && (a.status === 'running' || a.status === 'queued')) {
          nextAttempts.set(aid, { ...a, status: 'interrupted_unknown', endedAt: now });
        }
      }
      const att: AttemptRecord = {
        id,
        workUnitId,
        runId,
        generation: raw.generation ?? (typeof p.generation === 'number' ? p.generation : 0),
        status: 'running',
        bindingId: raw.bindingId ?? (p.bindingId as string | undefined),
        startedAt: raw.startedAt ?? now,
      };
      nextAttempts.set(id, att);
      let next = { ...metaOnly(), attempts: nextAttempts };
      if (att.bindingId && next.bindings.has(att.bindingId)) {
        const b = next.bindings.get(att.bindingId)!;
        next = { ...next, bindings: mapSet(next.bindings, b.id, { ...b, status: 'running', updatedAt: now }) };
      }
      return next;
    }

    case 'attempt_completed':
    case 'attempt_failed':
    case 'attempt_cancelled': {
      const id = String(p.attemptId ?? p.id ?? event.payload.attemptId ?? '');
      const a = state.attempts.get(id);
      if (!a) return metaOnly();
      const status = event.type === 'attempt_completed' ? 'completed' : event.type === 'attempt_failed' ? 'failed' : 'cancelled';
      const nextA: AttemptRecord = { ...a, status, endedAt: now };
      if (typeof p.outcome === 'string') nextA.outcome = p.outcome;
      return { ...metaOnly(), attempts: mapSet(state.attempts, id, nextA) };
    }

    case 'binding_opened': {
      const raw = (p.binding as Partial<BindingRecord> | undefined) ?? {};
      const id = raw.id ?? String(p.bindingId ?? `bind_${event.eventId}`);
      const b: BindingRecord = {
        id,
        threadId: raw.threadId ?? event.threadId,
        taskId: raw.taskId ?? (p.taskId as string | undefined) ?? event.taskId,
        runId: raw.runId ?? (p.runId as string | undefined) ?? event.runId,
        driverKind: raw.driverKind ?? (p.driverKind as string | undefined),
        status: raw.status ?? 'ready',
        pendingRequests: {},
        updatedAt: now,
      };
      return { ...metaOnly(), bindings: mapSet(state.bindings, id, b) };
    }

    case 'binding_state_changed': {
      const id = String(p.bindingId ?? '');
      const b = state.bindings.get(id);
      if (!b) return metaOnly();
      const status = (p.status ?? p.to ?? b.status) as BindingRecord['status'];
      let nextB: BindingRecord = { ...b, status, updatedAt: now };
      if (status === 'cancelling' || status === 'closed') {
        nextB = { ...cancelBindingPendingRequests(nextB, idx), status, updatedAt: now };
      }
      return { ...metaOnly(), bindings: mapSet(state.bindings, id, nextB) };
    }

    case 'binding_closed': {
      const id = String(p.bindingId ?? '');
      const b = state.bindings.get(id);
      if (!b) return metaOnly();
      return { ...metaOnly(), bindings: mapSet(state.bindings, id, { ...cancelBindingPendingRequests(b, idx), status: 'closed', updatedAt: now }) };
    }

    case 'prompt_intent': {
      const runId = event.runId ?? String(p.runId ?? '');
      const run = state.runs.get(runId);
      if (!run) return metaOnly();
      if (isTerminalRunStatus(run.status)) return metaOnly();
      const logicalKey = String(p.logicalTurnKey ?? p.promptId ?? event.dedupeKey ?? event.eventId);
      if (run.promptIntents[logicalKey]) return metaOnly();
      const promptId = String(p.promptId ?? logicalKey);
      const nextPromptIntents = { ...run.promptIntents, [logicalKey]: promptId };
      const nextPromptStates = { ...run.promptStates, [logicalKey]: 'queued' };
      const nextRun: RunRecord = {
        ...run,
        promptCount: run.promptCount + 1,
        lastPromptId: promptId,
        promptIntents: nextPromptIntents,
        promptStates: nextPromptStates,
        updatedAt: now,
      };
      const nextBudgets = updateBudgetForTask(state.budgets, run.taskId, (b) => ({ ...b, usedTurns: b.usedTurns + 1 }));
      return { ...metaOnly(), runs: mapSet(state.runs, runId, nextRun), budgets: nextBudgets };
    }

    case 'prompt_queued':
    case 'prompt_sent':
    case 'prompt_delivered':
    case 'prompt_uncertain':
    case 'prompt_superseded':
    case 'prompt_failed': {
      const runId = event.runId ?? String(p.runId ?? '');
      const run = state.runs.get(runId);
      if (!run || isTerminalRunStatus(run.status)) return metaOnly();
      const logicalKey = String(p.logicalTurnKey ?? '');
      if (!logicalKey) return metaOnly();
      const status = event.type.replace('prompt_', '');
      return {
        ...metaOnly(),
        runs: mapSet(state.runs, runId, { ...run, promptStates: { ...run.promptStates, [logicalKey]: status }, updatedAt: now }),
      };
    }

    case 'turn_started': {
      const runId = event.runId ?? String(p.runId ?? '');
      const run = state.runs.get(runId);
      if (!run || isTerminalRunStatus(run.status)) return metaOnly();
      const turnId = String(p.turnId ?? p.nativeTurnId ?? `turn_${event.eventId}`);
      const nextTurns = { ...run.turns, [turnId]: 'running' as const };
      const base = metaOnly();
      let next = { ...base, runs: mapSet(base.runs, runId, { ...run, turns: nextTurns, turnCount: Object.keys(nextTurns).length, updatedAt: now }) };
      const bindingId = findBindingId(state, event, p);
      if (bindingId && next.bindings.has(bindingId)) {
        const b = next.bindings.get(bindingId)!;
        next = { ...next, bindings: mapSet(next.bindings, bindingId, { ...b, activeTurnId: turnId, status: 'running', updatedAt: now }) };
      }
      return next;
    }

    case 'turn_completed':
    case 'turn_failed': {
      const runId = event.runId ?? String(p.runId ?? '');
      const run = state.runs.get(runId);
      if (!run || isTerminalRunStatus(run.status)) return metaOnly();
      const turnId = String(p.turnId ?? p.nativeTurnId ?? '');
      const base = metaOnly();
      let next = base;
      if (turnId && run.turns[turnId]) {
        const nextTurns = { ...run.turns, [turnId]: event.type === 'turn_completed' ? ('completed' as const) : ('failed' as const) };
        next = { ...base, runs: mapSet(base.runs, runId, { ...run, turns: nextTurns, updatedAt: now }) };
      }
      const bindingId = findBindingId(state, event, p);
      if (bindingId && next.bindings.has(bindingId)) {
        const b = next.bindings.get(bindingId)!;
        if (!b.activeTurnId || b.activeTurnId === turnId) {
          next = { ...next, bindings: mapSet(next.bindings, bindingId, { ...b, activeTurnId: undefined, status: b.status === 'closed' ? 'closed' : 'ready', updatedAt: now }) };
        }
      }
      return next;
    }

    case 'session_settled': {
      const bindingId = findBindingId(state, event, p);
      if (!bindingId || !state.bindings.has(bindingId)) return metaOnly();
      const b = state.bindings.get(bindingId)!;
      const status = b.status === 'closed' || b.status === 'cancelling' ? b.status : 'ready';
      return { ...metaOnly(), bindings: mapSet(state.bindings, bindingId, { ...b, status, activeTurnId: undefined, updatedAt: now }) };
    }

    case 'tool_started':
    case 'tool_completed': {
      // Late tool updates after run terminal must NOT reactivate or mutate run lifecycle state
      const runId = event.runId ?? String(p.runId ?? '');
      const run = state.runs.get(runId);
      if (!run || isTerminalRunStatus(run.status)) return metaOnly();
      const toolCallId = String(p.toolCallId ?? '');
      if (!toolCallId) return metaOnly();
      return {
        ...metaOnly(),
        runs: mapSet(state.runs, runId, {
          ...run,
          toolCalls: { ...run.toolCalls, [toolCallId]: event.type === 'tool_started' ? 'running' : 'completed' },
          updatedAt: now,
        }),
      };
    }

    case 'permission_requested':
    case 'user_input_requested': {
      const bindingId = findBindingId(state, event, p);
      if (!bindingId) return metaOnly();
      const b = state.bindings.get(bindingId);
      if (!b || b.status === 'closed') return metaOnly();
      const requestId = String(p.requestId ?? event.eventId);
      if (b.pendingRequests[requestId]) return metaOnly();
      const reqState: PendingRequestState = {
        kind: event.type === 'permission_requested' ? 'permission' : 'user_input',
        status: 'pending',
        openedAtAppliedIndex: idx,
      };
      return {
        ...metaOnly(),
        bindings: mapSet(state.bindings, bindingId, { ...b, pendingRequests: { ...b.pendingRequests, [requestId]: reqState }, updatedAt: now }),
      };
    }

    case 'request_resolved': {
      const bindingId = findBindingId(state, event, p);
      if (!bindingId || !state.bindings.has(bindingId)) return metaOnly();
      const b = state.bindings.get(bindingId)!;
      const requestId = String(p.requestId ?? '');
      if (!requestId) return metaOnly();
      const existing = b.pendingRequests[requestId];
      const outcome = String(p.outcome ?? 'resolved');
      let nextReq: PendingRequestState;
      if (!existing) {
        nextReq = {
          kind: p.kind === 'user_input' ? 'user_input' : 'permission',
          status: outcome === 'cancelled' ? 'cancelled' : 'resolved',
          openedAtAppliedIndex: idx,
          closedAtAppliedIndex: idx,
          outcome,
        };
      } else if (existing.status === 'cancelled') {
        // Never re-open a cancelled permission; allow recording late outcome without reopening
        nextReq = { ...existing, lateOutcome: outcome };
      } else if (existing.status === 'pending') {
        nextReq = { ...existing, status: outcome === 'cancelled' ? 'cancelled' : 'resolved', closedAtAppliedIndex: idx, outcome };
      } else {
        nextReq = existing;
      }
      return {
        ...metaOnly(),
        bindings: mapSet(state.bindings, bindingId, { ...b, pendingRequests: { ...b.pendingRequests, [requestId]: nextReq }, updatedAt: now }),
      };
    }

    case 'gate_opened': {
      const id = String(p.gateId ?? event.eventId);
      const g: GateRecord = {
        id,
        taskId: (p.taskId as string | undefined) ?? event.taskId,
        runId: (p.runId as string | undefined) ?? event.runId,
        status: 'open',
        title: p.title as string | undefined,
        revision: typeof p.revision === 'number' ? p.revision : 1,
        openedAt: now,
        ...(typeof p.actionDigest === 'string' && p.actionDigest.length > 0 ? { actionDigest: p.actionDigest } : {}),
      };
      return { ...metaOnly(), gates: mapSet(state.gates, id, g) };
    }

    case 'gate_resolved':
    case 'gate_expired':
    case 'gate_cancelled': {
      const id = String(p.gateId ?? '');
      const g = state.gates.get(id);
      if (!g) return metaOnly();
      const status = event.type === 'gate_resolved' ? 'resolved' : event.type === 'gate_expired' ? 'expired' : 'cancelled';
      return {
        ...metaOnly(),
        gates: mapSet(state.gates, id, {
          ...g,
          status,
          revision: typeof p.revision === 'number' ? p.revision : g.revision + 1,
          ...(p.choice !== undefined ? { choice: String(p.choice) } : {}),
          resolvedAt: now,
        }),
      };
    }

    case 'budget_reserved':
    case 'budget_spent': {
      const runId = event.runId ?? (p.runId as string | undefined);
      const taskId = event.taskId ?? (p.taskId as string | undefined) ?? (runId && state.runs.get(runId) ? state.runs.get(runId)!.taskId : undefined);
      if (!taskId) return metaOnly();
      const deltaCost = Number(p.costUsd ?? p.amountUsd ?? 0);
      const deltaTokens = Number(p.tokens ?? 0);
      const deltaReserved = Number(p.reservedDeltaUsd ?? (event.type === 'budget_reserved' ? deltaCost : -deltaCost));
      const nextBudgets = updateBudgetForTask(state.budgets, taskId, (b) => ({
        ...b,
        reservedCostUsd: Math.max(0, b.reservedCostUsd + (event.type === 'budget_reserved' ? deltaReserved : -Math.abs(deltaReserved))),
        spentCostUsd: event.type === 'budget_spent' ? b.spentCostUsd + deltaCost : b.spentCostUsd,
        spentTokens: event.type === 'budget_spent' ? b.spentTokens + deltaTokens : b.spentTokens,
      }));
      return { ...metaOnly(), budgets: nextBudgets };
    }

    case 'budget_exhausted': {
      const runId = event.runId ?? (p.runId as string | undefined);
      const taskId = event.taskId ?? (p.taskId as string | undefined) ?? (runId && state.runs.get(runId) ? state.runs.get(runId)!.taskId : undefined);
      const base = metaOnly();
      let next = base;
      if (taskId) {
        next = { ...next, budgets: updateBudgetForTask(base.budgets, taskId, (b) => ({ ...b, exhausted: true })) };
        const t = next.tasks.get(taskId);
        if (t) next = { ...next, tasks: mapSet(next.tasks, taskId, { ...t, status: 'budget_exhausted', updatedAt: now }) };
      }
      if (runId && next.runs.has(runId)) {
        const r = next.runs.get(runId)!;
        if (!isTerminalRunStatus(r.status)) {
          next = {
            ...next,
            runs: mapSet(next.runs, runId, { ...r, status: 'budget_exhausted', endedAt: now, updatedAt: now }),
            attempts: cancelRunAttempts(next.attempts, runId, now, false),
          };
        }
      }
      return next;
    }

    case 'effect_failed': {
      const runId = event.runId ?? (p.runId as string | undefined);
      const message = String(p.error ?? p.message ?? 'effect failed').slice(0, 512);
      if (runId && state.runs.has(runId)) {
        const r = state.runs.get(runId)!;
        if (!isTerminalRunStatus(r.status)) {
          return { ...metaOnly(), runs: mapSet(state.runs, runId, { ...r, lastError: message, updatedAt: now }) };
        }
      }
      return metaOnly();
    }

    case 'hypothesis_recorded': {
      const h = p.hypothesis as HypothesisRecord | undefined;
      if (h && typeof h.id === 'string' && h.id) {
        return { ...metaOnly(), hypotheses: mapSet(state.hypotheses, h.id, h) };
      }
      return metaOnly();
    }

    case 'hypothesis_updated': {
      const id = String(p.hypothesisId ?? '');
      const prev = state.hypotheses.get(id);
      if (!prev) return metaOnly();
      const next: HypothesisRecord = {
        ...prev,
        status: (p.status as HypothesisRecord['status']) ?? prev.status,
        ...(p.note !== undefined ? { note: String(p.note) } : {}),
        ...(Array.isArray(p.evidenceEventIds) ? { evidenceEventIds: p.evidenceEventIds.map(String) } : {}),
        updatedAt: now,
      };
      return { ...metaOnly(), hypotheses: mapSet(state.hypotheses, id, next) };
    }

    case 'decision_recorded': {
      const d = p.decision as DecisionRecord | undefined;
      if (d && typeof d.id === 'string' && d.id) {
        return { ...metaOnly(), decisions: mapSet(state.decisions, d.id, d) };
      }
      return metaOnly();
    }

    case 'plan_activated':
    case 'plan_patched': {
      const plan = p.plan as TaskPlanRecord | undefined;
      if (!plan || typeof plan.taskId !== 'string' || !Array.isArray(plan.units)) return metaOnly();
      const nextPlans = mapSet(state.plans, plan.taskId, plan);
      const nextWorkUnitsMap = new Map<string, WorkUnitRecord>();
      for (const [wuId, wu] of state.workUnits) {
        if (wu.taskId !== plan.taskId) nextWorkUnitsMap.set(wuId, wu);
      }
      for (const u of plan.units) {
        nextWorkUnitsMap.set(u.id, {
          id: u.id,
          taskId: u.taskId,
          title: u.title,
          status: u.status,
          dependsOn: [...u.dependsOn],
          generation: u.generation,
          ...(u.outcome !== undefined ? { outcome: u.outcome } : {}),
          ...(u.treeHash !== undefined ? { treeHash: u.treeHash } : {}),
          updatedAt: u.updatedAt,
        });
      }
      return { ...metaOnly(), plans: nextPlans, workUnits: nextWorkUnitsMap };
    }

    default:
      return metaOnly();
  }
}

export function replayEvents(initial: KernelState, events: Iterable<DomainEvent>): KernelState {
  let s = initial;
  for (const e of events) s = project(s, e);
  return s;
}
