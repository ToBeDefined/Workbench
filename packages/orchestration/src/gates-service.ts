import { randomUUID } from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';
import { inTransaction } from '@wb/storage/tx';
import type { Clock } from '@wb/contracts/clock';
import { systemClock } from '@wb/contracts/clock';
import { RiskClassSchema } from '@wb/contracts/policy';
import type { RiskClass } from '@wb/contracts/policy';
import {
  GateRecordSchema,
  GateResolutionSchema,
  GateTimeoutPolicySchema,
  choiceIdOf,
} from '@wb/contracts/control/gates';
import type {
  GateChoice,
  GateRecord,
  GateResolution,
  GateTimeoutPolicy,
  GateUpdatedEvent,
} from '@wb/contracts/control/gates';
import { GateTimerScheduler } from './gate-timers.js';

export type { GateRecord, GateResolution, GateChoice } from '@wb/contracts/control/gates';
export type GateUpdatedEventPayload = GateUpdatedEvent;

export type GateChangeKind = GateUpdatedEvent['changeKind'];

export interface OpenGateSpec {
  id?: string | undefined;
  taskId?: string | null | undefined;
  runId?: string | null | undefined;
  workUnitKey?: string | undefined;
  workUnitId?: string | undefined;
  gateKey?: string | undefined;
  kind?: string | undefined;
  title: string;
  summary?: string | undefined;
  choices?: GateChoice[] | undefined;
  recommended?: string | undefined;
  riskClass?: RiskClass | undefined;
  timeoutMs?: number | undefined;
  expiresAt?: number | undefined;
  timeoutPolicy?: Partial<GateTimeoutPolicy> | undefined;
  source?: string | undefined;
  sourceEndpoint?: string | undefined;
  meta?: Record<string, unknown> | undefined;
}

export interface ResolveGateInput {
  gateId: string;
  choice: string;
  note?: string | undefined;
  actorPrincipalId?: string | undefined;
  expectedRevision?: number | undefined;
  source?: string | undefined;
  sourceEndpoint?: string | undefined;
  channelKind?: string | undefined;
  idempotencyKey?: string | undefined;
}

export interface GateResolveResult {
  gateId: string;
  status: GateRecord['status'];
  resolution: GateResolution;
  gate: GateRecord;
  choice?: string | undefined;
  actorPrincipalId?: string | undefined;
  alreadyResolved: boolean;
  replayed: boolean;
}

export interface ListGatesQuery {
  status?: GateRecord['status'] | undefined;
  taskId?: string | undefined;
  runId?: string | undefined;
  limit?: number | undefined;
}

export interface GateWithdrawalInfo {
  gateId: string;
  reason: 'resolved' | 'expired' | 'cancelled';
  winningChoice?: string | undefined;
  resolution: GateResolution | null;
  gate: GateRecord;
}

export interface GateResolutionOutcome {
  outcome: 'selected' | 'cancelled' | 'timeout';
  cause: GateRecord['status'];
  choice: string | null;
  optionId?: string | null;
  reason?: string | undefined;
  resolution: GateResolution | null;
  gate: GateRecord;
}

export interface GatesServiceOptions {
  db?: DatabaseSync;
  clock?: Clock;
  now?: () => number;
  autoStartTimers?: boolean;
  maxTimerSleepMs?: number;
  idGen?: () => string;
  onGateChange?: (ev: GateUpdatedEvent) => void | Promise<void>;
  onWithdraw?: (info: GateWithdrawalInfo) => void | Promise<void>;
  onTimerError?: (err: unknown) => void;
}

interface GateRow {
  id: string;
  task_id: string | null;
  run_id: string | null;
  work_unit_key: string;
  gate_key: string;
  kind: string;
  status: string;
  title: string;
  summary: string | null;
  choices_json: string;
  recommended: string | null;
  timeout_policy_json: string;
  expires_at: number | null;
  resolution_json: string | null;
  opened_at: number;
  resolved_at: number | null;
}

export class GateServiceError extends Error {
  readonly code: string;
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly httpStatus: number;
  readonly details?: Record<string, unknown>;

  constructor(code: string, reasonCode: string, message: string, httpStatus = 400, details?: Record<string, unknown>) {
    super(message);
    this.name = 'GateServiceError';
    this.code = code;
    this.domainCode = code;
    this.reasonCode = reasonCode;
    this.httpStatus = httpStatus;
    if (details !== undefined) this.details = details;
  }
}

function parseJsonObject(raw: string | null | undefined): Record<string, unknown> {
  if (!raw) return {};
  try {
    const v: unknown = JSON.parse(raw);
    return v !== null && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

function parseChoices(raw: string): GateChoice[] {
  try {
    const v: unknown = JSON.parse(raw);
    if (!Array.isArray(v)) return [];
    return v.filter((c): c is GateChoice => typeof c === 'string' || (c !== null && typeof c === 'object' && typeof (c as { id?: unknown }).id === 'string'));
  } catch {
    return [];
  }
}

function toGateRecord(row: GateRow): GateRecord {
  const rawTimeout = parseJsonObject(row.timeout_policy_json);
  const tpParsed = GateTimeoutPolicySchema.safeParse(rawTimeout);
  const timeoutPolicy: GateTimeoutPolicy = tpParsed.success ? tpParsed.data : { timeoutAction: 'pause_safe' };
  const rcParsed = RiskClassSchema.safeParse(timeoutPolicy.riskClass);
  const riskClass: RiskClass = rcParsed.success ? rcParsed.data : 'medium';

  let resolution: GateResolution | null = null;
  if (row.resolution_json !== null) {
    const rObj = parseJsonObject(row.resolution_json);
    const rParsed = GateResolutionSchema.safeParse(rObj);
    resolution = rParsed.success
      ? rParsed.data
      : {
          choice: typeof rObj.choice === 'string' ? rObj.choice : null,
        };
  }

  const revFromResolution = resolution && typeof resolution.revision === 'number' ? resolution.revision : undefined;
  return GateRecordSchema.parse({
    id: row.id,
    taskId: row.task_id,
    runId: row.run_id,
    workUnitKey: row.work_unit_key,
    gateKey: row.gate_key,
    kind: row.kind,
    status: row.status,
    title: row.title,
    summary: row.summary,
    choices: parseChoices(row.choices_json),
    recommended: row.recommended,
    riskClass,
    timeoutPolicy,
    expiresAt: row.expires_at,
    resolution,
    openedAt: row.opened_at,
    resolvedAt: row.resolved_at,
    revision: revFromResolution ?? (row.status === 'open' ? 1 : 2),
  });
}

function toPromise<T>(fn: () => T): Promise<T> {
  try {
    return Promise.resolve(fn());
  } catch (err) {
    return Promise.reject(err);
  }
}

interface SubscriptionQueue {
  push(ev: GateUpdatedEvent): void;
  close(): void;
  [Symbol.asyncIterator](): AsyncIterator<GateUpdatedEvent>;
}

function createSubscriptionQueue(maxSize = 512): SubscriptionQueue & { done: () => boolean } {
  const items: GateUpdatedEvent[] = [];
  const pending: Array<(r: IteratorResult<GateUpdatedEvent>) => void> = [];
  let closed = false;
  return {
    push(ev) {
      if (closed) return;
      const waiter = pending.shift();
      if (waiter) {
        waiter({ done: false, value: ev });
      } else {
        items.push(ev);
        if (items.length > maxSize) items.shift();
      }
    },
    close() {
      if (closed) return;
      closed = true;
      while (pending.length) {
        const w = pending.shift()!;
        w({ done: true, value: undefined });
      }
    },
    done: () => closed,
    [Symbol.asyncIterator]() {
      return {
        next: () => {
          if (items.length > 0) return Promise.resolve({ done: false as const, value: items.shift()! });
          if (closed) return Promise.resolve({ done: true as const, value: undefined });
          return new Promise<IteratorResult<GateUpdatedEvent>>((resolve) => pending.push(resolve));
        },
        return: () => {
          this.close();
          return Promise.resolve({ done: true as const, value: undefined });
        },
      };
    },
  };
}

export class GatesService {
  readonly db: DatabaseSync;
  readonly timers: GateTimerScheduler;
  private readonly clock: Clock;
  private readonly nowFn: (() => number) | undefined;
  private readonly idGen: () => string;
  private readonly opts: GatesServiceOptions;
  private readonly listeners = new Set<(ev: GateUpdatedEvent) => void>();
  private readonly queues = new Set<SubscriptionQueue & { done: () => boolean }>();
  private readonly changeWaiters = new Map<string, Set<(gate: GateRecord) => void>>();
  private closed = false;

  constructor(optionsOrDb: GatesServiceOptions | DatabaseSync, extraOptions: Omit<GatesServiceOptions, 'db'> = {}) {
    const opts: GatesServiceOptions =
      optionsOrDb && typeof (optionsOrDb as DatabaseSync).prepare === 'function'
        ? { ...extraOptions, db: optionsOrDb as DatabaseSync }
        : (optionsOrDb as GatesServiceOptions);
    if (!opts.db) throw new Error('GatesService requires a DatabaseSync db');
    this.db = opts.db;
    this.opts = opts;
    this.clock = opts.clock ?? systemClock;
    this.nowFn = opts.now;
    this.idGen = opts.idGen ?? (() => `gate_${randomUUID()}`);

    this.timers = new GateTimerScheduler({
      clock: this.clock,
      expireDue: (now) => this.expireDueGatesSync(now),
      getNextExpiryAt: () => this.getNextOpenExpiryAtSync(),
      ...(opts.maxTimerSleepMs !== undefined ? { maxSleepMs: opts.maxTimerSleepMs } : {}),
      ...(opts.onTimerError !== undefined ? { onError: opts.onTimerError } : {}),
    });
    if (opts.autoStartTimers !== false) {
      this.timers.start();
    }
  }

  now(): number {
    return this.nowFn ? this.nowFn() : this.clock.now();
  }

  subscribe(listener: (ev: GateUpdatedEvent) => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  on(listener: (ev: GateUpdatedEvent) => void): () => void {
    return this.subscribe(listener);
  }

  subscribeEvents(filter: { taskId?: string | undefined; runId?: string | undefined } = {}): AsyncIterable<GateUpdatedEvent> {
    const q = createSubscriptionQueue();
    const filterWrapper: SubscriptionQueue & { done: () => boolean } = {
      push(ev) {
        if (filter.taskId !== undefined && ev.gate.taskId !== filter.taskId) return;
        if (filter.runId !== undefined && ev.gate.runId !== filter.runId) return;
        q.push(ev);
      },
      close: () => q.close(),
      done: q.done,
      [Symbol.asyncIterator]: () => q[Symbol.asyncIterator](),
    };
    this.queues.add(filterWrapper);
    return {
      [Symbol.asyncIterator]: () => {
        const it = filterWrapper[Symbol.asyncIterator]();
        return {
          next: () => it.next(),
          return: () => {
            this.queues.delete(filterWrapper);
            filterWrapper.close();
            return it.return ? it.return() : Promise.resolve({ done: true, value: undefined });
          },
        };
      },
    };
  }

  private emitChange(changeKind: GateChangeKind, gate: GateRecord): void {
    const ev: GateUpdatedEvent = {
      type: 'gate.updated',
      gateId: gate.id,
      changeKind,
      status: gate.status,
      gate,
      at: this.now(),
    };
    for (const l of this.listeners) {
      try {
        l(ev);
      } catch {
        // listener isolation
      }
    }
    if (this.opts.onGateChange) {
      try {
        void Promise.resolve(this.opts.onGateChange(ev)).catch(() => undefined);
      } catch {
        // ignore
      }
    }
    for (const q of this.queues) {
      try {
        q.push(ev);
      } catch {
        // queue isolation
      }
    }

    if (changeKind === 'resolved' || changeKind === 'expired' || changeKind === 'cancelled') {
      if (this.opts.onWithdraw) {
        try {
          void Promise.resolve(
            this.opts.onWithdraw({
              gateId: gate.id,
              reason: changeKind,
              ...(gate.resolution?.choice !== null && gate.resolution?.choice !== undefined ? { winningChoice: gate.resolution.choice } : {}),
              resolution: gate.resolution,
              gate,
            })
          ).catch(() => undefined);
        } catch {
          // ignore withdraw callback error
        }
      }
      const set = this.changeWaiters.get(gate.id);
      if (set) {
        this.changeWaiters.delete(gate.id);
        for (const fn of set) {
          try {
            fn(gate);
          } catch {
            // ignore waiter callback error
          }
        }
      }
    }
  }

  getNextOpenExpiryAtSync(): number | null {
    const row = this.db
      .prepare("SELECT expires_at FROM gates WHERE status = 'open' AND expires_at IS NOT NULL ORDER BY expires_at ASC LIMIT 1")
      .get() as { expires_at: number | null } | undefined;
    return row && typeof row.expires_at === 'number' ? row.expires_at : null;
  }

  private getRowSync(gateId: string): GateRow | undefined {
    return this.db.prepare('SELECT * FROM gates WHERE id = ?').get(gateId) as unknown as GateRow | undefined;
  }

  getGateSync(gateId: string): GateRecord | null {
    const row = this.getRowSync(gateId);
    return row ? toGateRecord(row) : null;
  }

  getGate(gateId: string): Promise<GateRecord | null> {
    return toPromise(() => this.getGateSync(gateId));
  }

  getGateOrThrow(gateId: string): GateRecord {
    const g = this.getGateSync(gateId);
    if (!g) throw new GateServiceError('NOT_FOUND', 'gate_not_found', `gate ${gateId} not found`, 404, { gateId });
    return g;
  }

  getGateRiskSync(gateId: string): RiskClass {
    const g = this.getGateSync(gateId);
    if (!g) throw new GateServiceError('NOT_FOUND', 'gate_not_found', `gate ${gateId} not found`, 404, { gateId });
    return g.riskClass;
  }

  getGateRisk(gateId: string): Promise<RiskClass> {
    return toPromise(() => this.getGateRiskSync(gateId));
  }

  listGatesSync(query: ListGatesQuery = {}): GateRecord[] {
    const where: string[] = [];
    const params: Array<string | number> = [];
    if (query.status !== undefined) {
      where.push('status = ?');
      params.push(query.status);
    }
    if (query.taskId !== undefined) {
      where.push('task_id = ?');
      params.push(query.taskId);
    }
    if (query.runId !== undefined) {
      where.push('run_id = ?');
      params.push(query.runId);
    }
    const whereSql = where.length ? `WHERE ${where.join(' AND ')}` : '';
    const limit = Math.min(Math.max(1, query.limit ?? 100), 1000);
    params.push(limit);
    const rows = this.db
      .prepare(`SELECT * FROM gates ${whereSql} ORDER BY opened_at DESC LIMIT ?`)
      .all(...params) as unknown as GateRow[];
    return rows.map(toGateRecord);
  }

  listGates(query: ListGatesQuery = {}): Promise<GateRecord[]> {
    return toPromise(() => this.listGatesSync(query));
  }

  listOpenGatesSync(extra: Omit<ListGatesQuery, 'status'> = {}): GateRecord[] {
    return this.listGatesSync({ ...extra, status: 'open' });
  }

  openGateSync(spec: OpenGateSpec): GateRecord {
    const res = this.openGateWithOutcomeSync(spec);
    return res.gate;
  }

  openGateWithOutcomeSync(spec: OpenGateSpec): { gate: GateRecord; created: boolean } {
    if (!spec.title || typeof spec.title !== 'string') throw new GateServiceError('INVALID_INPUT', 'gate_title_required', 'openGate requires title', 400);
    const now = this.now();
    const outcome = inTransaction(this.db, (): { gate: GateRecord; created: boolean; replayed?: boolean } => {
      const id = spec.id ?? this.idGen();
      const workUnitKey = spec.workUnitKey ?? spec.workUnitId ?? '';
      const gateKey = spec.gateKey ?? id;

      const existing = this.db
        .prepare("SELECT * FROM gates WHERE work_unit_key = ? AND gate_key = ? AND status = 'open'")
        .get(workUnitKey, gateKey) as unknown as GateRow | undefined;
      if (existing) {
        return { gate: toGateRecord(existing), created: false };
      }

      if (spec.taskId !== undefined && spec.taskId !== null) {
        const task = this.db.prepare('SELECT id FROM tasks WHERE id = ?').get(spec.taskId);
        if (!task) {
          throw new GateServiceError('NOT_FOUND', 'gate_task_not_found', `task ${spec.taskId} for gate not found`, 404);
        }
      }

      const basePolicy: Record<string, unknown> = { ...spec.timeoutPolicy };
      const mergedMeta: Record<string, unknown> = {
        ...(basePolicy.meta as Record<string, unknown> | undefined),
        ...spec.meta,
        ...(spec.source !== undefined ? { source: spec.source } : {}),
        ...(spec.sourceEndpoint !== undefined ? { sourceEndpoint: spec.sourceEndpoint } : {}),
      };
      if (spec.timeoutMs !== undefined) basePolicy.timeoutMs = spec.timeoutMs;
      basePolicy.timeoutAction = basePolicy.timeoutAction ?? 'pause_safe';
      if (spec.riskClass !== undefined) basePolicy.riskClass = spec.riskClass;
      if (Object.keys(mergedMeta).length > 0) basePolicy.meta = mergedMeta;
      const parsedTp = GateTimeoutPolicySchema.parse(basePolicy);

      let expiresAt: number | null;
      if (spec.expiresAt !== undefined) {
        expiresAt = spec.expiresAt;
      } else if (parsedTp.timeoutMs !== undefined) {
        expiresAt = now + parsedTp.timeoutMs;
      } else {
        expiresAt = null;
      }

      const choices = spec.choices && spec.choices.length > 0 ? spec.choices : ['allow_once', 'reject_once'];
      try {
        this.db
          .prepare(
            `INSERT INTO gates (id, task_id, run_id, work_unit_key, gate_key, kind, status, title, summary, choices_json, recommended, timeout_policy_json, expires_at, resolution_json, opened_at, resolved_at)
             VALUES (?, ?, ?, ?, ?, ?, 'open', ?, ?, ?, ?, ?, ?, NULL, ?, NULL)`
          )
          .run(
            id,
            spec.taskId ?? null,
            spec.runId ?? null,
            workUnitKey,
            gateKey,
            spec.kind ?? 'permission',
            spec.title,
            spec.summary ?? null,
            JSON.stringify(choices),
            spec.recommended ?? null,
            JSON.stringify(parsedTp),
            expiresAt,
            now
          );
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        if (msg.includes('gates_one_open_per_key') || msg.includes('UNIQUE constraint failed: gates.work_unit_key')) {
          const dup = this.db
            .prepare("SELECT * FROM gates WHERE work_unit_key = ? AND gate_key = ? AND status = 'open'")
            .get(workUnitKey, gateKey) as unknown as GateRow | undefined;
          if (dup) return { gate: toGateRecord(dup), created: false, replayed: true };
        }
        throw e;
      }
      const createdRow = this.db.prepare('SELECT * FROM gates WHERE id = ?').get(id) as unknown as GateRow;
      return { gate: toGateRecord(createdRow), created: true };
    });

    if (outcome.created) {
      this.timers.kick();
      this.emitChange('opened', outcome.gate);
    }
    return { gate: outcome.gate, created: outcome.created };
  }

  openGate(spec: OpenGateSpec): Promise<GateRecord> {
    return toPromise(() => this.openGateSync(spec));
  }

  openGateWithOutcome(spec: OpenGateSpec): Promise<{ gate: GateRecord; created: boolean }> {
    return toPromise(() => this.openGateWithOutcomeSync(spec));
  }

  resolveGateSync(input: ResolveGateInput): GateResolveResult {
    const now = this.now();
    const actor = input.actorPrincipalId ?? 'local-owner';
    const outcome = inTransaction(this.db, () => {
      const row = this.getRowSync(input.gateId);
      if (!row) {
        throw new GateServiceError('NOT_FOUND', 'gate_not_found', `gate ${input.gateId} not found`, 404, { gateId: input.gateId });
      }
      if (row.status !== 'open') {
        const existingResObj = parseJsonObject(row.resolution_json);
        const existingParsed = GateResolutionSchema.safeParse(existingResObj);
        const existingResolution: GateResolution = existingParsed.success
          ? existingParsed.data
          : { choice: typeof existingResObj.choice === 'string' ? existingResObj.choice : null };
        if (row.status === 'resolved' && existingResolution.choice === input.choice) {
          const gate = toGateRecord(row);
          return {
            kind: 'replay' as const,
            result: {
              gateId: gate.id,
              status: gate.status,
              resolution: existingResolution,
              gate,
              ...(input.choice !== undefined ? { choice: input.choice } : {}),
              actorPrincipalId: existingResolution.actorPrincipalId ?? actor,
              alreadyResolved: true,
              replayed: true,
            } satisfies GateResolveResult,
          };
        }
        const rc = row.status === 'expired' ? 'gate_expired' : row.status === 'cancelled' ? 'gate_cancelled' : 'gate_already_resolved';
        throw new GateServiceError(
          'GATE_ALREADY_RESOLVED',
          rc,
          `gate ${input.gateId} is already ${row.status} (requested choice '${input.choice}', existing choice '${String(existingResolution.choice)}')`,
          409,
          { gateId: input.gateId, status: row.status, existingChoice: existingResolution.choice }
        );
      }

      if (row.expires_at !== null && now >= row.expires_at) {
        return { kind: 'expired_before_resolve' as const };
      }

      const currentRevision = 1;
      if (input.expectedRevision !== undefined && input.expectedRevision !== currentRevision) {
        throw new GateServiceError(
          'VERSION_CONFLICT',
          'gate_revision_mismatch',
          `gate ${input.gateId} expectedRevision ${input.expectedRevision} does not match current revision ${currentRevision}`,
          409,
          { gateId: input.gateId, expectedRevision: input.expectedRevision, currentRevision }
        );
      }

      const choices = parseChoices(row.choices_json);
      const choiceIds = choices.map(choiceIdOf);
      if (choiceIds.length > 0 && !choiceIds.includes(input.choice)) {
        throw new GateServiceError(
          'INVALID_INPUT',
          'invalid_gate_choice',
          `choice '${input.choice}' is not one of gate choices [${choiceIds.join(', ')}]`,
          400,
          { gateId: input.gateId, choice: input.choice }
        );
      }

      const resolution: GateResolution = {
        choice: input.choice,
        optionId: input.choice,
        outcome: 'selected',
        actorPrincipalId: actor,
        resolvedBy: actor,
        source: input.source ?? input.sourceEndpoint ?? 'unknown',
        sourceEndpoint: input.sourceEndpoint ?? input.source ?? 'unknown',
        resolvedAt: now,
        revision: 2,
        ...(input.note !== undefined ? { note: input.note } : {}),
        ...(input.channelKind !== undefined ? { channelKind: input.channelKind } : {}),
        ...(input.idempotencyKey !== undefined ? { idempotencyKey: input.idempotencyKey } : {}),
      };
      const upd = this.db
        .prepare("UPDATE gates SET status = 'resolved', resolution_json = ?, resolved_at = ? WHERE id = ? AND status = 'open'")
        .run(JSON.stringify(resolution), now, input.gateId);

      if (Number(upd.changes) !== 1) {
        const fresh = this.getRowSync(input.gateId);
        throw new GateServiceError('GATE_ALREADY_RESOLVED', 'gate_already_resolved', `gate ${input.gateId} lost concurrent resolution`, 409, {
          gateId: input.gateId,
          status: fresh?.status ?? 'unknown',
        });
      }
      const freshRow = this.getRowSync(input.gateId)!;
      const gate = toGateRecord(freshRow);
      return {
        kind: 'resolved' as const,
        result: {
          gateId: gate.id,
          status: gate.status,
          resolution,
          gate,
          choice: input.choice,
          actorPrincipalId: actor,
          alreadyResolved: false,
          replayed: false,
        } satisfies GateResolveResult,
      };
    });

    if (outcome.kind === 'expired_before_resolve') {
      this.expireGateSync(input.gateId, 'gate_timeout_before_resolve');
      throw new GateServiceError('GATE_ALREADY_RESOLVED', 'gate_expired', `gate ${input.gateId} has expired`, 409, { gateId: input.gateId });
    }
    if (outcome.kind === 'resolved') {
      this.timers.kick();
      this.emitChange('resolved', outcome.result.gate);
    }
    return outcome.result;
  }

  resolveGate(input: ResolveGateInput): Promise<GateResolveResult> {
    return toPromise(() => this.resolveGateSync(input));
  }

  expireGateSync(gateId: string, reason = 'gate_timeout_expired'): GateRecord | null {
    const now = this.now();
    const gate = inTransaction(this.db, (): GateRecord | null => {
      const row = this.getRowSync(gateId);
      if (!row || row.status !== 'open') return null;
      const policyRaw = parseJsonObject(row.timeout_policy_json);
      const policy = GateTimeoutPolicySchema.parse(policyRaw);
      const timeoutAction = policy.timeoutAction ?? 'pause_safe';
      const resolution: Record<string, unknown> = {
        choice: null,
        optionId: null,
        outcome: 'timeout',
        timeoutAction,
        reason,
        actorPrincipalId: 'system',
        resolvedBy: 'timeout-policy',
        source: 'gate-timer',
        sourceEndpoint: 'gate-timer',
        resolvedAt: now,
        revision: 2,
        paused: timeoutAction === 'pause_safe',
      };
      if (timeoutAction === 'use_recommended' && policy.riskClass === 'low' && policy.lowRiskPreferenceConfirmed === true) {
        resolution.recommendedHint = row.recommended ?? null;
        resolution.recommendedApplied = false;
      }
      const upd = this.db
        .prepare("UPDATE gates SET status = 'expired', resolution_json = ?, resolved_at = ? WHERE id = ? AND status = 'open'")
        .run(JSON.stringify(resolution), now, gateId);
      if (Number(upd.changes) !== 1) return null;
      return toGateRecord(this.getRowSync(gateId)!);
    });

    if (gate) {
      this.timers.kick();
      this.emitChange('expired', gate);
    }
    return gate;
  }

  expireGate(gateId: string, reason?: string): Promise<GateRecord | null> {
    return toPromise(() => this.expireGateSync(gateId, reason));
  }

  expireDueGatesSync(now: number = this.now()): number {
    const rows = this.db
      .prepare("SELECT id FROM gates WHERE status = 'open' AND expires_at IS NOT NULL AND expires_at <= ? ORDER BY expires_at ASC LIMIT 500")
      .all(now) as unknown as Array<{ id: string }>;
    let count = 0;
    for (const r of rows) {
      if (this.expireGateSync(r.id, 'gate_timeout_due') !== null) count++;
    }
    return count;
  }

  expireDueGates(now?: number): Promise<number> {
    return toPromise(() => this.expireDueGatesSync(now ?? this.now()));
  }

  cancelGateSync(gateId: string, reason = 'gate_cancelled', actorPrincipalId = 'system'): GateRecord | null {
    const now = this.now();
    const gate = inTransaction(this.db, (): GateRecord | null => {
      const row = this.getRowSync(gateId);
      if (!row || row.status !== 'open') return null;
      const resolution = {
        choice: null,
        optionId: null,
        outcome: 'cancelled',
        reason,
        actorPrincipalId,
        resolvedBy: actorPrincipalId,
        source: 'gate-service',
        sourceEndpoint: 'gate-service',
        resolvedAt: now,
        revision: 2,
      };
      const upd = this.db
        .prepare("UPDATE gates SET status = 'cancelled', resolution_json = ?, resolved_at = ? WHERE id = ? AND status = 'open'")
        .run(JSON.stringify(resolution), now, gateId);
      if (Number(upd.changes) !== 1) return null;
      return toGateRecord(this.getRowSync(gateId)!);
    });
    if (gate) {
      this.timers.kick();
      this.emitChange('cancelled', gate);
    }
    return gate;
  }

  cancelGate(gateId: string, reason?: string, actorPrincipalId?: string): Promise<GateRecord | null> {
    return toPromise(() => this.cancelGateSync(gateId, reason, actorPrincipalId));
  }

  private cancelMatchingSync(
    column: 'task_id' | 'run_id',
    value: string,
    reason: string,
    actorPrincipalId: string
  ): GateRecord[] {
    const now = this.now();
    const cancelled = inTransaction(this.db, (): GateRecord[] => {
      const openRows = this.db
        .prepare(`SELECT id FROM gates WHERE status = 'open' AND ${column} = ?`)
        .all(value) as unknown as Array<{ id: string }>;
      const out: GateRecord[] = [];
      for (const r of openRows) {
        const resolution = {
          choice: null,
          optionId: null,
          outcome: 'cancelled',
          reason,
          actorPrincipalId,
          resolvedBy: actorPrincipalId,
          source: 'gate-service',
          sourceEndpoint: 'gate-service',
          resolvedAt: now,
          revision: 2,
        };
        const upd = this.db
          .prepare("UPDATE gates SET status = 'cancelled', resolution_json = ?, resolved_at = ? WHERE id = ? AND status = 'open'")
          .run(JSON.stringify(resolution), now, r.id);
        if (Number(upd.changes) === 1) {
          const fresh = this.getRowSync(r.id);
          if (fresh) out.push(toGateRecord(fresh));
        }
      }
      return out;
    });
    if (cancelled.length > 0) {
      this.timers.kick();
      for (const g of cancelled) this.emitChange('cancelled', g);
    }
    return cancelled;
  }

  cancelByTaskSync(taskId: string, reason = 'task_cancelled'): GateRecord[] {
    return this.cancelMatchingSync('task_id', taskId, reason, 'task-cancellation');
  }

  cancelByTask(taskId: string, reason?: string): Promise<GateRecord[]> {
    return toPromise(() => this.cancelByTaskSync(taskId, reason));
  }

  cancelByRunSync(runId: string, reason = 'run_cancelled'): GateRecord[] {
    return this.cancelMatchingSync('run_id', runId, reason, 'run-cancellation');
  }

  cancelByRun(runId: string, reason?: string): Promise<GateRecord[]> {
    return toPromise(() => this.cancelByRunSync(runId, reason));
  }

  cancelForThreadSync(threadId: string, reason = 'thread_cancelled'): GateRecord[] {
    const open = this.listOpenGatesSync({ limit: 1000 });
    const out: GateRecord[] = [];
    for (const g of open) {
      const meta = g.timeoutPolicy.meta ?? {};
      if (meta.threadId === threadId) {
        const c = this.cancelGateSync(g.id, reason, 'thread-cancellation');
        if (c) out.push(c);
      }
    }
    return out;
  }

  cancelForThread(threadId: string, reason?: string): Promise<GateRecord[]> {
    return toPromise(() => this.cancelForThreadSync(threadId, reason));
  }

  outcomeFromGate(gate: GateRecord): GateResolutionOutcome {
    if (gate.status === 'resolved') {
      const choice = gate.resolution?.choice ?? null;
      return {
        outcome: 'selected',
        cause: 'resolved',
        choice,
        optionId: choice,
        ...(gate.resolution ? { resolution: gate.resolution } : { resolution: null }),
        gate,
      };
    }
    if (gate.status === 'expired') {
      return {
        outcome: 'timeout',
        cause: 'expired',
        choice: null,
        reason: gate.resolution?.reason ?? 'gate_expired',
        resolution: gate.resolution,
        gate,
      };
    }
    return {
      outcome: 'cancelled',
      cause: gate.status === 'open' ? 'cancelled' : gate.status,
      choice: null,
      reason: gate.resolution?.reason ?? 'gate_cancelled',
      resolution: gate.resolution,
      gate,
    };
  }

  waitForResolution(
    gateId: string,
    opts: { timeoutMs?: number; signal?: AbortSignal } = {}
  ): Promise<GateResolutionOutcome> {
    const existing = this.getGateSync(gateId);
    if (!existing) return Promise.reject(new GateServiceError('NOT_FOUND', 'gate_not_found', `gate ${gateId} not found`, 404));
    if (existing.status !== 'open') return Promise.resolve(this.outcomeFromGate(existing));

    return new Promise<GateResolutionOutcome>((resolve) => {
      let timer: ReturnType<typeof setTimeout> | null = null;
      let settled = false;
      const cleanup = () => {
        if (timer !== null) clearTimeout(timer);
        opts.signal?.removeEventListener('abort', onAbort);
        const s = this.changeWaiters.get(gateId);
        if (s) {
          s.delete(onDone);
          if (s.size === 0) this.changeWaiters.delete(gateId);
        }
      };
      const onDone = (g: GateRecord) => {
        if (settled) return;
        settled = true;
        cleanup();
        resolve(this.outcomeFromGate(g));
      };
      const onAbort = () => {
        if (settled) return;
        settled = true;
        cleanup();
        resolve({
          outcome: 'cancelled',
          cause: 'cancelled',
          choice: null,
          reason: 'aborted',
          resolution: null,
          gate: this.getGateSync(gateId) ?? existing,
        });
      };
      let set = this.changeWaiters.get(gateId);
      if (!set) {
        set = new Set();
        this.changeWaiters.set(gateId, set);
      }
      set.add(onDone);
      if (opts.signal) {
        if (opts.signal.aborted) {
          onAbort();
          return;
        }
        opts.signal.addEventListener('abort', onAbort, { once: true });
      }
      if (opts.timeoutMs !== undefined && opts.timeoutMs > 0) {
        timer = setTimeout(() => {
          if (settled) return;
          settled = true;
          cleanup();
          const g = this.getGateSync(gateId) ?? existing;
          resolve({
            outcome: 'timeout',
            cause: g.status,
            choice: null,
            reason: 'wait_timeout',
            resolution: g.resolution,
            gate: g,
          });
        }, opts.timeoutMs);
        timer.unref();
      }
    });
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.timers.dispose();
    for (const q of this.queues) q.close();
    this.queues.clear();
    this.listeners.clear();
    for (const set of this.changeWaiters.values()) set.clear();
    this.changeWaiters.clear();
  }

  dispose(): void {
    this.close();
  }
}

export function createGatesService(optionsOrDb: GatesServiceOptions | DatabaseSync, extra?: Omit<GatesServiceOptions, 'db'>): GatesService {
  return new GatesService(optionsOrDb, extra);
}
