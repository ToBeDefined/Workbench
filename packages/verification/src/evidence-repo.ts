import type { DatabaseSync } from 'node:sqlite';
import { GateEvidenceSchema, EvidenceKindSchema, EvidenceVerdictSchema } from '@wb/contracts/verification';
import type { GateEvidence } from '@wb/contracts/verification';

type DbLike = Pick<DatabaseSync, 'prepare' | 'exec'>;

export const EVIDENCE_ARTIFACT_OWNER_REGISTRATION = {
  ownerKind: 'evidence',
  table: 'verification_evidence',
  pk: 'id',
} as const;

export interface EvidenceRecordInput {
  id: string;
  taskId?: string | undefined;
  workUnitId?: string | undefined;
  gateId?: string | undefined;
  criterionId?: string | undefined;
  kind?: string | undefined;
  verdict: string;
  treeHash: string;
  buildArtifactSha?: string | undefined;
  headCommitSha?: string | undefined;
  worktreeId?: string | undefined;
  runnerId?: string | undefined;
  deviceId?: string | undefined;
  jobId?: string | undefined;
  summary?: string | undefined;
  originalFailureSeen?: boolean | undefined;
  artifacts?: Array<{ sha256: string; sizeBytes?: number; mediaType?: string; kind?: string; preview?: string }> | undefined;
  provenance?: unknown;
  toolchain?: Record<string, string> | undefined;
  attempts?: unknown[] | undefined;
  durationMs?: number | undefined;
  startedAt?: number | undefined;
  createdAt?: number | undefined;
  expiresAt?: number | undefined;
  [key: string]: unknown;
}

export interface LatestEvidenceMatch {
  evidence: GateEvidence | null;
  stale: boolean;
  matchesCurrentTree: boolean;
  reason?: string | undefined;
}

export class EvidenceRepo {
  private readonly db: DbLike;
  private readonly now: () => number;

  constructor(db: DbLike, opts: { now?: () => number } = {}) {
    this.db = db;
    this.now = opts.now ?? Date.now;
  }

  insert(ev: EvidenceRecordInput): GateEvidence {
    return this.saveEvidence(ev);
  }

  saveEvidence(ev: EvidenceRecordInput): GateEvidence {
    const now = this.now();
    const createdAt = ev.createdAt ?? now;
    const id = ev.id;
    const kindParsed = EvidenceKindSchema.parse(ev.kind ?? 'ui_test');
    const verdictParsed = EvidenceVerdictSchema.parse(ev.verdict);
    if (!id || !ev.treeHash) throw new Error('EvidenceRepo requires id and treeHash');
    const gateId = ev.gateId ?? ev.criterionId ?? 'evidence';

    const rowArgs = [
      id,
      ev.taskId ?? null,
      ev.workUnitId ?? null,
      gateId,
      ev.criterionId ?? null,
      kindParsed,
      verdictParsed,
      ev.treeHash,
      ev.buildArtifactSha ?? null,
      ev.headCommitSha ?? null,
      ev.worktreeId ?? null,
      ev.runnerId ?? null,
      ev.deviceId ?? null,
      ev.jobId ?? null,
      ev.summary ?? null,
      ev.originalFailureSeen === true ? 1 : 0,
      JSON.stringify(ev.artifacts ?? []),
      ev.provenance !== undefined ? JSON.stringify(ev.provenance) : null,
      ev.toolchain ? JSON.stringify(ev.toolchain) : null,
      ev.attempts ? JSON.stringify(ev.attempts) : null,
      ev.durationMs ?? null,
      ev.startedAt ?? null,
      createdAt,
      ev.expiresAt ?? null,
    ];

    this.db.exec('BEGIN IMMEDIATE;');
    try {
      this.db.prepare(
        `INSERT INTO verification_evidence (id, task_id, work_unit_id, gate_id, criterion_id, kind, verdict, tree_hash, build_artifact_sha, head_commit_sha, worktree_id, runner_id, device_id, job_id, summary, original_failure_seen, artifacts_json, provenance_json, toolchain_json, attempts_json, duration_ms, started_at, created_at, expires_at)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
         ON CONFLICT(id) DO UPDATE SET
           task_id=excluded.task_id, work_unit_id=excluded.work_unit_id, gate_id=excluded.gate_id, criterion_id=excluded.criterion_id,
           kind=excluded.kind, verdict=excluded.verdict, tree_hash=excluded.tree_hash, build_artifact_sha=excluded.build_artifact_sha,
           head_commit_sha=excluded.head_commit_sha, worktree_id=excluded.worktree_id, runner_id=excluded.runner_id,
           device_id=excluded.device_id, job_id=excluded.job_id, summary=excluded.summary,
           original_failure_seen=excluded.original_failure_seen, artifacts_json=excluded.artifacts_json,
           provenance_json=excluded.provenance_json, toolchain_json=excluded.toolchain_json, attempts_json=excluded.attempts_json,
           duration_ms=excluded.duration_ms, started_at=excluded.started_at, expires_at=excluded.expires_at`,
      ).run(...rowArgs);

      // Same-transaction CAS links for any sha256 objects already registered in `artifacts` metadata.
      const shas = new Set<string>();
      if (ev.buildArtifactSha && /^[0-9a-f]{64}$/.test(ev.buildArtifactSha)) shas.add(ev.buildArtifactSha);
      for (const a of ev.artifacts ?? []) {
        if (a && typeof a.sha256 === 'string' && /^[0-9a-f]{64}$/.test(a.sha256)) shas.add(a.sha256);
      }
      for (const sha of shas) {
        this.db.prepare(
          "INSERT OR IGNORE INTO artifact_links (sha256, owner_kind, owner_id) SELECT ?, 'evidence', ? WHERE EXISTS (SELECT 1 FROM artifacts WHERE sha256 = ?)",
        ).run(sha, id, sha);
      }

      this.db.exec('COMMIT;');
    } catch (e) {
      try { this.db.exec('ROLLBACK;'); } catch { /* ignore */ }
      throw e;
    }

    return this.findById(id)!;
  }

  private rowToEvidence(row: Record<string, unknown>): GateEvidence {
    const obj: Record<string, unknown> = {
      id: String(row.id),
      gateId: String(row.gate_id ?? row.criterion_id ?? 'evidence'),
      kind: row.kind,
      treeHash: String(row.tree_hash),
      verdict: row.verdict,
      originalFailureSeen: Number(row.original_failure_seen) === 1,
      createdAt: Number(row.created_at),
    };
    if (row.task_id !== null && row.task_id !== undefined) obj.taskId = row.task_id;
    if (row.work_unit_id !== null && row.work_unit_id !== undefined) obj.workUnitId = row.work_unit_id;
    if (row.criterion_id !== null && row.criterion_id !== undefined) obj.criterionId = row.criterion_id;
    if (row.worktree_id !== null && row.worktree_id !== undefined) obj.worktreeId = row.worktree_id;
    if (row.build_artifact_sha !== null && row.build_artifact_sha !== undefined) obj.buildArtifactSha = row.build_artifact_sha;
    if (row.runner_id !== null && row.runner_id !== undefined) obj.runnerId = row.runner_id;
    if (row.toolchain_json) {
      try { obj.toolchain = JSON.parse(String(row.toolchain_json)); } catch { /* skip */ }
    }
    if (row.attempts_json) {
      try { obj.attempts = JSON.parse(String(row.attempts_json)); } catch { /* skip */ }
    }
    if (row.summary !== null && row.summary !== undefined) obj.summary = row.summary;
    if (row.duration_ms !== null && row.duration_ms !== undefined) obj.durationMs = Number(row.duration_ms);
    if (row.started_at !== null && row.started_at !== undefined) obj.startedAt = Number(row.started_at);
    if (row.expires_at !== null && row.expires_at !== undefined) obj.expiresAt = Number(row.expires_at);
    if (row.device_id) {
      obj.toolchain = { ...(isPlainObj(obj.toolchain) ? obj.toolchain : {}), deviceId: String(row.device_id) };
    }
    if (row.head_commit_sha) {
      obj.toolchain = { ...(isPlainObj(obj.toolchain) ? obj.toolchain : {}), headCommitSha: String(row.head_commit_sha) };
    }
    return GateEvidenceSchema.parse(obj);
  }

  findById(id: string): GateEvidence | null {
    const row = this.db.prepare('SELECT * FROM verification_evidence WHERE id = ?').get(id) as Record<string, unknown> | undefined;
    return row ? this.rowToEvidence(row) : null;
  }

  listForGate(opts: { gateId: string; taskId?: string; workUnitId?: string; treeHash?: string; limit?: number }): GateEvidence[] {
    const clauses = ['gate_id = ?'];
    const args: Array<string | number> = [opts.gateId];
    if (opts.taskId !== undefined) { clauses.push('task_id = ?'); args.push(opts.taskId); }
    if (opts.workUnitId !== undefined) { clauses.push('work_unit_id = ?'); args.push(opts.workUnitId); }
    if (opts.treeHash !== undefined) { clauses.push('tree_hash = ?'); args.push(opts.treeHash); }
    const limit = Math.max(1, Math.min(1000, Math.floor(opts.limit ?? 100)));
    const sql = `SELECT * FROM verification_evidence WHERE ${clauses.join(' AND ')} ORDER BY created_at DESC, id ASC LIMIT ${limit}`;
    const rows = this.db.prepare(sql).all(...args) as Array<Record<string, unknown>>;
    return rows.map((r) => this.rowToEvidence(r));
  }

  listByTask(taskId: string, opts: { treeHash?: string; gateId?: string } = {}): GateEvidence[] {
    const clauses = ['task_id = ?'];
    const args: string[] = [taskId];
    if (opts.treeHash !== undefined) { clauses.push('tree_hash = ?'); args.push(opts.treeHash); }
    if (opts.gateId !== undefined) { clauses.push('gate_id = ?'); args.push(opts.gateId); }
    const sql = `SELECT * FROM verification_evidence WHERE ${clauses.join(' AND ')} ORDER BY created_at DESC, id ASC LIMIT 500`;
    const rows = this.db.prepare(sql).all(...args) as Array<Record<string, unknown>>;
    return rows.map((r) => this.rowToEvidence(r));
  }

  findLatest(opts: { workUnitId?: string; taskId?: string; gateId: string; currentTreeHash?: string; now?: number }): LatestEvidenceMatch {
    const list = this.listForGate({ gateId: opts.gateId, ...(opts.taskId !== undefined ? { taskId: opts.taskId } : {}), ...(opts.workUnitId !== undefined ? { workUnitId: opts.workUnitId } : {}), limit: 1 });
    const latest = list[0] ?? null;
    if (!latest) return { evidence: null, stale: false, matchesCurrentTree: false, reason: 'no_evidence' };
    const now = opts.now ?? this.now();
    const treeStale = opts.currentTreeHash !== undefined ? latest.treeHash !== opts.currentTreeHash : false;
    const timeExpired = latest.expiresAt !== undefined && now >= latest.expiresAt;
    const stale = treeStale || timeExpired;
    return {
      evidence: latest,
      stale,
      matchesCurrentTree: !treeStale && latest.verdict === 'pass',
      ...(stale ? { reason: treeStale ? 'stale_tree_hash' : 'expired' } : {}),
    };
  }

  // GC reverse-reconciliation hook: unlink evidence rows that no longer exist in verification_evidence (registered owner_kind='evidence').
  deleteEvidenceInTx(evidenceId: string): number {
    this.db.prepare("DELETE FROM artifact_links WHERE owner_kind = 'evidence' AND owner_id = ?").run(evidenceId);
    const res = this.db.prepare('DELETE FROM verification_evidence WHERE id = ?').run(evidenceId);
    return Number(res.changes);
  }
}

export const EvidenceRepository = EvidenceRepo;

function isPlainObj(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}
