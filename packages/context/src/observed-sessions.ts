import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import { inTransaction } from '@wb/storage/tx';
import { ensureThreadRowInTx } from '@wb/storage/projections';
import { redactContextSecrets } from './blocks.js';
import { ContextStore } from './store.js';
import { tailJsonlFile } from './omp-jsonl-tail.js';
import { parseOmpSessionHeadLines } from './omp-discovery.js';

export type LeaseOwnerKind = 'external_interactive' | 'none_observed' | 'unknown';

export type LeaseProbeFn = (
  sessionIds: string[],
) => Promise<string[] | Set<string> | { held?: string[] }> | string[] | Set<string> | { held?: string[] };

export interface ObservedSessionObserverOptions {
  db: DatabaseSync;
  now?: () => number;
  leaseProbe?: LeaseProbeFn;
  enableCliLeaseProbe?: boolean;
  ompBinaryPath?: string;
  leaseThrottleMs?: number;
  batchLeaseSize?: number;
  leaseCommandTimeoutMs?: number;
  maxLineBytes?: number;
  maxBytesPerRead?: number;
  targetThreadId?: string;
}

export interface ObserveFileOptions {
  threadId?: string;
  sessionId?: string;
  bindingId?: string;
}

export interface ObserveFileResult {
  ok: true;
  path: string;
  threadId: string;
  bindingId: string;
  sessionId: string;
  originKind: 'observed';
  leaseOwner: LeaseOwnerKind;
  insertedCount: number;
  duplicateCount: number;
  skippedCount: number;
  resetOccurred: boolean;
  previousOffset: number;
  nextOffset: number;
  fileSize: number;
  binding: {
    id: string;
    threadId: string;
    sessionId: string;
    leaseOwner: LeaseOwnerKind;
    status: 'observed';
  };
}

interface FileTailState {
  offset: number;
  ino?: number;
  sessionId?: string;
  title?: string;
  cwd?: string;
}

const DEFAULT_LEASE_TTL_MS = 2_000;

export function normalizeLeaseProbeResult(raw: string[] | Set<string> | { held?: string[] }): string[] {
  if (Array.isArray(raw)) return raw.filter((x): x is string => typeof x === 'string');
  if (raw instanceof Set) return [...raw].filter((x): x is string => typeof x === 'string');
  if (raw && Array.isArray(raw.held)) return raw.held.filter((x): x is string => typeof x === 'string');
  return [];
}

export function runOmpLeaseCli(binaryPath: string, sessionIds: string[], timeoutMs = 2_000): string[] {
  if (sessionIds.length === 0) return [];
  const out = execFileSync(binaryPath, ['session', 'lease', '--json', '--', ...sessionIds], {
    encoding: 'utf8',
    timeout: timeoutMs,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env },
  });
  const parsed: unknown = JSON.parse(out);
  return normalizeLeaseProbeResult(parsed as { held?: string[] });
}

function sha256Hex(input: string): string {
  return crypto.createHash('sha256').update(input).digest('hex');
}

function safeJsonStringifyBounded(value: unknown, maxBytes = 96 * 1024): unknown {
  const redacted = redactContextSecrets(value);
  const s = JSON.stringify(redacted);
  if (s.length <= maxBytes) return redacted;
  return { truncated: true, preview: s.slice(0, maxBytes), originalBytes: Buffer.byteLength(s, 'utf8') };
}

function classifyEntry(obj: Record<string, unknown>): { kind: 'message' | 'compaction' | 'reset_boundary'; eventType: string } | null {
  const t = obj.type;
  if (t === 'message') return { kind: 'message', eventType: 'observed_message' };
  if (t === 'compaction') return { kind: 'compaction', eventType: 'observed_compaction' };
  if (t === 'reset_boundary') return { kind: 'reset_boundary', eventType: 'observed_reset_boundary' };
  if (t === 'custom' && obj.customType === 'reset_boundary') {
    return { kind: 'reset_boundary', eventType: 'observed_reset_boundary' };
  }
  return null;
}

function parseTimestampMs(ts: unknown, fallback: number): number {
  if (typeof ts === 'number' && Number.isFinite(ts) && ts > 0) return ts < 1e12 ? Math.floor(ts * 1000) : Math.floor(ts);
  if (typeof ts === 'string' && ts) {
    const ms = Date.parse(ts);
    if (Number.isFinite(ms)) return ms;
  }
  return fallback;
}

export class ObservedSessionObserver {
  private readonly db: DatabaseSync;
  private readonly now: () => number;
  private readonly contextStore: ContextStore;
  private readonly leaseProbe?: LeaseProbeFn;
  private readonly enableCliLeaseProbe: boolean;
  private readonly ompBinaryPath?: string;
  private readonly leaseThrottleMs: number;
  private readonly batchLeaseSize: number;
  private readonly leaseCommandTimeoutMs: number;
  private readonly maxLineBytes?: number;
  private readonly maxBytesPerRead?: number;
  private readonly targetThreadId?: string;

  private readonly fileStates = new Map<string, FileTailState>();
  private readonly leaseCache = new Map<string, { held: boolean; checkedAt: number }>();

  constructor(options: ObservedSessionObserverOptions) {
    this.db = options.db;
    this.now = options.now ?? Date.now;
    this.contextStore = new ContextStore(this.db, { now: this.now });
    if (options.leaseProbe) this.leaseProbe = options.leaseProbe;
    this.enableCliLeaseProbe = options.enableCliLeaseProbe ?? false;
    if (options.ompBinaryPath) this.ompBinaryPath = options.ompBinaryPath;
    this.leaseThrottleMs = options.leaseThrottleMs ?? DEFAULT_LEASE_TTL_MS;
    this.batchLeaseSize = Math.max(1, options.batchLeaseSize ?? 50);
    this.leaseCommandTimeoutMs = options.leaseCommandTimeoutMs ?? 2_000;
    if (options.maxLineBytes !== undefined) this.maxLineBytes = options.maxLineBytes;
    if (options.maxBytesPerRead !== undefined) this.maxBytesPerRead = options.maxBytesPerRead;
    if (options.targetThreadId) this.targetThreadId = options.targetThreadId;
  }

  async observeFile(filePath: string, opts: ObserveFileOptions = {}): Promise<ObserveFileResult> {
    const state = this.fileStates.get(filePath) ?? { offset: 0 };
    let offset = state.offset;
    let expectedIno = state.ino;
    let insertedCount = 0;
    let duplicateCount = 0;
    let skippedCount = 0;
    let anyReset = false;
    let lastNextOffset = offset;
    const initialOffset = offset;
    let fileSize = offset;
    const now = this.now();

    type PendingEvent = {
      entryId: string;
      dedupeKey: string;
      eventId: string;
      eventType: string;
      occurredAt: number;
      payloadJson: string;
    };

    let batchSessionId: string | undefined = opts.sessionId ?? state.sessionId;
    let batchTitle: string | undefined = state.title;
    let batchCwd: string | undefined = state.cwd;
    let pending: PendingEvent[] = [];

    const flushPending = (): void => {
      if (pending.length === 0 || !batchSessionId) {
        pending = [];
        return;
      }
      const sessionId = batchSessionId;
      const threadId = opts.threadId ?? this.targetThreadId ?? this.defaultThreadId(sessionId);
      inTransaction(this.db, () => {
        ensureThreadRowInTx(this.db, threadId, now);
        const ins = this.db.prepare(
          `INSERT OR IGNORE INTO events
             (event_id, epoch, thread_id, run_id, work_unit_id, type, schema_version, dedupe_key, causation_id, tree_hash, occurred_at, payload_json)
           VALUES (?, 'observed', ?, NULL, NULL, ?, 1, ?, NULL, NULL, ?, ?)`,
        );
        for (const ev of pending) {
          const info = ins.run(ev.eventId, threadId, ev.eventType, ev.dedupeKey, ev.occurredAt, ev.payloadJson);
          if (Number(info.changes) > 0) insertedCount += 1;
          else duplicateCount += 1;
        }
      });
      pending = [];
    };

    // Bounded loop over chunks until no more complete data.
    for (let iter = 0; iter < 10_000; iter++) {
      const tail = tailJsonlFile(filePath, offset, {
        ...(this.maxLineBytes !== undefined ? { maxLineBytes: this.maxLineBytes } : {}),
        ...(this.maxBytesPerRead !== undefined ? { maxBytesPerRead: this.maxBytesPerRead } : {}),
        ...(expectedIno !== undefined ? { expectedIno } : {}),
      });
      expectedIno = tail.ino;
      if (tail.resetOccurred) {
        anyReset = true;
        flushPending();
        if (opts.sessionId) {
          batchSessionId = opts.sessionId;
        } else {
          // Re-parse head from offset 0 on reset so sessionId/header is fresh
          batchSessionId = undefined;
        }
      }
      fileSize = tail.fileSize;
      lastNextOffset = tail.nextOffset;

      const headMeta = parseOmpSessionHeadLines(
        tail.entries.map((e) => e.value).filter((v): v is Record<string, unknown> => v !== null),
        batchSessionId ?? '',
      );
      if (!opts.sessionId && headMeta.header && typeof headMeta.header.id === 'string' && headMeta.header.id) {
        batchSessionId = headMeta.header.id;
      }
      if (!batchSessionId && opts.sessionId) batchSessionId = opts.sessionId;

      for (const ent of tail.entries) {
        const obj = ent.value;
        if (!obj) {
          skippedCount += 1;
          continue;
        }
        if (obj.type === 'title' && typeof obj.title === 'string') batchTitle = obj.title;
        if (obj.type === 'session') {
          if (typeof obj.id === 'string' && obj.id) {
            if (!batchSessionId || batchSessionId.startsWith('file_')) batchSessionId = obj.id;
          }
          if (typeof obj.cwd === 'string') batchCwd = obj.cwd;
          continue;
        }
        const cls = classifyEntry(obj);
        if (!cls) {
          skippedCount += 1;
          continue;
        }
        const sid = batchSessionId ?? opts.sessionId ?? this.fallbackSessionIdFromPath(filePath);
        batchSessionId = sid;
        const entryId =
          typeof obj.id === 'string' && obj.id
            ? obj.id
            : sha256Hex(ent.line).slice(0, 32);
        const dedupeKey = `omp:${sid}:${entryId}`;
        const eventId = `obs_${sha256Hex(dedupeKey).slice(0, 32)}`;
        const occurredAt = parseTimestampMs(obj.timestamp, now);
        const messageObj = obj.message && typeof obj.message === 'object' ? (obj.message as Record<string, unknown>) : undefined;
        const role = messageObj && typeof messageObj.role === 'string' ? messageObj.role : undefined;
        const payload = {
          originKind: 'observed',
          source: 'omp-jsonl',
          sessionId: sid,
          entryId,
          nativeType: obj.type,
          observedKind: cls.kind,
          ...(role !== undefined ? { role } : {}),
          ...(typeof obj.timestamp === 'string' ? { nativeTimestamp: obj.timestamp } : {}),
          data: safeJsonStringifyBounded(obj.message !== undefined ? obj.message : obj),
        };
        pending.push({
          entryId,
          dedupeKey,
          eventId,
          eventType: cls.eventType,
          occurredAt,
          payloadJson: JSON.stringify(payload),
        });
        if (pending.length >= 200) flushPending();
      }
      flushPending();

      offset = tail.nextOffset;
      state.offset = offset;
      state.ino = tail.ino;
      if (batchSessionId) state.sessionId = batchSessionId;
      if (batchTitle !== undefined) state.title = batchTitle;
      if (batchCwd !== undefined) state.cwd = batchCwd;
      this.fileStates.set(filePath, state);

      if (!tail.hasMore) break;
    }

    const sessionId = opts.sessionId ?? state.sessionId ?? this.fallbackSessionIdFromPath(filePath);
    const threadId = opts.threadId ?? this.targetThreadId ?? this.defaultThreadId(sessionId);
    const bindingId = opts.bindingId ?? this.defaultBindingId(sessionId);

    const leaseOwner = await this.resolveLeaseOwner(sessionId);

    // Persist binding + thread origin metadata AFTER event batches (outside inTransaction for ContextStore CAS).
    ensureThreadRowInTxOutsideTx(this.db, threadId, now);
    if (batchTitle) {
      this.db.prepare('UPDATE threads SET title = COALESCE(title, ?), updated_at = ? WHERE id = ?').run(batchTitle, now, threadId);
    }

    const configJson = JSON.stringify({
      originKind: 'observed',
      leaseOwner,
      sourceFile: filePath,
      sessionId,
      readOnly: true,
      observedOnly: true,
    });
    this.db
      .prepare(
        `INSERT INTO session_bindings
           (id, thread_id, task_id, driver_kind, driver_instance_id, runner_id, native_session_id, session_file_path,
            status, active_writer_key, fencing_generation, capabilities_json, config_json, last_native_seq, last_delivered_event_seq, created_at, updated_at)
         VALUES (?, ?, NULL, 'omp-observed', 'observed', 'local', ?, ?, 'observed', NULL, 1, '{}', ?, 0, 0, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
           thread_id = excluded.thread_id,
           native_session_id = excluded.native_session_id,
           session_file_path = excluded.session_file_path,
           status = 'observed',
           active_writer_key = NULL,
           config_json = excluded.config_json,
           updated_at = excluded.updated_at`,
      )
      .run(bindingId, threadId, sessionId, filePath, configJson, now, now);

    const existingMeta = this.contextStore.getLatestBlock(threadId, 'thread_origin_meta');
    if (!existingMeta) {
      this.contextStore.putBlock({
        threadId,
        kind: 'thread_origin_meta',
        content: { originKind: 'observed', sessionId, sourceFile: filePath, leaseOwner },
        provenance: { authorKind: 'system', threadId, bindingId },
        callerChannel: 'internal',
      });
    }

    return {
      ok: true,
      path: filePath,
      threadId,
      bindingId,
      sessionId,
      originKind: 'observed',
      leaseOwner,
      insertedCount,
      duplicateCount,
      skippedCount,
      resetOccurred: anyReset,
      previousOffset: initialOffset,
      nextOffset: lastNextOffset,
      fileSize,
      binding: { id: bindingId, threadId, sessionId, leaseOwner, status: 'observed' },
    };
  }

  resetFileCursor(filePath: string): void {
    this.fileStates.delete(filePath);
  }

  private defaultThreadId(sessionId: string): string {
    return `thread_obs_${sha256Hex(`omp-observed:${sessionId}`).slice(0, 24)}`;
  }

  private defaultBindingId(sessionId: string): string {
    return `bind_obs_${sha256Hex(`omp-observed-binding:${sessionId}`).slice(0, 24)}`;
  }

  private fallbackSessionIdFromPath(filePath: string): string {
    const base = filePath.split('/').pop() ?? filePath;
    const stem = base.endsWith('.jsonl') ? base.slice(0, -6) : base;
    return stem.includes('_') ? stem.slice(stem.lastIndexOf('_') + 1) || stem : stem;
  }

  private async resolveLeaseOwner(sessionId: string): Promise<LeaseOwnerKind> {
    const now = Date.now();
    const cached = this.leaseCache.get(sessionId);
    if (cached && now - cached.checkedAt < this.leaseThrottleMs) {
      return cached.held ? 'external_interactive' : 'none_observed';
    }

    if (this.leaseProbe) {
      try {
        const held = normalizeLeaseProbeResult(await this.leaseProbe([sessionId]));
        const isHeld = held.includes(sessionId);
        this.leaseCache.set(sessionId, { held: isHeld, checkedAt: now });
        return isHeld ? 'external_interactive' : 'none_observed';
      } catch {
        return 'unknown';
      }
    }

    if (this.enableCliLeaseProbe) {
      try {
        const bin = this.ompBinaryPath ?? 'omp';
        const held = runOmpLeaseCli(bin, [sessionId], this.leaseCommandTimeoutMs);
        const isHeld = held.includes(sessionId);
        this.leaseCache.set(sessionId, { held: isHeld, checkedAt: now });
        return isHeld ? 'external_interactive' : 'none_observed';
      } catch {
        return 'unknown';
      }
    }

    return 'unknown';
  }

  async checkLeasesBatch(sessionIds: string[]): Promise<Record<string, LeaseOwnerKind>> {
    const out: Record<string, LeaseOwnerKind> = {};
    const now = Date.now();
    const stale: string[] = [];
    for (const id of sessionIds) {
      const c = this.leaseCache.get(id);
      if (c && now - c.checkedAt < this.leaseThrottleMs) {
        out[id] = c.held ? 'external_interactive' : 'none_observed';
      } else if (!stale.includes(id)) {
        stale.push(id);
      }
    }
    if (stale.length > 0 && (this.leaseProbe || this.enableCliLeaseProbe)) {
      for (let i = 0; i < stale.length; i += this.batchLeaseSize) {
        const slice = stale.slice(i, i + this.batchLeaseSize);
        try {
          const held = this.leaseProbe
            ? normalizeLeaseProbeResult(await this.leaseProbe(slice))
            : runOmpLeaseCli(this.ompBinaryPath ?? 'omp', slice, this.leaseCommandTimeoutMs);
          const set = new Set(held);
          for (const id of slice) {
            this.leaseCache.set(id, { held: set.has(id), checkedAt: Date.now() });
            out[id] = set.has(id) ? 'external_interactive' : 'none_observed';
          }
        } catch {
          for (const id of slice) out[id] = 'unknown';
        }
      }
    } else {
      for (const id of stale) out[id] = 'unknown';
    }
    return out;
  }
}

function ensureThreadRowInTxOutsideTx(db: DatabaseSync, threadId: string, now: number): void {
  db.prepare('INSERT OR IGNORE INTO threads (id, task_id, created_at, updated_at) VALUES (?, NULL, ?, ?)').run(threadId, now, now);
}

export { ObservedSessionObserver as ObservedSessionIngestor };

export async function observeOmpSessionFile(
  observerOrDb: ObservedSessionObserver | DatabaseSync,
  filePath: string,
  opts: (Partial<Omit<ObservedSessionObserverOptions, 'db'>> & ObserveFileOptions) = {},
): Promise<ObserveFileResult> {
  const observer = observerOrDb instanceof ObservedSessionObserver ? observerOrDb : new ObservedSessionObserver({ ...opts, db: observerOrDb });
  return observer.observeFile(filePath, opts);
}
