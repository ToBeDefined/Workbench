import { randomUUID } from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';
import { inTransaction } from '@wb/storage/tx';
import { parseJson, stringifyJson } from '@wb/storage/json';

export function threadWriterKey(threadId: string): string {
  return `wb_thread_writer:${threadId}`;
}

export interface SessionBindingRow {
  id: string;
  threadId: string;
  taskId: string | null;
  driverKind: string;
  driverInstanceId: string;
  runnerId: string;
  nativeSessionId: string | null;
  sessionFilePath: string | null;
  status: string;
  activeWriterKey: string | null;
  fencingGeneration: number;
  lastNativeSeq: number;
  lastDeliveredEventSeq: number;
  capabilities: Record<string, unknown>;
  config: Record<string, unknown>;
  createdAt: number;
  updatedAt: number;
}

export interface CreateBindingInput {
  id?: string;
  threadId: string;
  taskId?: string;
  driverKind: string;
  driverInstanceId?: string;
  runnerId?: string;
  nativeSessionId?: string;
  sessionFilePath?: string;
  status?: string;
  activeWriter?: boolean;
  capabilities?: Record<string, unknown>;
  config?: Record<string, unknown>;
  now?: number;
}

interface RawBindingRow {
  id: string;
  thread_id: string;
  task_id: string | null;
  driver_kind: string;
  driver_instance_id: string;
  runner_id: string;
  native_session_id: string | null;
  session_file_path: string | null;
  status: string;
  active_writer_key: string | null;
  fencing_generation: number;
  last_native_seq: number;
  last_delivered_event_seq: number;
  capabilities_json: string;
  config_json: string;
  created_at: number;
  updated_at: number;
}

function mapRow(r: RawBindingRow): SessionBindingRow {
  return {
    id: r.id,
    threadId: r.thread_id,
    taskId: r.task_id,
    driverKind: r.driver_kind,
    driverInstanceId: r.driver_instance_id,
    runnerId: r.runner_id,
    nativeSessionId: r.native_session_id,
    sessionFilePath: r.session_file_path,
    status: r.status,
    activeWriterKey: r.active_writer_key,
    fencingGeneration: r.fencing_generation,
    lastNativeSeq: r.last_native_seq,
    lastDeliveredEventSeq: r.last_delivered_event_seq,
    capabilities: parseJson<Record<string, unknown>>(r.capabilities_json) ?? {},
    config: parseJson<Record<string, unknown>>(r.config_json) ?? {},
    createdAt: r.created_at,
    updatedAt: r.updated_at,
  };
}

export function ensureThreadAndTaskInTx(db: DatabaseSync, threadId: string, taskId: string | undefined, now: number, title?: string, parentThreadId?: string): void {
  if (taskId) {
    db.prepare(
      `INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at)
       VALUES (?, ?, ?, 'pending', 'A2', '{}', '{}', ?, ?)`,
    ).run(taskId, title ?? `Task ${taskId}`, title ?? taskId, now, now);
  }
  db.prepare('INSERT OR IGNORE INTO threads (id, task_id, parent_thread_id, title, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)').run(
    threadId,
    taskId ?? null,
    parentThreadId ?? null,
    title ?? null,
    now,
    now,
  );
  if (taskId) {
    db.prepare('UPDATE threads SET task_id = COALESCE(task_id, ?), updated_at = ? WHERE id = ?').run(taskId, now, threadId);
  }
  if (parentThreadId) {
    db.prepare('UPDATE threads SET parent_thread_id = COALESCE(parent_thread_id, ?), updated_at = ? WHERE id = ?').run(parentThreadId, now, threadId);
  }
}

export class BindingRepo {
  readonly db: DatabaseSync;
  private readonly nowFn: () => number;

  constructor(db: DatabaseSync, opts: { now?: () => number } = {}) {
    this.db = db;
    this.nowFn = opts.now ?? Date.now;
  }

  createBinding(input: CreateBindingInput): SessionBindingRow {
    const now = input.now ?? this.nowFn();
    const id = input.id ?? `bind_${randomUUID().slice(0, 16)}`;
    const activeWriter = input.activeWriter === true;
    const config = { ...input.config };
    const taskId = input.taskId;
    inTransaction(this.db, () => {
      ensureThreadAndTaskInTx(this.db, input.threadId, taskId, now);
      this.db
        .prepare(
          `INSERT INTO session_bindings
             (id, thread_id, task_id, driver_kind, driver_instance_id, runner_id, native_session_id, session_file_path,
              status, active_writer_key, fencing_generation, capabilities_json, config_json, last_native_seq, last_delivered_event_seq, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, 0, 0, ?, ?)`,
        )
        .run(
          id,
          input.threadId,
          taskId ?? null,
          input.driverKind,
          input.driverInstanceId ?? 'default',
          input.runnerId ?? 'local',
          input.nativeSessionId ?? null,
          input.sessionFilePath ?? null,
          input.status ?? (activeWriter ? 'active' : 'parked'),
          activeWriter ? threadWriterKey(input.threadId) : null,
          stringifyJson(input.capabilities ?? {}),
          stringifyJson(config),
          now,
          now,
        );
    });
    return this.getBindingOrThrow(id);
  }

  getBinding(bindingId: string): SessionBindingRow | undefined {
    const r = this.db.prepare('SELECT * FROM session_bindings WHERE id = ?').get(bindingId) as RawBindingRow | undefined;
    return r ? mapRow(r) : undefined;
  }

  getBindingOrThrow(bindingId: string): SessionBindingRow {
    const b = this.getBinding(bindingId);
    if (!b) {
      const err = new Error(`binding ${bindingId} not found`);
      (err as Error & { code?: string }).code = 'NOT_FOUND';
      throw err;
    }
    return b;
  }

  getActiveWriterBinding(threadId: string): SessionBindingRow | undefined {
    const key = threadWriterKey(threadId);
    const r = this.db
      .prepare('SELECT * FROM session_bindings WHERE thread_id = ? AND active_writer_key = ? ORDER BY updated_at DESC LIMIT 1')
      .get(threadId, key) as RawBindingRow | undefined;
    if (r) return mapRow(r);
    const r2 = this.db
      .prepare('SELECT * FROM session_bindings WHERE thread_id = ? AND active_writer_key IS NOT NULL ORDER BY updated_at DESC LIMIT 1')
      .get(threadId) as RawBindingRow | undefined;
    return r2 ? mapRow(r2) : undefined;
  }

  listBindingsForThread(threadId: string): SessionBindingRow[] {
    const rows = this.db.prepare('SELECT * FROM session_bindings WHERE thread_id = ? ORDER BY created_at ASC, rowid ASC').all(threadId) as unknown as RawBindingRow[];
    return rows.map(mapRow);
  }

  listThreads(opts: { taskId?: string; limit?: number } = {}): Array<Record<string, unknown>> {
    const limit = Math.min(500, Math.max(1, opts.limit ?? 100));
    const rows = opts.taskId
      ? (this.db.prepare('SELECT * FROM threads WHERE task_id = ? ORDER BY updated_at DESC LIMIT ?').all(opts.taskId, limit) as Array<Record<string, unknown>>)
      : (this.db.prepare('SELECT * FROM threads ORDER BY updated_at DESC LIMIT ?').all(limit) as Array<Record<string, unknown>>);
    return rows.map((r) => ({
      id: String(r.id),
      taskId: (r.task_id as string | null) ?? null,
      title: (r.title as string | null) ?? null,
      parentThreadId: (r.parent_thread_id as string | null) ?? null,
      createdAt: Number(r.created_at),
      updatedAt: Number(r.updated_at),
    }));
  }

  updateBindingStatus(bindingId: string, status: string, opts: { clearWriter?: boolean; now?: number } = {}): void {
    const now = opts.now ?? this.nowFn();
    if (opts.clearWriter !== false) {
      this.db.prepare('UPDATE session_bindings SET status = ?, active_writer_key = NULL, updated_at = ? WHERE id = ?').run(status, now, bindingId);
    } else {
      this.db.prepare('UPDATE session_bindings SET status = ?, updated_at = ? WHERE id = ?').run(status, now, bindingId);
    }
  }

  updateNativeRef(bindingId: string, ref: { sessionId?: string; sessionFile?: string; lastNativeSeq?: number; capabilities?: Record<string, unknown> }): void {
    const cur = this.getBinding(bindingId);
    if (!cur) return;
    const now = this.nowFn();
    this.db
      .prepare(
        `UPDATE session_bindings SET
           native_session_id = COALESCE(?, native_session_id),
           session_file_path = COALESCE(?, session_file_path),
           last_native_seq = MAX(last_native_seq, ?),
           capabilities_json = COALESCE(?, capabilities_json),
           updated_at = ?
         WHERE id = ?`,
      )
      .run(
        ref.sessionId ?? null,
        ref.sessionFile ?? null,
        ref.lastNativeSeq ?? 0,
        ref.capabilities !== undefined ? stringifyJson(ref.capabilities) : null,
        now,
        bindingId,
      );
  }

  mergeConfig(bindingId: string, patch: Record<string, unknown>): void {
    const cur = this.getBinding(bindingId);
    if (!cur) return;
    const next = { ...cur.config, ...patch };
    this.db.prepare('UPDATE session_bindings SET config_json = ?, updated_at = ? WHERE id = ?').run(stringifyJson(next), this.nowFn(), bindingId);
  }

  /**
   * Reclaims active_writer_key rows that are NOT in the live handle set of this process (e.g. leftover from crashed daemon).
   * Never touches bindings listed in `liveBindingIds`.
   */
  reclaimStaleWriterLeasesForThread(threadId: string, liveBindingIds: ReadonlySet<string>): number {
    const stale = this.db
      .prepare('SELECT id FROM session_bindings WHERE thread_id = ? AND active_writer_key IS NOT NULL')
      .all(threadId) as Array<{ id: string }>;
    let n = 0;
    for (const s of stale) {
      if (liveBindingIds.has(s.id)) continue;
      this.db
        .prepare("UPDATE session_bindings SET active_writer_key = NULL, status = CASE WHEN status IN ('closed','observed') THEN status ELSE 'interrupted' END, updated_at = ? WHERE id = ? AND active_writer_key IS NOT NULL")
        .run(this.nowFn(), s.id);
      n += 1;
    }
    return n;
  }

  swapActiveWriterInTx(input: { threadId: string; nextBindingId: string; expectedCurrentBindingId?: string | null }): { fencingGeneration: number } {
    return inTransaction(this.db, () => {
      const now = this.nowFn();
      const key = threadWriterKey(input.threadId);
      const current = this.getActiveWriterBinding(input.threadId);
      const currentId = current?.id ?? null;
      if (input.expectedCurrentBindingId !== undefined && input.expectedCurrentBindingId !== currentId) {
        throw Object.assign(new Error('active writer binding changed concurrently'), { code: 'VERSION_CONFLICT' });
      }
      if (currentId && currentId !== input.nextBindingId) {
        this.db.prepare("UPDATE session_bindings SET active_writer_key = NULL, status = 'parked', updated_at = ? WHERE id = ?").run(now, currentId);
      }
      const res = this.db
        .prepare("UPDATE session_bindings SET active_writer_key = ?, status = 'active', fencing_generation = fencing_generation + 1, updated_at = ? WHERE id = ?")
        .run(key, now, input.nextBindingId);
      if (Number(res.changes) !== 1) {
        throw new Error(`failed to set active writer on binding ${input.nextBindingId}`);
      }
      const next = this.getBindingOrThrow(input.nextBindingId);
      return { fencingGeneration: next.fencingGeneration };
    });
  }
}
