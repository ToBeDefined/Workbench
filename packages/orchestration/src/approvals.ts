import type { DatabaseSync } from 'node:sqlite';
import type { Clock } from '@wb/contracts/clock';
import type { RiskClass } from '@wb/contracts/policy';
import { GatesService } from './gates-service.js';
import type {
  GateRecord,
  GateResolutionOutcome,
  GateResolveResult,
  OpenGateSpec,
  ResolveGateInput,
} from './gates-service.js';
import type { GateUpdatedEvent } from '@wb/contracts/control/gates';

export type ApprovalOutcomeKind = 'selected' | 'allow_once' | 'reject' | 'cancelled' | 'expired';

export interface ApprovalOutcome {
  outcome: ApprovalOutcomeKind;
  decision?: 'allow_once' | 'deny' | 'cancelled' | 'expired';
  choice?: string | undefined;
  optionId?: string | undefined;
  reason?: string | undefined;
  actorPrincipalId?: string | undefined;
  sourceEndpoint?: string | undefined;
  resolution?: GateRecord['resolution'];
  gate?: GateRecord;
}

export interface PendingApprovalRecord {
  requestId: string;
  gateId: string;
  threadId?: string | undefined;
  bindingId?: string | undefined;
  kind: string;
  riskClass: RiskClass;
  options?: unknown[] | undefined;
  createdAt: number;
  status: 'pending' | 'settled';
  outcome?: ApprovalOutcome | undefined;
  meta: Record<string, unknown>;
}

export interface PendingApprovalHandle {
  gateId: string;
  requestId: string;
  gate: GateRecord;
  outcome: Promise<ApprovalOutcome>;
  isSettled(): boolean;
  cancel(reason?: string): Promise<void>;
}

export interface ApprovalDeliveryNotice {
  type: 'permission_request' | 'permission_resolved' | 'permission_withdrawn' | 'cancel_request';
  gateId: string;
  requestId: string;
  threadId?: string | undefined;
  targetConnectionId?: string | undefined;
  payload?: Record<string, unknown> | undefined;
}

export interface ApprovalBrokerOptions {
  db?: DatabaseSync;
  gatesService?: GatesService;
  clock?: Clock;
  onDeliver?: (notice: ApprovalDeliveryNotice) => void | Promise<void>;
  onWithdraw?: (info: { gateId: string; requestId: string; threadId?: string | undefined; reason: string }) => void | Promise<void>;
}

interface PendingInternal extends PendingApprovalRecord {
  settleOnce: (outcome: ApprovalOutcome) => void;
  outcomePromise: Promise<ApprovalOutcome>;
}

export class ApprovalBroker {
  readonly gatesService: GatesService;
  private readonly ownsService: boolean;
  private readonly opts: ApprovalBrokerOptions;
  private readonly pendingByGate = new Map<string, PendingInternal>();
  private readonly pendingByThread = new Map<string, Set<string>>();
  private readonly unsub: () => void;
  private disposed = false;

  constructor(optionsOrService: ApprovalBrokerOptions | GatesService, extra: Omit<ApprovalBrokerOptions, 'gatesService' | 'db'> = {}) {
    if (optionsOrService instanceof GatesService) {
      this.gatesService = optionsOrService;
      this.ownsService = false;
      this.opts = extra;
    } else {
      this.opts = optionsOrService;
      if (optionsOrService.gatesService) {
        this.gatesService = optionsOrService.gatesService;
        this.ownsService = false;
      } else if (optionsOrService.db) {
        this.gatesService = new GatesService({
          db: optionsOrService.db,
          ...(optionsOrService.clock !== undefined ? { clock: optionsOrService.clock } : {}),
        });
        this.ownsService = true;
      } else {
        throw new Error('ApprovalBroker requires a GatesService or db');
      }
    }

    this.unsub = this.gatesService.subscribe((ev: GateUpdatedEvent) => this.handleGateEvent(ev));
  }

  private handleGateEvent(ev: GateUpdatedEvent): void {
    const entry = this.pendingByGate.get(ev.gateId);
    if (!entry || entry.status === 'settled') return;
    const gate = ev.gate;

    if (ev.changeKind === 'resolved') {
      const choice = gate.resolution?.choice ?? '';
      const isApprove = /allow|approve|accept|yes|once/i.test(choice);
      const outcome: ApprovalOutcome = {
        outcome: isApprove ? 'allow_once' : 'reject',
        decision: isApprove ? 'allow_once' : 'cancelled',
        choice,
        optionId: choice,
        ...(gate.resolution?.actorPrincipalId !== undefined ? { actorPrincipalId: gate.resolution.actorPrincipalId } : {}),
        ...(gate.resolution?.sourceEndpoint !== undefined ? { sourceEndpoint: gate.resolution.sourceEndpoint } : {}),
        resolution: gate.resolution,
        gate,
      };
      this.settleEntry(entry, outcome);
      this.sendNoticeSafe({
        type: 'permission_resolved',
        gateId: entry.gateId,
        requestId: entry.requestId,
        ...(entry.threadId !== undefined ? { threadId: entry.threadId } : {}),
        payload: { choice, actorPrincipalId: gate.resolution?.actorPrincipalId ?? null, sourceEndpoint: gate.resolution?.sourceEndpoint ?? null },
      });
      this.fireWithdrawSafe(entry, 'resolved_elsewhere', choice);
    } else if (ev.changeKind === 'expired') {
      const outcome: ApprovalOutcome = {
        outcome: 'expired',
        decision: 'expired',
        reason: gate.resolution?.reason ?? 'approval_timeout',
        gate,
        resolution: gate.resolution,
      };
      this.settleEntry(entry, outcome);
      this.fireWithdrawSafe(entry, 'approval_expired');
    } else if (ev.changeKind === 'cancelled') {
      const reason = gate.resolution?.reason ?? 'cancelled';
      const outcome: ApprovalOutcome = {
        outcome: 'cancelled',
        decision: 'cancelled',
        reason,
        gate,
        resolution: gate.resolution,
      };
      this.settleEntry(entry, outcome);
      this.fireWithdrawSafe(entry, reason);
    }
  }

  private sendNoticeSafe(notice: ApprovalDeliveryNotice): void {
    if (!this.opts.onDeliver) return;
    try {
      void Promise.resolve(this.opts.onDeliver(notice)).catch(() => undefined);
    } catch {
      // ignore delivery errors
    }
  }

  private fireWithdrawSafe(entry: PendingApprovalRecord, reason: string, winningChoice?: string): void {
    this.sendNoticeSafe({
      type: 'permission_withdrawn',
      gateId: entry.gateId,
      requestId: entry.requestId,
      ...(entry.threadId !== undefined ? { threadId: entry.threadId } : {}),
      payload: { reason, ...(winningChoice !== undefined ? { winningChoice } : {}) },
    });
    this.sendNoticeSafe({
      type: 'cancel_request',
      gateId: entry.gateId,
      requestId: entry.requestId,
      ...(entry.threadId !== undefined ? { threadId: entry.threadId } : {}),
      payload: { reason },
    });
    if (this.opts.onWithdraw) {
      try {
        void Promise.resolve(
          this.opts.onWithdraw({
            gateId: entry.gateId,
            requestId: entry.requestId,
            ...(entry.threadId !== undefined ? { threadId: entry.threadId } : {}),
            reason,
          })
        ).catch(() => undefined);
      } catch {
        // ignore
      }
    }
  }

  private settleEntry(entry: PendingInternal, outcome: ApprovalOutcome): boolean {
    if (entry.status === 'settled') return false;
    entry.status = 'settled';
    entry.outcome = outcome;
    entry.settleOnce(outcome);
    this.pendingByGate.delete(entry.gateId);
    if (entry.threadId) {
      const set = this.pendingByThread.get(entry.threadId);
      if (set) {
        set.delete(entry.gateId);
        if (set.size === 0) this.pendingByThread.delete(entry.threadId);
      }
    }
    return true;
  }

  async openApproval(
    spec: OpenGateSpec & { requestId?: string | undefined; threadId?: string | undefined; bindingId?: string | undefined; options?: unknown[] | undefined }
  ): Promise<PendingApprovalHandle> {
    const requestId = spec.requestId ?? `req_${spec.gateKey ?? spec.title}_${Math.random().toString(36).slice(2, 10)}`;
    const meta: Record<string, unknown> = {
      ...spec.meta,
      requestId,
    };
    if (spec.threadId !== undefined) meta.threadId = spec.threadId;
    if (spec.bindingId !== undefined) meta.bindingId = spec.bindingId;

    const gate = await this.gatesService.openGate({
      ...spec,
      meta,
    });

    let resolveFn!: (o: ApprovalOutcome) => void;
    const outcomePromise = new Promise<ApprovalOutcome>((resolve) => {
      resolveFn = resolve;
    });

    const entry: PendingInternal = {
      requestId,
      gateId: gate.id,
      threadId: spec.threadId,
      bindingId: spec.bindingId,
      kind: spec.kind ?? 'permission',
      riskClass: gate.riskClass,
      ...(spec.options !== undefined ? { options: spec.options } : {}),
      createdAt: gate.openedAt,
      status: 'pending',
      meta,
      outcomePromise,
      settleOnce: (o) => resolveFn(o),
    };

    this.pendingByGate.set(gate.id, entry);
    if (entry.threadId) {
      let set = this.pendingByThread.get(entry.threadId);
      if (!set) {
        set = new Set();
        this.pendingByThread.set(entry.threadId, set);
      }
      set.add(entry.gateId);
    }

    if (gate.status !== 'open') {
      entry.status = 'settled';
      const outcome: ApprovalOutcome =
        gate.status === 'resolved'
          ? { outcome: 'selected', choice: gate.resolution?.choice ?? undefined, resolution: gate.resolution, gate }
          : { outcome: gate.status === 'expired' ? 'expired' : 'cancelled', reason: gate.resolution?.reason ?? gate.status, gate, resolution: gate.resolution };
      this.settleEntry(entry, outcome);
      return {
        gateId: gate.id,
        requestId,
        gate,
        outcome: Promise.resolve(outcome),
        isSettled: () => true,
        cancel: async () => undefined,
      };
    }

    this.sendNoticeSafe({
      type: 'permission_request',
      gateId: gate.id,
      requestId,
      ...(entry.threadId !== undefined ? { threadId: entry.threadId } : {}),
      payload: { title: gate.title, summary: gate.summary, choices: gate.choices, riskClass: gate.riskClass },
    });

    return {
      gateId: gate.id,
      requestId,
      gate,
      outcome: outcomePromise,
      isSettled: () => entry.status === 'settled',
      cancel: async (reason?: string) => {
        await this.cancelApproval(gate.id, reason ?? 'cancelled_by_caller');
      },
    };
  }

  requestApproval(spec: Parameters<ApprovalBroker['openApproval']>[0]): Promise<PendingApprovalHandle> {
    return this.openApproval(spec);
  }

  async awaitApproval(spec: Parameters<ApprovalBroker['openApproval']>[0]): Promise<ApprovalOutcome> {
    const h = await this.openApproval(spec);
    return h.outcome;
  }

  async completeApproval(input: ResolveGateInput): Promise<GateResolveResult> {
    return this.gatesService.resolveGate(input);
  }

  async resolveApproval(input: ResolveGateInput): Promise<GateResolveResult> {
    return this.completeApproval(input);
  }

  async cancelApproval(gateId: string, reason = 'cancelled'): Promise<void> {
    await this.gatesService.cancelGate(gateId, reason, 'approval-broker');
  }

  getPending(gateId: string): PendingApprovalRecord | undefined {
    return this.pendingByGate.get(gateId);
  }

  listPending(): PendingApprovalRecord[] {
    return [...this.pendingByGate.values()];
  }

  listPendingForThread(threadId: string): PendingApprovalRecord[] {
    const ids = this.pendingByThread.get(threadId);
    if (!ids) return [];
    return [...ids].map((id) => this.pendingByGate.get(id)).filter((e): e is PendingInternal => !!e);
  }

  async cancelPendingForThread(threadId: string, reason = 'session_cancelled'): Promise<string[]> {
    const ids = new Set<string>(this.pendingByThread.get(threadId) ?? []);
    const openDb = await this.gatesService.listGates({ status: 'open', limit: 1000 });
    for (const g of openDb) {
      const meta = g.timeoutPolicy.meta ?? {};
      if (meta.threadId === threadId || (g.runId === threadId)) ids.add(g.id);
    }
    const cancelledIds: string[] = [];
    for (const gateId of ids) {
      const entry = this.pendingByGate.get(gateId);
      const res = await this.gatesService.cancelGate(gateId, reason, 'thread-cancellation');
      if (res || entry) {
        cancelledIds.push(gateId);
        if (entry && entry.status !== 'settled') {
          this.settleEntry(entry, { outcome: 'cancelled', decision: 'cancelled', reason });
          this.fireWithdrawSafe(entry, reason);
        }
      }
    }
    return cancelledIds;
  }

  cancelByThread(threadId: string, reason?: string): Promise<string[]> {
    return this.cancelPendingForThread(threadId, reason);
  }

  cancelThreadPending(threadId: string, reason?: string): Promise<string[]> {
    return this.cancelPendingForThread(threadId, reason);
  }

  async cancelPendingForTask(taskId: string, reason = 'task_cancelled'): Promise<string[]> {
    const affected = await this.gatesService.cancelByTask(taskId, reason);
    return affected.map((g) => g.id);
  }

  async cancelPendingForRun(runId: string, reason = 'run_cancelled'): Promise<string[]> {
    const affected = await this.gatesService.cancelByRun(runId, reason);
    return affected.map((g) => g.id);
  }

  async waitForResolution(gateId: string): Promise<GateResolutionOutcome> {
    return this.gatesService.waitForResolution(gateId);
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.unsub();
    for (const entry of this.pendingByGate.values()) {
      this.settleEntry(entry, { outcome: 'cancelled', decision: 'cancelled', reason: 'approval_broker_disposed' });
    }
    if (this.ownsService) this.gatesService.close();
  }
}
