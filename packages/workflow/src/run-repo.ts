import type { DatabaseSync } from 'node:sqlite';
import type { WorkflowRunState } from './director.js';

type DbLike = Pick<DatabaseSync, 'prepare' | 'exec'>;

export class WorkflowRunRepo {
  private readonly db: DbLike;
  private readonly now: () => number;

  constructor(db: DatabaseSync | DbLike, opts: { now?: () => number } = {}) {
    this.db = db;
    this.now = opts.now ?? Date.now;
  }

  saveRun(state: WorkflowRunState): void {
    this.save(state);
  }

  save(state: WorkflowRunState): void {
    const now = this.now();
    const workflowId = state.ir.id ?? state.ir.name ?? 'workflow';
    const taskId = this.resolveExistingTaskId(state.taskId);
    const irJson = JSON.stringify(state.ir);
    const stateJson = JSON.stringify(state);
    const terminalAt = state.status === 'succeeded' || state.status === 'failed' || state.status === 'cancelled' ? (state.terminalAt ?? now) : null;

    this.db.exec('BEGIN IMMEDIATE;');
    try {
      this.db.prepare(
        `INSERT INTO workflow_runs (id, workflow_id, task_id, status, current_node_id, tree_hash, ir_json, state_json, created_at, updated_at, started_at, terminal_at)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?)
         ON CONFLICT(id) DO UPDATE SET
           workflow_id=excluded.workflow_id, task_id=excluded.task_id, status=excluded.status,
           current_node_id=excluded.current_node_id, tree_hash=excluded.tree_hash, ir_json=excluded.ir_json,
           state_json=excluded.state_json, updated_at=excluded.updated_at, terminal_at=excluded.terminal_at`,
      ).run(
        state.runId,
        workflowId,
        taskId,
        state.status,
        state.currentNodeId ?? null,
        typeof state.context.treeHash === 'string' ? state.context.treeHash : null,
        irJson,
        stateJson,
        state.createdAt || now,
        state.updatedAt || now,
        state.status === 'pending' ? null : state.createdAt || now,
        terminalAt,
      );

      for (const att of Object.values(state.attempts)) {
        this.db.prepare(
          `INSERT INTO workflow_node_attempts (id, run_id, node_id, attempt, execution_id, kind, status, outcome, input_json, output_json, started_at, ended_at, updated_at)
           VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)
           ON CONFLICT(id) DO UPDATE SET
             status=excluded.status, outcome=excluded.outcome, output_json=excluded.output_json, ended_at=excluded.ended_at, updated_at=excluded.updated_at`,
        ).run(
          att.attemptId,
          state.runId,
          att.nodeId,
          att.attempt,
          att.executionId,
          att.kind,
          att.status,
          att.outcome ?? null,
          JSON.stringify({ branchId: att.branchId, parentFanOutId: att.parentFanOutId }),
          att.output !== undefined ? JSON.stringify(att.output) : null,
          att.startedAt,
          att.endedAt ?? null,
          state.updatedAt || now,
        );
      }

      for (const t of Object.values(state.timers)) {
        const dbStatus = t.status === 'pending' ? 'pending' : t.status === 'fired' ? 'fired' : 'cancelled';
        this.db.prepare(
          `INSERT INTO workflow_timers (id, run_id, node_id, kind, fire_at, status, payload_json, created_at, updated_at)
           VALUES (?,?,?,?,?,?,?,?,?)
           ON CONFLICT(id) DO UPDATE SET
             fire_at=excluded.fire_at, status=excluded.status, payload_json=excluded.payload_json, updated_at=excluded.updated_at`,
        ).run(
          t.timerId,
          state.runId,
          t.nodeId ?? null,
          t.kind,
          t.fireAt,
          dbStatus,
          JSON.stringify(t.payload ?? {}),
          t.createdAt || now,
          now,
        );
      }

      this.db.exec('COMMIT;');
    } catch (e) {
      try { this.db.exec('ROLLBACK;'); } catch { /* ignore */ }
      throw e;
    }
  }

  private resolveExistingTaskId(taskId: string | undefined): string | null {
    if (!taskId) return null;
    const r = this.db.prepare('SELECT id FROM tasks WHERE id = ?').get(taskId) as { id: string } | undefined;
    return r ? r.id : null;
  }

  loadRun(runId: string): WorkflowRunState | null {
    const row = this.db.prepare('SELECT state_json, ir_json FROM workflow_runs WHERE id = ?').get(runId) as { state_json: string; ir_json: string } | undefined;
    if (!row) return null;
    try {
      const parsed = JSON.parse(row.state_json) as WorkflowRunState;
      if (parsed && typeof parsed.runId === 'string') return parsed;
    } catch { /* fall through */ }
    return null;
  }

  get(runId: string): WorkflowRunState | null {
    return this.loadRun(runId);
  }

  loadAttempts(runId: string): Array<Record<string, unknown>> {
    return this.db.prepare('SELECT * FROM workflow_node_attempts WHERE run_id = ? ORDER BY node_id, attempt').all(runId) as unknown as Array<Record<string, unknown>>;
  }

  loadPendingTimers(runId?: string, dueBeforeMs?: number): Array<Record<string, unknown>> {
    if (runId !== undefined && dueBeforeMs !== undefined) {
      return this.db.prepare("SELECT * FROM workflow_timers WHERE run_id = ? AND status = 'pending' AND fire_at <= ? ORDER BY fire_at ASC").all(runId, dueBeforeMs) as unknown as Array<Record<string, unknown>>;
    }
    if (dueBeforeMs !== undefined) {
      return this.db.prepare("SELECT * FROM workflow_timers WHERE status = 'pending' AND fire_at <= ? ORDER BY fire_at ASC").all(dueBeforeMs) as unknown as Array<Record<string, unknown>>;
    }
    if (runId !== undefined) {
      return this.db.prepare("SELECT * FROM workflow_timers WHERE run_id = ? AND status = 'pending' ORDER BY fire_at ASC").all(runId) as unknown as Array<Record<string, unknown>>;
    }
    return this.db.prepare("SELECT * FROM workflow_timers WHERE status = 'pending' ORDER BY fire_at ASC").all() as unknown as Array<Record<string, unknown>>;
  }

  listRunsByStatus(status: string, limit = 100): WorkflowRunState[] {
    const rows = this.db.prepare('SELECT state_json FROM workflow_runs WHERE status = ? ORDER BY updated_at DESC LIMIT ?').all(status, limit) as Array<{ state_json: string }>;
    const out: WorkflowRunState[] = [];
    for (const r of rows) {
      try { out.push(JSON.parse(r.state_json) as WorkflowRunState); } catch { /* skip corrupt */ }
    }
    return out;
  }

  markTimerStatus(timerId: string, status: 'pending' | 'fired' | 'cancelled'): void {
    this.db.prepare('UPDATE workflow_timers SET status = ?, updated_at = ? WHERE id = ?').run(status, this.now(), timerId);
  }

  deleteRun(runId: string): void {
    // workflow_node_attempts / workflow_timers cascade via FK ON DELETE CASCADE on workflow_runs(id).
    this.db.exec('BEGIN IMMEDIATE;');
    try {
      this.db.prepare('DELETE FROM workflow_runs WHERE id = ?').run(runId);
      this.db.exec('COMMIT;');
    } catch (e) {
      try { this.db.exec('ROLLBACK;'); } catch { /* ignore */ }
      throw e;
    }
  }

  getRun(runId: string): WorkflowRunState | null {
    return this.loadRun(runId);
  }

  findById(runId: string): WorkflowRunState | null {
    return this.loadRun(runId);
  }
}

export const RunRepo = WorkflowRunRepo;
