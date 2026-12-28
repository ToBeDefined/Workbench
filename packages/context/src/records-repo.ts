import crypto from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';
import { inTransaction } from '@wb/storage/tx';
import { prepared, ensureThreadRowInTx } from '@wb/storage/projections';
import { parseJson, stringifyJson } from '@wb/storage/json';
import { redactContextSecrets, redactStringSecretPatterns, type Provenance } from './blocks.js';

export type AdrStatus = 'proposed' | 'accepted' | 'superseded';
export interface AdrRecord {
  id: string;
  threadId: string;
  title: string;
  decision: string;
  rationale: string;
  status: AdrStatus;
  supersedesId?: string;
  supersededById?: string;
  provenance: Provenance;
  createdAt: number;
  updatedAt: number;
}

export type HypothesisStatus = 'open' | 'confirmed' | 'ruled_out';
export interface ContextHypothesisRecord {
  id: string;
  threadId: string;
  statement: string;
  status: HypothesisStatus;
  evidenceArtifactIds: string[];
  note?: string;
  provenance: Provenance;
  createdAt: number;
  updatedAt: number;
}

export interface ArtifactAnnotation {
  id: string;
  threadId: string;
  artifactId: string;
  annotation: string;
  lineStart?: number;
  lineEnd?: number;
  provenance: Provenance;
  createdAt: number;
}

function repoFail(code: string, reasonCode: string, message: string): never {
  throw Object.assign(new Error(message), { code, reasonCode });
}

function rowToAdr(r: Record<string, unknown>): AdrRecord {
  return {
    id: String(r.id),
    threadId: String(r.thread_id),
    title: String(r.title),
    decision: String(r.decision),
    rationale: String(r.rationale),
    status: r.status as AdrStatus,
    ...(r.supersedes_id ? { supersedesId: String(r.supersedes_id) } : {}),
    ...(r.superseded_by_id ? { supersededById: String(r.superseded_by_id) } : {}),
    provenance: parseJson<Provenance>(String(r.provenance_json)),
    createdAt: Number(r.created_at),
    updatedAt: Number(r.updated_at),
  };
}

function rowToHypothesis(r: Record<string, unknown>): ContextHypothesisRecord {
  return {
    id: String(r.id),
    threadId: String(r.thread_id),
    statement: String(r.statement),
    status: r.status as HypothesisStatus,
    evidenceArtifactIds: parseJson<string[]>(String(r.evidence_artifact_ids_json)),
    ...(r.note !== null && r.note !== undefined ? { note: String(r.note) } : {}),
    provenance: parseJson<Provenance>(String(r.provenance_json)),
    createdAt: Number(r.created_at),
    updatedAt: Number(r.updated_at),
  };
}

export class ContextRecordsRepo {
  private readonly db: DatabaseSync;
  private readonly now: () => number;

  constructor(db: DatabaseSync, opts: { now?: () => number } = {}) {
    this.db = db;
    this.now = opts.now ?? Date.now;
  }

  private getAdrOrThrow(id: string): AdrRecord {
    const row = prepared(this.db, 'SELECT * FROM adr_records WHERE id = ?').get(id) as Record<string, unknown> | undefined;
    if (!row) repoFail('NOT_FOUND', 'adr_not_found', `ADR ${id} not found`);
    return rowToAdr(row);
  }

  createAdr(input: {
    threadId: string;
    title: string;
    decision: string;
    rationale: string;
    provenance: Provenance;
    status?: 'proposed' | 'accepted';
    id?: string;
  }): AdrRecord {
    if (!input.title.trim() || !input.decision.trim() || !input.rationale.trim()) {
      repoFail('INVALID_INPUT', 'adr_fields_required', 'ADR title, decision and rationale are required');
    }
    const id = input.id ?? `adr_${crypto.randomUUID().slice(0, 12)}`;
    const now = this.now();
    return inTransaction(this.db, () => {
      ensureThreadRowInTx(this.db, input.threadId, now);
      prepared(
        this.db,
        `INSERT INTO adr_records (id, thread_id, title, decision, rationale, status, provenance_json, created_at, updated_at)
         VALUES (?,?,?,?,?,?,?,?,?)`,
      ).run(
        id,
        input.threadId,
        redactStringSecretPatterns(input.title),
        redactStringSecretPatterns(input.decision),
        redactStringSecretPatterns(input.rationale),
        input.status ?? 'proposed',
        stringifyJson(redactContextSecrets(input.provenance)),
        now,
        now,
      );
      return this.getAdrOrThrow(id);
    });
  }

  getAdr(id: string): AdrRecord | undefined {
    const row = prepared(this.db, 'SELECT * FROM adr_records WHERE id = ?').get(id) as Record<string, unknown> | undefined;
    return row ? rowToAdr(row) : undefined;
  }

  listAdrs(threadId: string): AdrRecord[] {
    return (prepared(this.db, 'SELECT * FROM adr_records WHERE thread_id = ? ORDER BY created_at ASC, id ASC').all(threadId) as Array<Record<string, unknown>>).map(rowToAdr);
  }

  acceptAdr(id: string): AdrRecord {
    return inTransaction(this.db, () => {
      const cur = this.getAdrOrThrow(id);
      if (cur.status === 'superseded') repoFail('INVALID_INPUT', 'adr_already_superseded', `Cannot accept superseded ADR ${id}`);
      if (cur.status === 'accepted') return cur;
      prepared(this.db, "UPDATE adr_records SET status = 'accepted', updated_at = ? WHERE id = ?").run(this.now(), id);
      return this.getAdrOrThrow(id);
    });
  }

  supersedeAdr(
    oldAdrId: string,
    input: { title?: string; decision?: string; rationale?: string; status?: 'proposed' | 'accepted'; provenance: Provenance; id?: string },
  ): { oldAdr: AdrRecord; newAdr: AdrRecord } {
    const now = this.now();
    return inTransaction(this.db, () => {
      const old = this.getAdrOrThrow(oldAdrId);
      if (old.status === 'superseded') {
        repoFail('VERSION_CONFLICT', 'adr_already_superseded', `ADR ${oldAdrId} was already superseded by ${old.supersededById ?? 'unknown'}`);
      }
      const newId = input.id ?? `adr_${crypto.randomUUID().slice(0, 12)}`;
      prepared(
        this.db,
        `INSERT INTO adr_records (id, thread_id, title, decision, rationale, status, supersedes_id, provenance_json, created_at, updated_at)
         VALUES (?,?,?,?,?,?,?,?,?,?)`,
      ).run(
        newId,
        old.threadId,
        redactStringSecretPatterns(input.title ?? old.title),
        redactStringSecretPatterns(input.decision ?? old.decision),
        redactStringSecretPatterns(input.rationale ?? old.rationale),
        input.status ?? 'accepted',
        old.id,
        stringifyJson(redactContextSecrets(input.provenance)),
        now,
        now,
      );
      prepared(
        this.db,
        "UPDATE adr_records SET status = 'superseded', superseded_by_id = ?, updated_at = ? WHERE id = ?",
      ).run(newId, now, old.id);
      return { oldAdr: this.getAdrOrThrow(old.id), newAdr: this.getAdrOrThrow(newId) };
    });
  }

  /** Ordered chain from oldest root ADR to newest successor ADR (cycle-safe). */
  getAdrChain(adrId: string): AdrRecord[] {
    const start = this.getAdrOrThrow(adrId);
    const seen = new Set<string>([start.id]);
    let root = start;
    while (root.supersedesId && !seen.has(root.supersedesId)) {
      const prev = this.getAdr(root.supersedesId);
      if (!prev) break;
      seen.add(prev.id);
      root = prev;
    }
    const chain: AdrRecord[] = [root];
    let cur = root;
    const forwardSeen = new Set<string>([root.id]);
    while (cur.supersededById && !forwardSeen.has(cur.supersededById)) {
      const next = this.getAdr(cur.supersededById);
      if (!next) break;
      forwardSeen.add(next.id);
      chain.push(next);
      cur = next;
    }
    return chain;
  }

  createHypothesis(input: {
    threadId: string;
    statement: string;
    provenance: Provenance;
    status?: HypothesisStatus;
    evidenceArtifactIds?: string[];
    note?: string;
    id?: string;
  }): ContextHypothesisRecord {
    if (!input.statement.trim()) repoFail('INVALID_INPUT', 'hypothesis_statement_required', 'Hypothesis statement is required');
    const id = input.id ?? `chyp_${crypto.randomUUID().slice(0, 12)}`;
    const now = this.now();
    return inTransaction(this.db, () => {
      ensureThreadRowInTx(this.db, input.threadId, now);
      prepared(
        this.db,
        `INSERT INTO hypothesis_records (id, thread_id, statement, status, evidence_artifact_ids_json, note, provenance_json, created_at, updated_at)
         VALUES (?,?,?,?,?,?,?,?,?)`,
      ).run(
        id,
        input.threadId,
        redactStringSecretPatterns(input.statement),
        input.status ?? 'open',
        stringifyJson([...new Set(input.evidenceArtifactIds ?? [])]),
        input.note !== undefined ? redactStringSecretPatterns(input.note) : null,
        stringifyJson(redactContextSecrets(input.provenance)),
        now,
        now,
      );
      const row = prepared(this.db, 'SELECT * FROM hypothesis_records WHERE id = ?').get(id) as Record<string, unknown>;
      return rowToHypothesis(row);
    });
  }

  updateHypothesisStatus(id: string, status: HypothesisStatus, note?: string): ContextHypothesisRecord {
    return inTransaction(this.db, () => {
      const exists = prepared(this.db, 'SELECT id FROM hypothesis_records WHERE id = ?').get(id);
      if (!exists) repoFail('NOT_FOUND', 'hypothesis_not_found', `Hypothesis ${id} not found`);
      prepared(this.db, 'UPDATE hypothesis_records SET status = ?, note = COALESCE(?, note), updated_at = ? WHERE id = ?')
        .run(status, note !== undefined ? redactStringSecretPatterns(note) : null, this.now(), id);
      const row = prepared(this.db, 'SELECT * FROM hypothesis_records WHERE id = ?').get(id) as Record<string, unknown>;
      return rowToHypothesis(row);
    });
  }

  addHypothesisEvidence(id: string, artifactId: string): ContextHypothesisRecord {
    if (!artifactId.trim()) repoFail('INVALID_INPUT', 'artifact_id_required', 'artifactId must be non-empty');
    return inTransaction(this.db, () => {
      const row = prepared(this.db, 'SELECT * FROM hypothesis_records WHERE id = ?').get(id) as Record<string, unknown> | undefined;
      if (!row) repoFail('NOT_FOUND', 'hypothesis_not_found', `Hypothesis ${id} not found`);
      const cur = rowToHypothesis(row);
      const nextIds = cur.evidenceArtifactIds.includes(artifactId)
        ? cur.evidenceArtifactIds
        : [...cur.evidenceArtifactIds, artifactId];
      prepared(this.db, 'UPDATE hypothesis_records SET evidence_artifact_ids_json = ?, updated_at = ? WHERE id = ?')
        .run(stringifyJson(nextIds), this.now(), id);
      const nextRow = prepared(this.db, 'SELECT * FROM hypothesis_records WHERE id = ?').get(id) as Record<string, unknown>;
      return rowToHypothesis(nextRow);
    });
  }

  listHypotheses(threadId: string, status?: HypothesisStatus): ContextHypothesisRecord[] {
    const rows = status
      ? prepared(this.db, 'SELECT * FROM hypothesis_records WHERE thread_id = ? AND status = ? ORDER BY created_at ASC').all(threadId, status)
      : prepared(this.db, 'SELECT * FROM hypothesis_records WHERE thread_id = ? ORDER BY created_at ASC').all(threadId);
    return (rows as Array<Record<string, unknown>>).map(rowToHypothesis);
  }

  addAnnotation(input: {
    threadId: string;
    artifactId: string;
    annotation: string;
    lineStart?: number;
    lineEnd?: number;
    provenance: Provenance;
    id?: string;
  }): ArtifactAnnotation {
    if (!input.artifactId.trim() || !input.annotation.trim()) {
      repoFail('INVALID_INPUT', 'annotation_fields_required', 'artifactId and annotation are required');
    }
    const id = input.id ?? `ann_${crypto.randomUUID().slice(0, 12)}`;
    const now = this.now();
    return inTransaction(this.db, () => {
      ensureThreadRowInTx(this.db, input.threadId, now);
      prepared(
        this.db,
        `INSERT INTO artifact_annotations (id, thread_id, artifact_id, annotation, line_start, line_end, provenance_json, created_at)
         VALUES (?,?,?,?,?,?,?,?)`,
      ).run(
        id,
        input.threadId,
        input.artifactId,
        redactStringSecretPatterns(input.annotation),
        input.lineStart ?? null,
        input.lineEnd ?? null,
        stringifyJson(redactContextSecrets(input.provenance)),
        now,
      );
      const row = prepared(this.db, 'SELECT * FROM artifact_annotations WHERE id = ?').get(id) as Record<string, unknown>;
      return {
        id: String(row.id),
        threadId: String(row.thread_id),
        artifactId: String(row.artifact_id),
        annotation: String(row.annotation),
        ...(row.line_start !== null && row.line_start !== undefined ? { lineStart: Number(row.line_start) } : {}),
        ...(row.line_end !== null && row.line_end !== undefined ? { lineEnd: Number(row.line_end) } : {}),
        provenance: parseJson<Provenance>(String(row.provenance_json)),
        createdAt: Number(row.created_at),
      };
    });
  }

  listAnnotations(threadId: string, artifactId?: string): ArtifactAnnotation[] {
    const rows = artifactId
      ? prepared(this.db, 'SELECT * FROM artifact_annotations WHERE thread_id = ? AND artifact_id = ? ORDER BY created_at ASC').all(threadId, artifactId)
      : prepared(this.db, 'SELECT * FROM artifact_annotations WHERE thread_id = ? ORDER BY created_at ASC').all(threadId);
    return (rows as Array<Record<string, unknown>>).map((row) => ({
      id: String(row.id),
      threadId: String(row.thread_id),
      artifactId: String(row.artifact_id),
      annotation: String(row.annotation),
      ...(row.line_start !== null && row.line_start !== undefined ? { lineStart: Number(row.line_start) } : {}),
      ...(row.line_end !== null && row.line_end !== undefined ? { lineEnd: Number(row.line_end) } : {}),
      provenance: parseJson<Provenance>(String(row.provenance_json)),
      createdAt: Number(row.created_at),
    }));
  }

  deleteAnnotation(id: string): boolean {
    const info = prepared(this.db, 'DELETE FROM artifact_annotations WHERE id = ?').run(id);
    return Number(info.changes) > 0;
  }
}
