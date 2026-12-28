import type { ControlRouter } from '@wb/contracts/control/core';
import type { DatabaseSync } from 'node:sqlite';
import type { GatesService, ListGatesQuery, ResolveGateInput } from '@wb/orchestration/gates-service';

export interface BridgeCanonicalEvent {
  eventId: string;
  seq: number;
  threadId: string | null;
  type: string;
  occurredAt: number;
  payload: unknown;
}

export function readThreadEventsSync(
  db: DatabaseSync,
  threadId: string,
  afterSeq = 0,
  limit = 500
): BridgeCanonicalEvent[] {
  const cappedLimit = Math.max(1, Math.min(2000, Math.floor(limit)));
  const rows = db
    .prepare('SELECT seq, event_id, thread_id, type, occurred_at, payload_json FROM events WHERE thread_id = ? AND seq > ? ORDER BY seq ASC LIMIT ?')
    .all(threadId, afterSeq, cappedLimit) as Array<{
      seq: number;
      event_id: string;
      thread_id: string | null;
      type: string;
      occurred_at: number;
      payload_json: string;
    }>;

  return rows.map((r) => {
    let payload: unknown = null;
    try {
      payload = JSON.parse(r.payload_json) as unknown;
    } catch {
      payload = r.payload_json;
    }
    return {
      eventId: r.event_id,
      seq: Number(r.seq),
      threadId: r.thread_id,
      type: r.type,
      occurredAt: Number(r.occurred_at),
      payload,
    };
  });
}

export function listThreadsInfoSync(
  db: DatabaseSync,
  limit = 200
): Array<{ id: string; threadId: string; taskId: string | null; title: string | null; parentThreadId: string | null; createdAt: number; updatedAt: number }> {
  const cappedLimit = Math.max(1, Math.min(2000, Math.floor(limit)));
  const rows = db
    .prepare('SELECT id, task_id, title, parent_thread_id, created_at, updated_at FROM threads ORDER BY updated_at DESC LIMIT ?')
    .all(cappedLimit) as Array<{
      id: string;
      task_id: string | null;
      title: string | null;
      parent_thread_id: string | null;
      created_at: number;
      updated_at: number;
    }>;
  return rows.map((r) => ({
    id: r.id,
    threadId: r.id,
    taskId: r.task_id,
    title: r.title,
    parentThreadId: r.parent_thread_id,
    createdAt: Number(r.created_at),
    updatedAt: Number(r.updated_at),
  }));
}

/**
 * Facade/plugin bridge Core-side service port (shared by Facade sessions manager, plugin bridge and Web).
 * Attached to route context by register() without adding duplicate RPC specs so registry parity stays exact.
 */
export function createBridgeCoreService(ctx: Record<string, unknown>) {
  const db = ctx.db as DatabaseSync | undefined;
  const gs = (ctx.gatesService ?? (ctx.m2Services as { gatesService?: GatesService } | undefined)?.gatesService) as GatesService | undefined;
  const sessionService = ctx.sessionService as Record<string, unknown> | undefined;
  const permissionRouter = ctx.permissionRouter ?? (ctx.m2Services as { permissionRouter?: unknown } | undefined)?.permissionRouter;
  const approvalBroker = ctx.approvalBroker ?? (ctx.m2Services as { approvalBroker?: unknown } | undefined)?.approvalBroker;

  return {
    gatesService: gs ?? null,
    permissionRouter: permissionRouter ?? null,
    approvalBroker: approvalBroker ?? null,
    sessionService: sessionService ?? null,

    listThreadsInfo(limit = 200): unknown[] {
      if (sessionService && typeof sessionService.listThreadsInfo === 'function') {
        const fn = sessionService.listThreadsInfo as (opts?: { limit?: number }) => unknown;
        const r = fn.call(sessionService, { limit });
        if (Array.isArray(r)) return r;
        if (r && typeof r === 'object' && Array.isArray((r as { threads?: unknown[] }).threads)) {
          return (r as { threads: unknown[] }).threads;
        }
      }
      if (!db) return [];
      return listThreadsInfoSync(db, limit);
    },

    getThreadEvents(threadId: string, afterSeq = 0, limit = 500): BridgeCanonicalEvent[] {
      if (!db) return [];
      return readThreadEventsSync(db, threadId, afterSeq, limit);
    },

    listGates(query?: ListGatesQuery) {
      if (!gs) return [];
      return gs.listGatesSync(query);
    },

    getGate(gateId: string) {
      return gs ? gs.getGateSync(gateId) : null;
    },

    resolveGate(input: ResolveGateInput) {
      if (!gs) throw new Error('gatesService unavailable for bridge resolveGate');
      return gs.resolveGate(input);
    },
  };
}

/**
 * Auto-discovered route module hook: binds bridge Core ports on the shared route context.
 * RPC methods for gates are registered by routes/gates.ts and routes/core.ts; this module intentionally
 * registers no duplicate RPC names so DefaultControlRouter and contracts registry remain 1:1.
 */
export function register(_router: ControlRouter, ctx: Record<string, unknown>): void {
  ctx.bridgeCore = createBridgeCoreService(ctx);
}
