import type { AutonomyProfile, TaskBudget, TaskStatus } from '@wb/contracts/task';
import type { WorkUnit, WorkUnitStatus } from '@wb/contracts/plan';

export type RunStatus =
  | 'running'
  | 'paused'
  | 'cancelling'
  | 'waiting_human'
  | 'succeeded'
  | 'failed'
  | 'cancelled'
  | 'budget_exhausted'
  | 'stagnated';

export const TERMINAL_RUN_STATUSES: readonly RunStatus[] = Object.freeze([
  'succeeded',
  'failed',
  'cancelled',
  'budget_exhausted',
  'stagnated',
]);

export function isTerminalRunStatus(status: RunStatus): boolean {
  return TERMINAL_RUN_STATUSES.includes(status);
}

export interface TaskRecord {
  id: string;
  title: string;
  objective: string;
  status: TaskStatus;
  autonomyProfile: AutonomyProfile;
  budget: TaskBudget;
  activeRunId?: string | undefined;
  lastTreeHash?: string | undefined;
  createdAt: number;
  updatedAt: number;
}

export interface WorkUnitRecord {
  id: string;
  taskId: string;
  parentId?: string | undefined;
  title?: string | undefined;
  status: WorkUnitStatus;
  dependsOn: string[];
  generation: number;
  outcome?: string | undefined;
  treeHash?: string | undefined;
  updatedAt: number;
}

export interface RunRecord {
  id: string;
  taskId: string;
  workUnitId?: string | undefined;
  status: RunStatus;
  generation: number;
  promptCount: number;
  turnCount: number;
  lastPromptId?: string | undefined;
  lastOutcome?: string | undefined;
  lastError?: string | undefined;
  promptIntents: Record<string, string>;
  promptStates: Record<string, string>;
  turns: Record<string, 'running' | 'completed' | 'failed'>;
  toolCalls: Record<string, 'running' | 'completed' | 'failed'>;
  startedAt: number;
  endedAt?: number | undefined;
  updatedAt: number;
}

export interface PendingRequestState {
  kind: 'permission' | 'user_input';
  status: 'pending' | 'cancelled' | 'resolved';
  openedAtAppliedIndex: number;
  closedAtAppliedIndex?: number | undefined;
  outcome?: string | undefined;
  lateOutcome?: string | undefined;
}

export interface BindingRecord {
  id: string;
  threadId?: string | undefined;
  taskId?: string | undefined;
  runId?: string | undefined;
  driverKind?: string | undefined;
  status: 'opening' | 'ready' | 'running' | 'cancelling' | 'parked' | 'closed';
  activeTurnId?: string | undefined;
  pendingRequests: Record<string, PendingRequestState>;
  updatedAt: number;
}

export interface AttemptRecord {
  id: string;
  workUnitId: string;
  runId: string;
  generation: number;
  status: 'queued' | 'running' | 'completed' | 'failed' | 'cancelled' | 'interrupted_unknown';
  bindingId?: string | undefined;
  startedAt: number;
  endedAt?: number | undefined;
  outcome?: string | undefined;
  treeHash?: string | undefined;
}

export interface GateRecord {
  actionDigest?: string;
  id: string;
  taskId?: string | undefined;
  runId?: string | undefined;
  status: 'open' | 'resolved' | 'expired' | 'cancelled';
  title?: string | undefined;
  choice?: string | undefined;
  revision: number;
  openedAt: number;
  resolvedAt?: number | undefined;
}

export interface BudgetAccount {
  taskId: string;
  maxCostUsd?: number | undefined;
  spentCostUsd: number;
  reservedCostUsd: number;
  maxTokens?: number | undefined;
  spentTokens: number;
  maxTurns?: number | undefined;
  usedTurns: number;
  exhausted: boolean;
}

export interface HypothesisRecord {
  id: string;
  taskId: string;
  statement: string;
  status: 'proposed' | 'testing' | 'supported' | 'rejected';
  note?: string;
  evidenceEventIds: string[];
  treeHash?: string;
  createdAt: number;
  updatedAt: number;
}

export interface DecisionRecord {
  id: string;
  taskId: string;
  title: string;
  choice: string;
  rationale: string;
  alternatives: string[];
  createdAt: number;
}

export interface TaskPlanRecord {
  taskId: string;
  planVersion: number;
  status: 'active' | 'completed' | 'superseded';
  units: WorkUnit[];
  autoSerialized: Array<[string, string]>;
  createdAt: number;
  updatedAt: number;
}

export interface KernelState {
  epoch: string;
  tasks: ReadonlyMap<string, TaskRecord>;
  workUnits: ReadonlyMap<string, WorkUnitRecord>;
  runs: ReadonlyMap<string, RunRecord>;
  bindings: ReadonlyMap<string, BindingRecord>;
  attempts: ReadonlyMap<string, AttemptRecord>;
  gates: ReadonlyMap<string, GateRecord>;
  budgets: ReadonlyMap<string, BudgetAccount>;
  hypotheses: ReadonlyMap<string, HypothesisRecord>;
  decisions: ReadonlyMap<string, DecisionRecord>;
  plans: ReadonlyMap<string, TaskPlanRecord>;
  processedEventIds: ReadonlySet<string>;
  appliedCount: number;
  maxSeqByThread: ReadonlyMap<string, number>;
}

export function createBudgetAccount(taskId: string, budget: TaskBudget = {}): BudgetAccount {
  const acc: BudgetAccount = {
    taskId,
    spentCostUsd: 0,
    reservedCostUsd: 0,
    spentTokens: 0,
    usedTurns: 0,
    exhausted: false,
  };
  if (budget.maxCostUsd !== undefined) acc.maxCostUsd = budget.maxCostUsd;
  if (budget.maxTokens !== undefined) acc.maxTokens = budget.maxTokens;
  if (budget.maxTurns !== undefined) acc.maxTurns = budget.maxTurns;
  return acc;
}

export function createInitialKernelState(epoch = 'kernel-epoch'): KernelState {
  return {
    epoch,
    tasks: new Map(),
    workUnits: new Map(),
    runs: new Map(),
    bindings: new Map(),
    attempts: new Map(),
    gates: new Map(),
    budgets: new Map(),
    hypotheses: new Map(),
    decisions: new Map(),
    plans: new Map(),
    processedEventIds: new Set(),
    appliedCount: 0,
    maxSeqByThread: new Map(),
  };
}

function sortedRecordFromMap<T>(m: ReadonlyMap<string, T>): Record<string, T> {
  const out: Record<string, T> = {};
  for (const k of [...m.keys()].sort()) out[k] = m.get(k)!;
  return out;
}

export interface SerializedKernelState {
  version: 1;
  epoch: string;
  tasks: Record<string, TaskRecord>;
  workUnits: Record<string, WorkUnitRecord>;
  runs: Record<string, RunRecord>;
  bindings: Record<string, BindingRecord>;
  attempts: Record<string, AttemptRecord>;
  gates: Record<string, GateRecord>;
  budgets: Record<string, BudgetAccount>;
  hypotheses?: Record<string, HypothesisRecord>;
  decisions?: Record<string, DecisionRecord>;
  plans?: Record<string, TaskPlanRecord>;
  processedEventIds: string[];
  appliedCount: number;
  maxSeqByThread: Record<string, number>;
}

export function toSerializableState(state: KernelState): SerializedKernelState {
  return {
    version: 1,
    epoch: state.epoch,
    tasks: sortedRecordFromMap(state.tasks),
    workUnits: sortedRecordFromMap(state.workUnits),
    runs: sortedRecordFromMap(state.runs),
    bindings: sortedRecordFromMap(state.bindings),
    attempts: sortedRecordFromMap(state.attempts),
    gates: sortedRecordFromMap(state.gates),
    budgets: sortedRecordFromMap(state.budgets),
    hypotheses: sortedRecordFromMap(state.hypotheses),
    decisions: sortedRecordFromMap(state.decisions),
    plans: sortedRecordFromMap(state.plans),
    processedEventIds: [...state.processedEventIds].sort(),
    appliedCount: state.appliedCount,
    maxSeqByThread: sortedRecordFromMap(state.maxSeqByThread),
  };
}

export function serializeKernelState(state: KernelState): string {
  return JSON.stringify(toSerializableState(state));
}

function entriesToMap<T>(rec: Record<string, T> | undefined): Map<string, T> {
  const m = new Map<string, T>();
  for (const k of Object.keys(rec ?? {}).sort()) m.set(k, rec![k]);
  return m;
}

export function deserializeKernelState(json: string | SerializedKernelState): KernelState {
  const raw: SerializedKernelState = typeof json === 'string' ? (JSON.parse(json) as SerializedKernelState) : json;
  return {
    epoch: raw.epoch,
    tasks: entriesToMap(raw.tasks),
    workUnits: entriesToMap(raw.workUnits),
    runs: entriesToMap(raw.runs),
    bindings: entriesToMap(raw.bindings),
    attempts: entriesToMap(raw.attempts),
    gates: entriesToMap(raw.gates),
    budgets: entriesToMap(raw.budgets),
    hypotheses: entriesToMap(raw.hypotheses),
    decisions: entriesToMap(raw.decisions),
    plans: entriesToMap(raw.plans),
    processedEventIds: new Set(raw.processedEventIds ?? []),
    appliedCount: raw.appliedCount ?? 0,
    maxSeqByThread: entriesToMap(raw.maxSeqByThread),
  };
}

export function mapSet<V>(m: ReadonlyMap<string, V>, key: string, value: V): Map<string, V> {
  const next = new Map(m);
  next.set(key, value);
  return next;
}
