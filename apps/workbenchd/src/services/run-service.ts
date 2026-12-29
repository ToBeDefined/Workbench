import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import type { ErrorCode } from '@wb/contracts/errors';
import { DomainEventSchema, type DomainEvent } from '@wb/contracts/events';
import type { LiveStreamFrame } from '@wb/contracts/control/core';
import type { DriverHostRequest, PermissionOrUserResponse } from '@wb/contracts/agent';
import { PolicyRequestSchema, type PolicyDecision, type PolicyRequest } from '@wb/contracts/policy';
import { AutonomyProfileSchema, isTerminalTaskStatus, TaskSpecSchema, type Task, type TaskSpec, type TaskStatus } from '@wb/contracts/task';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import type { WorkbenchDb } from '@wb/storage/db';
import { inTransaction } from '@wb/storage/tx';
import { prepared } from '@wb/storage/projections';
import { EventStore, type NewEventInput } from '@wb/storage/event-store';
import {
  claimOutbox,
  completeOutbox,
  failOutbox,
  heartbeatOutbox,
  releaseOutbox,
  type OutboxEffectInput,
} from '@wb/storage/outbox';
import { createInitialKernelState, isTerminalRunStatus, type KernelState, type RunRecord, type TaskRecord } from '@wb/kernel/state';
import { project } from '@wb/kernel/project';
import { decide } from '@wb/kernel/decide';
import { OutboxDispatcher } from '@wb/kernel/runtime/dispatcher';
import type { EffectResult, OutboxItemLike, OutboxSourcePort } from '@wb/kernel/ports';
import { createWorktree } from '@wb/workspace/worktrees';
import { computeTreeHash } from '@wb/workspace/tree';
import { createCheckpoint } from '@wb/workspace/checkpoints';
import { runGit } from '@wb/workspace/git';
import { closeAllHostLockConnections } from '@wb/workspace/pool/host-lock';
import type { PolicyEngine } from '@wb/policy/engine';
import type { AgentDriver } from '@wb/contracts/agent';
import type { HostToolBridge } from '@wb/runtime-omp/host-port';
import type { DaemonConfig } from '../config.js';
import { DomainErrorException } from '../router-loader.js';
import {
  isProcessAlive,
  LocalSessionHost,
  readProcessStartToken,
  type ManagedBinding,
} from '../runtime/local-session-host.js';
import type { DaemonMetricsMonitor } from './doctor-service.js';
import { LiveStreamHub } from './live-stream-hub.js';
import { collectProtectedPaths } from '@wb/contracts/acceptance';
import { createAutonomyHostBridge, type OutcomeReport } from '../autonomy/host-tools.js';
import { AutonomySupervisor, actionDigestOf, type CheckpointSummary, type RunWorkspaceInfo } from '../autonomy/supervisor.js';
import { buildProtectedManifest, loadProtectedManifest, saveProtectedManifest } from '../autonomy/protected-guard.js';

function sha256Hex(text: string): string {
  return crypto.createHash('sha256').update(text, 'utf8').digest('hex');
}

function shortId(prefix: string, bytes = 8): string {
  return `${prefix}${crypto.randomBytes(bytes).toString('hex')}`;
}

function estimateEventBytes(ev: DomainEvent): number {
  try {
    return Buffer.byteLength(JSON.stringify(ev), 'utf8');
  } catch {
    return 1024;
  }
}

export interface BoundedEventBufferOptions {
  epoch: string;
  maxBufferedEvents?: number;
  maxBufferedBytes?: number;
  filter?: (ev: DomainEvent) => boolean;
  onDispose?: (buf: BoundedEventBuffer) => void;
  now?: () => number;
}

/**
 * Per-subscriber bounded buffer (default 2000 events / 4 MiB, whichever hits first).
 * On overflow: drops accumulated backlog, enqueues a single `snapshot_required` reconcile_required sentinel,
 * and closes the stream once that sentinel is delivered so no unbounded memory can accumulate.
 */
export class BoundedEventBuffer implements AsyncIterable<DomainEvent> {
  private readonly opts: BoundedEventBufferOptions;
  private items: DomainEvent[] = [];
  private byteCount = 0;
  private maxDbSeqOffered = 0;
  private wakeResolve: (() => void) | null = null;
  private disposedFlag = false;
  private closedFlag = false;
  private closeAfterDrainFlag = false;
  private overflowFlag = false;
  private droppedCountValue = 0;

  constructor(opts: BoundedEventBufferOptions) {
    this.opts = opts;
  }

  get bufferedCount(): number {
    return this.items.length;
  }

  get bufferedBytes(): number {
    return this.byteCount;
  }

  get overflowed(): boolean {
    return this.overflowFlag;
  }

  get disposed(): boolean {
    return this.disposedFlag;
  }

  get droppedCount(): number {
    return this.droppedCountValue;
  }

  offer(ev: DomainEvent): void {
    if (this.disposedFlag || this.closedFlag || this.closeAfterDrainFlag) return;
    if (this.opts.filter && !this.opts.filter(ev)) return;
    if (ev.seq !== undefined) {
      if (ev.seq <= this.maxDbSeqOffered) return;
      this.maxDbSeqOffered = ev.seq;
    }
    const maxEvents = this.opts.maxBufferedEvents ?? 2_000;
    const maxBytes = this.opts.maxBufferedBytes ?? 4 * 1024 * 1024;
    const size = estimateEventBytes(ev);
    if (this.items.length + 1 > maxEvents || this.byteCount + size > maxBytes) {
      this.triggerOverflow(maxEvents, maxBytes);
      return;
    }
    this.items.push(ev);
    this.byteCount += size;
    this.wake();
  }

  private triggerOverflow(maxEvents: number, maxBytes: number): void {
    this.droppedCountValue = this.items.length + 1;
    this.items = [];
    this.byteCount = 0;
    this.overflowFlag = true;
    this.closeAfterDrainFlag = true;
    const sentinel = DomainEventSchema.parse({
      eventId: `snap_${crypto.randomUUID()}`,
      epoch: this.opts.epoch,
      type: 'reconcile_required',
      schemaVersion: 1,
      occurredAt: (this.opts.now ?? Date.now)(),
      payload: {
        type: 'snapshot_required',
        action: 'snapshot_required',
        reason: 'subscriber_buffer_limit_exceeded',
        maxBufferedEvents: maxEvents,
        maxBufferedBytes: maxBytes,
        droppedCount: this.droppedCountValue,
      },
    });
    this.items.push(sentinel);
    this.byteCount = estimateEventBytes(sentinel);
    this.wake();
  }

  close(): void {
    if (this.disposedFlag) return;
    this.closedFlag = true;
    this.wake();
  }

  dispose(): void {
    if (this.disposedFlag) return;
    this.disposedFlag = true;
    this.items = [];
    this.byteCount = 0;
    this.closeAfterDrainFlag = false;
    this.closedFlag = true;
    this.wake();
    this.opts.onDispose?.(this);
  }

  private wake(): void {
    const r = this.wakeResolve;
    this.wakeResolve = null;
    if (r) r();
  }

  async next(): Promise<IteratorResult<DomainEvent>> {
    for (;;) {
      if (this.items.length > 0) {
        const value = this.items.shift()!;
        this.byteCount = Math.max(0, this.byteCount - estimateEventBytes(value));
        if (this.closeAfterDrainFlag && this.items.length === 0) this.dispose();
        return { done: false, value };
      }
      if (this.disposedFlag || this.closedFlag || this.closeAfterDrainFlag) {
        if (!this.disposedFlag) this.dispose();
        return { done: true, value: undefined };
      }
      await new Promise<void>((resolve) => {
        this.wakeResolve = resolve;
      });
    }
  }

  [Symbol.asyncIterator](): AsyncIterator<DomainEvent> {
    return {
      next: () => this.next(),
      return: async () => {
        this.dispose();
        return { done: true, value: undefined };
      },
    };
  }
}

interface GateWaiter {
  promise: Promise<PermissionOrUserResponse>;
  resolve: (r: PermissionOrUserResponse) => void;
  timer: ReturnType<typeof setTimeout>;
  taskId?: string;
  runId?: string;
  bindingId?: string;
}



export interface RunServiceHooks {
  afterPromptDeliveredBeforeOutboxComplete?: (info: {
    logicalTurnKey: string;
    runId: string;
    taskId: string;
  }) => Promise<void> | void;
}

export interface RunServiceOptions {
  db: WorkbenchDb;
  cfg: DaemonConfig;
  policyEngine: PolicyEngine;
  metricsMonitor: DaemonMetricsMonitor;
  driver?: AgentDriver;
  bridge?: HostToolBridge;
  hooks?: RunServiceHooks;
  logger?: (level: 'info' | 'warn' | 'error', message: string) => void;
}

interface SubscriptionFilter {
  threadId?: string | undefined;
  taskId?: string | undefined;
  runId?: string | undefined;
}

const STREAM_BRIDGE_EVENT_TYPES = new Set([
  'turn_started',
  'turn_completed',
  'tool_started',
  'tool_completed',
  'message_completed',
  'permission_requested',
  'user_input_requested',
  'request_resolved',
  'session_settled',
]);

const TERMINAL_RUN_STATUSES_SET = new Set(['succeeded', 'failed', 'cancelled', 'budget_exhausted', 'stagnated']);

export class RunService {
  readonly db: WorkbenchDb;
  readonly cfg: DaemonConfig;
  readonly policyEngine: PolicyEngine;
  readonly metricsMonitor: DaemonMetricsMonitor;
  readonly localSessionHost: LocalSessionHost;
  readonly liveStreamHub: LiveStreamHub;
  readonly eventStore: EventStore;
  readonly dispatcherWorkerId = `disp_${crypto.randomUUID().slice(0, 8)}`;

  kernelState: KernelState;
  private readonly driver: AgentDriver | undefined;
  private readonly bridge: HostToolBridge | undefined;
  private readonly hooks: RunServiceHooks;
  private readonly logger: (level: 'info' | 'warn' | 'error', message: string) => void;

  private readonly taskSpecs = new Map<string, TaskSpec>();
  private readonly deliveredLogicalTurns = new Set<string>();
  private readonly subscribers = new Set<BoundedEventBuffer>();
  private readonly gateWaiters = new Map<string, GateWaiter>();
  private readonly runWorkspace = new Map<string, RunWorkspaceInfo>();
  private readonly terminalRunApiCache = new Map<string, Record<string, unknown>>();
  private readonly outcomeReports = new Map<string, OutcomeReport>();
  private readonly busyBindingIds = new Set<string>();
  private readonly queuedPrompts = new Map<string, Array<{ text: string; localPromptId: string; taskId: string; queuedAt: number }>>();
  private readonly suppressNextSettle = new Set<string>();
  private readonly settleWaiters = new Map<string, Set<{ resolve: (v: { binding: ManagedBinding; event: RuntimeEvent }) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }>>();
  private readonly autonomySupervisor: AutonomySupervisor;
  private readonly autonomyBridge: ReturnType<typeof createAutonomyHostBridge>;
  private dispatcher: OutboxDispatcher | null = null;

  private started = false;
  private stopping = false;
  private stopPromise: Promise<void> | null = null;
  private startedAtMs = 0;
  private dbIntegrityCheck = 'unknown';

  constructor(options: RunServiceOptions) {
    this.db = options.db;
    this.cfg = options.cfg;
    this.policyEngine = options.policyEngine;
    this.metricsMonitor = options.metricsMonitor;
    this.driver = options.driver;
    this.bridge = options.bridge;
    this.hooks = options.hooks ?? {};
    this.logger = options.logger ?? ((level, msg) => {
      if (this.cfg.logStderr) process.stderr.write(`[workbenchd:${level}] ${msg}\n`);
    });
    this.kernelState = createInitialKernelState(this.cfg.epoch);
    this.eventStore = new EventStore(this.db, { epoch: this.cfg.epoch });
    this.liveStreamHub = new LiveStreamHub();
    this.autonomyBridge = createAutonomyHostBridge({
      onOutcomeReport: (report, bindingId) => this.handleOutcomeReportFromTool(report, bindingId),
      onHypothesisRecord: (input, bindingId) => this.handleHypothesisFromTool(input, bindingId),
    });
    const effectiveBridge = this.bridge ?? this.autonomyBridge;
    this.localSessionHost = new LocalSessionHost({
      db: this.db,
      cfg: this.cfg,
      ...(this.driver ? { driver: this.driver } : {}),
      bridge: effectiveBridge,
      onRuntimeEvent: (binding, ev) => this.handleRuntimeEvent(binding, ev),
      onSessionClosed: (binding) => this.handleUnexpectedSessionClose(binding),
      onDriverRequest: (b, req) => this.handleDriverRequest(b, req),
      onPolicyCheck: (input, req) => this.evaluatePolicy(input, req),
      logger: this.logger,
    });

    this.autonomySupervisor = new AutonomySupervisor({
      db: this.db,
      cfg: this.cfg,
      logger: this.logger,
      getTaskSpec: (taskId) => this.taskSpecs.get(taskId),
      getRun: (runId) => this.kernelState.runs.get(runId),
      getTask: (taskId) => this.kernelState.tasks.get(taskId),
      getProtectedPathsForTask: (taskId) => this.getProtectedPathsForTask(taskId),
      getRunWorkspace: async (runId, taskId, b) => this.runWorkspace.get(runId) ?? await this.recoverWorkspaceInfoForRun(runId, taskId, b),
      submitKernel: (cmd) => {
        this.submitKernelCommand(cmd);
      },
      persistEvent: (type, payload, refs) => {
        this.persistStandaloneDomainEvent(type, payload, refs ?? {});
      },
      computeCheckpoint: (input) => this.computeCheckpointForRun(input),
      submitPromptToRun: (input) => this.dispatchKernelPromptToRun({ runId: input.runId, taskId: input.taskId, text: input.text }),
      hasQueuedPrompts: (runId) => this.hasQueuedPrompts(runId),
      flushQueuedPrompts: (runId) => { this.flushQueuedPrompts(runId); },
      waitForNextSettle: (runId, timeoutMs) => this.waitForNextSettle(runId, timeoutMs),
      openManualGate: (input) => this.openInternalManualGate(input),
      assertGateActionApproved: (gateId, expected) => this.assertGateActionApproved(gateId, expected),
      getRejectedHypotheses: (taskId, limit) => this.getRejectedHypothesesForTask(taskId, limit),
      consumeOutcomeReport: (runId) => {
        const r = this.outcomeReports.get(runId);
        this.outcomeReports.delete(runId);
        return r;
      },
      clearTerminalRunCache: (runId) => this.terminalRunApiCache.delete(runId),
    });
  }

  get autonomySupervisorStats(): { activeSupervisions: number; activeVerificationJobs: number } {
    return {
      activeSupervisions: this.autonomySupervisor.activeSupervisionCount,
      activeVerificationJobs: this.autonomySupervisor.activeVerificationJobCount,
    };
  }

  get activeSubscriptionCount(): number {
    return this.subscribers.size;
  }

  get activeLiveSubscriptionCount(): number {
    return this.liveStreamHub.activeCount;
  }

  get isStopping(): boolean {
    return this.stopping;
  }

  get pendingOutboxCount(): number {
    const r = prepared(this.db, "SELECT COUNT(*) AS c FROM outbox WHERE status IN ('pending', 'leased')").get() as { c: number };
    return Number(r.c);
  }

  get runningJobCount(): number {
    try {
      const r = prepared(this.db, "SELECT COUNT(*) AS c FROM jobs WHERE status = 'running'").get() as { c: number };
      return Number(r.c);
    } catch {
      return 0;
    }
  }

  async start(): Promise<void> {
    if (this.started) return;
    this.startedAtMs = Date.now();

    for (const row of prepared(this.db, 'SELECT id, spec_json FROM tasks').all() as Array<{ id: string; spec_json: string }>) {
      try {
        const parsed = TaskSpecSchema.safeParse(JSON.parse(row.spec_json));
        if (parsed.success) this.taskSpecs.set(row.id, parsed.data);
      } catch {}
    }

    let cursor = 0;
    for (;;) {
      const page = this.eventStore.pageEvents({ afterSeq: cursor, limit: 500, byteBudget: 16 * 1024 * 1024 });
      for (const ev of page.events) {
        this.kernelState = project(this.kernelState, ev);
        if (ev.seq !== undefined) cursor = Math.max(cursor, ev.seq);
      }
      if (!page.hasMore || page.events.length === 0) break;
    }

    for (const row of prepared(this.db, "SELECT logical_turn_key FROM prompt_deliveries WHERE status = 'delivered'").all() as Array<{ logical_turn_key: string }>) {
      this.deliveredLogicalTurns.add(row.logical_turn_key);
    }

    this.dbIntegrityCheck = String(
      (prepared(this.db, 'PRAGMA integrity_check').get() as { integrity_check: string }).integrity_check,
    );

    const { changedBindings, pidsToTerminate } = this.reconcileStartup();
    inTransaction(this.db, () => {
      this.syncTasksTableInTx(this.db, this.kernelState);
    });
    if (changedBindings > 0 || pidsToTerminate.length > 0) {
      this.persistStandaloneDomainEvent(
        'reconcile_required',
        { reason: 'startup_reconcile', interruptedBindings: changedBindings, terminatedOrphanPids: pidsToTerminate.length },
        {},
      );
    }

    const outboxPort: OutboxSourcePort = {
      claim: (opts) => {
        if (this.stopping) return [];
        return claimOutbox({
          db: this.db,
          lane: opts.lane,
          workerId: opts.workerId,
          limit: opts.limit,
          leaseMs: opts.leaseMs,
          now: opts.now,
        });
      },
      complete: (id, leaseOwner, expectedGeneration) =>
        completeOutbox({
          db: this.db,
          id,
          leaseOwner,
          ...(expectedGeneration !== undefined ? { expectedGeneration } : {}),
        }),
      fail: (opts) =>
        failOutbox({
          db: this.db,
          id: opts.id,
          leaseOwner: opts.leaseOwner,
          ...(opts.expectedGeneration !== undefined ? { expectedGeneration: opts.expectedGeneration } : {}),
          error: opts.error,
          retryable: opts.retryable ?? true,
          maxAttempts: 3,
        }),
      release: (id, leaseOwner) => releaseOutbox(this.db, id, leaseOwner),
    };

    this.dispatcher = new OutboxDispatcher({
      outbox: outboxPort,
      handlers: {
        'binding.abort': (effect, signal) => this.handleBindingAbort(effect, signal),
        'prompt.deliver': (effect, signal) => this.handlePromptDeliver(effect, signal),
        'run.resumeAfterSettle': async () => ({ ok: true }),
      },
      lanes: ['cancel', 'control', 'agent'],
      laneConcurrency: { cancel: 8, control: 4, agent: 4 },
      workerId: this.dispatcherWorkerId,
      leaseMs: this.cfg.outboxLeaseMs,
      effectTimeoutMs: 10 * 60_000,
      idleSleepMs: this.cfg.pollIntervalMs,
      commitCommand: (env) => {
        if (this.stopping) return;
        this.submitKernelCommand({
          commandId: shortId('dcmd_', 10),
          type: env.type,
          payload: env.payload,
        });
      },
      isGenerationCurrent: (item) => this.isOutboxItemCurrent(item),
      onWarning: (msg) => this.logger('warn', `outbox: ${msg}`),
    });

    this.started = true;
    this.dispatcher.start();
    void this.dispatcher.tickOnce().catch(() => {});
  }

  private reconcileStartup(): { changedBindings: number; pidsToTerminate: number[] } {
    const now = Date.now();
    const activeBindings = prepared(this.db, "SELECT id, pid, active_writer_key FROM session_bindings WHERE active_writer_key IS NOT NULL OR status IN ('active', 'running')")
      .all() as Array<{ id: string; pid: number | null; active_writer_key: string | null }>;

    let changedBindings = 0;
    const pidsToTerminate: number[] = [];
    for (const b of activeBindings) {
      const mp = prepared(this.db, 'SELECT process_start_token FROM managed_processes WHERE owner_binding_id = ? ORDER BY created_at DESC LIMIT 1')
        .get(b.id) as { process_start_token: string } | undefined;
      if (b.pid && isProcessAlive(b.pid) && mp?.process_start_token && mp.process_start_token !== 'unknown') {
        const currentToken = readProcessStartToken(b.pid);
        if (currentToken && currentToken === mp.process_start_token) {
          pidsToTerminate.push(b.pid);
        }
      }
      inTransaction(this.db, () => {
        prepared(this.db, "UPDATE session_bindings SET status = 'interrupted', active_writer_key = NULL, updated_at = ? WHERE id = ?")
          .run(now, b.id);
        prepared(this.db, "UPDATE managed_processes SET status = 'ended', ended_at = ? WHERE owner_binding_id = ? AND ended_at IS NULL")
          .run(now, b.id);
      });
      changedBindings += 1;
    }

    for (const pid of pidsToTerminate) {
      try { process.kill(pid, 'SIGTERM'); } catch {}
    }

    inTransaction(this.db, () => {
      prepared(this.db, "UPDATE outbox SET status = 'pending', lease_owner = NULL, lease_expires_at = NULL, updated_at = ? WHERE status = 'leased'")
        .run(now);
      prepared(this.db, "UPDATE prompt_deliveries SET status = 'uncertain', updated_at = ? WHERE status IN ('sent_awaiting_ack', 'prepared')")
        .run(now);
    });

    return { changedBindings, pidsToTerminate };
  }

  async stop(opts: { graceMs?: number } = {}): Promise<void> {
    if (this.stopPromise) return this.stopPromise;
    this.stopping = true;
    this.stopPromise = (async () => {
      try {
        if (this.dispatcher) await this.dispatcher.stop(opts.graceMs ?? this.cfg.shutdownGraceMs);
      } catch (err) {
        this.logger('warn', `dispatcher stop warning: ${(err as Error).message}`);
      }

      const waiters = [...this.gateWaiters.entries()];
      this.gateWaiters.clear();
      for (const [, w] of waiters) clearTimeout(w.timer);
      try {
        inTransaction(this.db, () => {
          prepared(this.db, "UPDATE gates SET status = 'cancelled', resolved_at = ? WHERE status = 'open'").run(Date.now());
        });
      } catch {}
      for (const [, w] of waiters) w.resolve({ outcome: 'cancelled' });

      await this.autonomySupervisor.stopAll();
      this.rejectAllSettleWaiters(new Error('daemon stopping'));
      await this.localSessionHost.closeAll({ park: this.cfg.closeBindingsOnShutdown === 'park' });
      try {
        closeAllHostLockConnections();
      } catch {}

      this.liveStreamHub.closeAll();
      for (const buf of this.subscribers) buf.dispose();
      this.subscribers.clear();
    })();
    return this.stopPromise;
  }

  private wakeOutbox(): void {
    if (this.dispatcher && !this.stopping) {
      void this.dispatcher.tickOnce().catch(() => {});
    }
  }

  private submitKernelCommand(input: {
    commandId?: string;
    type: string;
    payload: Record<string, unknown>;
    principalId?: string;
    result?: unknown;
    extraApplyInTx?: (tx: DatabaseSync) => void;
  }): { replayed: boolean; result: unknown; events: DomainEvent[] } {
    if (this.stopping) {
      throw new DomainErrorException('CANCELLED', 'daemon is stopping', { reasonCode: 'daemon_stopping', retryable: true });
    }
    const commandId = input.commandId ?? shortId('cmd_', 12);
    const principalId = input.principalId ?? 'local-owner';
    const payloadHash = sha256Hex(JSON.stringify({ type: input.type, payload: input.payload }));

    const existing = prepared(this.db, 'SELECT status, result_json, payload_hash FROM command_receipts WHERE command_id = ?')
      .get(commandId) as { status: string; result_json: string | null; payload_hash: string } | undefined;
    if (existing && existing.status === 'committed') {
      if (existing.payload_hash !== payloadHash) {
        throw new DomainErrorException('IDEMPOTENCY_CONFLICT', `commandId ${commandId} already committed with different payload`);
      }
      return {
        replayed: true,
        result: existing.result_json ? JSON.parse(existing.result_json) : undefined,
        events: [],
      };
    }

    const issuedAt = Date.now();
    const envelope = { commandId, type: input.type, payload: input.payload, issuedAt, principal: principalId };
    const dec = decide(this.kernelState, envelope);
    if (!dec.ok) {
      throw new DomainErrorException(dec.error.code as ErrorCode, dec.error.message, {
        ...(dec.error.reasonCode !== undefined ? { reasonCode: dec.error.reasonCode } : {}),
        ...(dec.error.retryable !== undefined ? { retryable: dec.error.retryable } : {}),
        ...(dec.error.details !== undefined ? { details: dec.error.details } : {}),
      });
    }

    let nextState = this.kernelState;
    for (const e of dec.events) nextState = project(nextState, e);

    if (dec.events.length === 0 && dec.effects.length === 0) {
      return { replayed: false, result: input.result, events: [] };
    }

    const newEvents: NewEventInput[] = dec.events.map((e) => this.toNewEventInput(e));
    const outboxEffects: OutboxEffectInput[] = dec.effects.map((eff) => ({
      kind: eff.kind,
      lane: eff.lane,
      dedupeKey: eff.dedupeKey,
      payload: eff.payload,
      generation: eff.generation ?? 1,
      ...(eff.runId !== undefined ? { runId: eff.runId } : {}),
      ...(eff.workUnitId !== undefined ? { workUnitId: eff.workUnitId } : {}),
      ...(eff.notBeforeMs !== undefined ? { notBefore: issuedAt + eff.notBeforeMs } : {}),
    }));

    const resultHolder = input.result;
    const committed = this.eventStore.commitCommand({
      commandId,
      principalId,
      payloadHash,
      events: newEvents,
      outboxEffects,
      now: issuedAt,
      applyProjection: (tx) => {
        this.syncTasksTableInTx(tx, nextState, this.collectDirtyTaskIds(dec.events, nextState));
        this.applyEventsToSqlInTx(tx, dec.events);
        this.linkThreadsToTasksInTx(tx, nextState, dec.events);
        input.extraApplyInTx?.(tx);
        return resultHolder;
      },
      result: resultHolder,
    });

    if (!committed.replayed) {
      this.kernelState = nextState;
      this.publishToBroker(committed.events);
      this.wakeOutbox();
    }
    return { replayed: committed.replayed, result: committed.result, events: committed.events };
  }

  persistStandaloneDomainEvent(
    type: DomainEvent['type'],
    payload: Record<string, unknown>,
    refs: { taskId?: string; runId?: string; threadId?: string; treeHash?: string } = {},
  ): DomainEvent {
    if (this.stopping) {
      throw new DomainErrorException('CANCELLED', 'daemon is stopping', { reasonCode: 'daemon_stopping', retryable: true });
    }
    const now = Date.now();
    const fullPayload = { ...payload, ...(refs.taskId && payload.taskId === undefined ? { taskId: refs.taskId } : {}) };
    const preview = DomainEventSchema.parse({
      eventId: `preview_${crypto.randomUUID()}`,
      epoch: this.cfg.epoch,
      type,
      schemaVersion: 1,
      occurredAt: now,
      payload: fullPayload,
      ...(refs.taskId ? { taskId: refs.taskId } : {}),
      ...(refs.runId ? { runId: refs.runId } : {}),
      ...(refs.threadId ? { threadId: refs.threadId } : {}),
      ...(refs.treeHash ? { treeHash: refs.treeHash } : {}),
    });
    const previewState = project(this.kernelState, preview);

    const newEv: NewEventInput = {
      type,
      payload: fullPayload,
      occurredAt: now,
      ...(refs.taskId ? { taskId: refs.taskId } : {}),
      ...(refs.runId ? { runId: refs.runId } : {}),
      ...(refs.threadId ? { threadId: refs.threadId } : {}),
      ...(refs.treeHash ? { treeHash: refs.treeHash } : {}),
    };

    const committed = this.eventStore.commitCommand({
      commandId: shortId('evc_', 12),
      principalId: 'workbenchd',
      payloadHash: sha256Hex(`${type}:${now}:${crypto.randomUUID()}`),
      events: [newEv],
      now,
      applyProjection: (tx) => {
        const dirty = refs.taskId ? [refs.taskId] : this.collectDirtyTaskIds([preview], previewState);
        this.syncTasksTableInTx(tx, previewState, dirty);
        this.applyEventsToSqlInTx(tx, [preview]);
        return null;
      },
      result: null,
    });

    for (const saved of committed.events) {
      this.kernelState = project(this.kernelState, saved);
    }
    this.publishToBroker(committed.events);
    return committed.events[0]!;
  }

  private toNewEventInput(e: DomainEvent): NewEventInput {
    const out: NewEventInput = {
      eventId: e.eventId,
      type: e.type,
      payload: e.payload,
      epoch: e.epoch,
      occurredAt: e.occurredAt,
    };
    if (e.threadId !== undefined) out.threadId = e.threadId;
    if (e.taskId !== undefined) out.taskId = e.taskId;
    if (e.runId !== undefined) out.runId = e.runId;
    if (e.workUnitId !== undefined) out.workUnitId = e.workUnitId;
    if (e.dedupeKey !== undefined) out.dedupeKey = e.dedupeKey;
    if (e.causationId !== undefined) out.causationId = e.causationId;
    if (e.treeHash !== undefined) out.treeHash = e.treeHash;
    return out;
  }

  private collectDirtyTaskIds(events: readonly DomainEvent[], state: KernelState): Set<string> {
    const ids = new Set<string>();
    for (const e of events) {
      const p = e.payload ?? {};
      if (e.taskId) ids.add(e.taskId);
      if (typeof p.taskId === 'string' && p.taskId) ids.add(p.taskId);
      const pTaskId = (p.task as { id?: string } | undefined)?.id;
      if (pTaskId) ids.add(pTaskId);
      const pRunTaskId = (p.run as { taskId?: string } | undefined)?.taskId;
      if (pRunTaskId) ids.add(pRunTaskId);
      const runId = e.runId ?? (typeof p.runId === 'string' ? p.runId : undefined);
      if (runId) {
        const tId = state.runs.get(runId)?.taskId;
        if (tId) ids.add(tId);
      }
    }
    return ids;
  }

  /** Upserts ONLY dirty tasks passed in `onlyTaskIds` (startup passes undefined to rebuild full projection). */
  private syncTasksTableInTx(tx: DatabaseSync, state: KernelState, onlyTaskIds?: Iterable<string>): void {
    const stmt = prepared(
      tx,
      `INSERT INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at, terminal_at)
       VALUES (?,?,?,?,?,?,?,?,?,?)
       ON CONFLICT(id) DO UPDATE SET
         title = excluded.title,
         objective = excluded.objective,
         status = excluded.status,
         autonomy_profile = excluded.autonomy_profile,
         budget_json = excluded.budget_json,
         spec_json = excluded.spec_json,
         updated_at = excluded.updated_at,
         terminal_at = COALESCE(tasks.terminal_at, excluded.terminal_at)`,
    );
    const ids = onlyTaskIds ? [...new Set(onlyTaskIds)] : [...state.tasks.keys()];
    for (const id of ids) {
      const t = state.tasks.get(id);
      if (!t) continue;
      const spec = this.getOrRebuildSpec(t);
      const terminalAt = isTerminalTaskStatus(t.status) ? t.updatedAt : null;
      stmt.run(
        t.id,
        t.title || 'Untitled task',
        t.objective || spec.objective || 'task',
        t.status,
        t.autonomyProfile,
        JSON.stringify(t.budget ?? {}),
        JSON.stringify(spec),
        t.createdAt,
        t.updatedAt,
        terminalAt,
      );
    }
  }

  private getOrRebuildSpec(t: TaskRecord): TaskSpec {
    const cached = this.taskSpecs.get(t.id);
    if (cached) return cached;
    const row = prepared(this.db, 'SELECT spec_json FROM tasks WHERE id = ?').get(t.id) as { spec_json: string } | undefined;
    if (row) {
      try {
        const parsed = TaskSpecSchema.safeParse(JSON.parse(row.spec_json));
        if (parsed.success) {
          this.taskSpecs.set(t.id, parsed.data);
          return parsed.data;
        }
      } catch {}
    }
    const rebuilt = TaskSpecSchema.parse({
      title: t.title || 'Untitled task',
      objective: t.objective || t.title || 'task',
      autonomyProfile: t.autonomyProfile,
      budget: t.budget ?? {},
    });
    this.taskSpecs.set(t.id, rebuilt);
    return rebuilt;
  }

  private applyEventsToSqlInTx(tx: DatabaseSync, events: readonly DomainEvent[]): void {
    for (const ev of events) {
      const p = ev.payload;
      if (ev.type === 'gate_opened') {
        const gateId = String(p.gateId ?? ev.eventId);
        const taskId = (p.taskId as string | undefined) ?? ev.taskId ?? null;
        const runId = (p.runId as string | undefined) ?? ev.runId ?? null;
        const choices = Array.isArray(p.choices) ? p.choices : ['Approve', 'Deny'];
        const expiresAt = this.cfg.gateTimeoutMs > 0 ? ev.occurredAt + this.cfg.gateTimeoutMs : null;
        prepared(tx, 
          `INSERT INTO gates (id, task_id, run_id, work_unit_key, gate_key, kind, status, title, summary, choices_json, recommended, timeout_policy_json, expires_at, resolution_json, opened_at, resolved_at)
           VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,NULL)
           ON CONFLICT(id) DO UPDATE SET title = excluded.title, choices_json = excluded.choices_json`,
        ).run(
          gateId,
          taskId,
          runId,
          '',
          gateId,
          String(p.kind ?? 'permission'),
          'open',
          String(p.title ?? 'Approval required'),
          p.summary !== undefined ? String(p.summary) : null,
          JSON.stringify(choices),
          null,
          JSON.stringify({ timeoutMs: this.cfg.gateTimeoutMs }),
          expiresAt,
          null,
          ev.occurredAt,
        );
      } else if (ev.type === 'gate_resolved' || ev.type === 'gate_expired' || ev.type === 'gate_cancelled') {
        const gateId = String(p.gateId ?? '');
        if (!gateId) continue;
        const status = ev.type === 'gate_resolved' ? 'resolved' : ev.type === 'gate_expired' ? 'expired' : 'cancelled';
        const resJson = JSON.stringify(
          ev.type === 'gate_resolved'
            ? { choice: p.choice ?? null, resolvedBy: 'local-owner' }
            : { reason: p.reason ?? ev.type },
        );
        prepared(tx, 'UPDATE gates SET status = ?, resolution_json = COALESCE(resolution_json, ?), resolved_at = COALESCE(resolved_at, ?) WHERE id = ?')
          .run(status, resJson, ev.occurredAt, gateId);
      } else if (ev.type === 'task_cancelled' || ev.type === 'run_cancelled') {
        const runId = (p.runId as string | undefined) ?? ev.runId;
        const taskId = (p.taskId as string | undefined) ?? ev.taskId;
        if (ev.type === 'run_cancelled' && runId) {
          prepared(tx, "UPDATE gates SET status = 'cancelled', resolved_at = ? WHERE status = 'open' AND run_id = ?").run(ev.occurredAt, runId);
        } else if (taskId) {
          prepared(tx, "UPDATE gates SET status = 'cancelled', resolved_at = ? WHERE status = 'open' AND task_id = ?").run(ev.occurredAt, taskId);
        }
      }
    }
  }

  private linkThreadsToTasksInTx(tx: DatabaseSync, state: KernelState, events: readonly DomainEvent[]): void {
    for (const ev of events) {
      const p = ev.payload;
      const taskId = (ev.taskId ?? (p.taskId as string | undefined) ?? (p.task as { id?: string } | undefined)?.id ?? (p.run as { taskId?: string } | undefined)?.taskId);
      if (!taskId) continue;
      const threadId = ev.threadId ?? (p.threadId as string | undefined);
      const candidateThread = threadId ?? `thr_${taskId}`;
      prepared(tx, 'INSERT OR IGNORE INTO threads (id, task_id, created_at, updated_at) VALUES (?, ?, ?, ?)').run(
        candidateThread,
        state.tasks.has(taskId) ? taskId : null,
        ev.occurredAt,
        ev.occurredAt,
      );
      prepared(tx, 'UPDATE threads SET task_id = ?, updated_at = ? WHERE id = ? AND task_id IS NULL').run(
        state.tasks.has(taskId) ? taskId : null,
        ev.occurredAt,
        candidateThread,
      );
    }
  }

  private publishToBroker(events: readonly DomainEvent[]): void {
    if (events.length === 0 || this.subscribers.size === 0) return;
    for (const ev of events) {
      for (const buf of this.subscribers) {
        try {
          buf.offer(ev);
        } catch {}
      }
    }
  }

  private matchesSubscriptionFilter(ev: DomainEvent, f: SubscriptionFilter): boolean {
    if (f.threadId && (ev.threadId ?? (ev.payload.threadId as string | undefined)) !== f.threadId) return false;
    if (f.runId && (ev.runId ?? (ev.payload.runId as string | undefined)) !== f.runId) return false;
    if (f.taskId) {
      const p = ev.payload;
      const candidate =
        ev.taskId ??
        (p.taskId as string | undefined) ??
        (p.task as { id?: string } | undefined)?.id ??
        (p.run as { taskId?: string } | undefined)?.taskId ??
        (ev.runId ? this.kernelState.runs.get(ev.runId)?.taskId : undefined);
      if (candidate !== f.taskId) return false;
    }
    return true;
  }

  subscribeEvents(req: { afterSeq: number; threadId?: string; taskId?: string; runId?: string }): BoundedEventBuffer {
    const maxSeqAtSubscribe = Number(
      (prepared(this.db, 'SELECT COALESCE(MAX(seq), 0) AS s FROM events').get() as { s: number }).s,
    );
    const filter: SubscriptionFilter = {
      ...(req.threadId !== undefined ? { threadId: req.threadId } : {}),
      ...(req.taskId !== undefined ? { taskId: req.taskId } : {}),
      ...(req.runId !== undefined ? { runId: req.runId } : {}),
    };

    let buf!: BoundedEventBuffer;
    buf = new BoundedEventBuffer({
      epoch: this.cfg.epoch,
      maxBufferedEvents: this.cfg.maxBufferedEvents,
      maxBufferedBytes: this.cfg.maxBufferedBytes,
      filter: (ev) => this.matchesSubscriptionFilter(ev, filter),
      onDispose: (b) => {
        this.subscribers.delete(b);
      },
    });
    this.subscribers.add(buf);

    let cursor = req.afterSeq;
    let guard = 0;
    while (cursor < maxSeqAtSubscribe && guard < 10_000) {
      guard += 1;
      let page;
      try {
        page = this.eventStore.pageEvents({
          afterSeq: cursor,
          limit: 500,
          byteBudget: 4 * 1024 * 1024,
          ...(req.threadId !== undefined ? { threadId: req.threadId } : {}),
        });
      } catch {
        break;
      }
      for (const ev of page.events) {
        if (ev.seq === undefined || ev.seq > maxSeqAtSubscribe) continue;
        if (ev.type === 'reconcile_required' && ev.payload.type === 'snapshot_required') continue;
        buf.offer(ev);
        if (buf.overflowed) break;
      }
      if (buf.overflowed) break;
      if (page.events.length === 0) break;
      const lastSeq = page.events[page.events.length - 1]!.seq ?? cursor;
      cursor = Math.max(cursor, lastSeq);
      if (!page.hasMore) break;
    }

    return buf;
  }

  subscribeLive(req: { bindingId?: string; taskId?: string; threadId?: string; runId?: string }): AsyncIterable<LiveStreamFrame> {
    return this.liveStreamHub.subscribe({
      ...(req.bindingId !== undefined ? { bindingId: req.bindingId } : {}),
      ...(req.taskId !== undefined ? { taskId: req.taskId } : {}),
      ...(req.runId !== undefined ? { runId: req.runId } : {}),
      ...(req.threadId !== undefined ? { threadId: req.threadId } : {}),
    });
  }

  // ---- Control API methods (return shapes validated by coreControlSpecs.response) ----

  health(): Record<string, unknown> {
    return {
      ok: !this.stopping && this.dbIntegrityCheck === 'ok',
      epoch: this.cfg.epoch,
      pid: process.pid,
      version: '0.0.0-m0',
      uptimeMs: Math.max(0, Date.now() - (this.startedAtMs || Date.now())),
      pendingRpcRequests: this.metricsMonitor.pendingRpcRequests,
      overloaded: this.metricsMonitor.isOverloaded(),
      dbQuickCheck: this.dbIntegrityCheck,
      integrityCheck: this.dbIntegrityCheck,
      activeBindings: this.localSessionHost.activeCount,
      outboxPending: this.pendingOutboxCount,
    };
  }

  metrics(): Record<string, unknown> {
    return {
      ...this.metricsMonitor.snapshot(),
      epoch: this.cfg.epoch,
      activeSubscriptions: this.activeSubscriptionCount,
      liveSubscriptionsActive: this.activeLiveSubscriptionCount,
      activeSupervisions: this.autonomySupervisorStats.activeSupervisions,
      activeVerificationJobs: this.autonomySupervisorStats.activeVerificationJobs,
      activeBindings: this.localSessionHost.activeCount,
      outboxPending: this.pendingOutboxCount,
      runningJobs: this.runningJobCount,
      dispatcher: this.dispatcher ? { ...this.dispatcher.metrics, inFlight: this.dispatcher.inFlightCount } : null,
    };
  }

  createTask(req: { commandId?: string; spec: TaskSpec }): { taskId: string; status: TaskStatus } {
    if (this.stopping) {
      throw new DomainErrorException('CANCELLED', 'daemon is shutting down', { reasonCode: 'daemon_stopping', retryable: true });
    }
    if (this.metricsMonitor.isOverloaded()) {
      throw new DomainErrorException('INFRA_ERROR', 'daemon overloaded: refusing new task creation', {
        reasonCode: 'daemon_overloaded',
        retryable: true,
      });
    }
    const spec = TaskSpecSchema.parse(req.spec);
    const taskId = shortId('task_', 8);
    this.taskSpecs.set(taskId, spec);

    this.submitKernelCommand({
      commandId: req.commandId ?? shortId('tcmd_', 12),
      type: 'task.create',
      payload: {
        taskId,
        title: spec.title,
        objective: spec.objective,
        autonomyProfile: spec.autonomyProfile,
        budget: spec.budget,
        ...(spec.acceptanceContract !== undefined ? { acceptanceContract: spec.acceptanceContract } : {}),
        ...(spec.cwd !== undefined ? { cwd: spec.cwd } : {}),
        ...(spec.driverKind !== undefined ? { driverKind: spec.driverKind } : {}),
      },
    });

    const t = this.kernelState.tasks.get(taskId);
    return { taskId, status: t?.status ?? 'ready' };
  }

  listTasks(req: { status?: TaskStatus; limit: number }): { tasks: Task[] } {
    const rows = req.status
      ? prepared(this.db, 'SELECT * FROM tasks WHERE status = ? ORDER BY updated_at DESC LIMIT ?').all(req.status, req.limit)
      : prepared(this.db, 'SELECT * FROM tasks ORDER BY updated_at DESC LIMIT ?').all(req.limit);
    return { tasks: (rows as Array<Record<string, unknown>>).map((r) => this.rowToApiTask(r)) };
  }

  private deepCloneJson<T>(value: T): T {
    return JSON.parse(JSON.stringify(value === undefined ? null : value)) as T;
  }

  getKernelOpenGatesMerged(): Array<Record<string, unknown>> {
    const out: Array<Record<string, unknown>> = [];
    for (const g of this.kernelState.gates.values()) {
      if (g.status !== 'open') continue;
      out.push(this.deepCloneJson({
        id: g.id,
        gateId: g.id,
        taskId: g.taskId ?? null,
        runId: g.runId ?? null,
        status: g.status,
        title: g.title ?? 'Approval required',
        revision: g.revision,
        openedAt: g.openedAt,
        ...(g.actionDigest !== undefined ? { actionDigest: g.actionDigest } : {}),
      }));
    }
    return out;
  }

  getKernelRunSummariesByTask(): Record<string, Array<Record<string, unknown>>> {
    const byTask: Record<string, Array<Record<string, unknown>>> = {};
    const runs = [...this.kernelState.runs.values()].sort((a, b) => b.startedAt - a.startedAt);
    for (const r of runs) {
      const arr = byTask[r.taskId] ?? [];
      if (arr.length < 5) {
        arr.push({
          id: r.id,
          status: r.status,
          startedAt: r.startedAt,
          endedAt: r.endedAt ?? null,
          lastOutcome: r.lastOutcome ?? null,
          lastError: r.lastError ?? null,
        });
      }
      byTask[r.taskId] = arr;
    }
    return byTask;
  }

  getAutonomyLedgerSnapshot(taskId: string): Record<string, unknown> {
    const task = this.kernelState.tasks.get(taskId);
    if (!task) {
      throw new DomainErrorException('NOT_FOUND', `task ${taskId} not found`, { reasonCode: 'task_not_found' });
    }
    const runs = [...this.kernelState.runs.values()].filter((r) => r.taskId === taskId).sort((a, b) => b.startedAt - a.startedAt);
    const activeRun = runs.find((r) => r.status === 'running' || r.status === 'waiting_human' || r.status === 'paused');
    const activeRunId = activeRun?.id ?? task.activeRunId ?? null;
    const workUnits = [...this.kernelState.workUnits.values()].filter((w) => w.taskId === taskId);
    const hypotheses = [...this.kernelState.hypotheses.values()]
      .filter((h) => h.taskId === taskId)
      .sort((a, b) => b.updatedAt - a.updatedAt);
    const decisions = [...this.kernelState.decisions.values()]
      .filter((d) => d.taskId === taskId)
      .sort((a, b) => b.createdAt - a.createdAt);
    const bindings = [...this.kernelState.bindings.values()]
      .filter((b) => b.taskId === taskId)
      .map((b) => ({
        id: b.id,
        threadId: b.threadId ?? null,
        taskId: b.taskId ?? null,
        runId: b.runId ?? null,
        driverKind: b.driverKind ?? null,
        status: b.status,
      }));
    const plan = this.kernelState.plans.get(taskId) ?? null;
    const budget = this.kernelState.budgets.get(taskId) ?? null;
    return this.deepCloneJson({
      activeRunId,
      plan,
      workUnits,
      hypotheses,
      decisions,
      budget,
      bindings,
      steerQueue: {
        activeRunId,
        queuedCount: activeRunId !== null ? (this.queuedPrompts.get(activeRunId)?.length ?? 0) : 0,
        turnInFlight: activeRunId !== null ? this.isRunTurnInFlight(activeRunId) : false,
      },
    });
  }

  getTask(req: { taskId: string }): { task: Task; recentRuns: unknown[]; openGates: unknown[] } {
    const row = prepared(this.db, 'SELECT * FROM tasks WHERE id = ?').get(req.taskId) as Record<string, unknown> | undefined;
    if (!row) {
      throw new DomainErrorException('NOT_FOUND', `task ${req.taskId} not found`, { reasonCode: 'task_not_found' });
    }
    const task = this.rowToApiTask(row);

    const runs = [...this.kernelState.runs.values()]
      .filter((r) => r.taskId === req.taskId)
      .sort((a, b) => b.startedAt - a.startedAt)
      .slice(0, 20)
      .map((r) => this.enrichRunForApi(r));

    const gateRows = prepared(this.db, "SELECT * FROM gates WHERE task_id = ? AND status = 'open' ORDER BY opened_at DESC")
      .all(req.taskId) as Array<Record<string, unknown>>;
    const openGates = gateRows.map((g) => ({
      gateId: String(g.id),
      id: String(g.id),
      taskId: g.task_id,
      runId: g.run_id,
      kind: g.kind,
      title: g.title,
      status: g.status,
      choices: JSON.parse(String(g.choices_json ?? '[]')),
      openedAt: g.opened_at,
      revision: this.kernelState.gates.get(String(g.id))?.revision ?? 1,
    }));

    return { task, recentRuns: runs, openGates };
  }

  private rowToApiTask(row: Record<string, unknown>): Task {
    const id = String(row.id);
    const spec = this.getOrRebuildSpec({
      id,
      title: String(row.title),
      objective: String(row.objective),
      status: row.status as TaskStatus,
      autonomyProfile: row.autonomy_profile as TaskRecord['autonomyProfile'],
      budget: JSON.parse(String(row.budget_json ?? '{}')),
      createdAt: Number(row.created_at),
      updatedAt: Number(row.updated_at),
    });
    const parsed = TaskSpecSchema.parse({
      ...spec,
      title: String(row.title),
      objective: String(row.objective),
      autonomyProfile: row.autonomy_profile,
      budget: JSON.parse(String(row.budget_json ?? '{}')),
    });
    const terminalAt = row.terminal_at === null || row.terminal_at === undefined ? undefined : Number(row.terminal_at);
    return {
      id,
      title: String(row.title),
      objective: String(row.objective),
      status: row.status as TaskStatus,
      autonomyProfile: row.autonomy_profile as Task['autonomyProfile'],
      budget: parsed.budget,
      spec: parsed,
      createdAt: Number(row.created_at),
      updatedAt: Number(row.updated_at),
      ...(terminalAt !== undefined ? { terminalAt } : {}),
    };
  }

  private enrichRunForApi(r: RunRecord): Record<string, unknown> {
    if (isTerminalRunStatus(r.status)) {
      const hit = this.terminalRunApiCache.get(r.id);
      if (hit) return hit;
    }
    const out: Record<string, unknown> = {
      id: r.id,
      runId: r.id,
      taskId: r.taskId,
      status: r.status,
      generation: r.generation,
      startedAt: r.startedAt,
      updatedAt: r.updatedAt,
      ...(r.endedAt !== undefined ? { endedAt: r.endedAt } : {}),
      ...(r.lastError !== undefined ? { lastError: r.lastError } : {}),
    };
    const ckptRow = prepared(this.db, "SELECT payload_json, tree_hash FROM events WHERE run_id = ? AND type = 'checkpoint_created' ORDER BY seq DESC LIMIT 1")
      .get(r.id) as { payload_json: string; tree_hash: string | null } | undefined;
    let ckptPayload: Record<string, unknown> = {};
    if (ckptRow) {
      try { ckptPayload = JSON.parse(ckptRow.payload_json) as Record<string, unknown>; } catch {}
    }
    const ws = this.runWorkspace.get(r.id);
    const wtRow = prepared(this.db, "SELECT root_path, base_sha, branch FROM worktrees WHERE owner_task_id = ? AND status != 'removed' ORDER BY updated_at DESC LIMIT 1")
      .get(r.taskId) as { root_path: string; base_sha: string; branch: string } | undefined;
    const bindingRow = prepared(this.db, 'SELECT session_file_path FROM session_bindings WHERE task_id = ? ORDER BY updated_at DESC LIMIT 1')
      .get(r.taskId) as { session_file_path: string | null } | undefined;

    const worktreePath =
      (typeof ckptPayload.worktreePath === 'string' && ckptPayload.worktreePath) ||
      ws?.worktreePath ||
      wtRow?.root_path;
    const checkpointTreeHash =
      (typeof ckptPayload.treeHash === 'string' && ckptPayload.treeHash) || ckptRow?.tree_hash || undefined;
    const checkpointCommitOid =
      (typeof ckptPayload.checkpointCommitOid === 'string' && ckptPayload.checkpointCommitOid) ||
      (typeof ckptPayload.commitOid === 'string' && ckptPayload.commitOid) ||
      undefined;
    const sessionFilePath =
      (typeof ckptPayload.sessionFilePath === 'string' && ckptPayload.sessionFilePath) ||
      bindingRow?.session_file_path ||
      undefined;

    if (worktreePath) out.worktreePath = worktreePath;
    if (checkpointTreeHash) out.checkpointTreeHash = checkpointTreeHash;
    if (checkpointCommitOid) out.checkpointCommitOid = checkpointCommitOid;
    if (typeof ckptPayload.diffStat === 'string') out.diffStat = ckptPayload.diffStat;
    if (sessionFilePath) out.sessionFilePath = sessionFilePath;
    if (wtRow?.branch) out.branch = wtRow.branch;
    const verRow = prepared(this.db, "SELECT payload_json FROM events WHERE run_id = ? AND type = 'verification_completed' ORDER BY seq DESC LIMIT 1").get(r.id) as { payload_json: string } | undefined;
    if (verRow) {
      try {
        const vp = JSON.parse(verRow.payload_json) as Record<string, unknown>;
        out.verification = {
          status: vp.status,
          round: vp.round,
          treeHash: vp.treeHash,
          ...(vp.gateVerdict !== undefined ? { gateVerdict: vp.gateVerdict } : {}),
          ...(vp.failureSignature !== undefined ? { failureSignature: vp.failureSignature } : {}),
          ...(vp.triageCategory !== undefined ? { triageCategory: vp.triageCategory } : {}),
          ...(vp.criteriaPassed !== undefined ? { criteriaPassed: vp.criteriaPassed, criteriaTotal: vp.criteriaTotal } : {}),
        };
      } catch {}
    }
    if (isTerminalRunStatus(r.status)) {
      if (this.terminalRunApiCache.size > 2_000) this.terminalRunApiCache.clear();
      this.terminalRunApiCache.set(r.id, out);
    }
    return out;
  }

  async cancelTask(req: { taskId: string; reason?: string }): Promise<{ taskId: string; status: TaskStatus; cancelled: boolean }> {
    const existing = this.kernelState.tasks.get(req.taskId);
    if (!existing) {
      throw new DomainErrorException('NOT_FOUND', `task ${req.taskId} not found`, { reasonCode: 'task_not_found' });
    }
    const activeRuns = [...this.kernelState.runs.values()].filter(
      (r) => r.taskId === req.taskId && !isTerminalRunStatus(r.status),
    );
    for (const r of activeRuns) {
      this.submitKernelCommand({
        type: 'run.cancel',
        payload: { runId: r.id, reason: req.reason ?? 'task cancelled' },
      });
    }
    if (activeRuns.length === 0 && !isTerminalTaskStatus(existing.status)) {
      this.persistStandaloneDomainEvent(
        'task_status_changed',
        { taskId: req.taskId, status: 'cancelled', reason: req.reason ?? 'cancelled by user' },
        { taskId: req.taskId },
      );
    }
    this.cancelGateWaitersForRunOrTask({ taskId: req.taskId });
    for (const b of this.localSessionHost.listActive().filter((x) => x.taskId === req.taskId)) {
      await this.localSessionHost.closeBinding(b.bindingId, { park: false });
    }
    const finalStatus = this.kernelState.tasks.get(req.taskId)?.status ?? existing.status;
    return { taskId: req.taskId, status: finalStatus, cancelled: finalStatus === 'cancelled' };
  }

  async cancelRun(req: { runId: string; reason?: string }): Promise<{ runId: string; status: string; cancelled: boolean }> {
    const run = this.kernelState.runs.get(req.runId);
    if (!run) {
      throw new DomainErrorException('NOT_FOUND', `run ${req.runId} not found`, { reasonCode: 'run_not_found' });
    }
    this.submitKernelCommand({
      type: 'run.cancel',
      payload: { runId: req.runId, ...(req.reason !== undefined ? { reason: req.reason } : {}) },
    });
    this.cancelGateWaitersForRunOrTask({ runId: req.runId });
    void this.localSessionHost.interruptRun(req.runId, req.reason ?? 'cancelled').catch(() => {});
    const after = this.kernelState.runs.get(req.runId);
    return { runId: req.runId, status: after?.status ?? 'cancelled', cancelled: after?.status === 'cancelled' };
  }

  resumeRun(req: { runId: string; reason?: string }): { runId: string; status: string } {
    this.terminalRunApiCache.delete(req.runId);
    if (!this.kernelState.runs.has(req.runId)) {
      throw new DomainErrorException('NOT_FOUND', `run ${req.runId} not found`, { reasonCode: 'run_not_found' });
    }
    this.submitKernelCommand({
      type: 'run.resume',
      payload: { runId: req.runId, ...(req.reason !== undefined ? { reason: req.reason } : {}) },
    });
    return { runId: req.runId, status: this.kernelState.runs.get(req.runId)?.status ?? 'running' };
  }

  async submitPrompt(req: {
    commandId?: string;
    taskId?: string;
    threadId?: string;
    runId?: string;
    text: string;
    mode?: 'auto' | 'steer' | 'interrupt';
  }): Promise<{ localPromptId: string; status: string; logicalTurnKey?: string; runId: string; queuedCount?: number }> {
    if (this.stopping) {
      throw new DomainErrorException('CANCELLED', 'daemon is shutting down', { reasonCode: 'daemon_stopping', retryable: true });
    }

    let targetRun: RunRecord | undefined;
    if (req.runId) {
      targetRun = this.kernelState.runs.get(req.runId);
      if (!targetRun) throw new DomainErrorException('NOT_FOUND', `run ${req.runId} not found`, { reasonCode: 'run_not_found' });
    } else if (req.taskId) {
      if (!this.kernelState.tasks.has(req.taskId)) {
        throw new DomainErrorException('NOT_FOUND', `task ${req.taskId} not found`, { reasonCode: 'task_not_found' });
      }
      targetRun = [...this.kernelState.runs.values()]
        .filter((r) => r.taskId === req.taskId && r.status === 'running')
        .sort((a, b) => b.startedAt - a.startedAt)[0];
      if (!targetRun) {
        const newRunId = shortId('run_', 10);
        const task = this.kernelState.tasks.get(req.taskId)!;
        if (isTerminalTaskStatus(task.status) && task.status !== 'failed') {
          throw new DomainErrorException('INVALID_INPUT', `task ${req.taskId} is in terminal status '${task.status}'`, { reasonCode: 'task_terminal' });
        }
        this.submitKernelCommand({ type: 'run.start', payload: { taskId: req.taskId, runId: newRunId } });
        targetRun = this.kernelState.runs.get(newRunId)!;
      }
    } else if (req.threadId) {
      targetRun = [...this.kernelState.runs.values()]
        .filter((r) => r.status === 'running' && this.taskMatchesThread(r.taskId, req.threadId!))
        .sort((a, b) => b.startedAt - a.startedAt)[0];
    }

    if (!targetRun) {
      throw new DomainErrorException('INVALID_INPUT', 'prompt.submit requires taskId, runId, or threadId of an active run');
    }

    const mode = req.mode ?? 'auto';
    const localPromptId = shortId('lp_', 8);
    const runId = targetRun.id;

    if (mode === 'interrupt') {
      for (const b of this.localSessionHost.findByRun(runId)) this.suppressNextSettle.add(b.bindingId);
      await this.localSessionHost.interruptRun(runId, 'user interrupt for new prompt').catch(() => {});
      return this.dispatchKernelPromptToRun({ runId, taskId: targetRun.taskId, text: req.text, ...(req.commandId ? { commandId: req.commandId } : {}), ...(req.threadId ? { threadId: req.threadId } : {}), localPromptId });
    }

    if (this.isRunTurnInFlight(runId)) {
      if (mode === 'steer') {
        const live = this.localSessionHost.findByRun(runId)[0];
        if (live) {
          try {
            const sr = await live.handle.steer({ text: req.text, localPromptId }, new AbortController().signal);
            if (sr.kind === 'injected') {
              this.persistStandaloneDomainEvent('prompt_sent', {
                promptId: localPromptId, logicalTurnKey: `steer_${crypto.randomUUID().slice(0, 8)}`, steered: true,
                textPreview: req.text.slice(0, 120), runId, taskId: targetRun.taskId,
              }, { taskId: targetRun.taskId, runId });
              return { localPromptId, status: 'steered', runId };
            }
          } catch {}
        }
      }

      const list = this.queuedPrompts.get(runId) ?? [];
      list.push({ text: req.text, localPromptId, taskId: targetRun.taskId, queuedAt: Date.now() });
      this.queuedPrompts.set(runId, list);
      this.persistStandaloneDomainEvent('prompt_queued', {
        promptId: localPromptId, logicalTurnKey: `q_${localPromptId}`, text: req.text, runId, taskId: targetRun.taskId,
      }, { taskId: targetRun.taskId, runId });
      return { localPromptId, status: 'queued', runId, queuedCount: list.length };
    }

    return this.dispatchKernelPromptToRun({
      runId,
      taskId: targetRun.taskId,
      text: req.text,
      localPromptId,
      ...(req.commandId !== undefined ? { commandId: req.commandId } : {}),
      ...(req.threadId !== undefined ? { threadId: req.threadId } : {}),
    });
  }

  private dispatchKernelPromptToRun(input: {
    runId: string;
    taskId: string;
    text: string;
    commandId?: string;
    threadId?: string;
    localPromptId?: string;
  }): { localPromptId: string; status: string; logicalTurnKey?: string; runId: string; dispatched: boolean; budgetExhausted?: boolean } {
    const res = this.submitKernelCommand({
      commandId: input.commandId ?? shortId('psub_', 12),
      type: 'prompt.submit',
      payload: {
        runId: input.runId,
        taskId: input.taskId,
        text: input.text,
        ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
      },
    });

    let promptId = input.localPromptId ?? '';
    let logicalTurnKey: string | undefined;
    let budgetExhausted = false;
    for (const ev of res.events) {
      if (ev.type === 'prompt_intent') {
        promptId = String(ev.payload.promptId ?? '');
        logicalTurnKey = String(ev.payload.logicalTurnKey ?? '');
      }
      if (ev.type === 'budget_exhausted') budgetExhausted = true;
    }
    if (!logicalTurnKey) {
      const pendingOutbox = prepared(this.db, "SELECT dedupe_key, payload_json FROM outbox WHERE run_id = ? AND kind = 'prompt.deliver' ORDER BY created_at DESC LIMIT 1")
        .get(input.runId) as { dedupe_key: string; payload_json: string } | undefined;
      if (pendingOutbox) {
        logicalTurnKey = pendingOutbox.dedupe_key;
        try { promptId = promptId || String((JSON.parse(pendingOutbox.payload_json) as { promptId?: string }).promptId ?? ''); } catch {}
      }
    }
    let dispatched = false;
    if (logicalTurnKey) {
      const row = prepared(this.db, "SELECT id FROM outbox WHERE dedupe_key = ? AND kind = 'prompt.deliver' AND status IN ('pending', 'leased', 'done')").get(logicalTurnKey) as { id: string } | undefined;
      dispatched = Boolean(row);
    }
    return {
      localPromptId: promptId || shortId('lp_', 8),
      status: logicalTurnKey && dispatched ? 'accepted' : 'queued',
      ...(logicalTurnKey !== undefined ? { logicalTurnKey } : {}),
      runId: input.runId,
      dispatched,
      ...(budgetExhausted ? { budgetExhausted: true } : {}),
    };
  }

  private isRunTurnInFlight(runId: string): boolean {
    for (const b of this.localSessionHost.findByRun(runId)) {
      if (this.busyBindingIds.has(b.bindingId)) return true;
    }
    return false;
  }

  private hasQueuedPrompts(runId: string): boolean {
    return (this.queuedPrompts.get(runId)?.length ?? 0) > 0;
  }

  private flushQueuedPrompts(runId: string): void {
    const list = this.queuedPrompts.get(runId);
    if (!list || list.length === 0) return;
    this.queuedPrompts.delete(runId);
    const run = this.kernelState.runs.get(runId);
    if (!run || isTerminalRunStatus(run.status)) return;
    const merged = list
      .map((item, i) => (list.length > 1 ? `--- Follow-up instruction ${i + 1} ---\n${item.text}` : item.text))
      .join('\n\n');
    this.dispatchKernelPromptToRun({ runId, taskId: run.taskId, text: merged });
  }

  private waitForNextSettle(runId: string, timeoutMs: number): Promise<{ binding: ManagedBinding; event: RuntimeEvent }> {
    return new Promise((resolve, reject) => {
      const entry = {
        resolve: (v: { binding: ManagedBinding; event: RuntimeEvent }) => {
          clearTimeout(entry.timer);
          this.removeSettleWaiter(runId, entry);
          resolve(v);
        },
        reject: (e: Error) => {
          clearTimeout(entry.timer);
          this.removeSettleWaiter(runId, entry);
          reject(e);
        },
        timer: setTimeout(() => {
          this.removeSettleWaiter(runId, entry);
          reject(new Error(`waitForNextSettle timeout after ${timeoutMs}ms for run ${runId}`));
        }, timeoutMs),
      };
      entry.timer.unref?.();
      const set = this.settleWaiters.get(runId) ?? new Set();
      set.add(entry);
      this.settleWaiters.set(runId, set);
    });
  }

  private removeSettleWaiter(runId: string, entry: { resolve: unknown; reject: unknown; timer: ReturnType<typeof setTimeout> }): void {
    const set = this.settleWaiters.get(runId);
    if (!set) return;
    for (const e of set) {
      if (e.timer === entry.timer) set.delete(e);
    }
    if (set.size === 0) this.settleWaiters.delete(runId);
  }

  private resolveSettleWaiters(runId: string, binding: ManagedBinding, ev: RuntimeEvent): void {
    const set = this.settleWaiters.get(runId);
    if (!set || set.size === 0) return;
    for (const e of set) e.resolve({ binding, event: ev });
  }

  private rejectAllSettleWaiters(err: Error, runId?: string): void {
    const targets = runId ? [runId] : [...this.settleWaiters.keys()];
    for (const id of targets) {
      const set = this.settleWaiters.get(id);
      if (!set) continue;
      for (const e of set) e.reject(err);
    }
  }

  private openInternalManualGate(input: { taskId: string; runId: string; title: string; choices: string[]; actionDigest?: string }): Promise<{ gateId: string; choice: string | null }> {
    const gateId = `gate_${crypto.randomUUID().slice(0, 12)}`;
    this.persistStandaloneDomainEvent('gate_opened', {
      gateId, title: input.title, revision: 1, choices: input.choices, kind: 'acceptance', taskId: input.taskId, runId: input.runId,
      ...(input.actionDigest !== undefined ? { actionDigest: input.actionDigest } : {}),
    }, { taskId: input.taskId, runId: input.runId });

    let resolveFn!: (r: PermissionOrUserResponse) => void;
    const promise = new Promise<PermissionOrUserResponse>((resolve) => { resolveFn = resolve; });
    const timer = setTimeout(() => this.expireGate(gateId), this.cfg.gateTimeoutMs);
    timer.unref?.();
    this.gateWaiters.set(gateId, {
      promise, resolve: resolveFn, timer, taskId: input.taskId, runId: input.runId,
    });
    return promise.then((res) => ({ gateId, choice: res.outcome === 'selected' ? res.optionId : null }));
  }

  assertGateActionApproved(gateId: string, expectedActionObj: unknown): void {
    const gate = this.kernelState.gates.get(gateId);
    if (!gate || gate.status !== 'resolved') {
      throw new DomainErrorException('POLICY_DENIED', `gate ${gateId} is not resolved`, { reasonCode: 'gate_not_resolved' });
    }
    if (gate.actionDigest) {
      const expectedDigest = actionDigestOf(expectedActionObj);
      if (gate.actionDigest !== expectedDigest) {
        throw new DomainErrorException('VERSION_CONFLICT', 'gate actionDigest does not match action being executed', { reasonCode: 'gate_action_digest_mismatch' });
      }
    }
  }

  private handleOutcomeReportFromTool(report: OutcomeReport, bindingId: string): void {
    const managed = this.localSessionHost.get(bindingId);
    if (!managed) throw new Error(`unknown binding ${bindingId} for wb_outcome_report`);
    this.outcomeReports.set(managed.runId, report);
    this.persistStandaloneDomainEvent('outcome_reported', { taskId: managed.taskId, runId: managed.runId, report }, {
      taskId: managed.taskId, runId: managed.runId, threadId: managed.threadId,
    });
  }

  private handleHypothesisFromTool(input: { statement: string; status: string }, bindingId: string): string {
    const managed = this.localSessionHost.get(bindingId);
    if (!managed) throw new Error(`unknown binding ${bindingId} for wb_hypothesis_record`);
    const res = this.submitKernelCommand({
      type: 'hypothesis.record',
      payload: { taskId: managed.taskId, statement: input.statement, status: input.status },
    });
    for (const e of res.events) {
      if (e.type === 'hypothesis_recorded') {
        const h = (e.payload.hypothesis as { id?: string } | undefined)?.id;
        if (h) return h;
      }
    }
    return 'recorded';
  }

  private getProtectedPathsForTask(taskId: string): string[] {
    const spec = this.taskSpecs.get(taskId);
    const set = new Set<string>();
    if (spec?.acceptanceContract) for (const p of collectProtectedPaths(spec.acceptanceContract)) set.add(p);
    const metaP = spec?.metadata?.protectedPaths;
    if (Array.isArray(metaP)) for (const p of metaP) if (typeof p === 'string' && p) set.add(p);
    return [...set].sort();
  }

  freezeProtectedPaths(taskId: string, worktreePath: string, relativePaths: string[]): void {
    const literal = relativePaths.filter((p) => !p.includes('*'));
    const manifest = buildProtectedManifest(worktreePath, literal);
    saveProtectedManifest(this.cfg.stateDir, taskId, manifest);
  }

  getProtectedManifestBaselineHash(taskId: string, relPath: string): string | undefined {
    return loadProtectedManifest(this.cfg.stateDir, taskId)?.files[relPath];
  }

  private getRejectedHypothesesForTask(taskId: string, limit: number): string[] {
    const out: string[] = [];
    for (const h of [...this.kernelState.hypotheses.values()].reverse()) {
      if (h.taskId === taskId && h.status === 'rejected') out.push(`${h.statement}${h.note ? ` -> ${h.note.slice(0, 120)}` : ''}`);
      if (out.length >= limit) break;
    }
    return out;
  }

  private taskMatchesThread(taskId: string, threadId: string): boolean {
    const row = prepared(this.db, 'SELECT task_id FROM threads WHERE id = ?').get(threadId) as { task_id: string | null } | undefined;
    return row?.task_id === taskId;
  }

  resolveGate(req: {
    gateId: string;
    choice: string;
    note?: string;
    expectedRevision?: number;
    idempotencyKey?: string;
    actionDigest?: string;
  }): { gateId: string; status: string; resolution?: unknown } {
    const existedBefore = this.kernelState.gates.get(req.gateId);
    if (!existedBefore) {
      throw new DomainErrorException('NOT_FOUND', `gate ${req.gateId} not found`, { reasonCode: 'gate_not_found' });
    }
    if (existedBefore.actionDigest && req.actionDigest !== undefined && req.actionDigest !== existedBefore.actionDigest) {
      throw new DomainErrorException('VERSION_CONFLICT', 'gate actionDigest mismatch: approved action differs from requested digest', {
        reasonCode: 'gate_action_digest_mismatch',
      });
    }
    const commandId = req.idempotencyKey
      ? `gate_resolve_${req.idempotencyKey}`.slice(0, 190)
      : shortId('gcmd_', 12);
    const res = this.submitKernelCommand({
      commandId,
      type: 'gate.resolve',
      payload: {
        gateId: req.gateId,
        choice: req.choice,
        ...(req.expectedRevision !== undefined ? { expectedRevision: req.expectedRevision } : {}),
      },
    });

    const waiter = this.gateWaiters.get(req.gateId);
    if (waiter) {
      clearTimeout(waiter.timer);
      this.gateWaiters.delete(req.gateId);
      waiter.resolve({ outcome: 'selected', optionId: req.choice });
    }

    const gate = this.kernelState.gates.get(req.gateId);
    return {
      gateId: req.gateId,
      status: gate?.status ?? 'resolved',
      resolution: { choice: req.choice, ...(req.note !== undefined ? { note: req.note } : {}), replayed: res.replayed },
    };
  }

  // ---- Policy & Gates ----

  private evaluatePolicy(input: { cwd: string; autonomyProfile?: string; taskId?: string }, req: PolicyRequest): PolicyDecision {
    try {
      const profileParsed = AutonomyProfileSchema.safeParse(input.autonomyProfile ?? req.autonomyProfile ?? 'A2');
      const taskId = input.taskId ?? req.taskId;
      const protectedPaths = taskId ? this.getProtectedPathsForTask(taskId) : [];
      const inferredPaths: string[] = [];
      if (req.paths) inferredPaths.push(...req.paths);
      if (req.input) {
        for (const k of ['path', 'filePath', 'file_path']) {
          const v = req.input[k];
          if (typeof v === 'string' && v && !inferredPaths.includes(v)) inferredPaths.push(v);
        }
      }
      const enriched = PolicyRequestSchema.parse({
        ...req,
        ...(inferredPaths.length > 0 ? { paths: inferredPaths } : {}),
        toolKind: req.toolKind || 'bash',
        cwd: req.cwd ?? input.cwd,
        worktreeRoot: req.worktreeRoot ?? input.cwd,
        readRoots: req.readRoots ?? [input.cwd],
        writeRoots: req.writeRoots ?? [input.cwd],
        autonomyProfile: profileParsed.success ? profileParsed.data : 'A2',
        ...(protectedPaths.length > 0 ? { protectedPaths } : {}),
      });
      return this.policyEngine.evaluate(enriched);
    } catch (err) {
      return {
        decision: 'ask_user',
        reasonCode: 'policy_evaluation_failed_closed',
        ruleId: 'workbenchd-fail-closed',
        matchedSummary: `policy evaluation error: ${(err as Error).message}`.slice(0, 200),
      };
    }
  }

  private async handleDriverRequest(
    b: { taskId: string; runId: string; bindingId: string },
    req: DriverHostRequest,
  ): Promise<PermissionOrUserResponse> {
    if (req.kind === 'policy_check') {
      const decision = this.evaluatePolicy({ cwd: '' }, req.request);
      if (decision.decision === 'allow') return { outcome: 'selected', optionId: 'Approve' };
      if (decision.decision === 'deny') return { outcome: 'selected', optionId: 'Deny' };
      return { outcome: 'cancelled' };
    }

    const info = req.request;
    const gateId = info.requestId;
    const existing = this.gateWaiters.get(gateId);
    if (existing) return existing.promise;

    const title = info.title || (req.kind === 'permission' ? 'Tool approval' : 'User input required');
    const choices = info.options && info.options.length > 0 ? info.options.map((o) => o.optionId) : ['Approve', 'Deny'];

    this.persistStandaloneDomainEvent(
      'gate_opened',
      {
        gateId,
        title,
        revision: 1,
        choices,
        kind: req.kind,
        taskId: b.taskId,
        runId: b.runId,
        bindingId: b.bindingId,
      },
      { taskId: b.taskId, runId: b.runId },
    );

    let resolveFn!: (r: PermissionOrUserResponse) => void;
    const promise = new Promise<PermissionOrUserResponse>((resolve) => {
      resolveFn = resolve;
    });
    const timer = setTimeout(() => {
      this.expireGate(gateId);
    }, this.cfg.gateTimeoutMs);
    timer.unref?.();

    this.gateWaiters.set(gateId, {
      promise,
      resolve: resolveFn,
      timer,
      taskId: b.taskId,
      runId: b.runId,
      bindingId: b.bindingId,
    });
    return promise;
  }

  private expireGate(gateId: string): void {
    const w = this.gateWaiters.get(gateId);
    if (!w) return;
    clearTimeout(w.timer);
    this.gateWaiters.delete(gateId);
    try {
      this.persistStandaloneDomainEvent('gate_expired', { gateId, reason: 'timeout' }, {
        ...(w.taskId ? { taskId: w.taskId } : {}),
        ...(w.runId ? { runId: w.runId } : {}),
      });
    } catch {}
    w.resolve({ outcome: 'cancelled' });
  }

  private cancelGateWaitersForRunOrTask(scope: { runId?: string; taskId?: string }): void {
    for (const [gateId, w] of this.gateWaiters) {
      const match = scope.runId ? w.runId === scope.runId : scope.taskId ? w.taskId === scope.taskId : false;
      if (!match) continue;
      clearTimeout(w.timer);
      this.gateWaiters.delete(gateId);
      try {
        this.persistStandaloneDomainEvent('gate_cancelled', { gateId, reason: 'cancelled' }, {
          ...(w.taskId ? { taskId: w.taskId } : {}),
          ...(w.runId ? { runId: w.runId } : {}),
        });
      } catch {}
      w.resolve({ outcome: 'cancelled' });
    }
  }

  // ---- Outbox handlers & runtime event bridge ----

  private isOutboxItemCurrent(item: OutboxItemLike): boolean {
    if (this.stopping) return false;
    const row = prepared(this.db, 'SELECT status, generation FROM outbox WHERE id = ?').get(item.id) as
      | { status: string; generation: number }
      | undefined;
    if (!row || row.status !== 'leased' || row.generation !== item.generation) return false;
    if (item.kind === 'prompt.deliver') {
      const runId = item.runId ?? undefined;
      if (runId) {
        const run = this.kernelState.runs.get(runId);
        if (run && (isTerminalRunStatus(run.status) || run.status === 'cancelling')) return false;
      }
    }
    return true;
  }

  private async handleBindingAbort(effect: { payload: Record<string, unknown>; runId?: string }, _signal: AbortSignal): Promise<EffectResult> {
    const runId = effect.runId ?? String(effect.payload.runId ?? '');
    if (!runId) return { ok: true, output: { skipped: 'no runId' } };
    await this.localSessionHost.interruptRun(runId, String(effect.payload.reason ?? 'cancelled'));
    return { ok: true, output: { interrupted: runId } };
  }

  private resolveThreadIdForRun(taskId: string, payloadThreadId: unknown): string {
    if (typeof payloadThreadId === 'string' && payloadThreadId) return payloadThreadId;
    const row = prepared(this.db, 'SELECT id FROM threads WHERE task_id = ? ORDER BY created_at ASC LIMIT 1')
      .get(taskId) as { id: string } | undefined;
    return row?.id ?? `thr_${taskId}`;
  }

  private async handlePromptDeliver(
    effect: { kind: string; lane: string; dedupeKey: string; payload: Record<string, unknown>; outboxId?: string; runId?: string },
    signal: AbortSignal,
  ): Promise<EffectResult> {
    const payload = effect.payload;
    const logicalTurnKey = effect.dedupeKey || String(payload.logicalTurnKey ?? '');
    const runId = String(effect.runId ?? payload.runId ?? '');
    const taskId = String(payload.taskId ?? this.kernelState.runs.get(runId)?.taskId ?? '');
    const text = String(payload.text ?? '');

    if (!runId || !taskId || !logicalTurnKey) {
      return { ok: false, errorMessage: 'prompt.deliver missing runId/taskId/logicalTurnKey', retryable: false };
    }
    if (this.stopping || signal.aborted) {
      return { ok: false, errorMessage: 'daemon stopping before delivery', errorCode: 'CANCELLED', retryable: true };
    }

    // Non-idempotent delivery dedupe gate: once status='delivered' is committed, never deliver again even if outbox stayed leased.
    const deliveryRow = prepared(this.db, 'SELECT status FROM prompt_deliveries WHERE logical_turn_key = ?')
      .get(logicalTurnKey) as { status: string } | undefined;
    if (deliveryRow?.status === 'delivered' || this.deliveredLogicalTurns.has(logicalTurnKey)) {
      this.deliveredLogicalTurns.add(logicalTurnKey);
      return { ok: true, output: { dedupedAlreadyDelivered: true, logicalTurnKey, runId } };
    }

    const run = this.kernelState.runs.get(runId);
    if (run && TERMINAL_RUN_STATUSES_SET.has(run.status)) {
      return { ok: true, output: { skippedTerminalRun: true, logicalTurnKey, runId } };
    }

    const heartbeatIntervalMs = Math.max(500, Math.min(15_000, Math.floor(this.cfg.outboxLeaseMs / 3)));
    const heartbeatTimer = setInterval(() => {
      if (!effect.outboxId) return;
      try {
        heartbeatOutbox(this.db, effect.outboxId, this.dispatcherWorkerId, this.cfg.outboxLeaseMs, Date.now());
      } catch {}
    }, heartbeatIntervalMs);
    heartbeatTimer.unref?.();

    try {
      const spec = this.taskSpecs.get(taskId) ?? null;
      const ws = await this.ensureWorkspaceForRun(taskId, runId, spec);
      if (this.stopping || signal.aborted) {
        return { ok: false, errorMessage: 'daemon stopping during workspace preparation', errorCode: 'CANCELLED', retryable: true };
      }

      const protectedRules = this.getProtectedPathsForTask(taskId).filter((p) => !p.includes('*'));
      if (protectedRules.length > 0 && !loadProtectedManifest(this.cfg.stateDir, taskId)) {
        try {
          saveProtectedManifest(this.cfg.stateDir, taskId, buildProtectedManifest(ws.worktreePath, protectedRules));
        } catch (err) {
          this.logger('warn', `protected baseline snapshot failed for task ${taskId}: ${(err as Error).message}`);
        }
      }

      const threadId = this.resolveThreadIdForRun(taskId, payload.threadId);

      const priorSession = prepared(this.db, 'SELECT session_file_path FROM session_bindings WHERE task_id = ? AND session_file_path IS NOT NULL ORDER BY updated_at DESC LIMIT 1')
        .get(taskId) as { session_file_path: string | null } | undefined;
      const resumeSessionFile =
        priorSession?.session_file_path && fs.existsSync(priorSession.session_file_path)
          ? priorSession.session_file_path
          : undefined;

      const managed = await this.localSessionHost.openOrGet({
        taskId,
        runId,
        threadId,
        cwd: ws.worktreePath,
        ...(ws.worktreeId !== undefined ? { worktreeId: ws.worktreeId } : {}),
        autonomyProfile: spec?.autonomyProfile ?? 'A2',
        ...(spec?.metadata?.model !== undefined ? { model: String(spec.metadata.model) } : {}),
        ...(resumeSessionFile !== undefined ? { resumeSessionFile } : {}),
      });

      if (this.stopping || signal.aborted) {
        try { await this.localSessionHost.closeBinding(managed.bindingId, { park: false }); } catch {}
        return { ok: false, errorMessage: 'daemon stopping after session open', errorCode: 'CANCELLED', retryable: true };
      }

      const now = Date.now();
      const maxSeq = Number((prepared(this.db, 'SELECT COALESCE(MAX(seq),0) AS s FROM events').get() as { s: number }).s);
      const deliveryId = `pd_${sha256Hex(logicalTurnKey).slice(0, 24)}`;
      const payloadHash = sha256Hex(text);
      const marker = `wb-prompt:${logicalTurnKey}`;
      inTransaction(this.db, () => {
        prepared(this.db, 
            `INSERT INTO prompt_deliveries
             (delivery_id, thread_id, binding_id, logical_turn_key, marker, payload_hash, capsule_hash, event_from_seq, event_to_seq, constraint_version, status, created_at, updated_at)
             VALUES (?,?,?,?,?,?,?,?,?,?, 'sent_awaiting_ack', ?, ?)
             ON CONFLICT(logical_turn_key) DO UPDATE SET
               binding_id = excluded.binding_id,
               status = 'sent_awaiting_ack',
               updated_at = excluded.updated_at`,
          )
          .run(deliveryId, threadId, managed.bindingId, logicalTurnKey, marker, payloadHash, payloadHash, maxSeq, maxSeq, 1, now, now);
      });

      this.persistStandaloneDomainEvent(
        'prompt_sent',
        { promptId: String(payload.promptId ?? ''), logicalTurnKey, runId, taskId },
        { taskId, runId, threadId },
      );

      const ack = await managed.handle.send(
        {
          text,
          localPromptId: String(payload.promptId ?? ''),
          logicalTurnKey,
          metadata: { marker },
        },
        signal,
      );

      // Commit business dedupe record BEFORE returning (outbox complete happens after this in dispatcher).
      inTransaction(this.db, () => {
        prepared(this.db, "UPDATE prompt_deliveries SET status = 'delivered', last_error = NULL, updated_at = ? WHERE logical_turn_key = ?")
          .run(Date.now(), logicalTurnKey);
      });
      this.deliveredLogicalTurns.add(logicalTurnKey);

      this.persistStandaloneDomainEvent(
        'prompt_delivered',
        { promptId: ack.localPromptId, logicalTurnKey, runId, taskId },
        { taskId, runId, threadId },
      );

      if (this.hooks.afterPromptDeliveredBeforeOutboxComplete) {
        await this.hooks.afterPromptDeliveredBeforeOutboxComplete({ logicalTurnKey, runId, taskId });
      }
      if (process.env.WB_E2E_CRASH_AFTER_PROMPT_DELIVER === '1') {
        process.kill(process.pid, 'SIGKILL');
      }

      return {
        ok: true,
        output: { logicalTurnKey, runId, localPromptId: ack.localPromptId },
      };
    } catch (err) {
      const e = err as { domainCode?: string; code?: string; message?: string };
      const msg = e?.message ?? String(err);
      if (!this.stopping) this.logger('error', `prompt.deliver failed for ${logicalTurnKey}: ${msg}`);
      if (!this.stopping) {
        try {
          inTransaction(this.db, () => {
            prepared(this.db, "UPDATE prompt_deliveries SET status = 'uncertain', last_error = ?, updated_at = ? WHERE logical_turn_key = ? AND status != 'delivered'")
              .run(msg.slice(0, 512), Date.now(), logicalTurnKey);
          });
        } catch {}
      }
      return {
        ok: false,
        errorMessage: msg.slice(0, 500),
        ...(e?.domainCode || e?.code ? { errorCode: e.domainCode ?? e.code } : {}),
        retryable: !(e?.domainCode === 'POLICY_DENIED' || e?.code === 'POLICY_DENIED' || e?.domainCode === 'INVALID_INPUT'),
      };
    } finally {
      clearInterval(heartbeatTimer);
    }
  }

  private async ensureWorkspaceForRun(taskId: string, runId: string, spec: TaskSpec | null): Promise<RunWorkspaceInfo> {
    const cached = this.runWorkspace.get(runId);
    if (cached && fs.existsSync(cached.worktreePath)) return cached;

    const existingWt = prepared(this.db, "SELECT id, root_path, base_sha FROM worktrees WHERE owner_task_id = ? AND status != 'removed' ORDER BY updated_at DESC LIMIT 1")
      .get(taskId) as { id: string; root_path: string; base_sha: string } | undefined;
    if (existingWt && fs.existsSync(existingWt.root_path)) {
      const info: RunWorkspaceInfo = {
        worktreePath: existingWt.root_path,
        worktreeId: existingWt.id,
        repoRoot: spec?.cwd ? path.resolve(spec.cwd) : existingWt.root_path,
        baseSha: existingWt.base_sha,
        isolated: true,
      };
      this.runWorkspace.set(runId, info);
      return info;
    }

    const repoCwd = path.resolve(spec?.cwd ?? process.cwd());
    if (this.stopping) {
      throw new DomainErrorException('CANCELLED', 'daemon stopping before workspace setup', { reasonCode: 'daemon_stopping', retryable: true });
    }
    const useWorktree = spec?.metadata?.useWorktree !== false && spec?.metadata?.workspaceMode !== 'in-place';
    if (useWorktree) {
      try {
        const probe = await runGit(['rev-parse', '--git-dir'], { cwd: repoCwd, allowNonZero: true, timeoutMs: 10_000 });
        if (this.stopping) throw new DomainErrorException('CANCELLED', 'daemon stopping', { reasonCode: 'daemon_stopping', retryable: true });
        if (probe.exitCode === 0) {
          const wt = await createWorktree({
            repoRoot: repoCwd,
            taskId,
            branchSlug: 'task',
            baseRef: 'HEAD',
            runnerId: this.cfg.runnerId,
            stateDir: this.cfg.worktreeStateDir,
            db: this.db,
          });
          const info: RunWorkspaceInfo = {
            worktreePath: wt.rootPath,
            worktreeId: wt.worktreeId,
            repoRoot: repoCwd,
            baseSha: wt.baseSha,
            isolated: true,
          };
          this.runWorkspace.set(runId, info);
          return info;
        }
      } catch (err) {
        if (this.stopping) throw err;
        this.logger('warn', `worktree creation fell back to repo cwd ${repoCwd} for task ${taskId}: ${(err as Error).message}`);
      }
    }

    const fallback: RunWorkspaceInfo = { worktreePath: repoCwd, repoRoot: repoCwd, isolated: false };
    this.runWorkspace.set(runId, fallback);
    return fallback;
  }

  private handleRuntimeEvent(binding: ManagedBinding, ev: RuntimeEvent): void {
    if (ev.type === 'message_delta' || ev.type === 'tool_progress') {
      this.liveStreamHub.offer(binding, ev);
      return;
    }
    if (ev.type === 'turn_started') this.busyBindingIds.add(binding.bindingId);
    if (ev.type === 'turn_completed' || ev.type === 'session_settled') {
      this.liveStreamHub.flushBinding(binding.bindingId);
      if (ev.type === 'session_settled') this.busyBindingIds.delete(binding.bindingId);
    }
    if (ev.type === 'session_settled' || STREAM_BRIDGE_EVENT_TYPES.has(ev.type)) {
      try {
        if (ev.type !== 'runtime_ready') {
          const saved = this.eventStore.appendEvent({
            type: ev.type,
            payload: { ...(ev as unknown as Record<string, unknown>) },
            threadId: binding.threadId,
            runId: binding.runId,
          });
          this.kernelState = project(this.kernelState, saved);
          this.publishToBroker([saved]);
        }
      } catch (err) {
        this.logger('warn', `failed to bridge runtime event ${ev.type}: ${(err as Error).message}`);
      }
    }

    if (ev.type === 'session_settled') {
      this.resolveSettleWaiters(binding.runId, binding, ev);
      if (this.suppressNextSettle.delete(binding.bindingId)) {
        if (this.hasQueuedPrompts(binding.runId)) this.flushQueuedPrompts(binding.runId);
        return;
      }
      if (this.autonomySupervisor.isSupervising(binding.runId)) return;
      if (this.hasQueuedPrompts(binding.runId)) {
        this.flushQueuedPrompts(binding.runId);
        return;
      }
      this.autonomySupervisor.startSupervision(binding, binding.runId, binding.taskId);
    } else if (ev.type === 'runtime_exited') {
      this.busyBindingIds.delete(binding.bindingId);
    }
  }

  private handleUnexpectedSessionClose(binding: ManagedBinding): void {
    this.busyBindingIds.delete(binding.bindingId);
    this.rejectAllSettleWaiters(new Error('session process closed'), binding.runId);
    if (this.stopping) return;
    const run = this.kernelState.runs.get(binding.runId);
    if (!run || isTerminalRunStatus(run.status)) return;

    try {
      this.submitKernelCommand({
        commandId: shortId('sessfail_', 10),
        type: 'effect_failed',
        payload: {
          runId: binding.runId,
          taskId: binding.taskId,
          bindingId: binding.bindingId,
          error: 'omp session process exited unexpectedly before logical settle',
        },
      });
      this.persistStandaloneDomainEvent(
        'run_status_changed',
        { runId: binding.runId, taskId: binding.taskId, status: 'paused', reason: 'session_process_exited' },
        { taskId: binding.taskId, runId: binding.runId },
      );
      this.cancelGateWaitersForRunOrTask({ runId: binding.runId });
    } catch (err) {
      this.logger('error', `failed to record session exit for run ${binding.runId}: ${(err as Error).message}`);
    }
  }

  private async computeCheckpointForRun(input: {
    runId: string;
    taskId: string;
    binding: ManagedBinding;
    extra?: Record<string, unknown>;
  }): Promise<CheckpointSummary> {
    const { runId, taskId, binding, extra } = input;
    const ws = this.runWorkspace.get(runId) ?? await this.recoverWorkspaceInfoForRun(runId, taskId, binding);
    let treeHash = '';
    let checkpointCommitOid: string | undefined;
    let refName: string | undefined;
    let diffStat = '';

    if (ws && fs.existsSync(ws.worktreePath)) {
      if (ws.worktreeId) {
        try {
          const ckpt = await createCheckpoint({
            db: this.db,
            worktreeId: ws.worktreeId,
            taskId,
            message: `workbench checkpoint ${runId}`,
          });
          treeHash = ckpt.treeHash;
          checkpointCommitOid = ckpt.commitOid;
          refName = ckpt.refName;
        } catch (err) {
          this.logger('warn', `checkpoint commit failed, computing tree hash directly: ${(err as Error).message}`);
        }
      }
      if (!treeHash) {
        try { treeHash = await computeTreeHash(ws.worktreePath); } catch {}
      }
      try {
        const baseRef = ws.baseSha ?? 'HEAD';
        const diff = checkpointCommitOid
          ? await runGit(['diff', '--stat', baseRef, checkpointCommitOid], { cwd: ws.worktreePath, allowNonZero: true, timeoutMs: 15_000 })
          : await runGit(['diff', '--stat', baseRef], { cwd: ws.worktreePath, allowNonZero: true, timeoutMs: 15_000 });
        diffStat = diff.stdout.trim();
        if (!diffStat) {
          const st = await runGit(['status', '--short'], { cwd: ws.worktreePath, allowNonZero: true, timeoutMs: 10_000 });
          diffStat = st.stdout.trim();
        }
      } catch {}
    }

    const sessionFilePath = binding.handle.nativeRef.sessionFile ?? binding.sessionFilePath;
    const payload: Record<string, unknown> = {
      ...extra,
      taskId,
      runId,
      treeHash,
      ...(checkpointCommitOid !== undefined ? { checkpointCommitOid, commitOid: checkpointCommitOid } : {}),
      ...(refName !== undefined ? { refName } : {}),
      diffStat,
      worktreePath: ws?.worktreePath ?? binding.cwd,
      ...(sessionFilePath ? { sessionFilePath } : {}),
    };
    this.persistStandaloneDomainEvent('checkpoint_created', payload, {
      taskId, runId, threadId: binding.threadId, ...(treeHash ? { treeHash } : {}),
    });
    this.terminalRunApiCache.delete(runId);

    return {
      treeHash,
      ...(checkpointCommitOid !== undefined ? { checkpointCommitOid } : {}),
      ...(refName !== undefined ? { refName } : {}),
      diffStat,
      worktreePath: ws?.worktreePath ?? binding.cwd,
    };
  }

  private async recoverWorkspaceInfoForRun(runId: string, taskId: string, binding: ManagedBinding): Promise<RunWorkspaceInfo> {
    const wtRow = prepared(this.db, "SELECT id, root_path, base_sha FROM worktrees WHERE owner_task_id = ? AND status != 'removed' ORDER BY updated_at DESC LIMIT 1")
      .get(taskId) as { id: string; root_path: string; base_sha: string } | undefined;
    if (wtRow && fs.existsSync(wtRow.root_path)) {
      const info: RunWorkspaceInfo = {
        worktreePath: wtRow.root_path,
        worktreeId: wtRow.id,
        repoRoot: wtRow.root_path,
        baseSha: wtRow.base_sha,
        isolated: true,
      };
      this.runWorkspace.set(runId, info);
      return info;
    }
    const info: RunWorkspaceInfo = { worktreePath: binding.cwd, repoRoot: binding.cwd, isolated: false };
    this.runWorkspace.set(runId, info);
    return info;
  }
}
