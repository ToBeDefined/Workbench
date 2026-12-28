import crypto from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';
import { inTransaction } from '@wb/storage/tx';
import { prepared, ensureThreadRowInTx } from '@wb/storage/projections';
import { parseJson, stringifyJson } from '@wb/storage/json';
import { canWriteHumanProvenance } from '@wb/contracts/evidence';
import {
  DEFAULT_CONTEXT_BLOCK_MAX_BYTES,
  ProvenanceWriteChannelSchema,
  redactContextSecrets,
  ContextBlockKindSchema,
  type ContextBlock,
  type PutBlockInput,
  type PutBlockResult,
  type Provenance,
} from './blocks.js';

interface RawBlockRow {
  id: string;
  thread_id: string;
  kind: string;
  version: number;
  status: 'active' | 'superseded' | 'archived';
  content_json: string;
  provenance_json: string;
  size_bytes: number;
  read_only: number;
  created_at: number;
}

function rowToBlock(r: RawBlockRow): ContextBlock {
  return {
    id: r.id,
    threadId: r.thread_id,
    kind: r.kind,
    version: r.version,
    status: r.status,
    content: parseJson<unknown>(r.content_json),
    provenance: parseJson<Provenance>(r.provenance_json),
    sizeBytes: r.size_bytes,
    readOnly: r.read_only === 1,
    createdAt: r.created_at,
  };
}

export class ContextStore {
  private readonly db: DatabaseSync;
  private readonly now: () => number;
  private readonly defaultMaxBytes: number;

  constructor(db: DatabaseSync, opts: { now?: () => number; defaultMaxBytes?: number } = {}) {
    this.db = db;
    this.now = opts.now ?? Date.now;
    this.defaultMaxBytes = opts.defaultMaxBytes ?? DEFAULT_CONTEXT_BLOCK_MAX_BYTES;
  }

  putBlock(input: PutBlockInput): PutBlockResult {
    const kindParsed = ContextBlockKindSchema.safeParse(input.kind);
    if (!kindParsed.success || !input.threadId || input.content === undefined) {
      return { ok: false, code: 'INVALID_INPUT', reasonCode: 'invalid_block_input', message: 'threadId, snake_case kind and defined content required', latestVersion: 0 };
    }
    if (input.provenance.threadId !== input.threadId) {
      return { ok: false, code: 'INVALID_INPUT', reasonCode: 'provenance_thread_mismatch', message: 'provenance.threadId must match block threadId', latestVersion: 0 };
    }
    if (input.expectedBaseVersion !== undefined && (!Number.isInteger(input.expectedBaseVersion) || input.expectedBaseVersion < 0)) {
      return { ok: false, code: 'INVALID_INPUT', reasonCode: 'invalid_expected_base_version', message: 'expectedBaseVersion must be integer >= 0', latestVersion: 0 };
    }
    const callerChannel = ProvenanceWriteChannelSchema.parse(input.callerChannel ?? 'model-tool');
    if (input.provenance.authorKind === 'human_user' && !canWriteHumanProvenance(callerChannel)) {
      const latest = this.getLatestBlock(input.threadId, input.kind);
      return {
        ok: false,
        code: 'POLICY_DENIED',
        reasonCode: 'human_provenance_forbidden_for_caller',
        message: `callerChannel '${callerChannel}' cannot write authorKind 'human_user'`,
        latestVersion: latest?.version ?? 0,
      };
    }

    let redactedContent: unknown;
    try {
      redactedContent = redactContextSecrets(input.content);
    } catch {
      return { ok: false, code: 'INVALID_INPUT', reasonCode: 'content_not_serializable', message: 'content could not be redacted/serialized', latestVersion: 0 };
    }
    let contentJson: string;
    try {
      contentJson = JSON.stringify(redactedContent);
    } catch {
      return { ok: false, code: 'INVALID_INPUT', reasonCode: 'content_not_serializable', message: 'content is not JSON-serializable', latestVersion: 0 };
    }
    if (contentJson === undefined) {
      return { ok: false, code: 'INVALID_INPUT', reasonCode: 'content_not_serializable', message: 'content is not JSON-serializable', latestVersion: 0 };
    }
    const sizeBytes = Buffer.byteLength(contentJson, 'utf8');
    const maxBytes = input.maxBytes ?? this.defaultMaxBytes;

    return inTransaction(this.db, () => {
      ensureThreadRowInTx(this.db, input.threadId, this.now());
      const latestRow = prepared(
        this.db,
        'SELECT * FROM context_blocks WHERE thread_id = ? AND kind = ? ORDER BY version DESC LIMIT 1',
      ).get(input.threadId, input.kind) as RawBlockRow | undefined;
      const latestVersion = latestRow ? latestRow.version : 0;

      if (input.expectedBaseVersion !== undefined && input.expectedBaseVersion !== latestVersion) {
        return {
          ok: false as const,
          code: 'VERSION_CONFLICT' as const,
          reasonCode: 'context_block_version_conflict',
          message: `expectedBaseVersion ${input.expectedBaseVersion} != current latest version ${latestVersion}`,
          latestVersion,
        };
      }
      if (latestRow && latestRow.read_only === 1) {
        return {
          ok: false as const,
          code: 'POLICY_DENIED' as const,
          reasonCode: 'context_block_read_only',
          message: `block ${input.threadId}/${input.kind} v${latestVersion} is marked read_only`,
          latestVersion,
        };
      }
      if (sizeBytes > maxBytes) {
        return {
          ok: false as const,
          code: 'FRAME_TOO_LARGE' as const,
          reasonCode: 'context_block_exceeds_max_bytes',
          message: `context block size ${sizeBytes} bytes exceeds maxBytes ${maxBytes}`,
          latestVersion,
          sizeBytes,
          maxBytes,
        };
      }

      const now = this.now();
      const newVersion = latestVersion + 1;
      const id = input.id ?? `cblk_${crypto.randomUUID().slice(0, 12)}`;
      const provenanceJson = stringifyJson(redactContextSecrets(input.provenance));

      prepared(this.db, "UPDATE context_blocks SET status = 'superseded' WHERE thread_id = ? AND kind = ? AND status = 'active'")
        .run(input.threadId, input.kind);
      prepared(
        this.db,
        `INSERT INTO context_blocks (id, thread_id, kind, version, status, content_json, provenance_json, size_bytes, read_only, created_at)
         VALUES (?,?,?,?, 'active', ?,?,?,?,?)`,
      ).run(
        id,
        input.threadId,
        input.kind,
        newVersion,
        contentJson,
        provenanceJson,
        sizeBytes,
        input.readOnly === true ? 1 : 0,
        now,
      );

      const inserted = prepared(this.db, 'SELECT * FROM context_blocks WHERE id = ?').get(id) as unknown as RawBlockRow;
      return { ok: true as const, block: rowToBlock(inserted) };
    });
  }

  /** Default read: latest `active` version only (history rows are immutable and never returned by default). */
  getLatestBlock(threadId: string, kind: string): ContextBlock | undefined {
    const row = prepared(
      this.db,
      "SELECT * FROM context_blocks WHERE thread_id = ? AND kind = ? AND status = 'active' ORDER BY version DESC LIMIT 1",
    ).get(threadId, kind) as RawBlockRow | undefined;
    return row ? rowToBlock(row) : undefined;
  }

  getBlockVersion(threadId: string, kind: string, version: number): ContextBlock | undefined {
    const row = prepared(
      this.db,
      'SELECT * FROM context_blocks WHERE thread_id = ? AND kind = ? AND version = ?',
    ).get(threadId, kind, version) as RawBlockRow | undefined;
    return row ? rowToBlock(row) : undefined;
  }

  listBlockVersions(threadId: string, kind: string, opts: { limit?: number } = {}): ContextBlock[] {
    const limit = Math.min(1000, Math.max(1, opts.limit ?? 100));
    const rows = prepared(
      this.db,
      'SELECT * FROM context_blocks WHERE thread_id = ? AND kind = ? ORDER BY version DESC LIMIT ?',
    ).all(threadId, kind, limit) as unknown as RawBlockRow[];
    return rows.map(rowToBlock);
  }

  listActiveBlocks(threadId: string): ContextBlock[] {
    const rows = prepared(
      this.db,
      "SELECT * FROM context_blocks WHERE thread_id = ? AND status = 'active' ORDER BY kind ASC",
    ).all(threadId) as unknown as RawBlockRow[];
    return rows.map(rowToBlock);
  }
}

export { ContextRecordsRepo } from './records-repo.js';
export type { AdrRecord, AdrStatus, ContextHypothesisRecord, HypothesisStatus, ArtifactAnnotation } from './records-repo.js';
