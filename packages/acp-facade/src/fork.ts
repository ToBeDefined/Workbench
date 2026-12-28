import { randomUUID } from 'node:crypto';
import { RequestError } from '@agentclientprotocol/sdk';
import { mapAcpMcpServersToCore } from './session-map.js';
import type { DomainEventLike } from './session-map.js';

export interface ForkCutSpec {
  messageId?: string;
  fingerprint?: string;
  occurrence?: number;
}

export function parseForkCutSpec(params: unknown): { parentThreadId: string; cut: ForkCutSpec } {
  const p = params && typeof params === 'object' ? (params as Record<string, unknown>) : {};
  const parentThreadId = typeof p.sessionId === 'string' && p.sessionId.length > 0
    ? p.sessionId
    : typeof p.threadId === 'string' ? p.threadId : '';
  if (!parentThreadId) {
    throw new RequestError(-32602, 'Invalid params: session/fork requires sessionId');
  }
  const meta = p._meta && typeof p._meta === 'object' ? (p._meta as Record<string, unknown>) : {};
  const jb = meta.jetbrains && typeof meta.jetbrains === 'object' ? (meta.jetbrains as Record<string, unknown>) : {};
  const air = jb.air && typeof jb.air === 'object' ? (jb.air as Record<string, unknown>) : {};
  const rawFork = (air.fork && typeof air.fork === 'object' ? air.fork : undefined)
    ?? (meta.fork && typeof meta.fork === 'object' ? meta.fork : undefined)
    ?? {};
  const f = rawFork as Record<string, unknown>;
  const cut: ForkCutSpec = {};
  if (typeof f.messageId === 'string' && f.messageId.length > 0) cut.messageId = f.messageId;
  if (typeof f.fingerprint === 'string' && f.fingerprint.length > 0) cut.fingerprint = f.fingerprint;
  if (typeof f.occurrence === 'number' && Number.isInteger(f.occurrence) && f.occurrence > 0) cut.occurrence = f.occurrence;
  return { parentThreadId, cut };
}

function eventMatchesCutMessage(ev: DomainEventLike, target: string): boolean {
  if (ev.eventId === target) return true;
  const p = ev.payload ?? {};
  for (const k of ['messageId', 'message_id', 'nativeMessageId', 'localPromptId', 'promptId', 'turnId']) {
    const v = p[k];
    if (typeof v === 'string' && v === target) return true;
  }
  return false;
}

export function computeForkPrefixSlice(history: readonly DomainEventLike[], cut: ForkCutSpec): DomainEventLike[] {
  const list = [...history];
  if (cut.messageId) {
    const matches: number[] = [];
    for (let i = 0; i < list.length; i++) {
      if (eventMatchesCutMessage(list[i]!, cut.messageId)) matches.push(i);
    }
    if (matches.length > 0) {
      const idx = cut.occurrence !== undefined
        ? matches[Math.min(matches.length, Math.max(1, cut.occurrence)) - 1]!
        : matches[matches.length - 1]!;
      return list.slice(0, idx + 1);
    }
  }
  // Fallback: most recent turn cut point
  for (let i = list.length - 1; i >= 0; i--) {
    const t = list[i]!.type;
    if (t === 'turn_completed' || t === 'session_settled') return list.slice(0, i + 1);
  }
  return list;
}

export interface ForkPersistInput {
  parentThreadId: string;
  childThreadId: string;
  title: string;
  cwd: string;
  driverKind: string;
  prefixEvents: readonly DomainEventLike[];
  cutMessageId: string | null;
  strategy: string;
  now: number;
}

export interface ForkStore {
  persistForkedThreadWithPrefix(input: ForkPersistInput): void;
  updateForkOutcome?(childThreadId: string, outcome: { strategy: string; fallbackReason?: string; nativeSessionId?: string }): void;
}

type SqlParam = string | number | null;

export interface SqliteForkDbLike {
  prepare(sql: string): {
    run(...params: SqlParam[]): { changes: number | bigint };
    get(...params: SqlParam[]): unknown;
  };
  exec(sql: string): void;
  readonly isTransaction?: boolean;
}

export function createSqliteForkStore(db: SqliteForkDbLike): ForkStore {
  const runTx = (fn: () => void) => {
    const already = db.isTransaction === true;
    if (!already) db.exec('BEGIN IMMEDIATE');
    try {
      fn();
      if (!already) db.exec('COMMIT');
    } catch (err) {
      if (!already) {
        try { db.exec('ROLLBACK'); } catch { /* ignore */ }
      }
      throw err;
    }
  };

  return {
    persistForkedThreadWithPrefix(input: ForkPersistInput): void {
      runTx(() => {
        const parentRow = db.prepare('SELECT id, task_id, title FROM threads WHERE id = ?').get(input.parentThreadId) as
          | { id: string; task_id: string | null; title: string | null }
          | undefined;
        if (!parentRow) {
          db.prepare('INSERT INTO threads (id, task_id, title, parent_thread_id, created_at, updated_at) VALUES (?, NULL, ?, NULL, ?, ?)').run(
            input.parentThreadId,
            `Fork parent ${input.parentThreadId}`,
            input.now,
            input.now
          );
        }
        const taskId = parentRow?.task_id ?? null;

        db.prepare('INSERT INTO threads (id, task_id, title, parent_thread_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)').run(
          input.childThreadId,
          taskId,
          input.title,
          input.parentThreadId,
          input.now,
          input.now
        );

        const insertEvent = db.prepare(
          'INSERT INTO events (event_id, epoch, thread_id, run_id, work_unit_id, type, schema_version, dedupe_key, causation_id, tree_hash, occurred_at, payload_json) VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?)'
        );
        for (let i = 0; i < input.prefixEvents.length; i++) {
          const ev = input.prefixEvents[i]!;
          const p = ev.payload ?? {};
          const evRec = ev as unknown as Record<string, unknown>;
          const runId = typeof evRec.runId === 'string' ? evRec.runId : null;
          const workUnitId = typeof evRec.workUnitId === 'string' ? evRec.workUnitId : null;
          const treeHash = typeof evRec.treeHash === 'string' ? evRec.treeHash : null;
          const epochRaw = typeof evRec.epoch === 'string' ? evRec.epoch : '';
          const epoch = epochRaw || 'fork-epoch';
          const dedupeKey = `fork:${input.childThreadId}:${i}`;
          insertEvent.run(
            `evt_${input.childThreadId}_${i}_${randomUUID().slice(0, 8)}`,
            epoch,
            input.childThreadId,
            runId,
            workUnitId,
            ev.type,
            dedupeKey,
            null,
            treeHash,
            typeof ev.occurredAt === 'number' ? ev.occurredAt : input.now,
            JSON.stringify(p)
          );
        }

        db.prepare(
          "INSERT INTO meta (key, value_json) VALUES (?, ?)"
        ).run(
          `thread_fork:${input.childThreadId}`,
          JSON.stringify({
            forkedFrom: input.parentThreadId,
            forkedFromThreadId: input.parentThreadId,
            cutMessageId: input.cutMessageId,
            strategy: input.strategy,
            prefixCount: input.prefixEvents.length,
            driverKind: input.driverKind,
            cwd: input.cwd,
            createdAt: input.now,
          })
        );
      });
    },

    updateForkOutcome(childThreadId: string, outcome: { strategy: string; fallbackReason?: string; nativeSessionId?: string }): void {
      runTx(() => {
        const key = `thread_fork:${childThreadId}`;
        const row = db.prepare('SELECT value_json FROM meta WHERE key = ?').get(key) as { value_json: string } | undefined;
        let prev: Record<string, unknown> = {};
        if (row) {
          try { prev = JSON.parse(row.value_json) as Record<string, unknown>; } catch { prev = {}; }
        }
        const next = { ...prev, ...outcome };
        if (row) {
          db.prepare('UPDATE meta SET value_json = ? WHERE key = ?').run(JSON.stringify(next), key);
        } else {
          db.prepare('INSERT INTO meta (key, value_json) VALUES (?, ?)').run(key, JSON.stringify(next));
        }
      });
    },
  };
}

export interface ForkCorePort {
  getThreadEvents(input: { threadId: string; afterSeq?: number; beforeSeq?: number; limit?: number }): {
    events: DomainEventLike[];
    nextAfterSeq: number;
    hasMore: boolean;
  };
  openOrAttach?(input: { threadId: string; cwd: string; driverKind: string; reuseExisting?: boolean; mcpServers?: ReturnType<typeof mapAcpMcpServersToCore> }): Promise<{ bindingId?: string; nativeSessionId?: string }>;
  listThreadsInfo?(opts?: { limit?: number }): { threads: readonly unknown[]; bindings: readonly unknown[] };
}

export interface ForkSessionEngineOptions {
  core: ForkCorePort;
  store: ForkStore;
  idGen?: () => string;
  defaultDriverKind?: string;
  preferNativeFork?: boolean;
  nativeForkRuntime?: (info: { parentThreadId: string; childThreadId: string; cutMessageId?: string; cut?: ForkCutSpec }) => Promise<unknown> | unknown;
  now?: () => number;
  logger?: { debug?(message: string, meta?: Record<string, unknown>): void };
}

export class ForkSessionEngine {
  private readonly opts: ForkSessionEngineOptions;
  private readonly idGen: () => string;
  private readonly now: () => number;

  constructor(options: ForkSessionEngineOptions) {
    this.opts = options;
    this.idGen = options.idGen ?? (() => `thr_${randomUUID().slice(0, 12)}`);
    this.now = options.now ?? (() => Date.now());
  }

  private resolveDriverKind(threadId: string): string {
    if (this.opts.core.listThreadsInfo) {
      try {
        const info = this.opts.core.listThreadsInfo({ limit: 500 });
        for (const b of info.bindings) {
          const rec = b as Record<string, unknown>;
          if (String(rec.threadId ?? rec.thread_id) === threadId && typeof rec.driverKind === 'string' && rec.driverKind) {
            return rec.driverKind;
          }
        }
      } catch {
        // fallback
      }
    }
    return this.opts.defaultDriverKind ?? 'omp-rpc';
  }

  private fetchAllHistory(threadId: string): DomainEventLike[] {
    const out: DomainEventLike[] = [];
    let afterSeq = 0;
    for (let page = 0; page < 5000; page++) {
      const res = this.opts.core.getThreadEvents({ threadId, afterSeq, limit: 500 });
      out.push(...res.events);
      if (!res.hasMore || res.nextAfterSeq <= afterSeq) break;
      afterSeq = res.nextAfterSeq;
    }
    out.sort((a, b) => (typeof a.seq === 'number' ? a.seq : 0) - (typeof b.seq === 'number' ? b.seq : 0));
    return out;
  }

  async handleFork(_connId: string, params: unknown): Promise<{ sessionId: string }> {
    const { parentThreadId, cut } = parseForkCutSpec(params);
    const p = params && typeof params === 'object' ? (params as Record<string, unknown>) : {};
    const cwd = typeof p.cwd === 'string' && p.cwd.length > 0 ? p.cwd : process.cwd();
    const mcpServers = mapAcpMcpServersToCore(p.mcpServers);

    const history = this.fetchAllHistory(parentThreadId);
    const prefix = computeForkPrefixSlice(history, cut);

    const childThreadId = this.idGen();
    const title = `Fork of ${parentThreadId}`;
    const driverKind = this.resolveDriverKind(parentThreadId);
    const wantNative = this.opts.nativeForkRuntime !== undefined && this.opts.preferNativeFork !== false;
    const plannedStrategy = wantNative ? 'native_fork' : 'portable_context';

    // Persist child Thread + canonical prefix ledger in ONE synchronous transaction BEFORE returning sessionId
    this.opts.store.persistForkedThreadWithPrefix({
      parentThreadId,
      childThreadId,
      title,
      cwd,
      driverKind,
      prefixEvents: prefix,
      cutMessageId: cut.messageId ?? null,
      strategy: plannedStrategy,
      now: this.now(),
    });

    let finalStrategy = plannedStrategy;
    let fallbackReason: string | undefined;

    if (this.opts.nativeForkRuntime && wantNative) {
      try {
        await this.opts.nativeForkRuntime({
          parentThreadId,
          childThreadId,
          ...(cut.messageId !== undefined ? { cutMessageId: cut.messageId } : {}),
          cut,
        });
      } catch (err) {
        finalStrategy = 'portable_context';
        fallbackReason = err instanceof Error ? err.message : String(err);
      }
    }

    if (this.opts.core.openOrAttach) {
      try {
        await this.opts.core.openOrAttach({
          threadId: childThreadId,
          cwd,
          driverKind,
          reuseExisting: false,
          ...(mcpServers.length > 0 ? { mcpServers } : {}),
        });
      } catch (err) {
        this.opts.logger?.debug?.('fork child openOrAttach deferred to session/load', { message: err instanceof Error ? err.message : String(err) });
      }
    }

    if (finalStrategy !== plannedStrategy || this.opts.store.updateForkOutcome) {
      this.opts.store.updateForkOutcome?.(childThreadId, {
        strategy: finalStrategy,
        ...(fallbackReason !== undefined ? { fallbackReason } : {}),
      });
    }

    return { sessionId: childThreadId };
  }

  sessionFork(connId: string, params: unknown): Promise<{ sessionId: string }> {
    return this.handleFork(connId, params);
  }

  createHandlers(connId: string): Record<string, (params: unknown) => Promise<unknown>> {
    return {
      'session/fork': (params: unknown) => this.handleFork(connId, params),
    };
  }
}

export { ForkSessionEngine as ForkEngine };
