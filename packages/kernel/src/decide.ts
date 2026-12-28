import type { DomainEvent } from '@wb/contracts/events';
import { ERROR_CODES, makeDomainError, type DomainError } from '@wb/contracts/errors';
import type { TaskBudget, TaskSpec } from '@wb/contracts/task';
import { TaskSpecSchema } from '@wb/contracts/task';
import {
  createBudgetAccount,
  type BudgetAccount,
  type KernelState,
  type RunRecord,
  type TaskRecord,
} from './state.js';
import { project } from './project.js';
import { checkInvariants } from './invariants.js';
import { CommandEnvelopeSchema, deterministicEventId } from './commands.js';
import { canReservePromptBudget, evaluateBudget } from './budget.js';
import { activeAttemptsForRun } from './attempts.js';
import type { DecisionResult, EffectIntent, TaskKernel } from './ports.js';

type DraftEvent = Omit<DomainEvent, 'eventId' | 'occurredAt' | 'schemaVersion'> & { eventId?: string };

function makeEventFactory(commandId: string, issuedAt: number, epoch: string) {
  let idx = 0;
  return (
    type: string,
    payload: Record<string, unknown>,
    refs: { taskId?: string; threadId?: string; runId?: string; workUnitId?: string; treeHash?: string; dedupeKey?: string } = {}
  ): DomainEvent => {
    const e: Record<string, unknown> = {
      eventId: deterministicEventId(commandId, idx++),
      epoch,
      type,
      schemaVersion: 1,
      occurredAt: issuedAt,
      payload,
    };
    for (const k of ['taskId', 'threadId', 'runId', 'workUnitId', 'treeHash', 'dedupeKey'] as const) {
      if (refs[k] !== undefined) e[k] = refs[k];
    }
    return e as DomainEvent;
  };
}

function findTargetRun(state: KernelState, payload: Record<string, unknown>): RunRecord | undefined {
  if (typeof payload.runId === 'string' && payload.runId) return state.runs.get(payload.runId);
  if (typeof payload.taskId === 'string' && payload.taskId) {
    const t = state.tasks.get(payload.taskId);
    if (t?.activeRunId) return state.runs.get(t.activeRunId);
    // Fall back to most recent non-terminal run of task
    const candidates = [...state.runs.values()].filter((r) => r.taskId === payload.taskId && r.status !== 'cancelled');
    if (candidates.length > 0) return candidates.sort((a, b) => b.startedAt - a.startedAt)[0];
  }
  if (typeof payload.threadId === 'string' && payload.threadId) {
    for (const b of state.bindings.values()) {
      if (b.threadId === payload.threadId && b.runId && state.runs.has(b.runId)) return state.runs.get(b.runId);
    }
  }
  return undefined;
}

export function decide(state: KernelState, rawEnvelope: unknown): DecisionResult {
  const parsed = CommandEnvelopeSchema.safeParse(rawEnvelope);
  if (!parsed.success) {
    return { ok: false, error: makeDomainError(ERROR_CODES.INVALID_PARAMS, 'invalid command envelope', { reasonCode: 'command_envelope_invalid' }) };
  }
  const envelope = parsed.data;
  const ev = makeEventFactory(envelope.commandId, envelope.issuedAt, state.epoch);
  const p = envelope.payload;

  const finish = (events: DomainEvent[], effects: EffectIntent[]): DecisionResult => {
    let next: KernelState = state;
    for (const e of events) next = project(next, e);
    const violations = checkInvariants(next);
    if (violations.length > 0) {
      return {
        ok: false,
        error: makeDomainError(ERROR_CODES.INTERNAL_ERROR, `command decision violated kernel invariants: ${violations.join('; ')}`, {
          reasonCode: 'kernel_invariant_violation',
        }),
      };
    }
    return { ok: true, events, effects };
  };

  switch (envelope.type) {
    case 'task.create': {
      const taskId = typeof p.taskId === 'string' && p.taskId ? p.taskId : `task_${envelope.commandId.replace(/[^a-zA-Z0-9_-]/g, '_').slice(0, 48)}`;
      if (state.tasks.has(taskId)) {
        return { ok: false, error: makeDomainError(ERROR_CODES.IDEMPOTENCY_CONFLICT, `task ${taskId} already exists`, { reasonCode: 'task_exists' }) };
      }
      const specParsed = TaskSpecSchema.safeParse({
        title: p.title ?? (p.spec as Partial<TaskSpec> | undefined)?.title ?? 'Untitled task',
        objective: p.objective ?? (p.spec as Partial<TaskSpec> | undefined)?.objective ?? '',
        autonomyProfile: p.autonomyProfile ?? (p.spec as Partial<TaskSpec> | undefined)?.autonomyProfile ?? 'A2',
        budget: (p.budget as TaskBudget | undefined) ?? (p.spec as Partial<TaskSpec> | undefined)?.budget ?? {},
        ...(p.acceptanceContract ? { acceptanceContract: p.acceptanceContract } : {}),
        ...(p.cwd ? { cwd: p.cwd } : {}),
        ...(p.driverKind ? { driverKind: p.driverKind } : {}),
      });
      if (!specParsed.success) {
        return { ok: false, error: makeDomainError(ERROR_CODES.INVALID_INPUT, 'invalid TaskSpec in task.create') };
      }
      const spec = specParsed.data;
      const task: TaskRecord = {
        id: taskId,
        title: spec.title,
        objective: spec.objective,
        status: 'ready',
        autonomyProfile: spec.autonomyProfile,
        budget: spec.budget,
        createdAt: envelope.issuedAt,
        updatedAt: envelope.issuedAt,
      };
      return { ok: true, events: [ev('task_created', { task }, { taskId })], effects: [] };
    }

    case 'run.start': {
      const taskId = typeof p.taskId === 'string' ? p.taskId : '';
      const task = state.tasks.get(taskId);
      if (!task) {
        return { ok: false, error: makeDomainError(ERROR_CODES.NOT_FOUND, `task ${taskId} not found`) };
      }
      if (task.status === 'cancelled') {
        return { ok: false, error: makeDomainError(ERROR_CODES.INVALID_INPUT, 'cannot start run for cancelled task', { reasonCode: 'task_cancelled' }) };
      }
      const budgetAcc = state.budgets.get(taskId) ?? createBudgetAccount(taskId, task.budget);
      const bCheck = evaluateBudget(budgetAcc);
      if (bCheck.exhausted) {
        // Budget already exhausted -> reject run.start without state change (state returned untouched in ok:false)
        return {
          ok: false,
          error: makeDomainError(ERROR_CODES.BUDGET_EXCEEDED, `run.start rejected: budget exhausted (${bCheck.reason ?? 'limit'})`, {
            reasonCode: bCheck.reason ?? 'budget_exhausted',
            retryable: false,
          }),
        };
      }

      const runId = typeof p.runId === 'string' && p.runId ? p.runId : `run_${envelope.commandId.replace(/[^a-zA-Z0-9_-]/g, '_').slice(0, 48)}`;
      if (state.runs.has(runId)) {
        return { ok: false, error: makeDomainError(ERROR_CODES.IDEMPOTENCY_CONFLICT, `run ${runId} already exists`) };
      }
      const run: RunRecord = {
        id: runId,
        taskId,
        ...(typeof p.workUnitId === 'string' ? { workUnitId: p.workUnitId } : {}),
        status: 'running',
        generation: 1,
        promptCount: 0,
        turnCount: 0,
        promptIntents: {},
        promptStates: {},
        turns: {},
        toolCalls: {},
        startedAt: envelope.issuedAt,
        updatedAt: envelope.issuedAt,
      };
      const events: DomainEvent[] = [
        ev('run_started', { run, generation: p.generation ?? 1 }, { taskId, runId, ...(typeof p.workUnitId === 'string' ? { workUnitId: p.workUnitId } : {}) }),
      ];
      if (typeof p.workUnitId === 'string' && state.workUnits.has(p.workUnitId)) {
        events.push(ev('work_unit_status_changed', { workUnitId: p.workUnitId, status: 'running' }, { workUnitId: p.workUnitId, runId }));
      }
      if (typeof p.bindingId === 'string' && p.bindingId) {
        events.push(ev('binding_opened', { bindingId: p.bindingId, threadId: p.threadId ?? eventThreadForRun(p, taskId), taskId, runId }, { taskId, runId, ...(typeof p.threadId === 'string' ? { threadId: p.threadId } : {}) }));
      }
      return finish(events, []);
    }

    case 'prompt.submit': {
      const run = findTargetRun(state, p);
      if (!run) {
        return { ok: false, error: makeDomainError(ERROR_CODES.NOT_FOUND, 'prompt.submit could not find target run', { reasonCode: 'run_not_found' }) };
      }
      if (run.status === 'cancelled' || run.status === 'succeeded' || run.status === 'failed' || run.status === 'budget_exhausted' || run.status === 'stagnated') {
        return {
          ok: false,
          error: makeDomainError(ERROR_CODES.INVALID_INPUT, `prompt.submit rejected: run ${run.id} is in terminal status '${run.status}' (use explicit run.resume first)`, {
            reasonCode: 'run_terminal_prompt_rejected',
          }),
        };
      }
      if (run.status === 'paused') {
        return {
          ok: false,
          error: makeDomainError(ERROR_CODES.INVALID_INPUT, `prompt.submit rejected while run ${run.id} is paused`, { reasonCode: 'run_paused' }),
        };
      }

      const task = state.tasks.get(run.taskId);
      const budgetAcc = state.budgets.get(run.taskId) ?? createBudgetAccount(run.taskId, task?.budget ?? {});
      const estCost = typeof p.estimatedCostUsd === 'number' ? p.estimatedCostUsd : 0;
      const res = canReservePromptBudget(budgetAcc, estCost);

      if (!res.ok) {
        if (res.exhausted) {
          // Reach limit -> transition budget_exhausted instead of allowing prompt
          return finish(
            [
              ev('budget_exhausted', { taskId: run.taskId, runId: run.id, reason: res.error.reasonCode }, { taskId: run.taskId, runId: run.id }),
            ],
            []
          );
        }
        return { ok: false, error: res.error };
      }

      const logicalTurnKey = `lt_${run.id}_g${run.generation}_p${run.promptCount + 1}_${deterministicEventId(envelope.commandId, 0).slice(-8)}`;
      const promptId = typeof p.promptId === 'string' && p.promptId ? p.promptId : `prompt_${run.promptCount + 1}_${logicalTurnKey.slice(-6)}`;
      const text = String(p.text ?? '');

      const events: DomainEvent[] = [
        ev('prompt_intent', { promptId, logicalTurnKey, text, generation: run.generation, runId: run.id }, { taskId: run.taskId, runId: run.id, ...(typeof p.threadId === 'string' ? { threadId: p.threadId } : {}), dedupeKey: logicalTurnKey }),
      ];
      if (estCost > 0) {
        events.push(ev('budget_reserved', { taskId: run.taskId, reservedDeltaUsd: estCost }, { taskId: run.taskId, runId: run.id }));
      }

      const effects: EffectIntent[] = [
        {
          kind: 'prompt.deliver',
          lane: 'agent',
          dedupeKey: logicalTurnKey,
          logicalTurnKey,
          generation: run.generation,
          runId: run.id,
          payload: {
            promptId,
            logicalTurnKey,
            runId: run.id,
            taskId: run.taskId,
            threadId: typeof p.threadId === 'string' ? p.threadId : undefined,
            text,
            generation: run.generation,
          },
        },
      ];
      // Clean undefined keys in effect payload for strict determinism
      const cleanPayload: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(effects[0].payload)) if (v !== undefined) cleanPayload[k] = v;
      effects[0] = { ...effects[0], payload: cleanPayload };

      return finish(events, effects);
    }

    case 'run.cancel': {
      const run = findTargetRun(state, p);
      if (!run) {
        return { ok: false, error: makeDomainError(ERROR_CODES.NOT_FOUND, 'run.cancel target run not found') };
      }
      if (run.status === 'cancelled') {
        // Idempotent cancel: no new abort effect, no duplicate events
        return { ok: true, events: [], effects: [] };
      }

      const events: DomainEvent[] = [];
      // Emit permission cancellation events for all open pending requests on bindings of this run in sorted order
      const pendingReqs: string[] = [];
      for (const b of state.bindings.values()) {
        if ((b.runId === run.id || b.taskId === run.taskId) && b.status !== 'closed') {
          for (const [reqId, st] of Object.entries(b.pendingRequests)) {
            if (st.status === 'pending') pendingReqs.push(reqId);
          }
        }
      }
      pendingReqs.sort();
      for (const requestId of pendingReqs) {
        events.push(ev('request_resolved', { requestId, outcome: 'cancelled' }, { taskId: run.taskId, runId: run.id }));
      }

      const activeAttemptIds = activeAttemptsForRun(state, run.id).map((a) => a.id).sort();
      events.push(ev('run_cancelled', { runId: run.id, reason: String(p.reason ?? 'cancelled'), cancelledAttemptIds: activeAttemptIds }, { taskId: run.taskId, runId: run.id }));

      const effects: EffectIntent[] = [
        {
          kind: 'binding.abort',
          lane: 'cancel',
          dedupeKey: `abort_${run.id}_g${run.generation}`,
          runId: run.id,
          generation: run.generation,
          payload: { runId: run.id, taskId: run.taskId, reason: String(p.reason ?? 'cancelled'), generation: run.generation },
        },
      ];
      return finish(events, effects);
    }

    case 'run.resume': {
      const run = findTargetRun(state, p);
      if (!run) return { ok: false, error: makeDomainError(ERROR_CODES.NOT_FOUND, 'run.resume target run not found') };
      if (run.status === 'running') return { ok: true, events: [], effects: [] };
      if (run.status === 'cancelling') {
        return { ok: false, error: makeDomainError(ERROR_CODES.SESSION_LEASED, 'cannot resume while cancel is still settling', { reasonCode: 'cancel_in_flight', retryable: true }) };
      }
      const task = state.tasks.get(run.taskId);
      const budgetAcc = state.budgets.get(run.taskId) ?? createBudgetAccount(run.taskId, task?.budget ?? {});
      const bCheck = evaluateBudget(budgetAcc);
      if (bCheck.exhausted && run.status === 'budget_exhausted' && p.allowWithBudget !== true) {
        return { ok: false, error: makeDomainError(ERROR_CODES.BUDGET_EXCEEDED, 'cannot resume exhausted run without raising budget') };
      }

      const events: DomainEvent[] = [
        ev('run_resumed', { runId: run.id, reason: String(p.reason ?? 'resume') }, { taskId: run.taskId, runId: run.id }),
      ];
      const nextStatus = 'running';
      return finish(events, [
        {
          kind: 'run.resumeAfterSettle',
          lane: 'control',
          dedupeKey: `resume_${run.id}_g${run.generation + 1}`,
          runId: run.id,
          generation: run.generation + 1,
          payload: { runId: run.id, nextStatus },
        },
      ]);
    }

    case 'run.reconcileResult': {
      const run = findTargetRun(state, p);
      if (!run) return { ok: false, error: makeDomainError(ERROR_CODES.NOT_FOUND, 'run.reconcileResult target run not found') };
      if (run.status === 'succeeded' || run.status === 'cancelled' || run.status === 'failed') {
        // Terminal run reconcile result is idempotent no-op
        return { ok: true, events: [], effects: [] };
      }
      const outcome = String(p.outcome ?? 'completed');
      const events: DomainEvent[] = [];
      if (outcome === 'verified' || outcome === 'completed' || outcome === 'done') {
        events.push(ev('run_completed', { runId: run.id, outcome }, { taskId: run.taskId, runId: run.id, ...(typeof p.treeHash === 'string' ? { treeHash: p.treeHash } : {}) }));
      } else if (outcome === 'failed' || outcome === 'error') {
        events.push(ev('run_failed', { runId: run.id, outcome, reason: p.reason ?? p.error ?? 'failed' }, { taskId: run.taskId, runId: run.id }));
      } else if (outcome === 'needs_human' || outcome === 'needs_repair' || outcome === 'blocked') {
        events.push(ev('run_status_changed', { runId: run.id, status: 'waiting_human', outcome }, { taskId: run.taskId, runId: run.id }));
      } else {
        events.push(ev('run_status_changed', { runId: run.id, status: 'running', outcome }, { taskId: run.taskId, runId: run.id }));
      }
      return finish(events, []);
    }

    case 'gate.resolve': {
      const gateId = String(p.gateId ?? '');
      const choice = String(p.choice ?? '');
      const gate = state.gates.get(gateId);
      if (!gate) return { ok: false, error: makeDomainError(ERROR_CODES.NOT_FOUND, `gate ${gateId} not found`) };
      if (gate.status !== 'open') {
        if (gate.status === 'resolved' && gate.choice === choice) return { ok: true, events: [], effects: [] };
        return { ok: false, error: makeDomainError(ERROR_CODES.GATE_ALREADY_RESOLVED, `gate ${gateId} already ${gate.status}`) };
      }
      if (p.expectedRevision !== undefined && p.expectedRevision !== gate.revision) {
        return { ok: false, error: makeDomainError(ERROR_CODES.VERSION_CONFLICT, `gate revision mismatch: expected ${String(p.expectedRevision)}, current ${gate.revision}`) };
      }
      return finish(
        [ev('gate_resolved', { gateId, choice, revision: gate.revision + 1 }, { ...(gate.taskId ? { taskId: gate.taskId } : {}), ...(gate.runId ? { runId: gate.runId } : {}) })],
        []
      );
    }

    case 'budget.recordUsage': {
      const run = findTargetRun(state, p);
      const taskId = run?.taskId ?? (typeof p.taskId === 'string' ? p.taskId : undefined);
      if (!taskId) return { ok: false, error: makeDomainError(ERROR_CODES.NOT_FOUND, 'budget.recordUsage missing task') };
      const events: DomainEvent[] = [
        ev('budget_spent', { taskId, costUsd: Number(p.costUsd ?? 0), tokens: Number(p.tokens ?? 0) }, { taskId, ...(run ? { runId: run.id } : {}) }),
      ];
      return finish(events, []);
    }

    case 'effect_failed':
    case 'effect_succeeded': {
      const type = envelope.type === 'effect_failed' ? 'effect_failed' : 'effect_succeeded';
      const events: DomainEvent[] = [ev(type, { ...p }, { ...(typeof p.taskId === 'string' ? { taskId: p.taskId } : {}), ...(typeof p.runId === 'string' ? { runId: p.runId } : {}) })];
      return finish(events, []);
    }

    default:
      return { ok: false, error: makeDomainError(ERROR_CODES.METHOD_NOT_FOUND, `unknown kernel command type '${envelope.type}'`, { reasonCode: 'unknown_command_type' }) };
  }
}

function eventThreadForRun(p: Record<string, unknown>, _taskId: string): string | undefined {
  return typeof p.threadId === 'string' ? p.threadId : undefined;
}

export class DefaultTaskKernel implements TaskKernel {
  decide(state: KernelState, command: unknown): DecisionResult {
    return decide(state, command);
  }
  project(state: KernelState, event: DomainEvent): KernelState {
    return project(state, event);
  }
}

export function createTaskKernel(): TaskKernel {
  return new DefaultTaskKernel();
}
