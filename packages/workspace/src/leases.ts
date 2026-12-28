import type { WorkbenchDb } from '@wb/storage/db';
import { inTransaction } from '@wb/storage/tx';

export class WorkspaceLeaseError extends Error {
  readonly domainCode: string;
  readonly code: string;
  readonly reasonCode: string;
  readonly details?: Record<string, unknown>;

  constructor(domainCode: string, reasonCode: string, message: string, details?: Record<string, unknown>) {
    super(message);
    this.name = 'WorkspaceLeaseError';
    this.domainCode = domainCode;
    this.code = domainCode;
    this.reasonCode = reasonCode;
    if (details !== undefined) this.details = details;
  }
}

export function makeWorkspaceError(domainCode: string, reasonCode: string, message: string, details?: Record<string, unknown>): WorkspaceLeaseError {
  return new WorkspaceLeaseError(domainCode, reasonCode, message, details);
}

export interface WorktreeWriterLease {
  worktreeId: string;
  generation: number;
  fencingGeneration: number;
  status: string;
  acquiredAt: number;
}

export interface WorktreeLeaseHandle extends WorktreeWriterLease {
  assertValid(): void;
  release(): void;
}

export interface AcquireWorktreeLeaseOptions {
  db: WorkbenchDb;
  worktreeId: string;
  taskId?: string;
  now?: () => number;
}

function readWorktreeLeaseRow(db: WorkbenchDb, worktreeId: string): { id: string; status: string; fencing_generation: number } {
  const row = db.prepare('SELECT id, status, fencing_generation FROM worktrees WHERE id = ?').get(worktreeId) as
    | { id: string; status: string; fencing_generation: number }
    | undefined;
  if (!row) {
    throw new WorkspaceLeaseError('NOT_FOUND', 'worktree_not_found', `worktrees row ${worktreeId} not found`);
  }
  return row;
}

/**
 * DB generation-based worktree writer lease on worktrees.fencing_generation.
 * Each acquire atomically bumps fencing_generation inside BEGIN IMMEDIATE, fencing out all older holders
 * across processes and main-DB connections.
 */
export function acquireWorktreeLease(opts: AcquireWorktreeLeaseOptions): WorktreeWriterLease {
  const now = opts.now ? opts.now() : Date.now();
  return inTransaction(opts.db, () => {
    const row = readWorktreeLeaseRow(opts.db, opts.worktreeId);
    if (row.status === 'removed') {
      throw new WorkspaceLeaseError('WORKTREE_BUSY', 'worktree_removed', `worktree ${opts.worktreeId} has status removed`);
    }
    const nextGen = row.fencing_generation + 1;
    const nextStatus = row.status === 'active' || row.status === 'ready' || row.status === 'leased' ? 'leased' : row.status;
    if (opts.taskId) {
      opts.db.prepare('UPDATE worktrees SET fencing_generation = ?, status = ?, owner_task_id = ?, updated_at = ? WHERE id = ?')
        .run(nextGen, nextStatus, opts.taskId, now, opts.worktreeId);
    } else {
      opts.db.prepare('UPDATE worktrees SET fencing_generation = ?, status = ?, updated_at = ? WHERE id = ?')
        .run(nextGen, nextStatus, now, opts.worktreeId);
    }
    return {
      worktreeId: opts.worktreeId,
      generation: nextGen,
      fencingGeneration: nextGen,
      status: nextStatus,
      acquiredAt: now,
    };
  });
}

export function assertWorktreeLeaseValid(db: WorkbenchDb, worktreeId: string, generation: number): void {
  const row = readWorktreeLeaseRow(db, worktreeId);
  if (row.status === 'removed' || row.status === 'released' || row.fencing_generation !== generation) {
    throw new WorkspaceLeaseError(
      'STALE_GENERATION',
      'worktree_lease_stale',
      `Worktree writer lease generation mismatch for ${worktreeId}: expected generation ${generation}, DB has generation ${row.fencing_generation} (status=${row.status})`,
      { worktreeId, expectedGeneration: generation, currentGeneration: row.fencing_generation, status: row.status },
    );
  }
}

export function releaseWorktreeLease(db: WorkbenchDb, worktreeId: string, generation: number, now: () => number = Date.now): void {
  assertWorktreeLeaseValid(db, worktreeId, generation);
  inTransaction(db, () => {
    const r = db.prepare("UPDATE worktrees SET status = 'ready', updated_at = ? WHERE id = ? AND fencing_generation = ?")
      .run(now(), worktreeId, generation);
    if (Number(r.changes) !== 1) {
      throw new WorkspaceLeaseError('STALE_GENERATION', 'worktree_lease_stale', `Lease release CAS failed for ${worktreeId} gen ${generation}`);
    }
  });
}

export function createWorktreeLeaseHandle(db: WorkbenchDb, worktreeId: string, taskId?: string, now?: () => number): WorktreeLeaseHandle {
  const lease = acquireWorktreeLease({ db, worktreeId, ...(taskId !== undefined ? { taskId } : {}), ...(now ? { now } : {}) });
  let released = false;
  return {
    ...lease,
    assertValid() {
      if (released) {
        throw new WorkspaceLeaseError('STALE_GENERATION', 'worktree_lease_released', `Worktree writer lease for ${worktreeId} already released`);
      }
      assertWorktreeLeaseValid(db, worktreeId, lease.generation);
    },
    release() {
      if (released) return;
      releaseWorktreeLease(db, worktreeId, lease.generation, now);
      released = true;
    },
  };
}
