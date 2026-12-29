import type { WorkflowIR, WorkflowNode, WorkflowEdge } from './ir.js';
import {
  scheduleTimerInMap,
  cancelTimersForNode,
  markTimerFired,
  parsePaceMs,
} from './timers.js';
import type { PersistedWorkflowTimer, TimerOp } from './timers.js';

export type { TimerOp, PersistedWorkflowTimer } from './timers.js';

export type NodeAttemptStatus = 'running' | 'completed' | 'failed' | 'cancelled' | 'cancel_requested';

export interface NodeAttemptState {
  attemptId: string;
  runId: string;
  nodeId: string;
  executionId: string;
  attempt: number;
  generation: number;
  branchId?: string | undefined;
  parentFanOutId?: string | undefined;
  kind: string;
  status: NodeAttemptStatus;
  gateId?: string | undefined;
  declaredOutcomes: string[];
  outcome?: string | undefined;
  output?: unknown;
  startedAt: number;
  endedAt?: number | undefined;
}

export interface FanOutBranchState {
  branchId: string;
  nodeId: string;
  attemptId?: string | undefined;
  item?: unknown;
  status: 'pending' | 'running' | 'completed' | 'cancelled';
  outcome?: string | undefined;
  output?: unknown;
}

export interface FanOutGroupState {
  fanOutId: string;
  fanOutNodeId: string;
  joinNodeIds: string[];
  branches: Record<string, FanOutBranchState>;
  total: number;
  completedBranchIds: string[];
  pendingBranchIds: string[];
  joined: boolean;
  concurrencyLimit?: number | undefined;
  paceMs?: number | undefined;
  nextDispatchAt?: number | undefined;
  cancelEvidence: Array<{ branchId: string; attemptId?: string | undefined; reason: string; at: number }>;
}

export interface ResourceSlotLease {
  resourceKey: string;
  nodeId: string;
  limit: number;
  paceMs?: number | undefined;
  activeAttemptIds: string[];
  availableSlots: number;
  nextAvailableAt: number;
}

export interface OrphanResultRecord {
  attemptId?: string | undefined;
  executionId?: string | undefined;
  outcome?: string | undefined;
  reason: string;
  at: number;
}

export interface WorkflowRunState {
  runId: string;
  taskId?: string | undefined;
  ir: WorkflowIR;
  status: 'pending' | 'running' | 'paused' | 'succeeded' | 'failed' | 'cancelled';
  entryNodeId?: string | undefined;
  currentNodeId?: string | undefined;
  activeAttemptIds: string[];
  attempts: Record<string, NodeAttemptState>;
  completedNodes: Record<string, { outcome: string; output?: unknown; completedAt: number }>;
  nodeVisits: Record<string, number>;
  nodeAttemptSeq: Record<string, number>;
  fanOuts: Record<string, FanOutGroupState>;
  timers: Record<string, PersistedWorkflowTimer>;
  deferredNodeIds: string[];
  requeuedTimerIds: string[];
  orphanResults: OrphanResultRecord[];
  context: Record<string, unknown>;
  lastOutcome?: string | undefined;
  terminalAt?: number | undefined;
  nextSeq: number;
  createdAt: number;
  updatedAt: number;
}

export type DirectorEffect =
  | {
      type: 'start_agent_step';
      runId: string;
      nodeId: string;
      attemptId: string;
      executionId: string;
      outcomes: string[];
      outputSchema?: Record<string, unknown> | undefined;
      role?: string | undefined;
      profileId?: string | undefined;
      modelRole?: string | undefined;
      prompt?: string | undefined;
      input?: unknown;
      parentFanOutId?: string | undefined;
      branchId?: string | undefined;
    }
  | {
      type: 'start_job';
      runId: string;
      nodeId: string;
      attemptId: string;
      executionId: string;
      jobKind?: string | undefined;
      argv?: string[] | undefined;
      commandRef?: string | undefined;
      cwd?: string | undefined;
      gateId?: string | undefined;
      parentFanOutId?: string | undefined;
      branchId?: string | undefined;
    }
  | {
      type: 'open_gate';
      runId: string;
      nodeId: string;
      attemptId: string;
      gateId: string;
      title?: string | undefined;
      choices: string[];
      recommended?: string | undefined;
      riskClass?: string | undefined;
      expiresAt?: number | undefined;
      timeoutMs?: number | undefined;
    }
  | {
      type: 'schedule_timer';
      runId: string;
      timerId: string;
      nodeId?: string | undefined;
      kind: string;
      fireAt: number;
      delayMs: number;
    }
  | {
      type: 'spawn_fan_out';
      runId: string;
      fanOutNodeId: string;
      fanOutId: string;
      items: unknown[];
      maxItems: number;
      branchIds: string[];
      joinNodeIds: string[];
      concurrency?: number | undefined;
    }
  | {
      type: 'cancel_branch';
      runId: string;
      branchId: string;
      fanOutId: string;
      attemptId?: string | undefined;
      nodeId?: string | undefined;
      reason: string;
    }
  | { type: 'cancel_attempt'; runId: string; attemptId: string; nodeId: string; reason: string }
  | { type: 'join_completed'; runId: string; fanOutId: string; joinNodeId: string; completedCount: number; total: number }
  | { type: 'reconcile_attempt'; runId: string; attemptId: string; executionId: string; nodeId: string }
  | { type: 'requeue_timer'; runId: string; timerId: string; fireAt: number };

export type DirectorInputType =
  | 'start'
  | 'step_completed'
  | 'step_failed'
  | 'gate_resolved'
  | 'gate_expired'
  | 'timer_fired'
  | 'event_received'
  | 'pause'
  | 'resume'
  | 'cancel';

export interface DirectorInput {
  type: DirectorInputType;
  runId?: string | undefined;
  nodeId?: string | undefined;
  attemptId?: string | undefined;
  executionId?: string | undefined;
  generation?: number | undefined;
  outcome?: string | undefined;
  output?: unknown;
  error?: unknown;
  gateId?: string | undefined;
  choice?: string | undefined;
  eventType?: string | undefined;
  correlationKey?: string | undefined;
  timerId?: string | undefined;
  reason?: string | undefined;
  context?: Record<string, unknown> | undefined;
}

export interface TransitionResult {
  nextState: WorkflowRunState;
  effects: DirectorEffect[];
  timers: TimerOp[];
}

export interface CompleteNodeAttemptCommand {
  runId?: string | undefined;
  attemptId: string;
  executionId?: string | undefined;
  generation?: number | undefined;
  outcome: string;
  output?: unknown;
  now?: number | undefined;
  runState?: WorkflowRunState | undefined;
  state?: WorkflowRunState | undefined;
}

export class InvalidOutcomeError extends Error {
  readonly code = 'INVALID_OUTCOME';
  readonly reasonCode = 'INVALID_OUTCOME';
  readonly attemptId: string;
  readonly outcome: string;
  readonly declaredOutcomes: string[];
  constructor(attemptId: string, outcome: string, declaredOutcomes: readonly string[]) {
    super(`Outcome '${outcome}' is not in declared outcomes [${declaredOutcomes.join(', ')}] for attempt ${attemptId}; attempt remains running so caller can re-report`);
    this.name = 'InvalidOutcomeError';
    this.attemptId = attemptId;
    this.outcome = outcome;
    this.declaredOutcomes = [...declaredOutcomes];
  }
}

export function createInitialRunState(
  runId: string,
  ir: WorkflowIR,
  opts: { entryNodeId?: string | undefined; context?: Record<string, unknown> | undefined; createdAt?: number | undefined; taskId?: string | undefined } = {},
): WorkflowRunState {
  const entry = opts.entryNodeId ?? ir.entryNodeId ?? ir.nodes[0]?.id ?? '';
  const now = opts.createdAt ?? 0;
  const state: WorkflowRunState = {
    runId,
    ir: structuredClone(ir),
    status: 'pending',
    activeAttemptIds: [],
    attempts: {},
    completedNodes: {},
    nodeVisits: {},
    nodeAttemptSeq: {},
    fanOuts: {},
    timers: {},
    deferredNodeIds: [],
    requeuedTimerIds: [],
    orphanResults: [],
    context: { ...opts.context },
    nextSeq: 1,
    createdAt: now,
    updatedAt: now,
  };
  if (entry) state.entryNodeId = entry;
  if (opts.taskId !== undefined) state.taskId = opts.taskId;
  return state;
}

function nodeMapOf(ir: WorkflowIR): Map<string, WorkflowNode> {
  return new Map(ir.nodes.map((n) => [n.id, n]));
}

function outgoingEdges(ir: WorkflowIR, from: string): WorkflowEdge[] {
  return (ir.edges ?? []).filter((e) => e.from === from);
}

function defaultEffectOutcomes(node: WorkflowNode): string[] {
  if (Array.isArray(node.outcomes) && node.outcomes.length > 0) return [...node.outcomes];
  return ['pass', 'fail'];
}

function joinNodeIdsForFanOut(ir: WorkflowIR, fanNodeId: string, branchNodeIds: readonly string[]): string[] {
  const set = new Set<string>();
  for (const n of ir.nodes) {
    if (n.kind !== 'join') continue;
    if (n.fanOutId === fanNodeId) {
      set.add(n.id);
      continue;
    }
    if (!n.fanOutId && Array.isArray(n.upstreamIds) && n.upstreamIds.some((u) => branchNodeIds.includes(u) || u === fanNodeId)) {
      set.add(n.id);
      continue;
    }
    if (!n.fanOutId && !n.upstreamIds) {
      const deps = n.dependsOn ?? [];
      if (deps.includes(fanNodeId) || (branchNodeIds.length > 0 && branchNodeIds.every((b) => deps.includes(b)))) set.add(n.id);
    }
  }
  if (set.size === 0) {
    for (const e of ir.edges ?? []) {
      if (!branchNodeIds.includes(e.from)) continue;
      const target = ir.nodes.find((n) => n.id === e.to);
      if (target?.kind === 'join') set.add(target.id);
    }
  }
  return [...set].sort();
}

function branchNodeIdsFromEdges(ir: WorkflowIR, fromId: string): string[] {
  const map = nodeMapOf(ir);
  return outgoingEdges(ir, fromId)
    .map((e) => e.to)
    .filter((id) => map.get(id)?.kind !== 'join');
}

function branchNodeIdsForFanOut(ir: WorkflowIR, node: WorkflowNode, _items: readonly unknown[]): string[] {
  const outs = branchNodeIdsFromEdges(ir, node.id);
  if (outs.length > 0) return [...new Set(outs)];
  if (node.kind === 'fan_out' && node.targetNodeId) return [node.targetNodeId];
  if (Array.isArray(node.next) && node.next.length > 0) {
    const map = nodeMapOf(ir);
    const nx = node.next.filter((id) => map.get(id)?.kind !== 'join');
    if (nx.length > 0) return nx;
  }
  return [];
}

function desiredOutcomesForRoute(ir: WorkflowIR, node: WorkflowNode, outcome: string): string[] {
  const edges = outgoingEdges(ir, node.id);
  const outs = edges.filter((e) => e.on === outcome).map((e) => e.to);
  if (outs.length > 0) return outs;
  const star = edges.filter((e) => e.on === '*').map((e) => e.to);
  if (star.length > 0) return star;
  if (node.next && node.next.length > 0) return [...node.next];
  const hasExplicitOutcomes = Array.isArray(node.outcomes) && node.outcomes.length > 0;
  if (!hasExplicitOutcomes && edges.length === 1) return [edges[0].to];
  if (node.kind === 'join' || node.kind === 'sleep' || node.kind === 'subgraph') {
    const nonLoop = edges.map((e) => e.to);
    if (nonLoop.length > 0) return nonLoop;
  }
  return [];
}

function findOnTimeoutTargets(ir: WorkflowIR, node: WorkflowNode): string[] {
  if (node.onTimeout) {
    const map = nodeMapOf(ir);
    if (map.has(node.onTimeout)) return [node.onTimeout];
    const byLabel = outgoingEdges(ir, node.id).filter((e) => e.on === node.onTimeout).map((e) => e.to);
    if (byLabel.length > 0) return byLabel;
  }
  return outgoingEdges(ir, node.id).filter((e) => e.on === 'timeout' || e.on === 'fail').map((e) => e.to);
}

export function computeQuorumNeeded(
  node: Extract<WorkflowNode, { kind: 'join' }> | undefined,
  strategy: string | undefined,
  total: number,
  quorumOverride?: number | undefined,
): number {
  if (total <= 0) return 0;
  const q = quorumOverride ?? node?.quorum;
  const effectiveStrategy = strategy ?? (q !== undefined ? 'quorum' : 'all');
  if (effectiveStrategy === 'all') return total;
  if (q === undefined) return total;
  if (q > 0 && q <= 1) return Math.min(total, Math.max(1, Math.ceil(q * total - 1e-9)));
  if (q > 1) return Math.min(total, Math.max(1, Math.floor(q)));
  return total;
}

export function computeResourceSlotLeases(state: WorkflowRunState): ResourceSlotLease[] {
  const map = nodeMapOf(state.ir);
  const groups = new Map<string, ResourceSlotLease>();
  const defaultLimit = state.ir.limits?.maxConcurrency ?? 1;
  for (const att of Object.values(state.attempts)) {
    if (att.status !== 'running') continue;
    const node = map.get(att.nodeId);
    const paceMs = node?.kind === 'fan_out' ? parsePaceMs(node.pace) : undefined;
    const conc = node?.kind === 'fan_out' ? node.concurrency : undefined;
    const limit = conc ?? defaultLimit;
    const key = node?.kind === 'fan_out' ? `fan_out:${node.id}` : `node:${att.nodeId}`;
    let g = groups.get(key);
    if (!g) {
      g = { resourceKey: key, nodeId: att.nodeId, limit, activeAttemptIds: [], availableSlots: limit, nextAvailableAt: state.updatedAt };
      if (paceMs !== undefined) g.paceMs = paceMs;
      groups.set(key, g);
    }
    g.activeAttemptIds.push(att.attemptId);
    g.availableSlots = Math.max(0, limit - g.activeAttemptIds.length);
    if (g.paceMs !== undefined) g.nextAvailableAt = Math.max(g.nextAvailableAt, state.updatedAt + g.paceMs);
  }
  return [...groups.values()].sort((a, b) => a.resourceKey.localeCompare(b.resourceKey));
}

class TransitionBuilder {
  state: WorkflowRunState;
  readonly effects: DirectorEffect[] = [];
  readonly timerOps: TimerOp[] = [];
  readonly nodeById: Map<string, WorkflowNode>;
  readonly ir: WorkflowIR;
  readonly now: number;

  constructor(base: WorkflowRunState, inputContext: Record<string, unknown> | undefined, now: number) {
    this.state = structuredClone(base);
    if (!Array.isArray(this.state.orphanResults)) this.state.orphanResults = [];
    if (inputContext) this.state.context = { ...this.state.context, ...inputContext };
    this.ir = this.state.ir;
    this.nodeById = nodeMapOf(this.ir);
    this.now = now;
  }

  private nextIds(nodeId: string): { attemptId: string; executionId: string } {
    const seq = this.state.nextSeq++;
    return { attemptId: `att_${nodeId}_${seq}`, executionId: `exec_${this.state.runId}_${seq}` };
  }

  private isAttemptActiveForNode(nodeId: string): boolean {
    for (const aid of this.state.activeAttemptIds) {
      const a = this.state.attempts[aid];
      if (a && (a.status === 'running' || a.status === 'cancel_requested') && a.nodeId === nodeId && !a.parentFanOutId) return true;
    }
    return false;
  }

  canActivateDownstream(): boolean {
    return this.state.status === 'running';
  }

  activateTargets(targetIds: readonly string[], fromNodeId?: string | undefined, visited: Set<string> = new Set()): void {
    const uniq = [...new Set(targetIds)].sort();
    for (const id of uniq) {
      const key = `${fromNodeId ?? ''}->${id}`;
      if (visited.has(key)) continue;
      visited.add(key);
      this.activateNode(id, fromNodeId, visited);
    }
  }

  activateNode(nodeId: string, fromNodeId?: string | undefined, visited: Set<string> = new Set()): void {
    const node = this.nodeById.get(nodeId);
    if (!node) return;
    if (!this.canActivateDownstream()) {
      if (this.state.status !== 'cancelled' && !this.state.deferredNodeIds.includes(nodeId)) this.state.deferredNodeIds.push(nodeId);
      return;
    }
    if (node.kind === 'join') {
      this.startJoinIfReady(node);
      return;
    }
    if (node.kind === 'fan_out') {
      this.startFanOut(node);
      return;
    }

    if (node.maxLoops !== undefined) {
      const visits = this.state.nodeVisits[nodeId] ?? 0;
      if (visits >= node.maxLoops) {
        this.routeMaxLoopsExceeded(node, fromNodeId, visited);
        return;
      }
    }
    if (this.isAttemptActiveForNode(nodeId)) return;

    const { attemptId, executionId } = this.nextIds(nodeId);
    const seq = (this.state.nodeAttemptSeq[nodeId] ?? 0) + 1;
    this.state.nodeAttemptSeq[nodeId] = seq;
    this.state.nodeVisits[nodeId] = (this.state.nodeVisits[nodeId] ?? 0) + 1;

    const att = this.registerAttempt(node, attemptId, executionId, seq);
    this.emitStartForNode(node, att);
  }

  private registerAttempt(
    node: WorkflowNode,
    attemptId: string,
    executionId: string,
    seq: number,
    branchCtx?: { parentFanOutId: string; branchId: string },
  ): NodeAttemptState {
    const declaredOutcomes = node.outcomes && node.outcomes.length > 0 ? [...node.outcomes] : [];
    const att: NodeAttemptState = {
      attemptId,
      runId: this.state.runId,
      nodeId: node.id,
      executionId,
      attempt: seq,
      generation: seq,
      kind: node.kind,
      status: 'running',
      declaredOutcomes,
      startedAt: this.now,
    };
    if (branchCtx) {
      att.parentFanOutId = branchCtx.parentFanOutId;
      att.branchId = branchCtx.branchId;
    }
    this.state.attempts[attemptId] = att;
    this.state.activeAttemptIds.push(attemptId);
    this.state.currentNodeId = node.id;
    return att;
  }

  private emitStartForNode(node: WorkflowNode, att: NodeAttemptState): void {
    const item = att.branchId && att.parentFanOutId ? this.state.fanOuts[att.parentFanOutId]?.branches[att.branchId]?.item : undefined;
    if (node.kind === 'agent_task') {
      const eff: DirectorEffect = {
        type: 'start_agent_step',
        runId: this.state.runId,
        nodeId: node.id,
        attemptId: att.attemptId,
        executionId: att.executionId,
        outcomes: defaultEffectOutcomes(node),
      };
      if (node.role !== undefined) eff.role = node.role;
      if (node.profileId !== undefined) eff.profileId = node.profileId;
      if (node.modelRole !== undefined) eff.modelRole = node.modelRole;
      if (node.prompt !== undefined) eff.prompt = node.prompt;
      if (node.outcomeSchema !== undefined) eff.outputSchema = node.outcomeSchema;
      if (item !== undefined) eff.input = item;
      if (att.parentFanOutId !== undefined) eff.parentFanOutId = att.parentFanOutId;
      if (att.branchId !== undefined) eff.branchId = att.branchId;
      this.effects.push(eff);
      return;
    }
    if (node.kind === 'job') {
      const eff: DirectorEffect = {
        type: 'start_job',
        runId: this.state.runId,
        nodeId: node.id,
        attemptId: att.attemptId,
        executionId: att.executionId,
      };
      if (node.jobKind !== undefined) eff.jobKind = node.jobKind;
      if (node.argv !== undefined) eff.argv = [...node.argv];
      if (node.commandRef !== undefined) eff.commandRef = node.commandRef;
      if (node.cwd !== undefined) eff.cwd = node.cwd;
      if (node.gateId !== undefined) eff.gateId = node.gateId;
      if (att.parentFanOutId !== undefined) eff.parentFanOutId = att.parentFanOutId;
      if (att.branchId !== undefined) eff.branchId = att.branchId;
      this.effects.push(eff);
      return;
    }
    if (node.kind === 'gate') {
      const gateId = node.gateId ?? att.attemptId;
      att.gateId = gateId;
      const eff: DirectorEffect = {
        type: 'open_gate',
        runId: this.state.runId,
        nodeId: node.id,
        attemptId: att.attemptId,
        gateId,
        choices: node.choices && node.choices.length > 0 ? [...node.choices] : ['approve', 'reject'],
      };
      eff.title = node.gateId ?? node.id;
      if (node.recommended !== undefined) eff.recommended = node.recommended;
      if (node.riskClass !== undefined) eff.riskClass = node.riskClass;
      if (node.expiresAt !== undefined) eff.expiresAt = node.expiresAt;
      if (node.timeoutMs !== undefined) eff.timeoutMs = node.timeoutMs;
      this.effects.push(eff);
      const fireAt = node.expiresAt ?? this.now + (node.timeoutMs ?? 3_600_000);
      this.addTimer(`tm_gate_${att.attemptId}`, node.id, 'gate_timeout', fireAt, { attemptId: att.attemptId, gateId });
      return;
    }
    if (node.kind === 'sleep') {
      const fireAt = node.wakeAt ?? this.now + (node.durationMs ?? 0);
      this.addTimer(`tm_sleep_${att.attemptId}`, node.id, 'sleep', fireAt, { attemptId: att.attemptId });
      return;
    }
    if (node.kind === 'wait_event') {
      const fireAt = this.now + (node.timeoutMs ?? 60_000);
      const payload: Record<string, unknown> = { attemptId: att.attemptId };
      if (node.eventType !== undefined) payload.eventType = node.eventType;
      this.addTimer(`tm_wait_${att.attemptId}`, node.id, 'wait_event_timeout', fireAt, payload);
      return;
    }
    if (node.kind === 'subgraph') {
      const eff: DirectorEffect = {
        type: 'start_job',
        runId: this.state.runId,
        nodeId: node.id,
        attemptId: att.attemptId,
        executionId: att.executionId,
        jobKind: 'subgraph',
        commandRef: node.workflowId ?? node.subgraphId ?? node.ref ?? node.id,
      };
      this.effects.push(eff);
    }
  }

  private addTimer(timerId: string, nodeId: string | undefined, kind: string, fireAt: number, payload: Record<string, unknown>): void {
    const input: { timerId: string; runId: string; nodeId?: string; kind: string; fireAt: number; payload: Record<string, unknown> } = {
      timerId,
      runId: this.state.runId,
      kind,
      fireAt,
      payload,
    };
    if (nodeId !== undefined) input.nodeId = nodeId;
    const res = scheduleTimerInMap(this.state.timers, input, this.now);
    this.state.timers = res.timers;
    this.timerOps.push(res.timerOp);
    const eff: DirectorEffect = { type: 'schedule_timer', runId: this.state.runId, timerId, kind, fireAt, delayMs: Math.max(0, fireAt - this.now) };
    if (nodeId !== undefined) eff.nodeId = nodeId;
    this.effects.push(eff);
  }

  private routeMaxLoopsExceeded(boundedNode: WorkflowNode, fromNodeId: string | undefined, visited: Set<string>): void {
    const exitLabel = boundedNode.onMaxLoopsExceeded;
    const targets: string[] = [];
    if (exitLabel) {
      if (this.nodeById.has(exitLabel)) targets.push(exitLabel);
      targets.push(...outgoingEdges(this.ir, boundedNode.id).filter((e) => e.on === exitLabel).map((e) => e.to));
      if (fromNodeId && fromNodeId !== boundedNode.id) {
        targets.push(...outgoingEdges(this.ir, fromNodeId).filter((e) => e.on === exitLabel).map((e) => e.to));
      }
    }
    const uniq = [...new Set(targets)];
    if (uniq.length === 0) {
      this.state.status = 'failed';
      this.state.lastOutcome = 'max_loops_exceeded';
      this.state.terminalAt = this.now;
      return;
    }
    this.activateTargets(uniq, boundedNode.id, visited);
  }

  private startFanOut(node: Extract<WorkflowNode, { kind: 'fan_out' }>): void {
    const existing = this.state.fanOuts[node.id];
    if (existing && !existing.joined) return;

    const rawItems = Array.isArray(node.items)
      ? node.items
      : node.itemsFrom && Array.isArray(this.state.context[node.itemsFrom])
        ? (this.state.context[node.itemsFrom] as unknown[])
        : [];
    const maxItems = node.maxItems ?? Math.max(1, rawItems.length || 1);
    const items = rawItems.slice(0, maxItems);

    const edgeBranchIds = branchNodeIdsFromEdges(this.ir, node.id);
    const templateNodeIds = branchNodeIdsForFanOut(this.ir, node, items);
    const joinNodeIds = joinNodeIdsForFanOut(this.ir, node.id, templateNodeIds);
    const useItemTemplate = edgeBranchIds.length <= 1 && (Array.isArray(node.items) || Boolean(node.itemsFrom));

    const branchMap: Record<string, FanOutBranchState> = {};
    const pendingBranchIds: string[] = [];

    if (useItemTemplate) {
      const templateNodeId = node.targetNodeId ?? templateNodeIds[0];
      for (let i = 0; i < items.length; i++) {
        const branchId = `${node.id}#b${i}`;
        const label = templateNodeId ?? `${node.id}__item`;
        const br: FanOutBranchState = { branchId, nodeId: label, status: 'pending' };
        if (items[i] !== undefined) br.item = items[i];
        branchMap[branchId] = br;
        pendingBranchIds.push(branchId);
      }
    } else {
      for (const bid of templateNodeIds) {
        branchMap[bid] = { branchId: bid, nodeId: bid, status: 'pending' };
        pendingBranchIds.push(bid);
      }
    }

    const group: FanOutGroupState = {
      fanOutId: node.id,
      fanOutNodeId: node.id,
      joinNodeIds,
      branches: branchMap,
      total: Object.keys(branchMap).length,
      completedBranchIds: [],
      pendingBranchIds,
      joined: false,
      cancelEvidence: [],
    };
    if (node.concurrency !== undefined) group.concurrencyLimit = node.concurrency;
    const paceMs = parsePaceMs(node.pace);
    if (paceMs !== undefined) group.paceMs = paceMs;
    this.state.fanOuts[node.id] = group;
    this.state.completedNodes[node.id] = { outcome: 'fan_out_spawned', completedAt: this.now };

    const eff: DirectorEffect = {
      type: 'spawn_fan_out',
      runId: this.state.runId,
      fanOutNodeId: node.id,
      fanOutId: node.id,
      items: useItemTemplate ? [...items] : Object.keys(branchMap),
      maxItems,
      branchIds: Object.keys(branchMap),
      joinNodeIds,
    };
    if (node.concurrency !== undefined) eff.concurrency = node.concurrency;
    this.effects.push(eff);

    this.promotePendingBranches(group);
    if (group.total === 0 && !group.joined) {
      group.joined = true;
      this.completeFanOutJoin(group);
    }
  }

  promotePendingBranches(group: FanOutGroupState): void {
    if (group.joined) return;
    if (group.nextDispatchAt !== undefined && this.now < group.nextDispatchAt && group.pendingBranchIds.length > 0) {
      const tid = `tm_pace_${group.fanOutId}`;
      if (!this.state.timers[tid] || this.state.timers[tid].status !== 'pending') {
        this.addTimer(tid, undefined, 'pace_dispatch', group.nextDispatchAt, { fanOutId: group.fanOutId });
      }
      return;
    }
    const limit = group.concurrencyLimit ?? Number.POSITIVE_INFINITY;
    const runningCount = () => Object.values(group.branches).filter((b) => b.status === 'running').length;
    while (group.pendingBranchIds.length > 0 && runningCount() < limit) {
      const bid = group.pendingBranchIds.shift();
      if (!bid) break;
      const br = group.branches[bid];
      if (!br || br.status !== 'pending') continue;
      br.status = 'running';
      this.activateBranchAttempt(group, br);
      if (group.paceMs !== undefined && group.pendingBranchIds.length > 0) {
        group.nextDispatchAt = this.now + group.paceMs;
        break;
      }
    }
    if (group.paceMs !== undefined && group.pendingBranchIds.length === 0) delete group.nextDispatchAt;
  }

  private activateBranchAttempt(group: FanOutGroupState, br: FanOutBranchState): void {
    const branchNode = this.nodeById.get(br.nodeId);
    const { attemptId, executionId } = this.nextIds(br.branchId.replace(/[^A-Za-z0-9_]/g, '_'));
    const seq = (this.state.nodeAttemptSeq[br.nodeId] ?? 0) + 1;
    this.state.nodeAttemptSeq[br.nodeId] = seq;
    this.state.nodeVisits[br.nodeId] = (this.state.nodeVisits[br.nodeId] ?? 0) + 1;
    br.attemptId = attemptId;

    if (branchNode && branchNode.kind !== 'fan_out' && branchNode.kind !== 'join') {
      const att = this.registerAttempt(branchNode, attemptId, executionId, seq, { parentFanOutId: group.fanOutId, branchId: br.branchId });
      this.emitStartForNode(branchNode, att);
      return;
    }

    const att: NodeAttemptState = {
      attemptId,
      runId: this.state.runId,
      nodeId: br.nodeId,
      branchId: br.branchId,
      parentFanOutId: group.fanOutId,
      executionId,
      attempt: seq,
      generation: seq,
      kind: 'agent_task',
      status: 'running',
      declaredOutcomes: ['pass', 'fail'],
      startedAt: this.now,
    };
    this.state.attempts[attemptId] = att;
    this.state.activeAttemptIds.push(attemptId);
    this.effects.push({
      type: 'start_agent_step',
      runId: this.state.runId,
      nodeId: br.nodeId,
      attemptId,
      executionId,
      outcomes: ['pass', 'fail'],
      prompt: 'Execute fan-out branch item',
      input: br.item,
      parentFanOutId: group.fanOutId,
      branchId: br.branchId,
    });
  }

  private startJoinIfReady(joinNode: Extract<WorkflowNode, { kind: 'join' }>): void {
    if (this.state.completedNodes[joinNode.id]) return;
    const fanId = joinNode.fanOutId;
    if (fanId && this.state.fanOuts[fanId]) {
      this.checkFanOutGroup(this.state.fanOuts[fanId], joinNode);
      return;
    }
    const ups = joinNode.upstreamIds ?? joinNode.dependsOn ?? [];
    if (ups.length > 0 && ups.every((u) => this.state.completedNodes[u] !== undefined || this.state.fanOuts[u]?.joined)) {
      this.completeStandaloneJoin(joinNode);
    }
  }

  private checkFanOutGroup(group: FanOutGroupState, joinNode?: WorkflowNode | undefined): void {
    if (group.joined) return;
    const effectiveJoin = joinNode ?? (group.joinNodeIds.length > 0 ? this.nodeById.get(group.joinNodeIds[0]) : undefined);
    const joinKindNode = effectiveJoin?.kind === 'join' ? effectiveJoin : undefined;
    const fanNodeRaw = this.nodeById.get(group.fanOutNodeId) as unknown as Record<string, unknown> | undefined;
    const fanQuorum = typeof fanNodeRaw?.quorum === 'number' ? (fanNodeRaw.quorum as number) : undefined;
    const strategy = joinKindNode?.strategy ?? (joinKindNode?.quorum !== undefined || fanQuorum !== undefined ? 'quorum' : 'all');
    const quorumVal = joinKindNode?.quorum ?? fanQuorum;
    const needed = computeQuorumNeeded(joinKindNode, strategy, group.total, quorumVal);

    if (group.completedBranchIds.length >= needed || group.total === 0) {
      group.joined = true;
      this.completeFanOutJoin(group, effectiveJoin, needed);
    }
  }

  private completeFanOutJoin(group: FanOutGroupState, joinNode?: WorkflowNode | undefined, needed?: number): void {
    void needed;
    group.pendingBranchIds = [];
    for (const [bid, b] of Object.entries(group.branches)) {
      if (group.completedBranchIds.includes(bid)) continue;
      if (b.status === 'cancelled' || b.status === 'completed') continue;
      b.status = 'cancelled';
      if (b.attemptId && this.state.attempts[b.attemptId]) {
        this.state.attempts[b.attemptId].status = 'cancel_requested';
        this.state.attempts[b.attemptId].endedAt = this.now;
        this.state.activeAttemptIds = this.state.activeAttemptIds.filter((id) => id !== b.attemptId);
      }
      const ce: { branchId: string; attemptId?: string | undefined; reason: string; at: number } = {
        branchId: bid,
        reason: 'quorum_reached_cancel_remaining',
        at: this.now,
      };
      if (b.attemptId !== undefined) ce.attemptId = b.attemptId;
      group.cancelEvidence.push(ce);
      const eff: DirectorEffect = {
        type: 'cancel_branch',
        runId: this.state.runId,
        branchId: bid,
        fanOutId: group.fanOutId,
        nodeId: b.nodeId,
        reason: 'quorum_reached',
      };
      if (b.attemptId !== undefined) eff.attemptId = b.attemptId;
      this.effects.push(eff);
    }

    if (joinNode && joinNode.kind === 'join') {
      this.completeStandaloneJoin(joinNode, group.fanOutId);
    } else {
      const fanNode = this.nodeById.get(group.fanOutNodeId);
      if (fanNode) {
        const targets = desiredOutcomesForRoute(this.ir, fanNode, 'joined').filter(
          (id) => !Object.values(group.branches).some((b) => b.nodeId === id),
        );
        this.activateTargets(targets, fanNode.id);
      }
      this.triggerReadyDependents();
      this.checkRunTerminal();
    }
  }

  private completeStandaloneJoin(joinNode: WorkflowNode, fanOutId?: string): void {
    if (this.state.completedNodes[joinNode.id]?.outcome === 'joined') return;
    this.state.completedNodes[joinNode.id] = { outcome: 'joined', completedAt: this.now };
    this.state.currentNodeId = joinNode.id;
    const group = fanOutId ? this.state.fanOuts[fanOutId] : undefined;
    this.effects.push({
      type: 'join_completed',
      runId: this.state.runId,
      fanOutId: fanOutId ?? (joinNode.kind === 'join' ? (joinNode.fanOutId ?? joinNode.id) : joinNode.id),
      joinNodeId: joinNode.id,
      completedCount: group ? group.completedBranchIds.length : (joinNode.kind === 'join' ? (joinNode.upstreamIds?.length ?? 0) : 0),
      total: group ? group.total : (joinNode.kind === 'join' ? (joinNode.upstreamIds?.length ?? 0) : 0),
    });

    const downstream = desiredOutcomesForRoute(this.ir, joinNode, 'joined');
    this.activateTargets(downstream, joinNode.id);
    this.triggerReadyDependents();
    this.checkRunTerminal();
  }

  triggerReadyDependents(): void {
    if (!this.canActivateDownstream()) return;
    const branchTargets = new Set<string>();
    for (const g of Object.values(this.state.fanOuts)) {
      for (const b of Object.values(g.branches)) branchTargets.add(b.nodeId);
    }
    for (const n of this.ir.nodes) {
      if (!n.dependsOn || n.dependsOn.length === 0) continue;
      if (n.kind === 'join' || n.kind === 'fan_out') continue;
      if (branchTargets.has(n.id) && !this.state.fanOuts[n.id]) {
        // Branch template nodes are driven by their fan-out group / join, not bare dependsOn.
        const isFanUpstream = n.dependsOn.some((d) => this.ir.nodes.some((f) => f.kind === 'fan_out' && f.id === d));
        if (isFanUpstream) continue;
      }
      if (this.state.completedNodes[n.id]) continue;
      if (this.isAttemptActiveForNode(n.id)) continue;
      if (n.dependsOn.every((d) => this.state.completedNodes[d] !== undefined || this.state.fanOuts[d]?.joined)) {
        this.activateNode(n.id);
      }
    }
  }

  checkRunTerminal(): void {
    if (this.state.status !== 'running') return;
    this.state.activeAttemptIds = this.state.activeAttemptIds.filter((aid) => this.state.attempts[aid]?.status === 'running');
    const hasOpenGroup = Object.values(this.state.fanOuts).some(
      (g) => !g.joined && Object.values(g.branches).some((b) => b.status === 'running' || b.status === 'pending'),
    );
    if (this.state.activeAttemptIds.length === 0 && !hasOpenGroup && this.state.deferredNodeIds.length === 0) {
      const hasPendingTimer = Object.values(this.state.timers).some((t) => t.status === 'pending');
      if (!hasPendingTimer) {
        const last = this.state.lastOutcome ?? 'pass';
        this.state.status = /fail|error|reject|timeout/.test(last.toLowerCase()) ? 'failed' : 'succeeded';
        this.state.terminalAt = this.now;
      }
    }
  }

  finishPassiveAttempt(att: NodeAttemptState, outcome: string): void {
    if (att.status !== 'running') return;
    att.status = 'completed';
    att.outcome = outcome;
    att.endedAt = this.now;
    this.state.activeAttemptIds = this.state.activeAttemptIds.filter((id) => id !== att.attemptId);
    this.state.completedNodes[att.nodeId] = { outcome, completedAt: this.now };
    this.state.lastOutcome = outcome;
    const canceled = cancelTimersForNode(this.state.timers, this.state.runId, att.nodeId);
    this.state.timers = canceled.timers;
    this.timerOps.push(...canceled.ops);
  }

  handleGateExpired(att: NodeAttemptState): void {
    const node = this.nodeById.get(att.nodeId);
    const outcome = node?.onTimeout ?? 'timeout';
    const timeoutTargets = node ? findOnTimeoutTargets(this.ir, node) : [];
    this.finishPassiveAttempt(att, outcome);
    if (timeoutTargets.length > 0) this.activateTargets(timeoutTargets, att.nodeId);
    else {
      this.state.status = 'failed';
      this.state.lastOutcome = 'gate_timeout';
      this.state.terminalAt = this.now;
    }
    this.triggerReadyDependents();
    this.checkRunTerminal();
  }

  completeAttempt(cmd: { attemptId: string; outcome: string; output?: unknown; treatAsFailure?: boolean | undefined; executionId?: string | undefined; generation?: number | undefined }): void {
    const att = this.state.attempts[cmd.attemptId];
    if (!att) {
      this.state.orphanResults.push({ attemptId: cmd.attemptId, outcome: cmd.outcome, reason: 'unknown_attempt', at: this.now });
      return;
    }
    if (cmd.executionId !== undefined && att.executionId !== cmd.executionId) {
      this.state.orphanResults.push({ attemptId: cmd.attemptId, executionId: cmd.executionId, outcome: cmd.outcome, reason: 'stale_execution_id', at: this.now });
      return;
    }
    if (cmd.generation !== undefined && att.generation !== cmd.generation) {
      this.state.orphanResults.push({ attemptId: cmd.attemptId, executionId: cmd.executionId, outcome: cmd.outcome, reason: 'stale_generation', at: this.now });
      return;
    }
    if (att.status !== 'running') {
      this.state.orphanResults.push({ attemptId: cmd.attemptId, outcome: cmd.outcome, reason: `attempt_already_${att.status}`, at: this.now });
      return;
    }

    if (att.declaredOutcomes.length > 0 && !att.declaredOutcomes.includes(cmd.outcome)) {
      throw new InvalidOutcomeError(att.attemptId, cmd.outcome, att.declaredOutcomes);
    }

    att.status = cmd.treatAsFailure ? 'failed' : 'completed';
    att.outcome = cmd.outcome;
    if (cmd.output !== undefined) att.output = cmd.output;
    att.endedAt = this.now;
    this.state.activeAttemptIds = this.state.activeAttemptIds.filter((id) => id !== att.attemptId);
    this.state.lastOutcome = cmd.outcome;

    const canceled = cancelTimersForNode(this.state.timers, this.state.runId, att.nodeId);
    this.state.timers = canceled.timers;
    this.timerOps.push(...canceled.ops);

    if (att.parentFanOutId && this.state.fanOuts[att.parentFanOutId]) {
      const group = this.state.fanOuts[att.parentFanOutId];
      const bid = att.branchId ?? Object.keys(group.branches).find((k) => group.branches[k].attemptId === att.attemptId);
      if (bid && group.branches[bid]) {
        const br = group.branches[bid];
        br.status = 'completed';
        br.outcome = cmd.outcome;
        if (cmd.output !== undefined) br.output = cmd.output;
        if (!group.completedBranchIds.includes(bid)) group.completedBranchIds.push(bid);
      }
      this.promotePendingBranches(group);
      this.checkFanOutGroup(group);
      this.checkRunTerminal();
      return;
    }

    this.state.completedNodes[att.nodeId] = { outcome: cmd.outcome, completedAt: this.now };
    if (cmd.output !== undefined) this.state.completedNodes[att.nodeId].output = cmd.output;
    this.state.currentNodeId = att.nodeId;

    const node = this.nodeById.get(att.nodeId);
    const targets = node ? desiredOutcomesForRoute(this.ir, node, cmd.outcome) : [];
    if (targets.length > 0) this.activateTargets(targets, att.nodeId);
    this.triggerReadyDependents();
    this.checkRunTerminal();
  }
}

export function completeNodeAttempt(runState: WorkflowRunState, cmd: CompleteNodeAttemptCommand, nowOverride?: number): TransitionResult;
export function completeNodeAttempt(cmd: CompleteNodeAttemptCommand & { runState?: WorkflowRunState | undefined; state?: WorkflowRunState | undefined }): TransitionResult;
export function completeNodeAttempt(
  first: WorkflowRunState | (CompleteNodeAttemptCommand & { runState?: WorkflowRunState | undefined; state?: WorkflowRunState | undefined }),
  second?: CompleteNodeAttemptCommand,
  nowOverride?: number,
): TransitionResult {
  let runState: WorkflowRunState | undefined;
  let cmd: CompleteNodeAttemptCommand;
  let now = nowOverride;
  if (second !== undefined) {
    runState = first as WorkflowRunState;
    cmd = second;
  } else {
    const single = first as CompleteNodeAttemptCommand & { runState?: WorkflowRunState | undefined; state?: WorkflowRunState | undefined };
    runState = single.runState ?? single.state;
    cmd = single;
  }
  if (!runState) throw new Error('completeNodeAttempt requires runState (first argument or runState property)');
  if (cmd.now !== undefined) now = cmd.now;
  const effectiveNow = now ?? runState.updatedAt;
  const b = new TransitionBuilder(runState, undefined, effectiveNow);
  const cmdExec: { attemptId: string; outcome: string; output?: unknown; executionId?: string | undefined; generation?: number | undefined } = {
    attemptId: cmd.attemptId,
    outcome: cmd.outcome,
  };
  if (cmd.output !== undefined) cmdExec.output = cmd.output;
  if (cmd.executionId !== undefined) cmdExec.executionId = cmd.executionId;
  if (cmd.generation !== undefined) cmdExec.generation = cmd.generation;
  b.completeAttempt(cmdExec);
  b.state.updatedAt = effectiveNow;
  return { nextState: b.state, effects: b.effects, timers: b.timerOps };
}

export function decideTransition(runState: WorkflowRunState, input: DirectorInput, now: number): TransitionResult {
  const b = new TransitionBuilder(runState, input.context, now);
  const s = b.state;

  if (input.type !== 'start' && (s.status === 'cancelled' || s.status === 'succeeded' || s.status === 'failed')) {
    return { nextState: s, effects: [], timers: [] };
  }

  switch (input.type) {
    case 'start': {
      if (s.status !== 'pending') return { nextState: s, effects: [], timers: [] };
      s.status = 'running';
      const entry = s.entryNodeId ?? s.ir.entryNodeId ?? s.ir.nodes[0]?.id;
      if (!entry) {
        s.status = 'succeeded';
        s.terminalAt = now;
        break;
      }
      b.activateNode(entry);
      b.triggerReadyDependents();
      break;
    }

    case 'step_completed':
    case 'step_failed': {
      const att = findAttempt(s, input);
      if (!att) break;
      const outcome = input.outcome ?? (input.type === 'step_failed' ? 'fail' : 'pass');
      const sc: { attemptId: string; outcome: string; treatAsFailure: boolean; output?: unknown; executionId?: string | undefined; generation?: number | undefined } = {
        attemptId: att.attemptId,
        outcome,
        treatAsFailure: input.type === 'step_failed',
      };
      if (input.output !== undefined) sc.output = input.output;
      if (input.executionId !== undefined) sc.executionId = input.executionId;
      if (input.generation !== undefined) sc.generation = input.generation;
      b.completeAttempt(sc);
      break;
    }

    case 'gate_resolved': {
      const att = findAttempt(s, input, true);
      if (!att) break;
      const outcome = input.choice ?? input.outcome ?? 'approve';
      const gateCmd: { attemptId: string; outcome: string; output?: unknown; generation?: number } = { attemptId: att.attemptId, outcome };
      if (input.output !== undefined) gateCmd.output = input.output;
      if (input.generation !== undefined) gateCmd.generation = input.generation;
      b.completeAttempt(gateCmd);
      break;
    }

    case 'gate_expired': {
      const att = findAttempt(s, input, true);
      if (att) b.handleGateExpired(att);
      break;
    }

    case 'timer_fired': {
      const tid = input.timerId;
      if (!tid) break;
      const t = s.timers[tid];
      if (!t || t.status !== 'pending') break;
      s.timers = markTimerFired(s.timers, tid);
      s.requeuedTimerIds = s.requeuedTimerIds.filter((id) => id !== tid);
      if (t.kind === 'pace_dispatch') {
        const fanId = (t.payload as { fanOutId?: string } | undefined)?.fanOutId;
        const group = fanId ? s.fanOuts[fanId] : undefined;
        if (group && s.status === 'running') {
          if (group.nextDispatchAt !== undefined && group.nextDispatchAt > now) group.nextDispatchAt = now;
          b.promotePendingBranches(group);
          b.checkRunTerminal();
        }
        break;
      }
      const att = input.attemptId ? s.attempts[input.attemptId] : findRunningAttemptByNodeOrTimer(s, t.nodeId, t.payload);
      if (!att || att.status !== 'running') break;
      if (t.kind === 'gate_timeout') {
        b.handleGateExpired(att);
      } else if (t.kind === 'wait_event_timeout') {
        b.finishPassiveAttempt(att, 'timeout');
        const node = b.nodeById.get(att.nodeId);
        const targets = node ? findOnTimeoutTargets(s.ir, node) : [];
        if (targets.length > 0) b.activateTargets(targets, att.nodeId);
        else {
          s.status = 'failed';
          s.lastOutcome = 'timeout';
          s.terminalAt = now;
        }
        b.triggerReadyDependents();
        b.checkRunTerminal();
      } else {
        b.finishPassiveAttempt(att, input.outcome ?? 'pass');
        const node = b.nodeById.get(att.nodeId);
        if (node && s.status === 'running') {
          const targets = desiredOutcomesForRoute(s.ir, node, input.outcome ?? 'pass');
          if (targets.length > 0) b.activateTargets(targets, node.id);
        }
        b.triggerReadyDependents();
        b.checkRunTerminal();
      }
      break;
    }

    case 'event_received': {
      if (s.status !== 'running') break;
      for (const aid of s.activeAttemptIds.slice()) {
        const att = s.attempts[aid];
        if (!att || att.status !== 'running' || att.kind !== 'wait_event') continue;
        const rawNode = b.nodeById.get(att.nodeId);
        if (!rawNode || rawNode.kind !== 'wait_event') continue;
        if (rawNode.eventType && input.eventType && rawNode.eventType !== input.eventType) continue;
        if (rawNode.correlationKey && input.correlationKey && rawNode.correlationKey !== input.correlationKey) continue;
        const outcome = input.outcome ?? 'event_received';
        b.finishPassiveAttempt(att, outcome);
        const rec: { outcome: string; output?: unknown; completedAt: number } = { outcome, completedAt: now };
        if (input.output !== undefined) rec.output = input.output;
        s.completedNodes[att.nodeId] = rec;
        const targets = desiredOutcomesForRoute(s.ir, rawNode, outcome);
        if (targets.length > 0) b.activateTargets(targets, rawNode.id);
        b.triggerReadyDependents();
      }
      b.checkRunTerminal();
      break;
    }

    case 'pause': {
      if (s.status === 'running') s.status = 'paused';
      break;
    }

    case 'resume': {
      if (s.status === 'paused') {
        s.status = 'running';
        const deferred = [...s.deferredNodeIds];
        s.deferredNodeIds = [];
        b.activateTargets(deferred);
        b.triggerReadyDependents();
        b.checkRunTerminal();
      }
      break;
    }

    case 'cancel': {
      if (s.status === 'cancelled') break;
      s.status = 'cancelled';
      s.deferredNodeIds = [];
      for (const aid of s.activeAttemptIds.slice()) {
        const att = s.attempts[aid];
        if (att && (att.status === 'running' || att.status === 'cancel_requested')) {
          att.status = 'cancelled';
          att.endedAt = now;
          b.effects.push({ type: 'cancel_attempt', runId: s.runId, attemptId: att.attemptId, nodeId: att.nodeId, reason: input.reason ?? 'run_cancelled' });
        }
      }
      s.activeAttemptIds = [];
      for (const g of Object.values(s.fanOuts)) {
        for (const br of Object.values(g.branches)) {
          if (br.status === 'pending' || br.status === 'running') br.status = 'cancelled';
        }
        g.pendingBranchIds = [];
      }
      for (const t of Object.values(s.timers)) {
        if (t.status === 'pending') {
          s.timers[t.timerId] = { ...t, status: 'cancelled' };
          b.timerOps.push({ op: 'cancel', timerId: t.timerId, runId: s.runId });
        }
      }
      s.terminalAt = now;
      break;
    }

    default:
      break;
  }

  s.updatedAt = now;
  s.activeAttemptIds = s.activeAttemptIds.filter((aid) => s.attempts[aid]?.status === 'running');
  return { nextState: s, effects: b.effects, timers: b.timerOps };
}

function findAttempt(s: WorkflowRunState, input: DirectorInput, isGate = false): NodeAttemptState | undefined {
  if (input.attemptId && s.attempts[input.attemptId]) return s.attempts[input.attemptId];
  if (input.executionId) {
    const byExec = Object.values(s.attempts).find((a) => a.executionId === input.executionId);
    if (byExec) return byExec;
  }
  if (input.gateId && isGate) {
    for (const aid of s.activeAttemptIds) {
      const a = s.attempts[aid];
      if (a && a.kind === 'gate' && (a.gateId === input.gateId || a.nodeId === input.gateId || (input.nodeId !== undefined && a.nodeId === input.nodeId))) return a;
    }
  }
  if (input.nodeId) {
    for (const aid of s.activeAttemptIds) {
      const a = s.attempts[aid];
      if (a && a.nodeId === input.nodeId) return a;
    }
  }
  return undefined;
}

function findRunningAttemptByNodeOrTimer(s: WorkflowRunState, nodeId: string | undefined, payload: unknown): NodeAttemptState | undefined {
  if (payload && typeof payload === 'object' && 'attemptId' in payload) {
    const pid = String((payload as { attemptId?: unknown }).attemptId);
    if (s.attempts[pid]) return s.attempts[pid];
  }
  if (!nodeId) return undefined;
  for (const aid of s.activeAttemptIds) {
    const a = s.attempts[aid];
    if (a && a.nodeId === nodeId && a.status === 'running') return a;
  }
  return undefined;
}

export function createWorkflowRun(runId: string, ir: WorkflowIR, now = 0, context?: Record<string, unknown>): TransitionResult {
  const init = createInitialRunState(runId, ir, { entryNodeId: ir.entryNodeId, context, createdAt: now });
  return decideTransition(init, { type: 'start', runId }, now);
}

export function recoverRunState(runState: WorkflowRunState, now: number): { nextState: WorkflowRunState; effects: DirectorEffect[]; timers: TimerOp[] } {
  const next = structuredClone(runState);
  const effects: DirectorEffect[] = [];
  const timers: TimerOp[] = [];

  for (const att of Object.values(next.attempts)) {
    if (att.status === 'running') {
      effects.push({ type: 'reconcile_attempt', runId: next.runId, attemptId: att.attemptId, executionId: att.executionId, nodeId: att.nodeId });
    }
  }

  for (const t of Object.values(next.timers)) {
    if (t.status !== 'pending') continue;
    if (t.fireAt <= now) {
      if (!next.requeuedTimerIds.includes(t.timerId)) next.requeuedTimerIds.push(t.timerId);
      effects.push({ type: 'requeue_timer', runId: next.runId, timerId: t.timerId, fireAt: t.fireAt });
    } else {
      const op: TimerOp = {
        op: 'schedule',
        timerId: t.timerId,
        runId: next.runId,
        kind: t.kind,
        fireAt: t.fireAt,
        delayMs: t.fireAt - now,
      };
      if (t.nodeId !== undefined) op.nodeId = t.nodeId;
      timers.push(op);
    }
  }
  next.requeuedTimerIds.sort();
  next.updatedAt = now;
  return { nextState: next, effects, timers };
}

export class WorkflowDirector {
  static decideTransition(runState: WorkflowRunState, input: DirectorInput, now: number): TransitionResult {
    return decideTransition(runState, input, now);
  }

  static createRun(runId: string, ir: WorkflowIR, now = 0, context?: Record<string, unknown>): TransitionResult {
    return createWorkflowRun(runId, ir, now, context);
  }

  decideTransition(runState: WorkflowRunState, input: DirectorInput, now: number): TransitionResult {
    return decideTransition(runState, input, now);
  }

  completeNodeAttempt(runState: WorkflowRunState, cmd: CompleteNodeAttemptCommand, now?: number): TransitionResult {
    return completeNodeAttempt(runState, cmd, now);
  }

  recover(runState: WorkflowRunState, now: number): { nextState: WorkflowRunState; effects: DirectorEffect[]; timers: TimerOp[] } {
    return recoverRunState(runState, now);
  }
}
