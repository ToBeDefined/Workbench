import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import zlib from 'node:zlib';
import { pipeline } from 'node:stream/promises';
import { Readable } from 'node:stream';
import type { DatabaseSync } from 'node:sqlite';
import { inTransaction } from '../tx.js';
import { parseJson, stringifyJson } from '../json.js';
import { OLDEST_AVAILABLE_SEQ_META_KEY } from '../event-store.js';

const DAY_MS = 24 * 60 * 60 * 1_000;
const GIB = 1024 * 1024 * 1024;

export class LifecycleError extends Error {
  readonly code: string;
  readonly reasonCode?: string;

  constructor(code: string, message: string, reasonCode?: string) {
    super(message);
    this.name = 'LifecycleError';
    this.code = code;
    if (reasonCode !== undefined) this.reasonCode = reasonCode;
  }
}

export interface LifecyclePolicy {
  outboxDoneTtlMs: number;
  outboxFailedTtlMs: number;
  inboxDedupTtlMs: number;
  commandReceiptTtlMs: number;
  hotEventsTtlMs: number;
  poolRollingTtlMs: number;
  poolRollingKeepCount: number;
  batchRows: number;
  hotEventsMaxBytes: number;
  hotEventsMaxRows: number;
  casHighBytes: number;
  casLowBytes: number;
  minFreeDiskBytes: number;
  warnFreeDiskBytes: number;
}

export const DEFAULT_LIFECYCLE_POLICY: Readonly<LifecyclePolicy> = Object.freeze({
  outboxDoneTtlMs: 7 * DAY_MS,
  outboxFailedTtlMs: 14 * DAY_MS,
  inboxDedupTtlMs: 30 * DAY_MS,
  commandReceiptTtlMs: 30 * DAY_MS,
  hotEventsTtlMs: 14 * DAY_MS,
  poolRollingTtlMs: 7 * DAY_MS,
  poolRollingKeepCount: 3,
  batchRows: 1_000,
  hotEventsMaxBytes: 3 * GIB,
  hotEventsMaxRows: 1_500_000,
  casHighBytes: 20 * GIB,
  casLowBytes: 12 * GIB,
  minFreeDiskBytes: 20 * GIB,
  warnFreeDiskBytes: 40 * GIB,
});

export const MIN_INBOX_DEDUP_TTL_MS = 7 * DAY_MS;

export function normalizeLifecyclePolicy(partial?: Partial<LifecyclePolicy>): LifecyclePolicy {
  const p: LifecyclePolicy = { ...DEFAULT_LIFECYCLE_POLICY, ...partial };
  if (p.inboxDedupTtlMs < MIN_INBOX_DEDUP_TTL_MS) {
    throw new LifecycleError('INVALID_INPUT', `inboxDedupTtlMs must be >= 7 days (${MIN_INBOX_DEDUP_TTL_MS}ms), got ${p.inboxDedupTtlMs}`, 'inbox_dedup_ttl_below_floor');
  }
  for (const key of ['outboxDoneTtlMs', 'outboxFailedTtlMs', 'commandReceiptTtlMs', 'hotEventsTtlMs', 'poolRollingTtlMs'] as const) {
    if (!Number.isFinite(p[key]) || p[key] <= 0) throw new LifecycleError('INVALID_INPUT', `${key} must be a positive number`);
  }
  if (!Number.isInteger(p.batchRows) || p.batchRows < 1 || p.batchRows > 100_000) {
    throw new LifecycleError('INVALID_INPUT', `batchRows must be an integer in 1..100000, got ${p.batchRows}`);
  }
  if (!Number.isInteger(p.poolRollingKeepCount) || p.poolRollingKeepCount < 0) {
    throw new LifecycleError('INVALID_INPUT', `poolRollingKeepCount must be an integer >= 0`);
  }
  if (p.casLowBytes > p.casHighBytes) {
    throw new LifecycleError('INVALID_INPUT', 'casLowBytes must not exceed casHighBytes');
  }
  return p;
}

export type UnlinkOwnerPort = (tx: DatabaseSync, ownerKind: string, ownerId: string) => number;

/** Default pure-SQL link unlinker identical to links.ts SQL (avoids storage importing @wb/artifacts). */
export const defaultUnlinkOwnerInTx: UnlinkOwnerPort = (tx, ownerKind, ownerId): number => {
  const info = tx.prepare('DELETE FROM artifact_links WHERE owner_kind = ? AND owner_id = ?').run(ownerKind, ownerId);
  return Number(info.changes);
};

export const RETENTION_SQL = Object.freeze({
  outboxDoneCandidates: `SELECT id FROM outbox WHERE status IN ('done', 'cancelled', 'orphaned') AND updated_at < ? AND (lease_expires_at IS NULL OR lease_expires_at <= ?) ORDER BY status, updated_at ASC LIMIT ?`,
  outboxFailedCandidates: `SELECT id FROM outbox WHERE status = 'failed' AND updated_at < ? AND (lease_expires_at IS NULL OR lease_expires_at <= ?) ORDER BY status, updated_at ASC LIMIT ?`,
  inboxDedupByReceived: `SELECT rowid AS rid FROM inbox_dedup WHERE received_at < ? ORDER BY received_at ASC LIMIT ?`,
  commandReceiptCandidates: `SELECT command_id FROM command_receipts
     WHERE status IN ('committed', 'failed') AND updated_at < ?
       AND NOT EXISTS (
         SELECT 1 FROM outbox o
         WHERE (o.id = command_receipts.command_id OR o.dedupe_key = command_receipts.command_id)
           AND o.status NOT IN ('done', 'cancelled', 'orphaned', 'failed')
       )
     ORDER BY status, updated_at ASC LIMIT ?`,
});

export interface SweepBucketReport {
  candidateCount: number;
  deletedCount: number;
  freedArtifactLinks: number;
  skippedProtected: number;
}

export interface SweepReport {
  ok: true;
  dryRun: boolean;
  startedAt: number;
  finishedAt: number;
  outbox: SweepBucketReport;
  inboxDedup: SweepBucketReport;
  commandReceipts: SweepBucketReport;
  poolBackups: SweepBucketReport & { cleanedBackupIds: string[]; keptCount: number };
  totals: { candidateCount: number; deletedCount: number; freedArtifactLinks: number };
}

function chunksOf<T>(arr: readonly T[], size: number): T[][] {
  const out: T[][] = [];
  for (let i = 0; i < arr.length; i += size) out.push(arr.slice(i, i + size));
  return out;
}

export function sweepRetention(input: {
  db: DatabaseSync;
  now?: number | (() => number);
  policy?: Partial<LifecyclePolicy>;
  dryRun?: boolean;
  unlinkOwnerInTx?: UnlinkOwnerPort;
  linkRepo?: { unlinkOwnerInTx?: UnlinkOwnerPort };
}): SweepReport {
  const db = input.db;
  const policy = normalizeLifecyclePolicy(input.policy);
  const now = typeof input.now === 'function' ? input.now() : (input.now ?? Date.now());
  const dryRun = input.dryRun === true;
  const unlinkFn = input.unlinkOwnerInTx ?? input.linkRepo?.unlinkOwnerInTx ?? defaultUnlinkOwnerInTx;
  const startedAt = Date.now();
  const batchRows = policy.batchRows;

  // 1. Terminal outbox rows per status group with separate done/failed TTLs and batch cap
  const outboxRep: SweepBucketReport = { candidateCount: 0, deletedCount: 0, freedArtifactLinks: 0, skippedProtected: 0 };
  const statusGroups: Array<{ sql: string; statuses: readonly string[]; ttlMs: number; countSql: string }> = [
    {
      sql: RETENTION_SQL.outboxDoneCandidates,
      statuses: ['done', 'cancelled', 'orphaned'],
      ttlMs: policy.outboxDoneTtlMs,
      countSql: "SELECT COUNT(*) AS c FROM outbox WHERE status IN ('done','cancelled','orphaned') AND updated_at < ? AND (lease_expires_at IS NULL OR lease_expires_at <= ?)",
    },
    {
      sql: RETENTION_SQL.outboxFailedCandidates,
      statuses: ['failed'],
      ttlMs: policy.outboxFailedTtlMs,
      countSql: "SELECT COUNT(*) AS c FROM outbox WHERE status = 'failed' AND updated_at < ? AND (lease_expires_at IS NULL OR lease_expires_at <= ?)",
    },
  ];
  for (const grp of statusGroups) {
    const cutoff = now - grp.ttlMs;
    if (dryRun) {
      outboxRep.candidateCount += Number((db.prepare(grp.countSql).get(cutoff, now) as { c: number }).c);
      outboxRep.freedArtifactLinks += Number((db.prepare("SELECT COUNT(*) AS c FROM artifact_links WHERE owner_kind = 'outbox' AND owner_id IN (SELECT id FROM outbox WHERE status IN ('done','cancelled','orphaned','failed') AND updated_at < ?)").get(cutoff) as { c: number }).c);
    } else {
      const inListSql = grp.statuses.map((st) => `'${st}'`).join(',');
      for (let iter = 0; iter < 100_000; iter++) {
        const res = inTransaction(db, () => {
          const rows = db.prepare(grp.sql).all(cutoff, now, batchRows) as Array<{ id: string }>;
          if (rows.length === 0) return { ids: [] as string[], links: 0, del: 0 };
          const ids = rows.map((r) => r.id);
          let links = 0;
          for (const id of ids) links += unlinkFn(db, 'outbox', id);
          let del = 0;
          for (const g of chunksOf(ids, 500)) {
            const ph = g.map(() => '?').join(', ');
            del += Number(db.prepare(`DELETE FROM outbox WHERE id IN (${ph}) AND status IN (${inListSql})`).run(...g).changes);
          }
          return { ids, links, del };
        });
        if (res.ids.length === 0) break;
        outboxRep.candidateCount += res.ids.length;
        outboxRep.deletedCount += res.del;
        outboxRep.freedArtifactLinks += res.links;
        if (res.ids.length < batchRows) break;
      }
    }
  }
  outboxRep.skippedProtected = Number((db.prepare("SELECT COUNT(*) AS c FROM outbox WHERE status IN ('pending','leased') AND updated_at < ?").get(now - policy.outboxDoneTtlMs) as { c: number }).c);

  // 2. inbox_dedup older than max(policy.inboxDedupTtlMs, 7d)
  const inboxRep: SweepBucketReport = { candidateCount: 0, deletedCount: 0, freedArtifactLinks: 0, skippedProtected: 0 };
  const inboxCutoff = now - Math.max(policy.inboxDedupTtlMs, MIN_INBOX_DEDUP_TTL_MS);
  if (dryRun) {
    inboxRep.candidateCount = Number((db.prepare('SELECT COUNT(*) AS c FROM inbox_dedup WHERE received_at < ?').get(inboxCutoff) as { c: number }).c);
  } else {
    for (let iter = 0; iter < 100_000; iter++) {
      const r = inTransaction(db, () => {
        const rows = db.prepare(RETENTION_SQL.inboxDedupByReceived).all(inboxCutoff, batchRows) as Array<{ rid: number }>;
        if (rows.length === 0) return { count: 0, del: 0, len: 0 };
        const rids = rows.map((x) => Number(x.rid));
        let del = 0;
        for (const g of chunksOf(rids, 500)) {
          const ph = g.map(() => '?').join(', ');
          del += Number(db.prepare(`DELETE FROM inbox_dedup WHERE rowid IN (${ph})`).run(...g).changes);
        }
        return { count: rows.length, del, len: rows.length };
      });
      if (r.count === 0) break;
      inboxRep.candidateCount += r.count;
      inboxRep.deletedCount += r.del;
      if (r.len < batchRows) break;
    }
  }

  // 3. Terminal command_receipts older than TTL with no non-terminal associated outbox
  const rcptRep: SweepBucketReport = { candidateCount: 0, deletedCount: 0, freedArtifactLinks: 0, skippedProtected: 0 };
  if (dryRun) {
    let lastId = '';
    for (;;) {
      const page = db.prepare('SELECT command_id, status FROM command_receipts WHERE command_id > ? AND status IN (?, ?) AND updated_at < ? ORDER BY command_id ASC LIMIT ?').all(lastId, 'committed', 'failed', now - policy.commandReceiptTtlMs, batchRows) as Array<{ command_id: string }>;
      if (page.length === 0) break;
      for (const row of page) {
        lastId = row.command_id;
        const openOutbox = db.prepare("SELECT 1 AS ok FROM outbox WHERE (id = ? OR dedupe_key = ?) AND status NOT IN ('done','cancelled','orphaned','failed') LIMIT 1").get(row.command_id, row.command_id);
        if (openOutbox) rcptRep.skippedProtected += 1;
        else rcptRep.candidateCount += 1;
      }
      if (page.length < batchRows) break;
    }
  } else {
    const cutoff = now - policy.commandReceiptTtlMs;
    for (let iter = 0; iter < 100_000; iter++) {
      const res = inTransaction(db, () => {
        const rows = db.prepare(RETENTION_SQL.commandReceiptCandidates).all(cutoff, batchRows) as Array<{ command_id: string }>;
        if (rows.length === 0) return { n: 0, del: 0 };
        const ids = rows.map((x) => x.command_id);
        let del = 0;
        for (const g of chunksOf(ids, 500)) {
          const ph = g.map(() => '?').join(', ');
          del += Number(db.prepare(`DELETE FROM command_receipts WHERE command_id IN (${ph}) AND status IN ('committed', 'failed')`).run(...g).changes);
        }
        return { n: ids.length, del };
      });
      if (res.n === 0) break;
      rcptRep.candidateCount += res.n;
      rcptRep.deletedCount += res.del;
      if (res.n < batchRows) break;
    }
    for (const st of ['committed', 'failed'] as const) {
      const remRows = db.prepare('SELECT command_id FROM command_receipts WHERE status = ? AND updated_at < ?').all(st, cutoff) as Array<{ command_id: string }>;
      for (const r of remRows) {
        const openOutbox = db.prepare("SELECT 1 AS ok FROM outbox WHERE (id = ? OR dedupe_key = ?) AND status NOT IN ('done','cancelled','orphaned','failed') LIMIT 1").get(r.command_id, r.command_id);
        if (openOutbox) rcptRep.skippedProtected += 1;
      }
    }
  }

  // 4. Pool rolling backups retention (same rule as pool broker enforcePoolBackupRetention; pure SQL + UnlinkOwnerPort)
  const poolRep: SweepBucketReport & { cleanedBackupIds: string[]; keptCount: number } = {
    candidateCount: 0,
    deletedCount: 0,
    freedArtifactLinks: 0,
    skippedProtected: 0,
    cleanedBackupIds: [],
    keptCount: 0,
  };
  {
    const rows = db.prepare("SELECT id, pool_slot_id, backup_kind, keep_until, created_at FROM pool_backups WHERE tier = 'rolling' AND cleaned_at IS NULL ORDER BY pool_slot_id ASC, created_at DESC, rowid DESC").all() as Array<{
      id: string;
      pool_slot_id: string;
      backup_kind: string;
      keep_until: number | null;
      created_at: number;
    }>;
    const slotStates = new Map<string, string>();
    for (const r of db.prepare('SELECT id, state FROM pool_slots').all() as Array<{ id: string; state: string }>) slotStates.set(r.id, r.state);

    const groups = new Map<string, typeof rows>();
    for (const r of rows) {
      const arr = groups.get(r.pool_slot_id) ?? [];
      arr.push(r);
      groups.set(r.pool_slot_id, arr);
    }

    const toClean: string[] = [];
    for (const [sid, group] of groups) {
      group.sort((a, b) => b.created_at - a.created_at);
      let protectedId: string | null = null;
      if (slotStates.get(sid) === 'quarantined') {
        const q = group.find((g) => g.backup_kind === 'quarantine');
        if (q) protectedId = q.id;
        else {
          const rel = group.find((g) => g.backup_kind === 'release');
          if (rel) protectedId = rel.id;
        }
      }
      group.forEach((row, idx) => {
        if (protectedId === row.id) {
          poolRep.skippedProtected += 1;
          return;
        }
        const keep = idx < policy.poolRollingKeepCount && (row.keep_until === null || row.keep_until > now);
        if (keep) poolRep.keptCount += 1;
        else toClean.push(row.id);
      });
    }

    poolRep.candidateCount = toClean.length;
    if (!dryRun && toClean.length > 0) {
      for (const group of chunksOf(toClean, batchRows)) {
        const c = inTransaction(db, () => {
          let links = 0;
          for (const id of group) links += unlinkFn(db, 'pool_backup', id);
          const info = db.prepare('UPDATE pool_backups SET cleaned_at = ? WHERE id = ? AND cleaned_at IS NULL');
          let n = 0;
          for (const id of group) n += Number(info.run(now, id).changes);
          return { links, n };
        });
        poolRep.freedArtifactLinks += c.links;
        poolRep.deletedCount += c.n;
        poolRep.cleanedBackupIds.push(...group);
      }
    }
  }

  const finishedAt = Date.now();
  return {
    ok: true,
    dryRun,
    startedAt,
    finishedAt,
    outbox: outboxRep,
    inboxDedup: inboxRep,
    commandReceipts: rcptRep,
    poolBackups: poolRep,
    totals: {
      candidateCount: outboxRep.candidateCount + inboxRep.candidateCount + rcptRep.candidateCount + poolRep.candidateCount,
      deletedCount: outboxRep.deletedCount + inboxRep.deletedCount + rcptRep.deletedCount + poolRep.deletedCount,
      freedArtifactLinks: outboxRep.freedArtifactLinks + inboxRep.freedArtifactLinks + rcptRep.freedArtifactLinks + poolRep.freedArtifactLinks,
    },
  };
}

export interface HotEventArchiveTrigger {
  shouldArchive: boolean;
  reasons: string[];
  rowCount: number;
  estimatedBytes: number;
  oldestAvailableSeq: number;
}

export function getHotEventsOldestAvailableSeq(db: DatabaseSync): number {
  const row = db.prepare('SELECT value_json FROM meta WHERE key = ?').get(OLDEST_AVAILABLE_SEQ_META_KEY) as { value_json: string } | undefined;
  if (!row) return 1;
  try {
    const v = parseJson<number>(row.value_json);
    return Number.isInteger(v) && v >= 1 ? v : 1;
  } catch {
    return 1;
  }
}

export function shouldArchiveHotEvents(input: { db: DatabaseSync; now?: number | (() => number); policy?: Partial<LifecyclePolicy> }): HotEventArchiveTrigger {
  const policy = normalizeLifecyclePolicy(input.policy);
  const now = typeof input.now === 'function' ? input.now() : (input.now ?? Date.now());
  const rowCount = Number((input.db.prepare('SELECT COUNT(*) AS c FROM events').get() as { c: number }).c);
  const estimatedBytes = Number((input.db.prepare('SELECT COALESCE(SUM(LENGTH(payload_json) + 128), 0) AS b FROM events').get() as { b: number }).b);
  const oldestCutoff = now - policy.hotEventsTtlMs;
  const oldCount = Number((input.db.prepare('SELECT COUNT(*) AS c FROM events WHERE occurred_at < ?').get(oldestCutoff) as { c: number }).c);
  const reasons: string[] = [];
  if (oldCount > 0) reasons.push('ttl');
  if (rowCount >= policy.hotEventsMaxRows) reasons.push('row_limit');
  if (estimatedBytes >= policy.hotEventsMaxBytes) reasons.push('byte_limit');
  return { shouldArchive: reasons.length > 0, reasons, rowCount, estimatedBytes, oldestAvailableSeq: getHotEventsOldestAvailableSeq(input.db) };
}

export interface ArchiveFileInfo {
  filePath: string;
  manifestPath: string;
  fromSeq: number;
  toSeqExclusive: number;
  count: number;
  gzipSha256: string;
  uncompressedBytes: number;
}

export interface ArchiveResult {
  archived: number;
  count: number;
  fromSeq: number;
  toSeqExclusive: number;
  oldestAvailableSeqBefore: number;
  oldestAvailableSeqAfter: number;
  filePath: string;
  manifestPath: string;
  gzipSha256: string;
  files: ArchiveFileInfo[];
  triggerReasons: string[];
  warning?: string;
  reason?: string;
}

export function computeSafeArchivePrefixCutoff(input: {
  db: DatabaseSync;
  ttlCutoffMs: number;
  forceSizeTrigger: boolean;
  maxPrefixRows?: number;
}): { fromSeq: number; toSeqExclusive: number; count: number; stoppedBy: string } {
  const db = input.db;
  const fromSeq = getHotEventsOldestAvailableSeq(db);
  const maxRows = Math.max(1, Math.min(100_000, input.maxPrefixRows ?? 50_000));

  // Read contiguous seq run starting from fromSeq and stop at first ineligible seq (zero middle holes).
  let cursor = fromSeq - 1;
  let lastSafeSeqExclusive = fromSeq;
  let count = 0;
  const batch = 2_000;
  for (;;) {
    const rows = db
      .prepare('SELECT seq, occurred_at FROM events WHERE seq > ? ORDER BY seq ASC LIMIT ?')
      .all(cursor, batch) as Array<{ seq: number; occurred_at: number }>;
    if (rows.length === 0) break;
    let progressed = 0;
    for (const r of rows) {
      const expectedSeq = lastSafeSeqExclusive;
      if (Number(r.seq) !== expectedSeq) {
        // seq gap detected right after cursor -> do not cross hole
        return { fromSeq, toSeqExclusive: lastSafeSeqExclusive, count, stoppedBy: 'seq_gap' };
      }
      // Check thread boundary safety via indexed thread_heads PK lookup
      const unsafeRow = db
        .prepare('SELECT 1 AS bad FROM events e WHERE e.seq = ? AND e.thread_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM thread_heads h WHERE h.thread_id = e.thread_id AND h.context_boundary_seq >= e.seq)')
        .get(r.seq) as { bad?: number } | undefined;
      if (unsafeRow) {
        return { fromSeq, toSeqExclusive: lastSafeSeqExclusive, count, stoppedBy: 'context_boundary_seq' };
      }
      if (!input.forceSizeTrigger && Number(r.occurred_at) >= input.ttlCutoffMs) {
        return { fromSeq, toSeqExclusive: lastSafeSeqExclusive, count, stoppedBy: 'ttl_cutoff' };
      }
      lastSafeSeqExclusive = Number(r.seq) + 1;
      cursor = Number(r.seq);
      count += 1;
      progressed += 1;
      if (count >= maxRows) return { fromSeq, toSeqExclusive: lastSafeSeqExclusive, count, stoppedBy: 'prefix_row_cap' };
    }
    if (progressed === 0) break;
    if (rows.length < batch) break;
  }
  return { fromSeq, toSeqExclusive: lastSafeSeqExclusive, count, stoppedBy: count > 0 ? 'end_of_events' : 'no_eligible_events' };
}

export async function archiveAndPruneEvents(input: {
  db: DatabaseSync;
  archiveDir: string;
  olderThanMs?: number;
  maxBatchRows?: number;
  now?: number | (() => number);
  policy?: Partial<LifecyclePolicy>;
  maxPrefixRows?: number;
}): Promise<ArchiveResult | { archived: 0; reason: string; error?: string }> {
  const db = input.db;
  const policy = normalizeLifecyclePolicy(input.policy);
  const now = typeof input.now === 'function' ? input.now() : (input.now ?? Date.now());
  const olderThanMs = input.olderThanMs ?? policy.hotEventsTtlMs;
  const maxBatchRows = Math.max(1, Math.min(100_000, input.maxBatchRows ?? 10_000));
  const ttlCutoffMs = now - olderThanMs;

  const trig = shouldArchiveHotEvents({ db, now, policy });
  const forceSizeTrigger = trig.reasons.includes('row_limit') || trig.reasons.includes('byte_limit');
  if (!trig.shouldArchive && !forceSizeTrigger && input.olderThanMs === undefined) {
    return { archived: 0, reason: 'below_ttl_and_size_thresholds' };
  }

  fs.mkdirSync(input.archiveDir, { recursive: true, mode: 0o700 });
  const archiveReal = fs.realpathSync.native(input.archiveDir);

  const files: ArchiveFileInfo[] = [];
  const oldestBefore = getHotEventsOldestAvailableSeq(db);

  // Compute full contiguous eligible prefix boundary up to maxPrefixRows, then write/prune in maxBatchRows chunks.
  const prefix = computeSafeArchivePrefixCutoff({
    db,
    ttlCutoffMs,
    forceSizeTrigger,
    ...(input.maxPrefixRows !== undefined ? { maxPrefixRows: input.maxPrefixRows } : { maxPrefixRows: 200_000 }),
  });

  if (prefix.count === 0 || prefix.toSeqExclusive <= prefix.fromSeq) {
    return {
      archived: 0,
      reason: prefix.stoppedBy === 'context_boundary_seq' ? 'blocked_by_context_boundary_seq' : 'no_safe_contiguous_prefix',
    };
  }

  let currentFrom = prefix.fromSeq;
  const endExclusive = prefix.toSeqExclusive;

  while (currentFrom < endExclusive) {
    // For chunks after first, next chunk start = currentFrom (still contiguous); compute next chunk exclusive bound by scanning exact seqs
    const rowsForChunk = db
      .prepare('SELECT * FROM events WHERE seq >= ? AND seq < ? ORDER BY seq ASC LIMIT ?')
      .all(currentFrom, endExclusive, maxBatchRows) as Array<Record<string, unknown>>;

    if (rowsForChunk.length === 0) break;
    const firstSeq = Number(rowsForChunk[0]!.seq);
    const lastSeq = Number(rowsForChunk[rowsForChunk.length - 1]!.seq);
    const toSeqExclusive = lastSeq + 1;
    const count = rowsForChunk.length;

    const baseName = `events-${firstSeq}-${toSeqExclusive}`;
    const finalGzPath = path.join(archiveReal, `${baseName}.jsonl.gz`);
    const tmpGzPath = path.join(archiveReal, `${baseName}.jsonl.gz.tmp`);
    const finalManifestPath = path.join(archiveReal, `${baseName}.manifest.json`);
    const tmpManifestPath = path.join(archiveReal, `${baseName}.manifest.json.tmp`);

    // 1) Write gzip JSONL outside any DB transaction; compute uncompressed bytes & lines, then hash gz file bytes.
    let uncompressedBytes = 0;
    const gzipStream = zlib.createGzip({ level: 6 });
    const outStream = fs.createWriteStream(tmpGzPath, { mode: 0o600, flags: 'w' });
    const inputGen = (async function* () {
      for (const r of rowsForChunk) {
        const payload = parseJson<Record<string, unknown>>(String(r.payload_json ?? '{}'));
        const rec = {
          seq: Number(r.seq),
          eventId: String(r.event_id),
          epoch: String(r.epoch),
          threadId: r.thread_id ?? null,
          runId: r.run_id ?? null,
          workUnitId: r.work_unit_id ?? null,
          type: String(r.type),
          schemaVersion: Number(r.schema_version ?? 1),
          dedupeKey: r.dedupe_key ?? null,
          causationId: r.causation_id ?? null,
          treeHash: r.tree_hash ?? null,
          occurredAt: Number(r.occurred_at),
          payload,
        };
        const line = JSON.stringify(rec) + '\n';
        uncompressedBytes += Buffer.byteLength(line, 'utf8');
        yield Buffer.from(line, 'utf8');
      }
    })();

    try {
      await pipeline(Readable.from(inputGen), gzipStream, outStream);
    } catch (err) {
      try { fs.rmSync(tmpGzPath, { force: true }); } catch {}
      return { archived: 0, reason: 'archive_write_failed', ...(err instanceof Error ? { error: err.message } : {}) };
    }

    const gzBuf = fs.readFileSync(tmpGzPath);
    const gzipSha256 = crypto.createHash('sha256').update(gzBuf).digest('hex');
    const manifestObj = {
      fromSeq: firstSeq,
      toSeqExclusive,
      count,
      gzipSha256,
      uncompressedBytes,
      createdAt: now,
      fileName: `${baseName}.jsonl.gz`,
      manifestVersion: 1,
    };
    fs.writeFileSync(tmpManifestPath, JSON.stringify(manifestObj, null, 2), { mode: 0o600 });
    fs.renameSync(tmpGzPath, finalGzPath);
    fs.renameSync(tmpManifestPath, finalManifestPath);

    // Verify manifest & file consistency before touching hot DB
    const verifySha = crypto.createHash('sha256').update(fs.readFileSync(finalGzPath)).digest('hex');
    if (verifySha !== gzipSha256) {
      return { archived: 0, reason: 'archive_sha_verify_failed' };
    }

    // 2) Single short BEGIN IMMEDIATE transaction: re-verify oldest seq & thread boundaries, delete events + links, advance meta.
    const txOutcome = inTransaction(db, () => {
      const curOldest = getHotEventsOldestAvailableSeq(db);
      if (curOldest !== firstSeq) {
        return { committed: false, reason: `oldest_available_seq_changed(${curOldest} != ${firstSeq})` };
      }
      const boundaryViolations = Number((db
        .prepare('SELECT COUNT(*) AS c FROM events e WHERE e.seq >= ? AND e.seq < ? AND e.thread_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM thread_heads h WHERE h.thread_id = e.thread_id AND h.context_boundary_seq >= e.seq)')
        .get(firstSeq, toSeqExclusive) as { c: number }).c);
      if (boundaryViolations > 0) {
        return { committed: false, reason: 'context_boundary_seq_not_reached_for_some_events' };
      }

      const evIds: string[] = [];
      const idRows = db.prepare('SELECT event_id FROM events WHERE seq >= ? AND seq < ? LIMIT ?').all(firstSeq, toSeqExclusive, maxBatchRows) as Array<{ event_id: string }>;
      for (const r of idRows) evIds.push(r.event_id);

      const delInfo = db.prepare('DELETE FROM events WHERE seq >= ? AND seq < ?').run(firstSeq, toSeqExclusive);
      const delCount = Number(delInfo.changes);
      if (delCount !== count) {
        throw new LifecycleError('INTERNAL_ERROR', `archived event count mismatch (deleted ${delCount} != expected ${count}); rolled back`);
      }

      let unlinkedLinks = 0;
      for (const g of chunksOf(evIds, 500)) {
        const ph = g.map(() => '?').join(', ');
        unlinkedLinks += Number(db.prepare(`DELETE FROM artifact_links WHERE owner_kind = 'event' AND owner_id IN (${ph})`).run(...g).changes);
      }

      db.prepare('INSERT INTO meta (key, value_json) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json')
        .run(OLDEST_AVAILABLE_SEQ_META_KEY, stringifyJson(toSeqExclusive));

      return { committed: true, unlinkedLinks };
    });

    if (!txOutcome.committed) {
      const doneCount = files.reduce<number>((s, f) => s + f.count, 0);
      return {
        archived: doneCount,
        count: doneCount,
        fromSeq: oldestBefore,
        toSeqExclusive: files.length > 0 ? files[files.length - 1]!.toSeqExclusive : oldestBefore,
        oldestAvailableSeqBefore: oldestBefore,
        oldestAvailableSeqAfter: getHotEventsOldestAvailableSeq(db),
        filePath: files[0]?.filePath ?? '',
        manifestPath: files[0]?.manifestPath ?? '',
        gzipSha256: files[0]?.gzipSha256 ?? '',
        files,
        triggerReasons: trig.reasons,
        reason: txOutcome.reason ?? 'not_committed',
      };
    }

    files.push({
      filePath: finalGzPath,
      manifestPath: finalManifestPath,
      fromSeq: firstSeq,
      toSeqExclusive,
      count,
      gzipSha256,
      uncompressedBytes,
    });
    currentFrom = toSeqExclusive;
  }

  const totalCount = files.reduce((s, f) => s + f.count, 0);
  const newOldest = getHotEventsOldestAvailableSeq(db);
  // Warn metric when size/row pressure could not reduce below caps due to context boundary lag
  let warning: string | undefined;
  if (forceSizeTrigger && files.length > 0) {
    const postTrig = shouldArchiveHotEvents({ db, now, policy });
    if (postTrig.reasons.includes('row_limit') || postTrig.reasons.includes('byte_limit')) {
      warning = 'Hot events still above size/row threshold after archiving safe prefix; ContextFabric should advance context_boundary_seq compaction';
    }
  }

  return {
    archived: totalCount,
    count: totalCount,
    fromSeq: oldestBefore,
    toSeqExclusive: files.length > 0 ? files[files.length - 1]!.toSeqExclusive : oldestBefore,
    oldestAvailableSeqBefore: oldestBefore,
    oldestAvailableSeqAfter: newOldest,
    filePath: files[0]?.filePath ?? '',
    manifestPath: files[0]?.manifestPath ?? '',
    gzipSha256: files[0]?.gzipSha256 ?? '',
    files,
    ...(warning !== undefined ? { warning } : {}),
    triggerReasons: trig.reasons,
  };
}

export function purgeTaskSoftData(db: DatabaseSync, input: { taskId: string; confirm: boolean; now?: number }): Record<string, unknown> {
  if (input.confirm !== true) throw new LifecycleError('INVALID_INPUT', 'data.purge requires confirm=true');
  const taskId = input.taskId;
  const now = input.now ?? Date.now();
  const tRow = db.prepare('SELECT id, status FROM tasks WHERE id = ?').get(taskId) as { id: string; status: string } | undefined;
  if (!tRow) throw new LifecycleError('NOT_FOUND', `task ${taskId} not found`);
  const activeLeases = Number((db.prepare('SELECT COUNT(*) AS c FROM resource_leases WHERE owner_task_id = ? AND released_at IS NULL').get(taskId) as { c: number }).c);
  if (activeLeases > 0) throw new LifecycleError('WORKTREE_BUSY', `task ${taskId} still has ${activeLeases} active resource leases; release before purge`, 'active_task_leases');

  const res = inTransaction(db, () => {
    const g = db.prepare("UPDATE gates SET status = 'cancelled', resolved_at = ? WHERE task_id = ? AND status = 'open'").run(now, taskId);
    db.prepare("UPDATE tasks SET status = 'cancelled', terminal_at = COALESCE(terminal_at, ?), updated_at = ? WHERE id = ?").run(now, now, taskId);
    return { gatesCancelled: Number(g.changes) };
  });
  return { ok: true, taskId, purged: true, mode: 'soft_state_purge', tasksMarked: 1, gatesCancelled: res.gatesCancelled, nextStep: 'Run retention/GC sweep after grace TTL to reclaim unlinked artifacts' };
}
