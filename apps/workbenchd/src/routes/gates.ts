import type { ControlMethodSpec, ControlRouter } from '@wb/contracts/control/core';
import { gateControlSpecs, type GateOpenRequest, type GateListRequest, type GateGetRequest, type GateUpdatedEvent } from '@wb/contracts/control/gates';
import type { GatesService, OpenGateSpec, ResolveGateInput } from '@wb/orchestration/gates-service';

export const gateRoutesControlSpecs = gateControlSpecs;

function resolveGatesService(ctx: Record<string, unknown>): GatesService {
  const direct = ctx.gatesService as GatesService | undefined;
  const fromM2 = (ctx.m2Services as { gatesService?: GatesService } | undefined)?.gatesService;
  const gs = direct ?? fromM2;
  if (!gs || typeof gs.openGateSync !== 'function' || typeof gs.resolveGate !== 'function') {
    throw new Error('routes/gates requires ctx.gatesService (GatesService instance)');
  }
  return gs;
}

function specOf(name: string): ControlMethodSpec {
  const s = gateControlSpecs[name];
  if (!s) throw new Error(`gateControlSpecs missing '${name}'`);
  return s;
}

function createGateEventStream(gs: GatesService, filter: { taskId?: string | undefined; runId?: string | undefined }): AsyncIterable<GateUpdatedEvent> {
  const queue: GateUpdatedEvent[] = [];
  const MAX_QUEUED = 1000;
  let closed = false;
  let unsub: (() => void) | null = null;
  let waiter: (() => void) | null = null;

  const wake = () => {
    const w = waiter;
    waiter = null;
    w?.();
  };

  const close = () => {
    if (closed) return;
    closed = true;
    queue.length = 0;
    if (unsub) {
      try { unsub(); } catch {}
      unsub = null;
    }
    wake();
  };

  unsub = gs.subscribe((ev: GateUpdatedEvent) => {
    if (closed) return;
    if (filter.taskId !== undefined && ev.gate.taskId !== filter.taskId) return;
    if (filter.runId !== undefined && ev.gate.runId !== filter.runId) return;
    if (queue.length >= MAX_QUEUED) queue.shift();
    queue.push(ev);
    wake();
  });

  return {
    [Symbol.asyncIterator]() {
      return {
        async next(): Promise<IteratorResult<GateUpdatedEvent>> {
          while (queue.length === 0) {
            if (closed) return { done: true, value: undefined };
            await new Promise<void>((resolve) => {
              waiter = resolve;
            });
          }
          const value = queue.shift()!;
          return { done: false, value };
        },
        async return(): Promise<IteratorResult<GateUpdatedEvent>> {
          close();
          return { done: true, value: undefined };
        },
        async throw(err?: unknown): Promise<IteratorResult<GateUpdatedEvent>> {
          close();
          throw err;
        },
      };
    },
  };
}

export function register(router: ControlRouter, ctx: Record<string, unknown>): void {
  const gs = resolveGatesService(ctx);

  router.register(specOf('gate.open'), (req: GateOpenRequest) => {
    const { commandId: _commandId, ...rest } = req;
    void _commandId;
    const gate = gs.openGateSync(rest as OpenGateSpec);
    const owned = ctx.m2OwnedGateIds as Set<string> | undefined;
    owned?.add(gate.id);
    return { gate };
  });

  router.register(specOf('gate.list'), (req: GateListRequest) => ({
    gates: gs.listGatesSync({ status: req.status, taskId: req.taskId, runId: req.runId, limit: req.limit }),
  }));

  router.register(specOf('gate.get'), (req: GateGetRequest) => ({
    gate: gs.getGateSync(req.gateId),
  }));

  router.register(
    specOf('gate.subscribe'),
    (req: { taskId?: string | undefined; runId?: string | undefined }) => createGateEventStream(gs, { taskId: req.taskId, runId: req.runId })
  );
}

/**
 * Unified `gate.resolve` resolver: routes gates tracked by M2 `GatesService` (Facade/broker/plugin/web)
 * through `GatesService.resolveGate` so every surface resolves the same row and wakes ApprovalBroker waiters;
 * falls back to the original M0 kernel gate resolver for legacy RunService kernel gates.
 */
export function createUnifiedGateResolver(
  gs: GatesService,
  fallback: (req: { gateId: string; choice: string; note?: string; expectedRevision?: number; idempotencyKey?: string; actionDigest?: string }) => unknown,
  isManagedGate?: (gateId: string) => boolean
) {
  const ownsGate = isManagedGate ?? (() => true);
  return (req: {
    gateId: string;
    choice: string;
    note?: string | undefined;
    expectedRevision?: number | undefined;
    idempotencyKey?: string | undefined;
    actionDigest?: string | undefined;
    actorPrincipalId?: string | undefined;
  }): unknown | Promise<unknown> => {
    if (ownsGate(req.gateId) && gs.getGateSync(req.gateId)) {
      const input: ResolveGateInput = { gateId: req.gateId, choice: req.choice };
      if (req.note !== undefined) input.note = req.note;
      if (req.actorPrincipalId !== undefined) input.actorPrincipalId = req.actorPrincipalId;
      if (req.expectedRevision !== undefined) input.expectedRevision = req.expectedRevision;
      if (req.idempotencyKey !== undefined) input.idempotencyKey = req.idempotencyKey;
      input.sourceEndpoint = 'workbenchd';
      input.channelKind = 'control';
      return gs.resolveGate(input);
    }
    return fallback({
      gateId: req.gateId,
      choice: req.choice,
      ...(req.note !== undefined ? { note: req.note } : {}),
      ...(req.expectedRevision !== undefined ? { expectedRevision: req.expectedRevision } : {}),
      ...(req.idempotencyKey !== undefined ? { idempotencyKey: req.idempotencyKey } : {}),
      ...(req.actionDigest !== undefined ? { actionDigest: req.actionDigest } : {}),
    });
  };
}
