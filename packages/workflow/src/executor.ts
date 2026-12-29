import type {
  AgentInspectResult,
  AgentStepRunnerPort,
  JobInspectResult,
  JobStepRunnerPort,
  JobStepStartRequest,
  GatePort,
  OpenGateResult,
  WorkflowPorts,
  OutcomeReportEvent,
  ExecutorStartOptions,
} from './ports.js';
import type { WorkflowIR, WorkflowNode } from './ir.js';
import type { DirectorEffect, DirectorInput, TransitionResult, TimerOp, WorkflowRunState, NodeAttemptState } from './director.js';
import {
  createInitialRunState,
  decideTransition,
  recoverRunState,
} from './director.js';
import {
  OUTCOME_REPORT_TOOL,
  OutcomeRetryTracker,
  fallbackFailureOutcome,
} from './outcome-retry.js';
import { AttemptReconciler } from './attempt-reconciler.js';
import type { AttemptReconciliationPlan, AnyInspection } from './attempt-reconciler.js';

type JobPortTag = 'job' | 'mobile' | 'workspace';

interface InflightEntry {
  attemptId: string;
  nodeId: string;
  attemptKind: string;
  jobKind?: string | undefined;
  commandRef?: string | undefined;
  portTag: 'agent' | JobPortTag | 'gate' | 'other';
  externalExecutionId: string;
  generation: number;
  slotKey?: string | undefined;
  releaseSlot?: (() => void) | undefined;
  slotReleased: boolean;
  settled: boolean;
  waitAttached: boolean;
}

export interface OrphanRecord {
  attemptId?: string | undefined;
  executionId?: string | undefined;
  generation?: number | undefined;
  outcome?: string | undefined;
  reason: string;
  at: number;
}

export interface RejectedOutcomeRecord {
  attemptId: string;
  outcome: string;
  at: number;
  retriesUsed: number;
  action: string;
}

export interface OutcomeHandleResult {
  accepted: boolean;
  reason?: string;
  retryRequested?: boolean;
}

export interface WorkflowExecutorOptions {
  nodeConcurrency?: Record<string, number> | undefined;
  maxNodeConcurrency?: number | undefined;
  allowImplicitOutcome?: boolean | Record<string, boolean> | undefined;
  maxOutcomeFollowUps?: number | undefined;
  maxInvalidOutcomeRetries?: number | undefined;
  clock?: (() => number) | undefined;
  autoFireTimers?: boolean | undefined;
  autoAdvanceTimersOnIdle?: boolean | undefined;
}

export interface WaitForIdleOptions {
  timeoutMs?: number | undefined;
  pollIntervalMs?: number | undefined;
  autoAdvanceTimers?: boolean | undefined;
}

export class Semaphore {
  readonly limit: number;
  private activeCount = 0;

  constructor(limit: number) {
    this.limit = Math.max(1, Math.floor(limit));
  }

  get active(): number {
    return this.activeCount;
  }

  tryAcquire(): (() => void) | null {
    if (this.activeCount >= this.limit) return null;
    this.activeCount += 1;
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this.activeCount = Math.max(0, this.activeCount - 1);
    };
  }
}

interface DeferredStartItem {
  slotKey: string;
  limit: number;
  eff: Extract<DirectorEffect, { type: 'start_agent_step' }> | Extract<DirectorEffect, { type: 'start_job' }>;
}

function realSleep(ms: number): Promise<void> {
  return new Promise((resolve) => {
    const h = setTimeout(resolve, ms);
    if (typeof h.unref === 'function') h.unref();
  });
}

function isSuccessStatus(s: string | undefined): boolean {
  return s === 'succeeded' || s === 'completed' || s === 'pass';
}

function isFailureStatus(s: string | undefined): boolean {
  return s === 'failed' || s === 'timed_out' || s === 'spawn_error' || s === 'orphaned' || s === 'fail' || s === 'cancelled';
}

function isImmediateTerminalStatus(s: string | undefined): boolean {
  return isSuccessStatus(s) || isFailureStatus(s) || s === 'settled' || s === 'idle';
}

function successOutcomeFor(declared: readonly string[]): string {
  if (declared.length === 0) return 'pass';
  if (declared.includes('pass')) return 'pass';
  if (declared.includes('approve')) return 'approve';
  if (declared.includes('approved')) return 'approved';
  return declared[0];
}

export function buildControlledBrief(eff: Extract<DirectorEffect, { type: 'start_agent_step' }>, state: WorkflowRunState): string {
  const lines: string[] = [];
  if (eff.role) lines.push(`Role: ${eff.role}`);
  if (eff.prompt) lines.push(eff.prompt);
  if (eff.parentFanOutId && eff.branchId && eff.input !== undefined) {
    lines.push(`Branch item: ${JSON.stringify(eff.input)}`);
  }
  const task = state.taskId ? `Task: ${state.taskId}` : '';
  if (task) lines.push(task);
  lines.push(`Declared outcomes: [${eff.outcomes.join(', ')}].`);
  lines.push(`When finished, call ${OUTCOME_REPORT_TOOL} with {"outcome": one of declared outcomes, "output": object}. Reporting undeclared outcomes is rejected.`);
  const brief = lines.join('\n');
  return brief.length > 12_000 ? `${brief.slice(0, 11_500)}\n...[brief truncated]...\n${brief.slice(-400)}` : brief;
}

export class WorkflowExecutor {
  readonly ports: WorkflowPorts;
  readonly opts: WorkflowExecutorOptions;
  readonly orphanRecords: OrphanRecord[] = [];
  readonly rejectedOutcomes: RejectedOutcomeRecord[] = [];
  readonly retryTracker: OutcomeRetryTracker;

  private _state: WorkflowRunState | null = null;
  private chain: Promise<unknown> = Promise.resolve();
  private readonly semaphores = new Map<string, Semaphore>();
  private readonly deferredStarts: DeferredStartItem[] = [];
  private readonly inflight = new Map<string, InflightEntry>();
  private readonly externalToAttempt = new Map<string, string>();
  private readonly extByAttempt: Record<string, string> = {};
  private readonly gateAttemptByGateId = new Map<string, string>();
  private readonly timerHandles = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly pendingBackground = new Set<Promise<unknown>>();
  private manualNow: number | undefined;
  private runSeq = 0;
  lastReconciliation: AttemptReconciliationPlan | null = null;

  constructor(ports: WorkflowPorts, opts: WorkflowExecutorOptions = {}) {
    this.ports = ports;
    this.opts = opts;
    this.retryTracker = new OutcomeRetryTracker({
      maxFollowUps: opts.maxOutcomeFollowUps ?? 2,
      maxInvalidOutcomeRetries: opts.maxInvalidOutcomeRetries ?? 2,
    });
    const extInit = this._state?.context.externalExecutionByAttempt as Record<string, string> | undefined;
    if (extInit) Object.assign(this.extByAttempt, extInit);
  }

  get state(): WorkflowRunState {
    if (!this._state) throw new Error('WorkflowExecutor has no active run state; call startRun or restore first');
    return this._state;
  }

  get runState(): WorkflowRunState {
    return this.state;
  }

  getRunState(): WorkflowRunState {
    return structuredClone(this.state);
  }

  get invalidOutcomes(): RejectedOutcomeRecord[] {
    return this.rejectedOutcomes;
  }

  get orphans(): OrphanRecord[] {
    return this.orphanRecords;
  }

  private now(): number {
    if (this.opts.clock) return this.opts.clock();
    if (this.manualNow !== undefined) return this.manualNow;
    return Date.now();
  }

  private autoFireTimersEnabled(): boolean {
    if (this.opts.autoFireTimers !== undefined) return this.opts.autoFireTimers;
    return !this.opts.clock;
  }

  private enqueue<T>(fn: () => Promise<T> | T): Promise<T> {
    const next = this.chain.then(fn, fn);
    this.chain = next.then(() => undefined, () => undefined);
    return next;
  }

  async flush(): Promise<void> {
    await this.chain;
  }

  private trackBackground(p: Promise<unknown>): void {
    this.pendingBackground.add(p);
    void p.finally(() => {
      this.pendingBackground.delete(p);
    }).catch(() => undefined);
  }

  private nodeConcurrencyLimit(nodeId: string): number {
    if (this.opts.nodeConcurrency && this.opts.nodeConcurrency[nodeId] !== undefined) {
      return Math.max(1, this.opts.nodeConcurrency[nodeId]);
    }
    if (this.opts.maxNodeConcurrency !== undefined) return Math.max(1, this.opts.maxNodeConcurrency);
    const node = this.state.ir.nodes.find((n) => n.id === nodeId);
    if (node?.kind === 'fan_out' && node.concurrency) return node.concurrency;
    return this.state.ir.limits?.maxConcurrency ?? 8;
  }

  private getSemaphore(slotKey: string, limit: number): Semaphore {
    let s = this.semaphores.get(slotKey);
    if (!s) {
      s = new Semaphore(limit);
      this.semaphores.set(slotKey, s);
    }
    return s;
  }

  private releaseInflightSlot(entry: InflightEntry): void {
    if (entry.slotReleased) return;
    entry.slotReleased = true;
    entry.releaseSlot?.();
  }

  startRun(ir: WorkflowIR, opts?: ExecutorStartOptions): Promise<WorkflowRunState>;
  startRun(runId: string, ir: WorkflowIR, opts?: ExecutorStartOptions): Promise<WorkflowRunState>;
  startRun(
    first: string | WorkflowIR,
    second?: WorkflowIR | ExecutorStartOptions,
    third?: ExecutorStartOptions,
  ): Promise<WorkflowRunState> {
    const runIdArg = typeof first === 'string' ? first : undefined;
    const ir = typeof first === 'string' ? (second as WorkflowIR) : first;
    const startOpts = (typeof first === 'string' ? third : (second as ExecutorStartOptions | undefined)) ?? {};
    return this.enqueue(async () => {
      const now = this.now();
      const runId = runIdArg ?? startOpts.runId ?? `wfr_${++this.runSeq}_${now}`;
      const init = createInitialRunState(runId, ir, {
        entryNodeId: ir.entryNodeId,
        context: startOpts.context,
        createdAt: now,
        taskId: startOpts.taskId,
      });
      this._state = init;
      const tr = decideTransition(init, { type: 'start', runId }, now);
      await this.internalCommit(tr);
      return this.state;
    });
  }

  dispatch(input: DirectorInput): Promise<WorkflowRunState> {
    return this.enqueue(async () => {
      await this.internalApplyInput(input);
      return this.state;
    });
  }

  pause(reason?: string): Promise<WorkflowRunState> {
    return this.dispatch({ type: 'pause', reason });
  }

  resume(reason?: string): Promise<WorkflowRunState> {
    return this.dispatch({ type: 'resume', reason });
  }

  cancel(reason?: string): Promise<WorkflowRunState> {
    return this.dispatch({ type: 'cancel', reason });
  }

  private async internalApplyInput(input: DirectorInput): Promise<void> {
    const tr = decideTransition(this.state, input, this.now());
    await this.internalCommit(tr);
    if (input.type === 'cancel' && this.state.status === 'cancelled') {
      await this.ports.deviceLeases?.releaseForRun?.(this.state.runId, input.reason ?? 'run_cancelled');
      await this.ports.mobileVerify?.cancelDeviceSessions?.(this.state.runId);
    }
  }

  private async internalCommit(tr: TransitionResult): Promise<void> {
    let nextState = tr.nextState;
    nextState = {
      ...nextState,
      context: { ...nextState.context, externalExecutionByAttempt: { ...this.extByAttempt } },
    };
    this._state = nextState;

    // Persist attempt intent before invoking external execution ports.
    if (this.ports.persistence) await this.ports.persistence.saveRun(nextState);

    // Release node-level semaphore slots for attempts that finished / were cancelled.
    for (const entry of this.inflight.values()) {
      if (entry.slotReleased) continue;
      const att = nextState.attempts[entry.attemptId];
      if (!att || (att.status !== 'running' && att.status !== 'cancel_requested')) {
        entry.settled = true;
        this.retryTracker.clear(entry.attemptId);
        this.releaseInflightSlot(entry);
      }
    }

    this.applyTimerOps(tr.timers);

    for (const eff of tr.effects) {
      await this.internalApplyEffect(eff);
    }

    await this.drainDeferredStarts();
  }

  private async persistCurrent(): Promise<void> {
    if (!this._state || !this.ports.persistence) return;
    this._state = {
      ...this._state,
      context: { ...this._state.context, externalExecutionByAttempt: { ...this.extByAttempt } },
    };
    await this.ports.persistence.saveRun(this._state);
  }

  private applyTimerOps(ops: TimerOp[]): void {
    for (const op of ops) {
      if (op.op === 'cancel') {
        const h = this.timerHandles.get(op.timerId);
        if (h !== undefined) {
          clearTimeout(h);
          this.timerHandles.delete(op.timerId);
        }
      } else if (this.autoFireTimersEnabled()) {
        const prev = this.timerHandles.get(op.timerId);
        if (prev !== undefined) clearTimeout(prev);
        const delay = Math.max(0, op.fireAt - this.now());
        const handle = setTimeout(() => {
          this.timerHandles.delete(op.timerId);
          void this.enqueue(() => this.internalApplyInput({ type: 'timer_fired', timerId: op.timerId }));
        }, delay);
        if (typeof handle.unref === 'function') handle.unref();
        this.timerHandles.set(op.timerId, handle);
      }
    }
  }

  private async drainDeferredStarts(): Promise<void> {
    let guard = 0;
    while (this.deferredStarts.length > 0 && guard < 500) {
      guard++;
      const item = this.deferredStarts[0];
      const sem = this.getSemaphore(item.slotKey, item.limit);
      const rel = sem.tryAcquire();
      if (!rel) {
        // Check whether any later item uses a different semaphore key with free capacity.
        const altIdx = this.deferredStarts.findIndex((it) => {
          const s = this.semaphores.get(it.slotKey);
          return s && s.active < s.limit;
        });
        if (altIdx < 0) break;
        const alt = this.deferredStarts.splice(altIdx, 1)[0];
        const altRel = this.getSemaphore(alt.slotKey, alt.limit).tryAcquire();
        if (altRel) await this.launchEffectWithSlot(alt.eff, alt.slotKey, altRel);
        continue;
      }
      this.deferredStarts.shift();
      await this.launchEffectWithSlot(item.eff, item.slotKey, rel);
    }
  }

  private async launchEffectWithSlot(
    eff: Extract<DirectorEffect, { type: 'start_agent_step' }> | Extract<DirectorEffect, { type: 'start_job' }>,
    slotKey: string,
    rel: () => void,
  ): Promise<void> {
    if (eff.type === 'start_agent_step') await this.launchAgentNow(eff, slotKey, rel);
    else await this.launchJobNow(eff, slotKey, rel);
  }

  private async internalApplyEffect(eff: DirectorEffect): Promise<void> {
    const state = this.state;
    if (eff.type === 'start_agent_step') {
      const slotKey = `agent:${state.runId}:${eff.nodeId}`;
      const limit = this.nodeConcurrencyLimit(eff.nodeId);
      const rel = this.getSemaphore(slotKey, limit).tryAcquire();
      if (!rel) {
        this.deferredStarts.push({ slotKey, limit, eff });
        return;
      }
      await this.launchAgentNow(eff, slotKey, rel);
      return;
    }

    if (eff.type === 'start_job') {
      const slotKey = `job:${state.runId}:${eff.nodeId}`;
      const limit = this.nodeConcurrencyLimit(eff.nodeId);
      const rel = this.getSemaphore(slotKey, limit).tryAcquire();
      if (!rel) {
        this.deferredStarts.push({ slotKey, limit, eff });
        return;
      }
      await this.launchJobNow(eff, slotKey, rel);
      return;
    }

    if (eff.type === 'open_gate') {
      const entry: InflightEntry = {
        attemptId: eff.attemptId,
        nodeId: eff.nodeId,
        attemptKind: 'gate',
        portTag: 'gate',
        externalExecutionId: eff.gateId,
        generation: state.attempts[eff.attemptId]?.generation ?? 1,
        slotReleased: true,
        settled: false,
        waitAttached: false,
      };
      this.inflight.set(eff.attemptId, entry);
      this.gateAttemptByGateId.set(eff.gateId, eff.attemptId);
      const gport: GatePort | undefined = this.ports.gates;
      const opener = gport ? (gport.openGate ?? gport.open) : undefined;
      if (gport && opener) {
        const res = (await opener.call(gport, {
          runId: eff.runId,
          nodeId: eff.nodeId,
          attemptId: eff.attemptId,
          gateId: eff.gateId,
          title: eff.title,
          choices: eff.choices,
          recommended: eff.recommended,
          riskClass: eff.riskClass,
          expiresAt: eff.expiresAt,
          timeoutMs: eff.timeoutMs,
        })) as OpenGateResult | { choice?: string; resolution?: { choice?: string | null } | null } | undefined;
        const resolvedChoice = res?.choice ?? res?.resolution?.choice ?? undefined;
        if (resolvedChoice !== undefined && resolvedChoice !== null && this.state.attempts[eff.attemptId]?.status === 'running') {
          await this.internalApplyInput({ type: 'gate_resolved', attemptId: eff.attemptId, choice: resolvedChoice, outcome: resolvedChoice });
        }
      }
      return;
    }

    if (eff.type === 'cancel_branch') {
      if (eff.attemptId) await this.cancelExternalForAttempt(eff.attemptId, eff.reason);
      return;
    }

    if (eff.type === 'cancel_attempt') {
      await this.cancelExternalForAttempt(eff.attemptId, eff.reason);
      return;
    }

    if (eff.type === 'requeue_timer') {
      // Re-arm future schedule op if not yet due; due timers are dispatched via tick/restore.
      this.applyTimerOps([{ op: 'schedule', timerId: eff.timerId, runId: eff.runId, kind: 'requeued', fireAt: eff.fireAt, delayMs: Math.max(0, eff.fireAt - this.now()) }]);
    }
  }

  getExternalExecutionId(attemptId: string): string | undefined {
    return this.extByAttempt[attemptId] ?? this.inflight.get(attemptId)?.externalExecutionId;
  }

  private resolveExternalExec(att: NodeAttemptState): string {
    const infl = this.inflight.get(att.attemptId);
    if (infl) return infl.externalExecutionId;
    return this.extByAttempt[att.attemptId] ?? att.executionId;
  }

  private async cancelExternalForAttempt(attemptId: string, reason: string): Promise<void> {
    const infl = this.inflight.get(attemptId);
    const att = this._state?.attempts[attemptId];
    const extId = infl?.externalExecutionId ?? (att ? this.resolveExternalExec(att) : undefined);
    const portTag = infl?.portTag ?? (att?.kind === 'agent_task' ? 'agent' : 'job');
    try {
      if (extId) {
        if (portTag === 'agent') await this.ports.agentRunner.cancel(extId);
        else await this.pickJobPort(portTag === 'mobile' || portTag === 'workspace' ? portTag : 'job').cancel(extId);
      }
    } catch {
      // Cancellation is best-effort; run state transition has already recorded cancellation.
    }
    if (infl) {
      infl.settled = true;
      this.releaseInflightSlot(infl);
    }
    await this.ports.deviceLeases?.releaseForAttempt?.(attemptId, reason);
  }

  private pickJobPort(tag: JobPortTag): JobStepRunnerPort {
    if (tag === 'mobile' && this.ports.mobileVerify) return this.ports.mobileVerify;
    if (tag === 'workspace' && this.ports.workspace) return this.ports.workspace;
    return this.ports.jobRunner;
  }

  private resolveJobPortTag(jobKind: string | undefined, commandRef: string | undefined): JobPortTag {
    if (this.ports.mobileVerify) {
      if (jobKind === 'mobile_verify' || jobKind === 'mobile_build' || jobKind === 'mobile_ui_gate') return 'mobile';
      if (commandRef && (commandRef.startsWith('mobile:') || commandRef.includes(':ui-gate'))) return 'mobile';
    }
    if (this.ports.workspace) {
      if (jobKind === 'workspace_provision' || jobKind === 'delivery_prep') return 'workspace';
      if (commandRef && (commandRef.startsWith('workspace:') || commandRef.startsWith('delivery:'))) return 'workspace';
    }
    return 'job';
  }

  private async launchAgentNow(
    eff: Extract<DirectorEffect, { type: 'start_agent_step' }>,
    slotKey: string,
    rel: () => void,
  ): Promise<void> {
    const att = this.state.attempts[eff.attemptId];
    if (!att || att.status !== 'running' || this.state.status !== 'running') {
      rel();
      return;
    }
    const entry: InflightEntry = {
      attemptId: att.attemptId,
      nodeId: att.nodeId,
      attemptKind: 'agent_task',
      portTag: 'agent',
      externalExecutionId: eff.executionId,
      generation: att.generation,
      slotKey,
      releaseSlot: rel,
      slotReleased: false,
      settled: false,
      waitAttached: false,
    };
    this.inflight.set(att.attemptId, entry);
    this.externalToAttempt.set(eff.executionId, att.attemptId);

    const brief = buildControlledBrief(eff, this.state);
    const req = {
      runId: this.state.runId,
      taskId: this.state.taskId,
      nodeId: eff.nodeId,
      attemptId: eff.attemptId,
      executionId: eff.executionId,
      generation: att.generation,
      brief,
      prompt: brief,
      role: eff.role,
      profileId: eff.profileId,
      modelRole: eff.modelRole,
      outcomes: [...eff.outcomes],
      outputSchema: eff.outputSchema,
      input: eff.input,
      context: this.state.context,
      branchId: eff.branchId,
      parentFanOutId: eff.parentFanOutId,
    };

    let handle;
    try {
      handle = await this.ports.agentRunner.start(req);
    } catch {
      entry.settled = true;
      this.releaseInflightSlot(entry);
      await this.internalApplyInput({ type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(att.declaredOutcomes) });
      return;
    }

    const extId = handle.executionId || eff.executionId;
    entry.externalExecutionId = extId;
    this.extByAttempt[att.attemptId] = extId;
    this.externalToAttempt.set(extId, att.attemptId);
    await this.persistCurrent();

    if (this.state.attempts[att.attemptId]?.status !== 'running') return;

    if (handle.outcome !== undefined) {
      const o: OutcomeReportEvent = { attemptId: att.attemptId, executionId: extId, generation: att.generation, outcome: handle.outcome };
      if (handle.output !== undefined) o.output = handle.output;
      await this.internalHandleOutcomeReport(o);
      return;
    }

    if (isImmediateTerminalStatus(handle.status)) {
      await this.internalHandleSettledAttempt(att.attemptId, { lastReply: handle.lastReply, status: handle.status, output: handle.output });
      return;
    }

    if (this.ports.agentRunner.wait && !entry.waitAttached) {
      entry.waitAttached = true;
      this.attachAgentWaiter(att.attemptId, extId, this.ports.agentRunner);
    }
  }

  private async launchJobNow(
    eff: Extract<DirectorEffect, { type: 'start_job' }>,
    slotKey: string,
    rel: () => void,
  ): Promise<void> {
    const att = this.state.attempts[eff.attemptId];
    if (!att || att.status !== 'running') {
      rel();
      return;
    }
    const portTag = this.resolveJobPortTag(eff.jobKind, eff.commandRef);
    const port = this.pickJobPort(portTag);
    const entry: InflightEntry = {
      attemptId: att.attemptId,
      nodeId: att.nodeId,
      attemptKind: 'job',
      jobKind: eff.jobKind,
      commandRef: eff.commandRef,
      portTag,
      externalExecutionId: eff.executionId,
      generation: att.generation,
      slotKey,
      releaseSlot: rel,
      slotReleased: false,
      settled: false,
      waitAttached: false,
    };
    this.inflight.set(att.attemptId, entry);
    this.externalToAttempt.set(eff.executionId, att.attemptId);

    const req: JobStepStartRequest = {
      runId: this.state.runId,
      taskId: this.state.taskId,
      nodeId: eff.nodeId,
      attemptId: eff.attemptId,
      executionId: eff.executionId,
      jobKind: eff.jobKind,
      commandRef: eff.commandRef,
      argv: eff.argv,
      cwd: eff.cwd,
      gateId: eff.gateId,
      context: this.state.context,
    };

    let handle;
    try {
      handle = await port.start(req);
    } catch {
      entry.settled = true;
      this.releaseInflightSlot(entry);
      await this.internalApplyInput({ type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(att.declaredOutcomes) });
      return;
    }

    const extId = handle.executionId || handle.jobId || eff.executionId;
    entry.externalExecutionId = extId;
    this.extByAttempt[att.attemptId] = extId;
    this.externalToAttempt.set(extId, att.attemptId);
    if (handle.jobId) this.externalToAttempt.set(handle.jobId, att.attemptId);
    await this.persistCurrent();

    if (this.state.attempts[att.attemptId]?.status !== 'running') return;

    if (handle.outcome !== undefined) {
      await this.internalHandleOutcomeReport({ attemptId: att.attemptId, executionId: extId, outcome: handle.outcome, output: handle.output });
      return;
    }
    if (handle.exitCode !== undefined && handle.exitCode !== null) {
      const outcome = handle.exitCode === 0 ? successOutcomeFor(att.declaredOutcomes) : fallbackFailureOutcome(att.declaredOutcomes);
      if (handle.exitCode === 0) await this.internalApplyInput({ type: 'step_completed', attemptId: att.attemptId, outcome });
      else await this.internalApplyInput({ type: 'step_failed', attemptId: att.attemptId, outcome });
      return;
    }
    if (isSuccessStatus(handle.status)) {
      await this.internalApplyInput({ type: 'step_completed', attemptId: att.attemptId, outcome: successOutcomeFor(att.declaredOutcomes) });
      return;
    }
    if (isFailureStatus(handle.status)) {
      await this.internalApplyInput({ type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(att.declaredOutcomes) });
      return;
    }

    if (port.wait && !entry.waitAttached) {
      entry.waitAttached = true;
      this.attachJobWaiter(att.attemptId, extId, port);
    }
  }

  private attachAgentWaiter(attemptId: string, extId: string, port: AgentStepRunnerPort): void {
    const waitFn = port.wait;
    if (!waitFn) return;
    const p = (async () => {
      try {
        const res = (await waitFn.call(port, extId)) as AgentInspectResult;
        await this.enqueue(() => this.internalOnAsyncInspection(attemptId, extId, res));
      } catch {
        await this.enqueue(() => this.internalHandleSettledAttempt(attemptId, {}));
      }
    })();
    this.trackBackground(p);
  }

  private attachJobWaiter(attemptId: string, extId: string, port: JobStepRunnerPort): void {
    const waitFn = port.wait;
    if (!waitFn) return;
    const p = (async () => {
      try {
        const res = (await waitFn.call(port, extId)) as JobInspectResult;
        await this.enqueue(() => this.internalOnAsyncInspection(attemptId, extId, res));
      } catch {
        await this.enqueue(async () => {
          const att = this._state?.attempts[attemptId];
          if (att && att.status === 'running') {
            await this.internalApplyInput({ type: 'step_failed', attemptId, outcome: fallbackFailureOutcome(att.declaredOutcomes) });
          }
        });
      }
    })();
    this.trackBackground(p);
  }

  private async internalOnAsyncInspection(attemptId: string, extId: string, res: AgentInspectResult | JobInspectResult | null | undefined): Promise<void> {
    const att = this._state?.attempts[attemptId];
    if (!att) {
      if (res && 'outcome' in res && res.outcome) {
        await this.internalHandleOutcomeReport({ attemptId, executionId: extId, outcome: res.outcome });
      }
      return;
    }
    if (att.status !== 'running') {
      const outcome = res && 'outcome' in res && res.outcome ? res.outcome : 'pass';
      await this.internalHandleOutcomeReport({ attemptId: att.attemptId, executionId: extId, outcome: String(outcome) });
      return;
    }
    if (res && res.outcome !== undefined) {
      await this.internalHandleOutcomeReport({ attemptId: att.attemptId, outcome: res.outcome, output: res.output });
      return;
    }
    if (att.kind === 'agent_task') {
      const insp: AgentInspectResult = res ? (res as AgentInspectResult) : { status: 'settled' };
      await this.internalHandleSettledAttempt(att.attemptId, { lastReply: insp.lastReply, status: String(insp.status ?? 'settled'), output: insp.output });
      return;
    }
    const jres: JobInspectResult | undefined = res ? (res as JobInspectResult) : undefined;
    const status = String(jres?.status ?? 'succeeded');
    if (isFailureStatus(status) || (jres?.exitCode !== undefined && jres.exitCode !== null && jres.exitCode !== 0)) {
      await this.internalApplyInput({ type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(att.declaredOutcomes) });
    } else {
      const okInput: DirectorInput = { type: 'step_completed', attemptId: att.attemptId, outcome: successOutcomeFor(att.declaredOutcomes) };
      if (jres && jres.output !== undefined) okInput.output = jres.output;
      await this.internalApplyInput(okInput);
    }
  }

  private allowImplicitForNode(nodeId: string): boolean {
    const v = this.opts.allowImplicitOutcome;
    if (typeof v === 'boolean') return v;
    if (v && typeof v === 'object') return Boolean(v[nodeId]);
    return false;
  }

  private async internalHandleSettledAttempt(attemptId: string, hint: { lastReply?: string | undefined; status?: string | undefined; output?: unknown }): Promise<void> {
    const att = this._state?.attempts[attemptId];
    if (!att || att.status !== 'running') return;
    const extId = this.resolveExternalExec(att);
    let lastReply = hint.lastReply;
    let inspected: AgentInspectResult | null | undefined;

    if (this.ports.agentRunner.inspect && att.kind === 'agent_task') {
      try {
        inspected = await this.ports.agentRunner.inspect(extId);
      } catch {
        inspected = undefined;
      }
    }
    if (inspected) {
      if (inspected.outcome !== undefined) {
        await this.internalHandleOutcomeReport({ attemptId: att.attemptId, outcome: inspected.outcome, output: inspected.output });
        return;
      }
      if (inspected.lastReply !== undefined) lastReply = inspected.lastReply;
      if (inspected.status && isFailureStatus(String(inspected.status))) {
        await this.internalApplyInput({ type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(att.declaredOutcomes) });
        return;
      }
    }

    const decision = this.retryTracker.recordMissingOutcome(att.attemptId, att.declaredOutcomes, {
      lastReply,
      allowImplicit: this.allowImplicitForNode(att.nodeId),
    });

    if (decision.action === 'accept_candidate' && decision.candidate) {
      await this.internalHandleOutcomeReport({ attemptId: att.attemptId, outcome: decision.candidate, output: hint.output ?? inspected?.output });
      return;
    }
    if (decision.action === 'follow_up') {
      if (this.ports.agentRunner.followUp && decision.followUpPrompt) {
        await this.ports.agentRunner.followUp(extId, decision.followUpPrompt);
      }
      return;
    }
    await this.internalApplyInput({ type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(att.declaredOutcomes) });
  }

  receiveOutcomeReport(report: OutcomeReportEvent): Promise<OutcomeHandleResult> {
    return this.enqueue(() => this.internalHandleOutcomeReport(report));
  }

  onToolGatewayOutcome(report: OutcomeReportEvent): Promise<OutcomeHandleResult> {
    return this.receiveOutcomeReport(report);
  }

  reportOutcome(report: OutcomeReportEvent): Promise<OutcomeHandleResult> {
    return this.receiveOutcomeReport(report);
  }

  private findAttemptForReport(report: OutcomeReportEvent): NodeAttemptState | undefined {
    const s = this.state;
    if (report.attemptId && s.attempts[report.attemptId]) return s.attempts[report.attemptId];
    if (report.executionId) {
      const mapped = this.externalToAttempt.get(report.executionId);
      if (mapped && s.attempts[mapped]) return s.attempts[mapped];
      const byInternal = Object.values(s.attempts).find((a) => a.executionId === report.executionId);
      if (byInternal) return byInternal;
      for (const entry of this.inflight.values()) {
        if (entry.externalExecutionId === report.executionId && s.attempts[entry.attemptId]) return s.attempts[entry.attemptId];
      }
    }
    if (report.nodeId && report.generation !== undefined) {
      return Object.values(s.attempts).find((a) => a.nodeId === report.nodeId && a.status === 'running' && a.generation === report.generation)
        ?? Object.values(s.attempts).filter((a) => a.nodeId === report.nodeId).sort((a, b) => b.attempt - a.attempt)[0];
    }
    if (report.nodeId) {
      return Object.values(s.attempts).find((a) => a.nodeId === report.nodeId && a.status === 'running');
    }
    return undefined;
  }

  private async internalHandleOutcomeReport(report: OutcomeReportEvent): Promise<OutcomeHandleResult> {
    const att = this.findAttemptForReport(report);
    const now = report.reportedAt ?? this.now();

    if (!att) {
      const orphan: OrphanRecord = {
        attemptId: report.attemptId,
        executionId: report.executionId,
        generation: report.generation,
        outcome: report.outcome,
        reason: 'unknown_attempt',
        at: now,
      };
      this.orphanRecords.push(orphan);
      const s = this.state;
      this._state = {
        ...s,
        orphanResults: [...s.orphanResults, { attemptId: report.attemptId, executionId: report.executionId, outcome: report.outcome, reason: 'unknown_attempt', at: now }],
        updatedAt: now,
      };
      await this.persistCurrent();
      return { accepted: false, reason: 'unknown_attempt' };
    }

    const infl = this.inflight.get(att.attemptId);
    const execKnownCurrent = !report.executionId
      || report.executionId === att.executionId
      || report.executionId === infl?.externalExecutionId
      || report.executionId === this.extByAttempt[att.attemptId];
    const generationMismatch = report.generation !== undefined && report.generation !== att.generation;

    if (generationMismatch || !execKnownCurrent) {
      const reason = generationMismatch ? 'stale_generation' : 'stale_execution_id';
      this.orphanRecords.push({
        attemptId: att.attemptId,
        executionId: report.executionId ?? infl?.externalExecutionId,
        generation: report.generation,
        outcome: report.outcome,
        reason,
        at: now,
      });
      // Route through pure reducer so state.orphanResults records it while attempt status stays untouched.
      const input: DirectorInput = { type: 'step_completed', attemptId: att.attemptId, outcome: report.outcome };
      input.executionId = execKnownCurrent ? att.executionId : (report.executionId ?? 'stale-exec');
      input.generation = report.generation ?? att.generation;
      const tr = decideTransition(this.state, input, now);
      await this.internalCommit(tr);
      return { accepted: false, reason };
    }

    if (att.status !== 'running') {
      const reason = `attempt_not_running:${att.status}`;
      this.orphanRecords.push({
        attemptId: att.attemptId,
        executionId: report.executionId,
        generation: report.generation,
        outcome: report.outcome,
        reason,
        at: now,
      });
      await this.internalApplyInput({ type: 'step_completed', attemptId: att.attemptId, outcome: report.outcome });
      return { accepted: false, reason };
    }

    const declared = att.declaredOutcomes;
    if (declared.length > 0 && !declared.includes(report.outcome)) {
      if (att.kind === 'agent_task') {
        const rej = this.retryTracker.rejectInvalidOutcome(att.attemptId, report.outcome, declared);
        this.rejectedOutcomes.push({
          attemptId: att.attemptId,
          outcome: report.outcome,
          at: now,
          retriesUsed: rej.retriesUsed,
          action: rej.action,
        });
        if (rej.action === 'retry') {
          if (this.ports.agentRunner.followUp && rej.followUpPrompt) {
            await this.ports.agentRunner.followUp(this.resolveExternalExec(att), rej.followUpPrompt);
          }
          return { accepted: false, reason: 'invalid_outcome', retryRequested: true };
        }
        await this.internalApplyInput({ type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(declared) });
        return { accepted: false, reason: 'invalid_outcome_exhausted' };
      }
      this.rejectedOutcomes.push({ attemptId: att.attemptId, outcome: report.outcome, at: now, retriesUsed: 0, action: 'non_agent_rejected' });
      await this.internalApplyInput({ type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(declared) });
      return { accepted: false, reason: 'invalid_outcome_non_agent' };
    }

    this.retryTracker.clear(att.attemptId);
    const input: DirectorInput = { type: 'step_completed', attemptId: att.attemptId, outcome: report.outcome };
    if (report.output !== undefined) input.output = report.output;
    await this.internalApplyInput(input);
    return { accepted: true };
  }

  async notifyTurnSettled(ref: { attemptId?: string | undefined; executionId?: string | undefined }): Promise<WorkflowRunState> {
    return this.enqueue(async () => {
      const att = ref.attemptId
        ? this.state.attempts[ref.attemptId]
        : Object.values(this.state.attempts).find((a) => this.resolveExternalExec(a) === ref.executionId || a.executionId === ref.executionId);
      if (att) await this.internalHandleSettledAttempt(att.attemptId, {});
      return this.state;
    });
  }

  submitGateDecision(gateOrAttemptId: string | { gateId?: string; attemptId?: string; choice: string; output?: unknown }, choice?: string, output?: unknown): Promise<WorkflowRunState> {
    return this.enqueue(async () => {
      const key = typeof gateOrAttemptId === 'string' ? gateOrAttemptId : (gateOrAttemptId.attemptId ?? gateOrAttemptId.gateId ?? '');
      const ch = typeof gateOrAttemptId === 'string' ? choice : gateOrAttemptId.choice;
      const outVal = typeof gateOrAttemptId === 'string' ? output : gateOrAttemptId.output;
      if (ch === undefined) return this.state;
      const s = this.state;
      let attemptId = this.gateAttemptByGateId.get(key) ?? (s.attempts[key]?.kind === 'gate' ? key : undefined);
      if (!attemptId) {
        for (const aid of s.activeAttemptIds) {
          const a = s.attempts[aid];
          if (a && a.kind === 'gate' && (a.gateId === key || a.nodeId === key)) {
            attemptId = aid;
            break;
          }
        }
      }
      if (!attemptId) return this.state;
      const input: DirectorInput = { type: 'gate_resolved', attemptId, choice: ch, outcome: ch };
      if (outVal !== undefined) input.output = outVal;
      await this.internalApplyInput(input);
      return this.state;
    });
  }

  async advanceTimersTo(targetNow: number): Promise<WorkflowRunState> {
    return this.enqueue(async () => {
      this.manualNow = Math.max(this.manualNow ?? Number.NEGATIVE_INFINITY, targetNow);
      await this.internalAdvanceDueTimers(this.now());
      return this.state;
    });
  }

  async tick(nowOverride?: number): Promise<WorkflowRunState> {
    return this.enqueue(() => this.internalTick(nowOverride ?? this.now()));
  }

  private async internalAdvanceDueTimers(now: number): Promise<void> {
    let guard = 0;
    while (guard < 200) {
      guard++;
      const due = Object.values(this.state.timers).find((t) => t.status === 'pending' && t.fireAt <= now);
      if (!due) break;
      await this.internalApplyInput({ type: 'timer_fired', timerId: due.timerId });
      if (this.state.status !== 'running') break;
    }
  }

  private async internalTick(now: number): Promise<WorkflowRunState> {
    await this.internalAdvanceDueTimers(now);
    if (this.state.status !== 'running') return this.state;

    // Poll running external attempts that do not have an active wait subscription.
    const toInspect = [...this.inflight.values()].filter((e) => !e.settled && !e.waitAttached && (e.portTag === 'agent' || e.portTag === 'job' || e.portTag === 'mobile' || e.portTag === 'workspace'));
    for (const entry of toInspect) {
      const att = this.state.attempts[entry.attemptId];
      if (!att || att.status !== 'running') continue;
      try {
        if (entry.portTag === 'agent') {
          const insp = await this.ports.agentRunner.inspect(entry.externalExecutionId);
          if (!insp) continue;
          if (insp.outcome !== undefined) {
            await this.internalHandleOutcomeReport({ attemptId: att.attemptId, outcome: insp.outcome, output: insp.output });
          } else if (insp.turnSettled === true || String(insp.status) === 'settled' || String(insp.status) === 'idle') {
            await this.internalHandleSettledAttempt(att.attemptId, { lastReply: insp.lastReply });
          }
        } else {
          const port = this.pickJobPort(entry.portTag as JobPortTag);
          const insp = (await port.inspect(entry.externalExecutionId)) as AnyInspection;
          if (!insp) continue;
          if (insp.outcome !== undefined) {
            await this.internalHandleOutcomeReport({ attemptId: att.attemptId, outcome: insp.outcome, output: insp.output });
          } else if (isSuccessStatus(String(insp.status)) || insp.exitCode === 0) {
            await this.internalApplyInput({ type: 'step_completed', attemptId: att.attemptId, outcome: successOutcomeFor(att.declaredOutcomes) });
          } else if (isFailureStatus(String(insp.status)) || (insp.exitCode !== undefined && insp.exitCode !== null && insp.exitCode !== 0)) {
            await this.internalApplyInput({ type: 'step_failed', attemptId: att.attemptId, outcome: fallbackFailureOutcome(att.declaredOutcomes) });
          }
        }
      } catch {
        // Transient inspect errors are retried on next tick; do not kill attempt on inspection blip.
      }
    }
    await this.persistCurrent();
    return this.state;
  }

  async waitForIdle(opts: WaitForIdleOptions = {}): Promise<WorkflowRunState> {
    const timeoutMs = opts.timeoutMs ?? 5_000;
    const pollMs = opts.pollIntervalMs ?? 2;
    const autoTimers = opts.autoAdvanceTimers ?? this.opts.autoAdvanceTimersOnIdle ?? true;
    const startReal = Date.now();

    while (Date.now() - startReal < timeoutMs) {
      await this.flush();
      if (!this._state) throw new Error('WorkflowExecutor not started');
      if (this._state.status !== 'running' && this.pendingBackground.size === 0) return this._state;

      if (this._state.status === 'running') {
        const runningExternal = this._state.activeAttemptIds.some((aid) => {
          const a = this._state!.attempts[aid];
          return a && (a.kind === 'agent_task' || a.kind === 'job');
        });
        const pendingTimers = Object.values(this._state.timers).filter((t) => t.status === 'pending');
        if (!runningExternal && pendingTimers.length > 0 && autoTimers) {
          const nextFire = Math.min(...pendingTimers.map((t) => t.fireAt));
          await this.advanceTimersTo(Math.max(nextFire, this.now()));
          continue;
        }
        await this.tick(this.now());
        if (this._state.status !== 'running') {
          await this.flush();
          if (this.pendingBackground.size === 0) return this._state;
        }
      }

      if (this.pendingBackground.size > 0) {
        await Promise.race([
          Promise.all(this.pendingBackground),
          realSleep(pollMs),
        ]);
      } else {
        await realSleep(pollMs);
      }
    }
    return this.state;
  }

  runUntilIdle(opts?: WaitForIdleOptions): Promise<WorkflowRunState> {
    return this.waitForIdle(opts);
  }

  restore(runIdOrState: string | WorkflowRunState, opts: { reconcile?: boolean; fireDueTimers?: boolean } = {}): Promise<WorkflowRunState> {
    return this.enqueue(async () => {
      let loaded: WorkflowRunState | null | undefined = typeof runIdOrState === 'string' ? undefined : structuredClone(runIdOrState);
      if (typeof runIdOrState === 'string') {
        if (!this.ports.persistence?.loadRun) throw new Error('restore by runId requires ports.persistence.loadRun');
        loaded = await this.ports.persistence.loadRun(runIdOrState);
      }
      if (!loaded) throw new Error('Cannot restore workflow run: state not found');

      this._state = loaded;
      const persistedExt = (loaded.context.externalExecutionByAttempt as Record<string, string> | undefined) ?? {};
      for (const [k, v] of Object.entries(persistedExt)) this.extByAttempt[k] = v;

      for (const att of Object.values(loaded.attempts)) {
        const extId = this.extByAttempt[att.attemptId] ?? att.executionId;
        this.externalToAttempt.set(att.executionId, att.attemptId);
        this.externalToAttempt.set(extId, att.attemptId);
      }

      const rec = recoverRunState(this.state, this.now());
      this._state = rec.nextState;
      await this.persistCurrent();

      if (opts.reconcile !== false) {
        const reconciler = new AttemptReconciler(this.ports, { allowImplicitOutcome: this.opts.allowImplicitOutcome });
        const { plan } = await reconciler.inspectAll(this.state, { resolveExternalExecutionId: (att) => this.resolveExternalExec(att) });
        this.lastReconciliation = plan;

        for (const entry of plan.cancelledCleanups) {
          await this.cancelExternalForAttempt(entry.attemptId, 'cancel_cleanup_on_recovery');
        }

        // Re-attach running handles without calling start (no blind side-effect replay).
        for (const entry of plan.resumable) {
          const att = this.state.attempts[entry.attemptId];
          if (!att || att.status !== 'running') continue;
          this.attachResumedInflight(att, entry.externalExecutionId);
        }

        for (const entry of plan.completedPending) {
          if (entry.input && this.state.attempts[entry.attemptId]?.status === 'running') {
            await this.internalApplyInput(entry.input);
          }
        }

        for (const entry of [...plan.failedOrCancelled, ...plan.unknownOutcomes]) {
          if (entry.disposition === 'unknown_outcome') {
            this.orphanRecords.push({
              attemptId: entry.attemptId,
              executionId: entry.externalExecutionId,
              outcome: undefined,
              reason: `unknown_outcome:${entry.reason}`,
              at: this.now(),
            });
          }
          if (entry.input && this.state.attempts[entry.attemptId]?.status === 'running') {
            await this.internalApplyInput(entry.input);
          }
        }
      }

      this.applyTimerOps(rec.timers);

      if (opts.fireDueTimers !== false) {
        const now = this.now();
        for (const t of Object.values(this.state.timers)) {
          if (t.status === 'pending' && t.fireAt <= now) {
            await this.internalApplyInput({ type: 'timer_fired', timerId: t.timerId });
          }
        }
      }
      await this.persistCurrent();
      return this.state;
    });
  }

  private attachResumedInflight(att: NodeAttemptState, extId: string): void {
    const slotKey = `${att.kind === 'agent_task' ? 'agent' : 'job'}:${this.state.runId}:${att.nodeId}`;
    const limit = this.nodeConcurrencyLimit(att.nodeId);
    const rel = this.getSemaphore(slotKey, limit).tryAcquire() ?? undefined;
    const portTag: InflightEntry['portTag'] = att.kind === 'agent_task'
      ? 'agent'
      : (() => {
        const node: WorkflowNode | undefined = this.state.ir.nodes.find((n) => n.id === att.nodeId);
        const jobKind = node?.kind === 'job' ? node.jobKind : undefined;
        const commandRef = node?.kind === 'job' ? node.commandRef : undefined;
        return this.resolveJobPortTag(jobKind, commandRef);
      })();
    const entry: InflightEntry = {
      attemptId: att.attemptId,
      nodeId: att.nodeId,
      attemptKind: att.kind,
      portTag,
      externalExecutionId: extId,
      generation: att.generation,
      slotKey,
      releaseSlot: rel,
      slotReleased: !rel,
      settled: false,
      waitAttached: false,
    };
    this.inflight.set(att.attemptId, entry);
    this.externalToAttempt.set(extId, att.attemptId);
    if (portTag === 'agent' && this.ports.agentRunner.wait) {
      entry.waitAttached = true;
      this.attachAgentWaiter(att.attemptId, extId, this.ports.agentRunner);
    } else if (portTag !== 'agent') {
      const p = this.pickJobPort(portTag as JobPortTag);
      if (p.wait) {
        entry.waitAttached = true;
        this.attachJobWaiter(att.attemptId, extId, p);
      }
    }
  }

  dispose(opts: { cancelRunning?: boolean } = {}): Promise<void> {
    return this.enqueue(async () => {
      for (const h of this.timerHandles.values()) clearTimeout(h);
      this.timerHandles.clear();
      if (opts.cancelRunning) {
        await this.internalApplyInput({ type: 'cancel', reason: 'executor_disposed' });
      }
    });
  }
}
