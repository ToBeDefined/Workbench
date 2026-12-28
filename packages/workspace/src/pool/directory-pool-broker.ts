import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import crypto from 'node:crypto';
import { execFileSync, spawnSync } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import { inTransaction } from '@wb/storage/tx';
import {
  POOL_REASON_CODES,
  POOL_REASON_CODE_DOMAIN_CODE,
  PoolCleanupPolicySchema,
  PoolSelectorSchema,
  PoolSlotBaselineSchema,
  PoolSlotSchema,
  type PoolCleanupPolicy,
  type PoolOwnership,
  type PoolReasonCode,
  type PoolSelector,
  type PoolSlot,
  type PoolSlotBaseline,
  type PoolSlotState,
} from '@wb/contracts/pool';
import { linkArtifactsInTx, unlinkOwnerInTx } from '@wb/artifacts/links';
import { canonicalRealpath, isSameOrDescendant, pathsOverlap } from './path-guards.js';
import { LeaseCoordinator, LeaseCoordinatorError, type LeaseHandle } from './lease-coordinator.js';
import { computeTreeHash } from '../tree.js';
import {
  PoolSlotWorkspaceSet,
  type PoolWorkspaceRepoEntry,
} from './pool-workspace-provider.js';
import {
  assertGitCommonInsideSlot,
  backupSlotState,
  hasRemoteTrackingRefs,
  isWorkingTreeCleanForAdmit,
  listUnpushedCommitShas,
  listUntrackedNonIgnoredFiles,
  runGitText,
  scanSlotGitRepos,
  type BackupManifest,
  type PoolCasLike,
} from './slot-snapshot-backup.js';
import { restoreSlotToBaseline } from './slot-restore.js';

export { PoolSlotWorkspaceSet } from './pool-workspace-provider.js';
export type { BackupManifest } from './slot-snapshot-backup.js';

const ROLLING_TTL_DEFAULT_MS = 7 * 24 * 60 * 60 * 1000;
const DEFAULT_POLL_INTERVAL_MS = 25;

// Module-level registry of live LeaseHandles per lease row id so a fresh broker instance in the same process
// (e.g. test simulating daemon crash on same process) can release host-lock handles during reconcile/release.
const GLOBAL_LEASE_HANDLES = new Map<string, LeaseHandle>();

export class PoolBrokerError extends Error {
  readonly code: string;
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly retryable: boolean;
  readonly details?: Record<string, unknown>;

  constructor(code: string, reasonCode: string, message: string, details?: Record<string, unknown>) {
    super(message);
    this.name = 'PoolBrokerError';
    this.code = code;
    this.domainCode = code;
    this.reasonCode = reasonCode;
    this.retryable = code === 'WORKTREE_BUSY';
    if (details !== undefined) this.details = details;
  }

  toDomainError(): { code: string; message: string; reasonCode: string; retryable: boolean; details?: Record<string, unknown> } {
    return {
      code: this.code,
      message: this.message,
      reasonCode: this.reasonCode,
      retryable: this.retryable,
      ...(this.details !== undefined ? { details: this.details } : {}),
    };
  }
}

function throwPoolReason(reason: PoolReasonCode, message: string, details?: Record<string, unknown>): never {
  throw new PoolBrokerError(POOL_REASON_CODE_DOMAIN_CODE[reason], reason, message, details);
}

export interface PoolProcessProbeContext {
  slotId: string;
  slotDir: string;
  taskId?: string;
  leaseId?: string;
}

export type PoolProcessProbe = (ctx: PoolProcessProbeContext) => unknown | Promise<unknown>;

export interface PoolBrokerHooks {
  afterMarkedReleasing?: () => Promise<void> | void;
  afterBackupBeforeRestore?: () => Promise<void> | void;
  beforeRestore?: () => Promise<void> | void;
}

export interface PoolBrokerOptions {
  stateDir: string;
  now?: () => number;
  processProbe?: PoolProcessProbe;
  buildLockProbe?: (slotDir: string) => Promise<boolean> | boolean;
  rollingTtlMs?: number;
  maxUntrackedFileBytes?: number;
  acquirePollIntervalMs?: number;
  minFreeDiskBytes?: number;
  hooks?: PoolBrokerHooks;
}

export interface ImportPoolInput {
  projectKey: string;
  runnerId?: string;
  name?: string;
  parentDir: string;
  ownership?: PoolOwnership;
  slotDirs?: Array<string | { path: string }>;
  tags?: string[];
}

export interface ImportPoolResult {
  poolId: string;
  pool: Record<string, unknown>;
  slots: PoolSlot[];
  importedCount: number;
}

export interface AdmitOptions {
  confirmDirtyBaseline?: boolean;
  allowDirtyBaseline?: boolean;
  confirmRetainBaseline?: boolean;
}

export interface AcquireForTaskInput {
  taskId: string;
  runnerId?: string;
  projectKey: string;
  selector?: PoolSelector | Record<string, unknown>;
  cleanupPolicy?: PoolCleanupPolicy;
  maxWaitMs?: number;
}

export interface AcquiredPoolSlot {
  ok: true;
  slotId: string;
  poolSlot: PoolSlot;
  slot: PoolSlot;
  leaseId: string;
  leaseIds: string[];
  taskId: string;
  runnerId: string;
  projectKey: string;
  ownership: PoolOwnership;
  canonicalPath: string;
  cwd: string;
  workspaceRoot: string;
  fencingToken: number;
  leaseFencingToken: number;
  cleanupPolicy: PoolCleanupPolicy;
  env: Record<string, string>;
  workspaceSet: PoolSlotWorkspaceSet;
  workspaceSetId: string;
  assertValid(): void;
  release(opts?: { fencingToken?: number; cleanupPolicy?: PoolCleanupPolicy }): Promise<ReleaseSlotResult>;
}

export interface ReleaseSlotOptions {
  fencingToken?: number;
  cleanupPolicy?: PoolCleanupPolicy;
}

export interface ReleaseSlotResult {
  ok: boolean;
  released: boolean;
  slotId: string;
  leaseId: string;
  state: PoolSlotState;
  quarantined: boolean;
  cleanupPolicy: PoolCleanupPolicy;
  reasonCode?: string;
  detail?: string;
  backupId?: string;
  health?: Record<string, unknown>;
  slot: PoolSlot;
}

export interface ReconcileOnStartupItem {
  slotId: string;
  fromState: string;
  toState: PoolSlotState;
  backupId?: string;
  reasonCode?: string;
}

export interface PoolBackupInspectItem {
  backupId: string;
  poolSlotId: string;
  tier: 'rolling' | 'pinned';
  backupKind: string;
  createdAt: number;
  keepUntil: number | null;
  cleanedAt: number | null;
  blobAvailable: boolean;
  restorable: boolean;
  notice: string;
  manifest: {
    repos: unknown[];
    bundleSha256: string[];
    bundleSha256s: string[];
  };
}

export interface RetentionOptions {
  db: DatabaseSync;
  slotId?: string;
  rollingKeepCount?: number;
  rollingTtlMs?: number;
  now?: number | (() => number);
  unlinkOwnerInTx?: (tx: DatabaseSync, ownerKind: string, ownerId: string) => number;
}

export interface RetentionReport {
  scannedCount: number;
  cleanedCount: number;
  keptCount: number;
  protectedCount: number;
  cleanedBackupIds: string[];
  skippedProtectedIds: string[];
}

interface RawSlotRow {
  id: string;
  pool_id: string;
  runner_id: string;
  canonical_path: string;
  display_name: string;
  ownership: 'dedicated' | 'borrowed';
  state: PoolSlotState;
  enabled: number;
  drain_after_release: number;
  fencing_generation: number;
  current_lease_id: string | null;
  tags_json: string;
  modules_json: string;
  baseline_json: string;
  cache_hint_json: string;
  last_health_json: string | null;
  created_at: number;
  updated_at: number;
}

function parseJsonSafe<T>(text: string | null | undefined, fallback: T): T {
  if (!text) return fallback;
  try { return JSON.parse(text) as T; } catch { return fallback; }
}

function rowToPoolSlot(r: RawSlotRow): PoolSlot {
  const rawBaseline = parseJsonSafe<unknown>(r.baseline_json, null);
  const hasRepos = Boolean(rawBaseline && typeof rawBaseline === 'object' && Array.isArray((rawBaseline as { repos?: unknown }).repos));
  const baseline = PoolSlotBaselineSchema.parse(
    hasRepos ? rawBaseline : { repos: [], capturedAt: 0 },
  );
  const parsed = PoolSlotSchema.parse({
    id: r.id,
    poolId: r.pool_id,
    runnerId: r.runner_id,
    canonicalPath: r.canonical_path,
    displayName: r.display_name,
    ownership: r.ownership,
    state: r.state,
    enabled: r.enabled === 1,
    drainAfterRelease: r.drain_after_release === 1,
    fencingGeneration: Number(r.fencing_generation),
    ...(r.current_lease_id !== null ? { currentLeaseId: r.current_lease_id } : {}),
    tags: parseJsonSafe<string[]>(r.tags_json, []),
    modules: parseJsonSafe<string[]>(r.modules_json, []),
    baseline,
  });
  return parsed;
}

function sha256Hex(s: string): string {
  return crypto.createHash('sha256').update(s).digest('hex');
}

function strictAncestorsContainMarker(slotReal: string, marker = '.futuclient-root'): string | null {
  const root = path.parse(slotReal).root;
  let cur = path.dirname(slotReal);
  for (;;) {
    if (fs.existsSync(path.join(cur, marker))) return path.join(cur, marker);
    if (cur === root) break;
    const next = path.dirname(cur);
    if (next === cur) break;
    cur = next;
  }
  return null;
}

function assertSlotPathRules(slotReal: string): void {
  const ancestorMarker = strictAncestorsContainMarker(slotReal);
  if (ancestorMarker) {
    throwPoolReason(
      POOL_REASON_CODES.FOREIGN_WORKSPACE_ROOT_ANCESTOR,
      `slot ${slotReal} is nested inside an external workspace root marker ${ancestorMarker}`,
      { slotDir: slotReal, ancestorMarker },
    );
  }
}

function assertSlotAdmissibleNow(slotReal: string): void {
  const st = fs.lstatSync(slotReal);
  if (!st.isDirectory() || st.isSymbolicLink()) {
    throw new PoolBrokerError('INVALID_INPUT', 'slot_not_real_dir', `slot path is not a real directory: ${slotReal}`);
  }
  const ancestorMarker = strictAncestorsContainMarker(slotReal);
  if (ancestorMarker) {
    throwPoolReason(POOL_REASON_CODES.FOREIGN_WORKSPACE_ROOT_ANCESTOR, `slot ${slotReal} has ancestor workspace marker ${ancestorMarker}`);
  }
}

function isPidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try { process.kill(pid, 0); return true; } catch (e) { return Boolean(e && (e as NodeJS.ErrnoException).code === 'EPERM'); }
}

function readProcessStartToken(pid: number): string {
  try {
    return execFileSync('ps', ['-o', 'lstart=', '-p', String(pid)], {
      encoding: 'utf8',
      timeout: 2_000,
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
  } catch {
    return '';
  }
}

const PY_FLOCK_NONBLOCK = [
  'import sys, fcntl',
  'fd = open(sys.argv[1], "rb")',
  'try:',
  '    fcntl.flock(fd.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)',
  '    fcntl.flock(fd.fileno(), fcntl.LOCK_UN)',
  '    sys.exit(0)',
  'except BlockingIOError:',
  '    sys.exit(42)',
].join('\n');

export async function probeFtcBuildLockAvailable(slotDir: string): Promise<boolean> {
  const lockFile = path.join(slotDir, '.ftc', 'locks', 'build-workspace.lock');
  if (!fs.existsSync(lockFile)) return true;
  const r = spawnSync('python3', ['-c', PY_FLOCK_NONBLOCK, lockFile], {
    encoding: 'utf8',
    timeout: 3_000,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (r.error) return true; // python3 unavailable -> non-fatal fallback (never modify lock file)
  return r.status !== 42;
}

function checkDiskSpaceBytes(slotDir: string, minFreeBytes: number): { ok: boolean; freeBytes: number } {
  try {
    const st = fs.statfsSync(slotDir);
    const freeBytes = Number(st.bavail) * Number(st.bsize);
    return { ok: freeBytes >= minFreeBytes, freeBytes };
  } catch {
    return { ok: true, freeBytes: -1 };
  }
}

function hasPendingFtcAutoStash(slotDir: string): boolean {
  const p = path.join(slotDir, '.ftc', 'auto_stash');
  try {
    if (!fs.existsSync(p)) return false;
    const st = fs.lstatSync(p);
    if (!st.isDirectory() || st.isSymbolicLink()) return false;
    return fs.readdirSync(p).length > 0;
  } catch {
    return false;
  }
}

export function enforcePoolBackupRetention(opts: RetentionOptions): RetentionReport {
  const db = opts.db;
  const rollingKeepCount = Math.max(0, Math.floor(opts.rollingKeepCount ?? 3));
  const rollingTtlMs = opts.rollingTtlMs ?? ROLLING_TTL_DEFAULT_MS;
  void rollingTtlMs; // keep_until is computed at backup creation time; query compares keep_until against now
  const now = typeof opts.now === 'function' ? opts.now() : (opts.now ?? Date.now());
  const unlinkFn = opts.unlinkOwnerInTx ?? ((tx: DatabaseSync, kind: string, id: string) => unlinkOwnerInTx(tx, kind, id));

  const rows = (opts.slotId
    ? db.prepare("SELECT id, pool_slot_id, tier, backup_kind, keep_until, created_at FROM pool_backups WHERE pool_slot_id = ? AND tier = 'rolling' AND cleaned_at IS NULL ORDER BY created_at DESC, rowid DESC").all(opts.slotId)
    : db.prepare("SELECT id, pool_slot_id, tier, backup_kind, keep_until, created_at FROM pool_backups WHERE tier = 'rolling' AND cleaned_at IS NULL ORDER BY created_at DESC, rowid DESC").all()) as Array<{
      id: string;
      pool_slot_id: string;
      tier: string;
      backup_kind: string;
      keep_until: number | null;
      created_at: number;
    }>;

  const slotStates = new Map<string, string>();
  for (const r of db.prepare('SELECT id, state FROM pool_slots').all() as Array<{ id: string; state: string }>) {
    slotStates.set(r.id, r.state);
  }

  const groups = new Map<string, typeof rows>();
  for (const r of rows) {
    const arr = groups.get(r.pool_slot_id) ?? [];
    arr.push(r);
    groups.set(r.pool_slot_id, arr);
  }
  for (const arr of groups.values()) {
    arr.sort((a, b) => (b.created_at - a.created_at));
  }

  const toClean: string[] = [];
  const protectedIds: string[] = [];
  let keptCount = 0;

  for (const [slotId, group] of groups) {
    // Determine quarantine-protected latest quarantine backup (or fallback latest release backup while still quarantined).
    let quarantineProtectedId: string | null = null;
    if (slotStates.get(slotId) === 'quarantined') {
      const q = group.find((g) => g.backup_kind === 'quarantine');
      if (q) {
        quarantineProtectedId = q.id;
      } else {
        const rel = group.find((g) => g.backup_kind === 'release');
        if (rel) quarantineProtectedId = rel.id;
      }
    }

    group.forEach((row, idx) => {
      if (row.tier === 'pinned') {
        protectedIds.push(row.id);
        return;
      }
      if (quarantineProtectedId === row.id) {
        protectedIds.push(row.id);
        return;
      }
      const withinCount = idx < rollingKeepCount;
      const withinTtl = row.keep_until === null || row.keep_until > now;
      if (withinCount && withinTtl) {
        keptCount += 1;
      } else {
        toClean.push(row.id);
      }
    });
  }

  if (toClean.length > 0) {
    inTransaction(db, () => {
      for (const id of toClean) {
        unlinkFn(db, 'pool_backup', id);
        db.prepare('UPDATE pool_backups SET cleaned_at = ? WHERE id = ? AND cleaned_at IS NULL').run(now, id);
      }
    });
  }

  return {
    scannedCount: rows.length,
    cleanedCount: toClean.length,
    keptCount,
    protectedCount: protectedIds.length,
    cleanedBackupIds: toClean,
    skippedProtectedIds: protectedIds,
  };
}

export function listPoolBackupsForInspect(db: DatabaseSync, slotId: string): PoolBackupInspectItem[] {
  const rows = db
    .prepare('SELECT id, pool_slot_id, backup_kind, tier, manifest_json, keep_until, cleaned_at, created_at FROM pool_backups WHERE pool_slot_id = ? ORDER BY created_at DESC, rowid DESC')
    .all(slotId) as Array<{
      id: string;
      pool_slot_id: string;
      backup_kind: string;
      tier: 'rolling' | 'pinned';
      manifest_json: string;
      keep_until: number | null;
      cleaned_at: number | null;
      created_at: number;
    }>;
  return rows.map((r) => {
    const m = parseJsonSafe<{ repos?: unknown[]; bundleSha256s?: string[]; bundleSha256?: string[] }>(r.manifest_json, {});
    const bundles = Array.isArray(m.bundleSha256s) ? m.bundleSha256s : (Array.isArray(m.bundleSha256) ? m.bundleSha256 : []);
    const blobAvailable = r.cleaned_at === null;
    return {
      backupId: r.id,
      poolSlotId: r.pool_slot_id,
      tier: r.tier,
      backupKind: r.backup_kind,
      createdAt: Number(r.created_at),
      keepUntil: r.keep_until !== null ? Number(r.keep_until) : null,
      cleanedAt: r.cleaned_at !== null ? Number(r.cleaned_at) : null,
      blobAvailable,
      restorable: blobAvailable,
      notice: blobAvailable
        ? '备份 blob 完整保留在 CAS 中（link 未解绑），可据此恢复'
        : '大对象已按保留策略回收（cleaned_at 非空且 links 已解绑），仅剩审计 sha 摘要，不可谎称仍可恢复',
      manifest: {
        repos: Array.isArray(m.repos) ? m.repos : [],
        bundleSha256: bundles,
        bundleSha256s: bundles,
      },
    };
  });
}

export class DirectoryPoolBroker {
  readonly db: DatabaseSync;
  readonly cas: PoolCasLike;
  readonly leaseCoordinator: LeaseCoordinator;
  readonly opts: PoolBrokerOptions;
  private readonly nowFn: () => number;
  private readonly inFlightReleases = new Map<string, Promise<ReleaseSlotResult>>();

  constructor(
    dbOrOpts: DatabaseSync | { db: DatabaseSync; cas: PoolCasLike; leaseCoordinator?: LeaseCoordinator } & Partial<PoolBrokerOptions>,
    casArg?: PoolCasLike,
    leaseCoordinatorArg?: LeaseCoordinator,
    optsArg?: Partial<PoolBrokerOptions>,
  ) {
    if (typeof (dbOrOpts as DatabaseSync).prepare === 'function') {
      this.db = dbOrOpts as DatabaseSync;
      this.cas = casArg ?? {};
      this.leaseCoordinator = leaseCoordinatorArg ?? new LeaseCoordinator({ db: this.db, hostLockDir: path.join((optsArg?.stateDir ?? '/tmp'), 'host-locks') });
      const fallbackStateDir = path.join(os.tmpdir(), 'wb-pool-default-state');
      this.opts = { stateDir: fallbackStateDir, ...optsArg } as PoolBrokerOptions;
      this.nowFn = this.opts.now ?? Date.now;
      fs.mkdirSync(this.opts.stateDir, { recursive: true, mode: 0o700 });
      return;
    }
    const obj = dbOrOpts as { db: DatabaseSync; cas: PoolCasLike; leaseCoordinator?: LeaseCoordinator } & PoolBrokerOptions;
    this.db = obj.db;
    this.cas = obj.cas;
    this.leaseCoordinator = obj.leaseCoordinator ?? new LeaseCoordinator({ db: this.db, hostLockDir: path.join(obj.stateDir, 'host-locks') });
    this.opts = { ...obj };
    this.nowFn = this.opts.now ?? Date.now;
    fs.mkdirSync(this.opts.stateDir, { recursive: true, mode: 0o700 });
  }

  private getSlotRowOrThrow(slotId: string): RawSlotRow {
    const r = this.db.prepare('SELECT * FROM pool_slots WHERE id = ?').get(slotId) as unknown as RawSlotRow | undefined;
    if (!r) throw new PoolBrokerError('NOT_FOUND', 'slot_not_found', `pool slot ${slotId} not found`);
    return r;
  }

  private allSlotCanonicalPaths(): string[] {
    return (this.db.prepare('SELECT canonical_path FROM pool_slots').all() as Array<{ canonical_path: string }>).map((x) => x.canonical_path);
  }

  getSlot(slotId: string): PoolSlot {
    return rowToPoolSlot(this.getSlotRowOrThrow(slotId));
  }

  listSlots(filter: { poolId?: string; state?: PoolSlotState; enabled?: boolean } = {}): PoolSlot[] {
    const where: string[] = [];
    const params: Array<string | number> = [];
    if (filter.poolId) { where.push('pool_id = ?'); params.push(filter.poolId); }
    if (filter.state) { where.push('state = ?'); params.push(filter.state); }
    if (filter.enabled !== undefined) { where.push('enabled = ?'); params.push(filter.enabled ? 1 : 0); }
    const sql = `SELECT * FROM pool_slots${where.length ? ` WHERE ${where.join(' AND ')}` : ''} ORDER BY canonical_path ASC`;
    return (this.db.prepare(sql).all(...params) as unknown as RawSlotRow[]).map(rowToPoolSlot);
  }

  importPool(input: ImportPoolInput): ImportPoolResult {
    if (!input || !input.projectKey) throw new PoolBrokerError('INVALID_INPUT', 'project_key_required', 'importPool requires projectKey and parentDir');
    const ownership: PoolOwnership = input.ownership ?? 'borrowed';
    if (ownership !== 'dedicated' && ownership !== 'borrowed') {
      throw new PoolBrokerError('INVALID_INPUT', 'invalid_ownership', `invalid ownership '${ownership}'`);
    }
    const parentReal = canonicalRealpath(input.parentDir);
    if (!fs.statSync(parentReal).isDirectory()) throw new PoolBrokerError('INVALID_INPUT', 'parent_not_dir', `parentDir is not a directory: ${input.parentDir}`);
    const runnerId = input.runnerId ?? 'local';
    const now = this.nowFn();

    const candidateSet = new Set<string>();
    if (Array.isArray(input.slotDirs)) {
      for (const item of input.slotDirs) {
        const rawP = typeof item === 'string' ? item : item.path;
        const abs = path.isAbsolute(rawP) ? rawP : path.resolve(parentReal, rawP);
        const real = canonicalRealpath(abs);
        candidateSet.add(real);
      }
    } else {
      for (const ent of fs.readdirSync(parentReal, { withFileTypes: true })) {
        if (!ent.isDirectory() || ent.isSymbolicLink()) continue;
        if (ent.name.startsWith('.')) continue;
        const real = canonicalRealpath(path.join(parentReal, ent.name));
        candidateSet.add(real);
      }
    }

    const sortedCandidates = [...candidateSet].sort();
    const existingPaths = this.allSlotCanonicalPaths();
    for (const c of sortedCandidates) {
      const st = fs.lstatSync(c);
      if (!st.isDirectory() || st.isSymbolicLink()) throw new PoolBrokerError('INVALID_INPUT', 'slot_not_real_dir', `candidate slot is not a real directory: ${c}`);
      // Nested within same batch or foreign existing slot -> reject; exact same path re-import is idempotent.
      for (const other of sortedCandidates) {
        if (other !== c && pathsOverlap(c, other)) {
          throwPoolReason(POOL_REASON_CODES.PATH_OVERLAP, `candidate slot ${c} is nested/overlapping with ${other}`);
        }
      }
      for (const ex of existingPaths) {
        if (ex !== c && pathsOverlap(ex, c)) {
          throwPoolReason(POOL_REASON_CODES.PATH_OVERLAP, `candidate slot ${c} overlaps existing pool slot ${ex}`);
        }
      }
      // Ancestor .futuclient-root check (slot's own marker allowed; ancestor marker forbidden)
      assertSlotPathRules(c);
    }

    const poolId = `dpool_${sha256Hex(`${runnerId}:${parentReal}`).slice(0, 20)}`;
    inTransaction(this.db, () => {
      this.db
        .prepare(
          `INSERT INTO directory_pools (id, project_key, runner_id, name, parent_dir, ownership, default_enabled, config_json, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, 0, '{}', ?, ?)
           ON CONFLICT(runner_id, parent_dir) DO UPDATE SET updated_at = excluded.updated_at`,
        )
        .run(poolId, input.projectKey, runnerId, input.name ?? path.basename(parentReal), parentReal, ownership, now, now);

      for (const c of sortedCandidates) {
        const slotId = `pslot_${sha256Hex(c).slice(0, 20)}`;
        this.db
          .prepare(
            `INSERT INTO pool_slots
               (id, pool_id, runner_id, canonical_path, display_name, ownership, state, enabled, drain_after_release,
                fencing_generation, current_lease_id, tags_json, modules_json, baseline_json, cache_hint_json, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, 'admission_pending', 0, 0, 0, NULL, ?, '[]', '{}', '{}', ?, ?)
             ON CONFLICT(canonical_path) DO NOTHING`,
          )
          .run(slotId, poolId, runnerId, c, path.basename(c), ownership, JSON.stringify(input.tags ?? []), now, now);
      }
    });

    const poolRow = this.db.prepare('SELECT * FROM directory_pools WHERE id = ?').get(poolId) as Record<string, unknown>;
    const slots = sortedCandidates.map((c) => {
      const r = this.db.prepare('SELECT * FROM pool_slots WHERE canonical_path = ?').get(c) as unknown as RawSlotRow;
      return rowToPoolSlot(r);
    });
    return { poolId, pool: poolRow, slots, importedCount: slots.length };
  }

  async provisionDedicatedSlots(input: { projectKey: string; runnerId?: string; parentDir: string; count: number; prefix?: string }): Promise<ImportPoolResult> {
    const parentReal = canonicalRealpath(input.parentDir);
    for (let i = 0; i < input.count; i++) {
      const dir = path.join(parentReal, `${input.prefix ?? 'wb-slot'}-${i + 1}`);
      fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
      const isGit = fs.existsSync(path.join(dir, '.git'));
      if (!isGit) {
        const { spawnSync: sp } = await import('node:child_process');
        sp('git', ['init', '-q', dir], { stdio: 'ignore' });
      }
    }
    const imported = this.importPool({
      projectKey: input.projectKey,
      ...(input.runnerId !== undefined ? { runnerId: input.runnerId } : {}),
      parentDir: parentReal,
      ownership: 'dedicated',
    });
    return imported;
  }

  async admit(slotId: string, opts: AdmitOptions = {}): Promise<Record<string, unknown>> {
    const row = this.getSlotRowOrThrow(slotId);
    const slot = rowToPoolSlot(row);
    if (slot.state === 'available' && slot.enabled) {
      return { ok: true, admitted: true, alreadyAdmitted: true, slotId, state: slot.state, enabled: slot.enabled, slot };
    }

    const failPending = (reasonCode: string, detail: string, summary: Record<string, unknown>): Record<string, unknown> => {
      this.db
        .prepare("UPDATE pool_slots SET last_health_json = ?, updated_at = ? WHERE id = ? AND state NOT IN ('active','reserved')")
        .run(JSON.stringify({ ok: false, stage: 'admit', reasonCode, detail, summary, at: this.nowFn() }), this.nowFn(), slotId);
      return { ok: false, admitted: false, slotId, state: row.state, enabled: false, reasonCode, detail, summary, slot: this.getSlot(slotId) };
    };

    let slotReal: string;
    try {
      assertSlotAdmissibleNow(row.canonical_path);
      slotReal = canonicalRealpath(row.canonical_path);
    } catch (err) {
      return failPending((err as { reasonCode?: string })?.reasonCode ?? 'slot_path_invalid', err instanceof Error ? err.message : String(err), {});
    }

    // Other existing slot overlap guard
    for (const ex of this.allSlotCanonicalPaths()) {
      if (ex !== slotReal && pathsOverlap(ex, slotReal)) {
        return failPending(POOL_REASON_CODES.PATH_OVERLAP, `slot overlaps ${ex}`, {});
      }
    }

    // External process occupancy probe
    const extOcc = await this.probeExternalOccupancy({ id: row.id, canonical_path: slotReal }, undefined, undefined);
    if (extOcc.occupied) {
      return failPending('external_process_active', 'external process occupies slot during admit', { processProbe: extOcc });
    }

    let repos;
    try {
      repos = await scanSlotGitRepos(slotReal);
    } catch (err) {
      return failPending('repo_scan_failed', err instanceof Error ? err.message : String(err), {});
    }
    if (repos.length === 0) {
      return failPending('repo_not_accessible', 'no git repository found inside slot', {});
    }

    for (const r of repos) {
      try {
        assertGitCommonInsideSlot(r.absDir, slotReal);
      } catch (err) {
        return failPending(POOL_REASON_CODES.GITDIR_OUTSIDE_SLOT, err instanceof Error ? err.message : String(err), { repoDir: r.absDir });
      }
    }

    const baselineRepos: PoolSlotBaseline['repos'] = [];
    const summaryRepos: Array<Record<string, unknown>> = [];
    const baselineUntracked: Record<string, string[]> = {};
    let allClean = true;
    let unpushedTotal = 0;

    for (const r of repos) {
      const headSha = runGitText(r.absDir, ['rev-parse', '--verify', 'HEAD'], { allowNonZero: true }) || 'unborn';
      const treeHash = await computeTreeHash(r.absDir);
      const clean = isWorkingTreeCleanForAdmit(r.absDir);
      const unpushedCount = hasRemoteTrackingRefs(r.absDir) && headSha !== 'unborn' ? listUnpushedCommitShas(r.absDir).length : 0;
      if (!clean || unpushedCount > 0) allClean = false;
      unpushedTotal += unpushedCount;
      baselineRepos.push({
        repoId: r.repoId,
        relPath: r.relDir,
        headSha,
        branchName: r.branchName,
        treeHash,
      });
      summaryRepos.push({ repoId: r.repoId, relPath: r.relDir, branchName: r.branchName, headSha, treeHash, clean, unpushedCount });
      baselineUntracked[r.relDir] = listUntrackedNonIgnoredFiles(r.absDir);
    }

    const confirmDirty = Boolean(opts.confirmDirtyBaseline || opts.allowDirtyBaseline || opts.confirmRetainBaseline);
    const summary = {
      repos: summaryRepos,
      allClean,
      unpushedTotal,
      dirtyRepoCount: summaryRepos.filter((x) => x.clean === false).length,
      capturedAt: this.nowFn(),
    };

    if (!allClean && !confirmDirty) {
      return failPending('slot_dirty_requires_confirmation', 'slot has uncommitted/unpushed changes; keep admission_pending until confirmDirtyBaseline=true', summary);
    }

    const baseline: PoolSlotBaseline = PoolSlotBaselineSchema.parse({
      repos: baselineRepos,
      capturedAt: this.nowFn(),
    });
    const now = this.nowFn();
    this.db
      .prepare(
        `UPDATE pool_slots
         SET state = 'available', enabled = 1, baseline_json = ?, cache_hint_json = ?, modules_json = ?, last_health_json = ?, updated_at = ?
         WHERE id = ? AND state IN ('admission_pending', 'disabled', 'available')`,
      )
      .run(
        JSON.stringify(baseline),
        JSON.stringify({ baselineUntracked }),
        JSON.stringify(baselineRepos.map((r) => r.relPath)),
        JSON.stringify({ ok: true, stage: 'admit', confirmDirty, summary, at: now }),
        now,
        slotId,
      );
    return { ok: true, admitted: true, alreadyAdmitted: false, slotId, state: 'available', enabled: true, baseline, summary, slot: this.getSlot(slotId) };
  }

  setSlotDrain(slotId: string, drain: boolean): PoolSlot {
    this.getSlotRowOrThrow(slotId);
    this.db.prepare('UPDATE pool_slots SET drain_after_release = ?, updated_at = ? WHERE id = ?').run(drain ? 1 : 0, this.nowFn(), slotId);
    return this.getSlot(slotId);
  }

  drain(slotId: string, drain = true): PoolSlot {
    return this.setSlotDrain(slotId, drain);
  }

  disableSlot(slotId: string): PoolSlot {
    const row = this.getSlotRowOrThrow(slotId);
    if (row.state === 'active' || row.state === 'reserved' || row.state === 'releasing') {
      this.db.prepare('UPDATE pool_slots SET drain_after_release = 1, updated_at = ? WHERE id = ?').run(this.nowFn(), slotId);
    } else {
      this.db.prepare("UPDATE pool_slots SET state = 'disabled', enabled = 0, updated_at = ? WHERE id = ?").run(this.nowFn(), slotId);
    }
    return this.getSlot(slotId);
  }

  disable(slotId: string): PoolSlot {
    return this.disableSlot(slotId);
  }

  quarantineSlot(slotId: string, reasonCode = 'manual_quarantine'): PoolSlot {
    this.getSlotRowOrThrow(slotId);
    this.db
      .prepare("UPDATE pool_slots SET state = 'quarantined', enabled = 0, last_health_json = ?, updated_at = ? WHERE id = ?")
      .run(JSON.stringify({ ok: false, reasonCode, manual: true, at: this.nowFn() }), this.nowFn(), slotId);
    return this.getSlot(slotId);
  }

  quarantine(slotId: string, reason?: string): PoolSlot {
    return this.quarantineSlot(slotId, reason ?? 'manual_quarantine');
  }

  private async probeExternalOccupancy(row: { id: string; canonical_path: string }, taskId: string | undefined, leaseId: string | undefined): Promise<{ occupied: boolean; raw?: unknown }> {
    if (!this.opts.processProbe) return { occupied: false };
    let raw: unknown;
    try {
      raw = await this.opts.processProbe({ slotId: row.id, slotDir: row.canonical_path, ...(taskId !== undefined ? { taskId } : {}), ...(leaseId !== undefined ? { leaseId } : {}) });
    } catch (err) {
      return { occupied: true, raw: { probeError: String(err) } };
    }
    if (raw === true) return { occupied: true, raw };
    if (typeof raw === 'number') return { occupied: raw > 0, raw };
    if (raw && typeof raw === 'object') {
      const o = raw as Record<string, unknown>;
      if (o.occupied === true || o.externalOccupied === true) return { occupied: true, raw };
      if (Number(o.externalCount ?? 0) > 0 || Number(o.externalProcessCount ?? 0) > 0) return { occupied: true, raw };
      if (Array.isArray(o.externalProcesses) && o.externalProcesses.length > 0) return { occupied: true, raw };
      if (Array.isArray(o.processes)) {
        const others = o.processes.filter((p) => {
          if (!p || typeof p !== 'object') return true;
          const rec = p as Record<string, unknown>;
          if (rec.ownerTaskId !== undefined && taskId !== undefined && rec.ownerTaskId === taskId) return false;
          if (rec.ownedByLease === true) return false;
          return true;
        });
        if (others.length > 0) return { occupied: true, raw };
      }
    }
    return { occupied: false, raw };
  }

  private candidateMatchesSelector(row: RawSlotRow, selector: PoolSelector): boolean {
    if (selector.ownership === 'dedicated' && row.ownership !== 'dedicated') return false;
    if (selector.ownership === 'borrowed' && row.ownership !== 'borrowed') return false;
    if (selector.poolIds && selector.poolIds.length > 0 && !selector.poolIds.includes(row.pool_id)) return false;
    if (selector.tags && selector.tags.length > 0) {
      const tags = parseJsonSafe<string[]>(row.tags_json, []);
      if (!selector.tags.every((t) => tags.includes(t))) return false;
    }
    if (selector.modules && selector.modules.length > 0) {
      const mods = parseJsonSafe<string[]>(row.modules_json, []);
      if (!selector.modules.every((m) => mods.includes(m))) return false;
    }
    return true;
  }

  async acquireForTask(input: AcquireForTaskInput): Promise<AcquiredPoolSlot> {
    const selector = PoolSelectorSchema.parse(input.selector ?? {});
    const cleanupPolicy: PoolCleanupPolicy = input.cleanupPolicy !== undefined ? PoolCleanupPolicySchema.parse(input.cleanupPolicy) : 'bundle-and-restore';
    const runnerId = input.runnerId ?? 'local';
    const maxWaitMs = Math.max(0, input.maxWaitMs ?? selector.maxWaitMs ?? 0);
    const pollMs = Math.max(5, this.opts.acquirePollIntervalMs ?? DEFAULT_POLL_INTERVAL_MS);
    const deadline = Date.now() + maxWaitMs;

    for (;;) {
      const candidates = this.db
        .prepare(
          `SELECT s.* FROM pool_slots s
           JOIN directory_pools p ON p.id = s.pool_id
           WHERE p.project_key = ? AND s.state = 'available' AND s.enabled = 1 AND s.drain_after_release = 0
           ORDER BY s.updated_at ASC, s.id ASC`,
        )
        .all(input.projectKey) as unknown as RawSlotRow[];

      for (const cand of candidates) {
        if (!this.candidateMatchesSelector(cand, selector)) continue;

        // Cheap path rules outside transaction before reservation CAS
        try {
          assertSlotAdmissibleNow(cand.canonical_path);
        } catch (err) {
          if ((err as { reasonCode?: string }).reasonCode === POOL_REASON_CODES.FOREIGN_WORKSPACE_ROOT_ANCESTOR) {
            throw err;
          }
          continue;
        }

        const reservationLeaseKey = `res_${crypto.randomUUID()}`;
        const claim = inTransaction(this.db, () => {
          const nowPre = this.nowFn();
          const fresh = this.db.prepare('SELECT * FROM pool_slots WHERE id = ?').get(cand.id) as unknown as RawSlotRow | undefined;
          if (!fresh || fresh.state !== 'available' || fresh.enabled !== 1 || fresh.drain_after_release !== 0) return null;
          const poolRow = this.db.prepare('SELECT project_key FROM directory_pools WHERE id = ?').get(fresh.pool_id) as { project_key: string } | undefined;
          if (!poolRow || poolRow.project_key !== input.projectKey) return null;
          this.db
            .prepare(
              `INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at)
               VALUES (?, ?, ?, 'running', 'A2', '{}', '{}', ?, ?)`,
            )
            .run(input.taskId, `Pool task ${input.taskId}`, 'Pool slot task', nowPre, nowPre);
          const res = this.db
            .prepare(
              "UPDATE pool_slots SET state = 'reserved', current_lease_id = ?, fencing_generation = fencing_generation + 1, updated_at = ? WHERE id = ? AND state = 'available' AND enabled = 1",
            )
            .run(reservationLeaseKey, this.nowFn(), fresh.id);
          if (Number(res.changes) !== 1) return null;
          const after = this.getSlotRowOrThrow(fresh.id);
          return { row: after, fencingToken: after.fencing_generation };
        });

        if (!claim) continue;

        const slotId = cand.id;
        const fencingToken = claim.fencingToken;
        const canonicalPath = cand.canonical_path;

        const rollbackReservation = async (quarantine: boolean, reasonCode: string): Promise<void> => {
          const held = [...GLOBAL_LEASE_HANDLES.values()].filter((h) => (h as unknown as { __slotResKey?: string }).__slotResKey === reservationLeaseKey);
          if (held.length > 0) {
            try { await this.leaseCoordinator.releaseMany(held); } catch {}
            for (const h of held) GLOBAL_LEASE_HANDLES.delete(h.id);
          }
          if (quarantine) {
            this.db
              .prepare("UPDATE pool_slots SET state = 'quarantined', enabled = 0, current_lease_id = NULL, last_health_json = ?, updated_at = ? WHERE id = ? AND state = 'reserved' AND fencing_generation = ?")
              .run(JSON.stringify({ ok: false, stage: 'acquire_prepare', reasonCode, at: this.nowFn() }), this.nowFn(), slotId, fencingToken);
          } else {
            this.db
              .prepare("UPDATE pool_slots SET state = 'available', enabled = 1, current_lease_id = NULL, updated_at = ? WHERE id = ? AND state = 'reserved' AND fencing_generation = ?")
              .run(this.nowFn(), slotId, fencingToken);
          }
        };

        // Acquire LeaseCoordinator dir-slot + path-overlap mutexes OUTSIDE DB write transaction
        // Single LeaseCoordinator lease carrying both slot-unique resourceKey and canonicalPath:
        // LeaseCoordinator rejects intra-batch overlapping canonicalPaths, and this single row enforces BOTH
        // resource_key host lock + cross-DB canonical path overlap exclusion.
        const requests = [
          { resourceKey: `pool-dir-slot:${slotId}`, kind: 'dir-slot' as const, canonicalPath },
        ];
        let handles: LeaseHandle[] = [];
        try {
          handles = await this.leaseCoordinator.acquire(requests, {
            ownerTaskId: input.taskId,
            runnerId,
            poolSlotId: slotId,
            meta: {
              brokerSlotReservation: reservationLeaseKey,
              taskId: input.taskId,
              cleanupPolicy,
              fencingToken,
              slotId,
            },
          }, { waitMs: 0 });
        } catch (err) {
          // Another lease holds overlapping path/host lock -> release reservation cleanly and try next candidate;
          // non-busy programming/FK errors propagate after cleanup instead of masquerading as pool_exhausted.
          this.db
            .prepare("UPDATE pool_slots SET state = 'available', enabled = 1, current_lease_id = NULL, updated_at = ? WHERE id = ? AND state = 'reserved' AND fencing_generation = ?")
            .run(this.nowFn(), slotId, fencingToken);
          if (err instanceof LeaseCoordinatorError && err.domainCode === 'WORKTREE_BUSY') continue;
          throw err;
        }

        for (const h of handles) {
          (h as unknown as { __slotResKey?: string }).__slotResKey = reservationLeaseKey;
          GLOBAL_LEASE_HANDLES.set(h.id, h);
        }

        try {
          // Verify fencing & baseline coherence & gitdir inside slot before activating
          const curRow = this.getSlotRowOrThrow(slotId);
          if (curRow.fencing_generation !== fencingToken || curRow.state !== 'reserved') {
            await this.rollbackAcquiredHandles(handles, slotId, fencingToken);
            continue;
          }
          const baseline = PoolSlotBaselineSchema.safeParse(parseJsonSafe(curRow.baseline_json, null));
          if (!baseline.success || baseline.data.repos.length === 0) {
            await rollbackReservation(false, 'baseline_missing');
            continue;
          }
          for (const br of baseline.data.repos) {
            const rDir = path.join(canonicalPath, br.relPath === '.' ? '' : br.relPath);
            assertGitCommonInsideSlot(rDir, canonicalPath);
          }

          const leaseIds = handles.map((h) => h.id);
          const primaryLeaseId = handles[0]!.id;
          const now = this.nowFn();

          // Merge meta with group ids and cleanupPolicy on all group lease rows
          for (const h of handles) {
            const rRow = this.db.prepare('SELECT meta_json FROM resource_leases WHERE id = ?').get(h.id) as { meta_json: string } | undefined;
            const m = parseJsonSafe<Record<string, unknown>>(rRow?.meta_json, {});
            const nextMeta = { ...m, leaseGroupIds: leaseIds, primaryLeaseId, cleanupPolicy, fencingToken, workspaceSetId: `ws_pool_${slotId}_${fencingToken}` };
            this.db.prepare('UPDATE resource_leases SET meta_json = ? WHERE id = ?').run(JSON.stringify(nextMeta), h.id);
          }

          const activated = inTransaction(this.db, () => {
            const upd = this.db
              .prepare("UPDATE pool_slots SET state = 'active', current_lease_id = ?, updated_at = ? WHERE id = ? AND state = 'reserved' AND fencing_generation = ?")
              .run(primaryLeaseId, now, slotId, fencingToken);
            return Number(upd.changes) === 1;
          });
          if (!activated) {
            await this.rollbackAcquiredHandles(handles, slotId, fencingToken);
            continue;
          }

          const finalRow = this.getSlotRowOrThrow(slotId);
          const finalSlot = rowToPoolSlot(finalRow);
          const wsId = `ws_pool_${slotId}_${fencingToken}`;

          const wsRepos: PoolWorkspaceRepoEntry[] = baseline.data.repos.map((br) => {
            const rAbs = path.resolve(canonicalPath, br.relPath === '.' ? '' : br.relPath);
            return {
              id: br.repoId,
              repoId: br.repoId,
              relPath: br.relPath === '.' ? path.basename(canonicalPath) : br.relPath,
              originalRoot: rAbs,
              isolatedDir: rAbs,
              mode: 'pool',
              baseSha: br.headSha,
              branchName: br.branchName ?? null,
              baselineTreeHash: br.treeHash,
              currentTreeHash: br.treeHash,
              hasChanges: false,
            };
          });

          const topology = wsRepos.length > 1 ? 'multi-git' : 'single-git';
          const workspaceSet = new PoolSlotWorkspaceSet({
            workspaceSetId: wsId,
            slotId,
            leaseId: primaryLeaseId,
            fencingToken,
            taskId: input.taskId,
            runnerId,
            projectKey: input.projectKey,
            canonicalPath,
            topology,
            baseline: baseline.data,
            repos: wsRepos,
            createdAt: now,
            db: this.db,
          });

          inTransaction(this.db, () => {
            this.db
              .prepare(
                `INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at)
                 VALUES (?, ?, ?, 'running', 'A2', '{}', '{}', ?, ?)`,
              )
              .run(input.taskId, `Pool task ${input.taskId}`, 'Pool slot task', now, now);
            this.db
              .prepare(
                `INSERT INTO workspace_sets (id, task_id, runner_id, root_dir, topology, isolation_policy, project_key, state, baseline_json, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, 'directory-pool', ?, 'active', '{}', ?, ?)
                 ON CONFLICT(id) DO NOTHING`,
              )
              .run(wsId, input.taskId, runnerId, canonicalPath, topology, input.projectKey, now, now);
            for (const r of wsRepos) {
              this.db
                .prepare(
                  `INSERT INTO workspace_set_repos
                     (id, workspace_set_id, repo_id, rel_path, original_root, isolated_dir, mode, base_sha, branch_name, baseline_tree_hash, current_tree_hash, has_changes, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, 'pool', ?, ?, ?, ?, 0, ?, ?)
                   ON CONFLICT(workspace_set_id, repo_id) DO NOTHING`,
                )
                .run(`wsr_${sha256Hex(`${wsId}:${r.repoId}`).slice(0, 16)}`, wsId, r.repoId, r.relPath, r.originalRoot, r.isolatedDir, r.baseSha, r.branchName, r.baselineTreeHash, r.currentTreeHash, now, now);
            }
          });

          return {
            ok: true as const,
            slotId,
            poolSlot: finalSlot,
            slot: finalSlot,
            leaseId: primaryLeaseId,
            leaseIds,
            taskId: input.taskId,
            runnerId,
            projectKey: input.projectKey,
            ownership: finalSlot.ownership,
            canonicalPath,
            cwd: canonicalPath,
            workspaceRoot: canonicalPath,
            fencingToken,
            leaseFencingToken: handles[0]!.fencingToken,
            cleanupPolicy,
            env: { ...workspaceSet.env },
            workspaceSet,
            workspaceSetId: wsId,
            assertValid: () => {
              this.assertLeaseValid(primaryLeaseId);
            },
            release: async (opts?: { fencingToken?: number; cleanupPolicy?: PoolCleanupPolicy }): Promise<ReleaseSlotResult> => {
              return this.releaseSlot(primaryLeaseId, opts);
            },
          };
        } catch (err) {
          await rollbackReservation(true, (err as { reasonCode?: string })?.reasonCode ?? 'acquire_prepare_failed');
          const held = [...GLOBAL_LEASE_HANDLES.values()].filter((h) => (h as unknown as { __slotResKey?: string }).__slotResKey === reservationLeaseKey);
          if (held.length > 0) {
            try { await this.leaseCoordinator.releaseMany(held); } catch {}
            for (const h of held) GLOBAL_LEASE_HANDLES.delete(h.id);
          }
          this.db
            .prepare('UPDATE resource_leases SET state = ?, released_at = ?, heartbeat_at = ? WHERE pool_slot_id = ? AND released_at IS NULL')
            .run('released', this.nowFn(), this.nowFn(), slotId);
          throw err;
        }
      }

      if (Date.now() >= deadline) break;
      await new Promise((r) => setTimeout(r, Math.min(pollMs, Math.max(1, deadline - Date.now()))));
    }

    // Pool exhausted / busy summary (never fall back to grabbing borrowed user directories!)
    const summaries = this.db
      .prepare(
        `SELECT s.id, s.display_name, s.canonical_path, s.ownership, s.state, s.enabled, s.current_lease_id
         FROM pool_slots s JOIN directory_pools p ON p.id = s.pool_id
         WHERE p.project_key = ? ORDER BY s.id ASC`,
      )
      .all(input.projectKey) as Array<Record<string, unknown>>;
    throwPoolReason(
      POOL_REASON_CODES.POOL_EXHAUSTED,
      `no available pool slot for project '${input.projectKey}' within maxWaitMs=${maxWaitMs}`,
      { projectKey: input.projectKey, runnerId, selector, slotSummaries: summaries },
    );
  }

  private async rollbackAcquiredHandles(handles: LeaseHandle[], slotId: string, fencingToken: number): Promise<void> {
    try { await this.leaseCoordinator.releaseMany(handles); } catch {}
    for (const h of handles) GLOBAL_LEASE_HANDLES.delete(h.id);
    this.db
      .prepare("UPDATE resource_leases SET state = 'released', released_at = ?, heartbeat_at = ? WHERE pool_slot_id = ? AND released_at IS NULL")
      .run(this.nowFn(), this.nowFn(), slotId);
    this.db
      .prepare("UPDATE pool_slots SET state = 'available', enabled = 1, current_lease_id = NULL, updated_at = ? WHERE id = ? AND state = 'reserved' AND fencing_generation = ?")
      .run(this.nowFn(), slotId, fencingToken);
  }

  assertLeaseValid(leaseId: string): void {
    const slotRow = this.db.prepare('SELECT * FROM pool_slots WHERE current_lease_id = ?').get(leaseId) as unknown as RawSlotRow | undefined;
    if (!slotRow || slotRow.state !== 'active') {
      throw new PoolBrokerError('STALE_GENERATION', 'slot_not_active_for_lease', `slot lease ${leaseId} is not active`);
    }
    const lr = this.db.prepare('SELECT state, released_at FROM resource_leases WHERE id = ?').get(leaseId) as { state: string; released_at: number | null } | undefined;
    if (lr && lr.released_at !== null) {
      throw new PoolBrokerError('STALE_GENERATION', 'lease_released', `lease ${leaseId} already released`);
    }
  }

  private async stopLeaseOwnedProcesses(slot: RawSlotRow, leaseIds: string[]): Promise<{ stoppedPids: number[]; skippedPids: number[] }> {
    const stoppedPids: number[] = [];
    const skippedPids: number[] = [];
    const candidates = new Map<number, { pid: number; pgid: number; token: string }>();

    // From lease meta_json processes records
    for (const lid of leaseIds) {
      const r = this.db.prepare('SELECT meta_json FROM resource_leases WHERE id = ?').get(lid) as { meta_json: string } | undefined;
      const meta = parseJsonSafe<Record<string, unknown>>(r?.meta_json, {});
      const procs = Array.isArray(meta.processes) ? meta.processes : (Array.isArray(meta.pids) ? (meta.pids as number[]).map((p) => ({ pid: p })) : []);
      for (const pr of procs) {
        if (!pr || typeof pr !== 'object') continue;
        const rec = pr as Record<string, unknown>;
        const pid = Number(rec.pid);
        if (!Number.isInteger(pid) || pid <= 0) continue;
        const pgid = Number(rec.pgid ?? pid);
        const token = String(rec.processStartToken ?? rec.process_start_token ?? '');
        candidates.set(pid, { pid, pgid, token });
      }
    }

    // From managed_processes belonging to this task AND cwd inside slot (never unrelated dirs/processes)
    const ownerTaskRows = this.db
      .prepare("SELECT id, pid, pgid, process_start_token, cwd, status, owner_task_id FROM managed_processes WHERE status NOT IN ('exited','terminated','killed')")
      .all() as Array<{ id: string; pid: number; pgid: number; process_start_token: string; cwd: string; status: string; owner_task_id: string | null }>;
    const leaseMetaTaskIds = new Set<string>();
    for (const lid of leaseIds) {
      const r = this.db.prepare('SELECT owner_task_id FROM resource_leases WHERE id = ?').get(lid) as { owner_task_id: string | null } | undefined;
      if (r?.owner_task_id) leaseMetaTaskIds.add(r.owner_task_id);
    }
    for (const mp of ownerTaskRows) {
      let inSlot = false;
      try { inSlot = isSameOrDescendant(fs.realpathSync.native(mp.cwd), slot.canonical_path); } catch { inSlot = false; }
      if (!inSlot) continue;
      if (leaseMetaTaskIds.size > 0 && (!mp.owner_task_id || !leaseMetaTaskIds.has(mp.owner_task_id))) continue;
      candidates.set(mp.pid, { pid: mp.pid, pgid: mp.pgid, token: mp.process_start_token });
    }

    for (const c of candidates.values()) {
      if (!isPidAlive(c.pid)) {
        this.db.prepare("UPDATE managed_processes SET status = 'terminated', ended_at = ? WHERE pid = ? AND ended_at IS NULL").run(this.nowFn(), c.pid);
        continue;
      }
      const currentToken = readProcessStartToken(c.pid);
      if (c.token && currentToken && c.token !== currentToken) {
        // PID was reused by an unrelated process -> NEVER kill
        skippedPids.push(c.pid);
        continue;
      }
      try { process.kill(-c.pgid, 'SIGTERM'); } catch { try { process.kill(c.pid, 'SIGTERM'); } catch {} }
      const deadline = Date.now() + 1_500;
      while (Date.now() < deadline && isPidAlive(c.pid)) {
        await new Promise((r) => setTimeout(r, 30));
      }
      if (isPidAlive(c.pid)) {
        const tok2 = readProcessStartToken(c.pid);
        if (!c.token || tok2 === c.token) {
          try { process.kill(-c.pgid, 'SIGKILL'); } catch { try { process.kill(c.pid, 'SIGKILL'); } catch {} }
        }
      }
      this.db.prepare("UPDATE managed_processes SET status = 'terminated', ended_at = ? WHERE pid = ? AND ended_at IS NULL").run(this.nowFn(), c.pid);
      stoppedPids.push(c.pid);
    }
    return { stoppedPids, skippedPids };
  }

  private persistBackupInTx(slotId: string, leaseId: string, taskId: string, manifest: BackupManifest, kind: BackupManifest['backupKind'], tier: 'rolling' | 'pinned'): string {
    const backupId = `pbak_${crypto.randomUUID()}`;
    const now = this.nowFn();
    const taskExists = this.db.prepare('SELECT 1 AS ok FROM tasks WHERE id = ?').get(taskId);
    const keepUntil = tier === 'pinned' ? null : now + (this.opts.rollingTtlMs ?? ROLLING_TTL_DEFAULT_MS);
    const shas = new Set<string>([...manifest.bundleSha256s, ...manifest.diffSha256s]);
    for (const r of manifest.repos) {
      for (const u of r.untracked) if (u.archived && u.sha256) shas.add(u.sha256);
    }
    inTransaction(this.db, () => {
      this.db
        .prepare(
          `INSERT INTO pool_backups (id, pool_slot_id, task_id, lease_id, backup_kind, tier, manifest_json, keep_until, cleaned_at, created_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, ?)`,
        )
        .run(backupId, slotId, taskExists ? taskId : null, leaseId, kind, tier, JSON.stringify(manifest), keepUntil, now);
      if (shas.size > 0) {
        linkArtifactsInTx(this.db, [...shas], 'pool_backup', backupId);
      }
    });
    return backupId;
  }

  private async runBackupRestoreHealth(input: {
    slotRow: RawSlotRow;
    leaseIds: string[];
    leaseId: string;
    taskId: string;
    cleanupPolicy: PoolCleanupPolicy;
    tier?: 'rolling' | 'pinned';
    initialBackupKind?: BackupManifest['backupKind'];
  }): Promise<{ ok: boolean; reasonCode?: string; detail?: string; backupId?: string; health: Record<string, unknown> }> {
    const { slotRow, leaseIds, leaseId, taskId, cleanupPolicy } = input;
    const slotDir = slotRow.canonical_path;

    try {
      // Stop lease-owned processes first (never touches other PIDs or mismatched start tokens).
      await this.stopLeaseOwnedProcesses(slotRow, leaseIds);
    } catch {
      // Process stop failures will be caught by process health gate below
    }

    const baselineParsed = PoolSlotBaselineSchema.safeParse(parseJsonSafe(slotRow.baseline_json, null));
    if (!baselineParsed.success) {
      return { ok: false, reasonCode: 'baseline_missing', detail: 'slot baseline_json missing/invalid', health: { ok: false } };
    }
    const baseline = baselineParsed.data;
    const cacheHint = parseJsonSafe<{ baselineUntracked?: Record<string, string[]> }>(slotRow.cache_hint_json, {});
    const baselineUntracked = cacheHint.baselineUntracked ?? {};

    // pending auto_stash guard -> backup现场 then quarantine, never restore over it
    if (hasPendingFtcAutoStash(slotDir)) {
      let backupId: string | undefined;
      try {
        const m = await backupSlotState(slotDir, taskId, this.cas, {
          now: this.nowFn,
          ...(this.opts.maxUntrackedFileBytes !== undefined ? { maxUntrackedFileBytes: this.opts.maxUntrackedFileBytes } : {}),
          baselineUntracked,
          backupKind: 'quarantine',
        });
        backupId = this.persistBackupInTx(slotRow.id, leaseId, taskId, m, 'quarantine', input.tier ?? 'rolling');
      } catch {}
      return { ok: false, reasonCode: POOL_REASON_CODES.PENDING_AUTO_STASH, detail: 'pending .ftc/auto_stash records present', ...(backupId !== undefined ? { backupId } : {}), health: { ok: false, reasonCode: POOL_REASON_CODES.PENDING_AUTO_STASH, ...(backupId !== undefined ? { backupId } : {}) } };
    }

    let manifest: BackupManifest | undefined;
    let backupId: string | undefined;
    try {
      manifest = await backupSlotState(slotDir, taskId, this.cas, {
        now: this.nowFn,
        ...(this.opts.maxUntrackedFileBytes !== undefined ? { maxUntrackedFileBytes: this.opts.maxUntrackedFileBytes } : {}),
        baselineUntracked,
        backupKind: input.initialBackupKind ?? 'release',
      });
      backupId = this.persistBackupInTx(slotRow.id, leaseId, taskId, manifest, input.initialBackupKind ?? 'release', input.tier ?? 'rolling');
    } catch (err) {
      return { ok: false, reasonCode: (err as { reasonCode?: string })?.reasonCode ?? 'backup_failed', detail: err instanceof Error ? err.message : String(err), health: { ok: false, reasonCode: 'backup_failed' } };
    }

    if (this.opts.hooks?.afterBackupBeforeRestore) {
      await this.opts.hooks.afterBackupBeforeRestore();
    }

    if (cleanupPolicy !== 'retain') {
      try {
        if (this.opts.hooks?.beforeRestore) await this.opts.hooks.beforeRestore();
        const restoreRes = await restoreSlotToBaseline(slotDir, baseline, manifest, {
          cleanupPolicy,
          taskId,
          baselineUntracked,
          returnQuarantineResult: true,
        });
        if (!restoreRes.ok) {
          const detailText = restoreRes.detail ?? String(restoreRes.reasonCode ?? 'restore_quarantine');
          return {
            ok: false,
            reasonCode: restoreRes.reasonCode ?? POOL_REASON_CODES.UNARCHIVED_UNTRACKED,
            detail: detailText,
            backupId,
            health: { ok: false, reasonCode: restoreRes.reasonCode ?? 'restore_quarantine', backupId, detail: detailText },
          };
        }
      } catch (err) {
        const reason = (err as { reasonCode?: string })?.reasonCode ?? 'restore_exception';
        return {
          ok: false,
          reasonCode: reason,
          detail: err instanceof Error ? err.message : String(err),
          backupId,
          health: { ok: false, reasonCode: reason, backupId, detail: err instanceof Error ? err.message : String(err) },
        };
      }
    }

    // Health gate: treeHash == baseline per repo, HEAD == baseline headSha, no external processes, build lock free, disk space
    const failures: string[] = [];
    const repoChecks: Array<Record<string, unknown>> = [];
    if (cleanupPolicy !== 'retain') {
      for (const br of baseline.repos) {
        const rDir = path.join(slotDir, br.relPath === '.' ? '' : br.relPath);
        let actualTree = '';
        let actualHead = '';
        try {
          actualTree = await computeTreeHash(rDir);
          actualHead = runGitText(rDir, ['rev-parse', '--verify', 'HEAD'], { allowNonZero: true });
        } catch {
          failures.push(`tree_compute_error:${br.relPath}`);
        }
        const treeOk = actualTree === br.treeHash;
        const headOk = br.headSha === 'unborn' || actualHead === br.headSha;
        if (!treeOk) failures.push(`tree_mismatch:${br.relPath}`);
        if (!headOk) failures.push(`head_mismatch:${br.relPath}`);
        repoChecks.push({ repoId: br.repoId, relPath: br.relPath, expectedTree: br.treeHash, actualTree, treeOk, expectedHead: br.headSha, actualHead, headOk });
      }
    }

    const extOcc = await this.probeExternalOccupancy({ id: slotRow.id, canonical_path: slotDir }, taskId, leaseId);
    if (extOcc.occupied) failures.push('external_process_occupied');

    const buildLockFree = this.opts.buildLockProbe
      ? Boolean(await this.opts.buildLockProbe(slotDir))
      : await probeFtcBuildLockAvailable(slotDir);
    if (!buildLockFree) failures.push('build_lock_busy');

    const disk = checkDiskSpaceBytes(slotDir, this.opts.minFreeDiskBytes ?? 0);
    if (!disk.ok) failures.push('disk_space_low');

    const health = {
      ok: failures.length === 0,
      checkedAt: this.nowFn(),
      cleanupPolicy,
      failures,
      repoChecks,
      externalProcess: extOcc,
      buildLockFree,
      disk,
      backupId,
      bundleSha256s: manifest.bundleSha256s,
      skippedUnarchivedRepos: manifest.repos.filter((r) => r.skippedUnarchived.length > 0).map((r) => ({ relPath: r.relPath, skipped: r.skippedUnarchived })),
      retained: cleanupPolicy === 'retain',
    };

    if (cleanupPolicy === 'retain') {
      return { ok: true, backupId, health, detail: 'retained without restore; slot disabled' };
    }
    return health.ok
      ? { ok: true, backupId, health }
      : { ok: false, reasonCode: POOL_REASON_CODES.CLEANUP_HEALTH_CHECK_FAILED, detail: failures.join(', '), backupId, health };
  }

  async releaseSlot(leaseIdOrOpts: string | ({ leaseId: string } & ReleaseSlotOptions), maybeOpts?: ReleaseSlotOptions): Promise<ReleaseSlotResult> {
    const leaseId = typeof leaseIdOrOpts === 'string' ? leaseIdOrOpts : leaseIdOrOpts.leaseId;
    const opts: ReleaseSlotOptions = typeof leaseIdOrOpts === 'string' ? (maybeOpts ?? {}) : leaseIdOrOpts;

    const existingInFlight = this.inFlightReleases.get(leaseId);
    if (existingInFlight) return existingInFlight;

    const run = this.executeRelease(leaseId, opts);
    this.inFlightReleases.set(leaseId, run);
    try {
      return await run;
    } finally {
      this.inFlightReleases.delete(leaseId);
    }
  }

  private async executeRelease(leaseId: string, opts: ReleaseSlotOptions): Promise<ReleaseSlotResult> {
    // Locate slot via current_lease_id or lease group / resource_leases rows
    let slotRow = this.db.prepare('SELECT * FROM pool_slots WHERE current_lease_id = ?').get(leaseId) as unknown as RawSlotRow | undefined;
    if (!slotRow) {
      const lr = this.db.prepare('SELECT pool_slot_id FROM resource_leases WHERE id = ?').get(leaseId) as { pool_slot_id: string | null } | undefined;
      if (lr?.pool_slot_id) slotRow = this.db.prepare('SELECT * FROM pool_slots WHERE id = ?').get(lr.pool_slot_id) as unknown as RawSlotRow | undefined;
    }
    if (!slotRow) throw new PoolBrokerError('NOT_FOUND', 'pool_lease_not_found', `no pool slot found for lease ${leaseId}`);

    // Phase 1: atomic transition active/reserved -> releasing, verify fencing token, keep lease rows unreleased & host locks held.
    inTransaction(this.db, () => {
      const fresh = this.db.prepare('SELECT * FROM pool_slots WHERE id = ?').get(slotRow!.id) as unknown as RawSlotRow | undefined;
      if (!fresh) throw new PoolBrokerError('NOT_FOUND', 'slot_not_found', 'slot row disappeared');
      if (opts.fencingToken !== undefined && Number(opts.fencingToken) !== Number(fresh.fencing_generation)) {
        throw new PoolBrokerError('STALE_GENERATION', POOL_REASON_CODES.FENCING_TOKEN_MISMATCH, `stale fencingToken ${opts.fencingToken} != current ${fresh.fencing_generation}`, { slotId: fresh.id });
      }
      if (fresh.state !== 'active' && fresh.state !== 'reserved' && fresh.state !== 'releasing') {
        throw new PoolBrokerError('STALE_GENERATION', 'slot_not_releasable_state', `slot ${fresh.id} state ${fresh.state} cannot be released`);
      }
      if (fresh.current_lease_id !== null && fresh.current_lease_id !== leaseId) {
        // Check lease group membership
        const groupRows = this.db.prepare('SELECT id FROM resource_leases WHERE pool_slot_id = ? AND released_at IS NULL').all(fresh.id) as Array<{ id: string }>;
        if (!groupRows.some((g) => g.id === leaseId)) {
          throw new PoolBrokerError('STALE_GENERATION', 'lease_mismatch', `lease ${leaseId} is not the current lease of slot ${fresh.id}`);
        }
      }
      this.db.prepare("UPDATE pool_slots SET state = 'releasing', updated_at = ? WHERE id = ?").run(this.nowFn(), fresh.id);
      this.db.prepare("UPDATE resource_leases SET state = 'releasing', heartbeat_at = ? WHERE pool_slot_id = ? AND released_at IS NULL").run(this.nowFn(), fresh.id);
    });

    const freshAfterMark = this.getSlotRowOrThrow(slotRow.id);
    const leaseRows = this.db
      .prepare('SELECT id, owner_task_id, meta_json FROM resource_leases WHERE pool_slot_id = ? AND released_at IS NULL')
      .all(slotRow.id) as Array<{ id: string; owner_task_id: string | null; meta_json: string }>;
    const leaseIds = leaseRows.map((r) => r.id);
    const primaryLeaseId = freshAfterMark.current_lease_id ?? leaseId;
    const leaseMeta = leaseIds.length > 0
      ? parseJsonSafe<Record<string, unknown>>(
          (this.db.prepare('SELECT meta_json FROM resource_leases WHERE id = ?').get(primaryLeaseId) as { meta_json: string } | undefined)?.meta_json,
          {},
        )
      : {};
    const taskId = (leaseRows.find((r) => r.id === primaryLeaseId)?.owner_task_id ?? leaseRows[0]?.owner_task_id ?? 'pool-task');
    const cleanupPolicy: PoolCleanupPolicy = opts.cleanupPolicy ?? (typeof leaseMeta.cleanupPolicy === 'string' ? PoolCleanupPolicySchema.parse(leaseMeta.cleanupPolicy) : 'bundle-and-restore');
    const groupHandles = leaseIds.map((id) => GLOBAL_LEASE_HANDLES.get(id)).filter((h): h is LeaseHandle => Boolean(h));

    if (this.opts.hooks?.afterMarkedReleasing) {
      await this.opts.hooks.afterMarkedReleasing();
    }

    const evalRes = await this.runBackupRestoreHealth({
      slotRow: freshAfterMark,
      leaseIds,
      leaseId: primaryLeaseId,
      taskId,
      cleanupPolicy,
    });

    // Phase 4: single atomic finalize transaction
    const drain = freshAfterMark.drain_after_release === 1;
    let finalState: PoolSlotState;
    if (evalRes.ok) {
      if (cleanupPolicy === 'retain') finalState = 'disabled';
      else finalState = drain ? 'disabled' : 'available';
    } else {
      finalState = 'quarantined';
    }

    const wsId = typeof leaseMeta.workspaceSetId === 'string' ? leaseMeta.workspaceSetId : undefined;
    const finalized = inTransaction(this.db, () => {
      const now = this.nowFn();
      if (finalState === 'available') {
        this.db
          .prepare("UPDATE pool_slots SET state = 'available', enabled = 1, drain_after_release = 0, current_lease_id = NULL, last_health_json = ?, updated_at = ? WHERE id = ?")
          .run(JSON.stringify(evalRes.health), now, freshAfterMark.id);
      } else if (finalState === 'disabled') {
        this.db
          .prepare("UPDATE pool_slots SET state = 'disabled', enabled = 0, drain_after_release = 0, current_lease_id = NULL, last_health_json = ?, updated_at = ? WHERE id = ?")
          .run(JSON.stringify(evalRes.health), now, freshAfterMark.id);
      } else {
        this.db
          .prepare("UPDATE pool_slots SET state = 'quarantined', enabled = 0, current_lease_id = NULL, last_health_json = ?, updated_at = ? WHERE id = ?")
          .run(JSON.stringify({ ...evalRes.health, reasonCode: evalRes.reasonCode }), now, freshAfterMark.id);
        if (evalRes.backupId) {
          this.db.prepare("UPDATE pool_backups SET backup_kind = 'quarantine' WHERE id = ?").run(evalRes.backupId);
        }
      }
      this.db
        .prepare("UPDATE resource_leases SET state = 'released', released_at = ?, heartbeat_at = ? WHERE pool_slot_id = ? AND released_at IS NULL")
        .run(now, now, freshAfterMark.id);
      if (wsId) {
        this.db.prepare("UPDATE workspace_sets SET state = ?, released_at = ?, updated_at = ? WHERE id = ?").run(finalState === 'available' ? 'released' : 'closed', now, now, wsId);
      }
      return this.getSlotRowOrThrow(freshAfterMark.id);
    });

    // Post-commit host lock release via LeaseCoordinator
    if (groupHandles.length > 0) {
      try { await this.leaseCoordinator.releaseMany(groupHandles); } catch {}
      for (const h of groupHandles) GLOBAL_LEASE_HANDLES.delete(h.id);
    }

    const finalSlot = rowToPoolSlot(finalized);
    return {
      ok: evalRes.ok,
      released: true,
      slotId: finalSlot.id,
      leaseId: primaryLeaseId,
      state: finalSlot.state,
      quarantined: finalSlot.state === 'quarantined',
      cleanupPolicy,
      ...(evalRes.reasonCode !== undefined ? { reasonCode: evalRes.reasonCode } : {}),
      ...(evalRes.detail !== undefined ? { detail: evalRes.detail } : {}),
      ...(evalRes.backupId !== undefined ? { backupId: evalRes.backupId } : {}),
      health: evalRes.health,
      slot: finalSlot,
    };
  }

  async reconcileOnStartup(runnerId?: string, opts: { onlyDeadHolders?: boolean } = {}): Promise<{ items: ReconcileOnStartupItem[]; availableCount: number; quarantinedCount: number }> {
    const rows = (runnerId !== undefined
      ? this.db.prepare("SELECT * FROM pool_slots WHERE runner_id = ? AND state IN ('reserved','active','releasing') ORDER BY id ASC").all(runnerId)
      : this.db.prepare("SELECT * FROM pool_slots WHERE state IN ('reserved','active','releasing') ORDER BY id ASC").all()) as unknown as RawSlotRow[];

    const items: ReconcileOnStartupItem[] = [];
    for (const row of rows) {
      if (opts.onlyDeadHolders) {
        const lr = this.db.prepare('SELECT meta_json FROM resource_leases WHERE pool_slot_id = ? AND released_at IS NULL LIMIT 1').get(row.id) as { meta_json: string } | undefined;
        const pid = Number(parseJsonSafe<Record<string, unknown>>(lr?.meta_json, {}).pid ?? 0);
        if (pid > 0 && pid !== process.pid && isPidAlive(pid)) continue;
      }

      inTransaction(this.db, () => {
        this.db.prepare("UPDATE pool_slots SET state = 'releasing', updated_at = ? WHERE id = ?").run(this.nowFn(), row.id);
        this.db.prepare("UPDATE resource_leases SET state = 'releasing', heartbeat_at = ? WHERE pool_slot_id = ? AND released_at IS NULL").run(this.nowFn(), row.id);
      });

      const leaseRows = this.db
        .prepare('SELECT id, owner_task_id, meta_json FROM resource_leases WHERE pool_slot_id = ? AND released_at IS NULL')
        .all(row.id) as Array<{ id: string; owner_task_id: string | null; meta_json: string }>;
      const leaseIds = leaseRows.map((l) => l.id);
      const primaryLeaseId = row.current_lease_id && leaseIds.includes(row.current_lease_id) ? row.current_lease_id : (leaseIds[0] ?? `recovered_${row.id}`);
      const meta = parseJsonSafe<Record<string, unknown>>(leaseRows.find((l) => l.id === primaryLeaseId)?.meta_json, {});
      const taskId = leaseRows.find((l) => l.id === primaryLeaseId)?.owner_task_id ?? 'startup-reconcile';
      const cleanupPolicy: PoolCleanupPolicy = typeof meta.cleanupPolicy === 'string' ? PoolCleanupPolicySchema.parse(meta.cleanupPolicy) : 'bundle-and-restore';

      // Never directly put back to available: run full idempotent backup + restore + health gate.
      const evalRes = await this.runBackupRestoreHealth({
        slotRow: { ...row, state: 'releasing' },
        leaseIds,
        leaseId: primaryLeaseId,
        taskId,
        cleanupPolicy: cleanupPolicy === 'retain' ? 'bundle-and-restore' : cleanupPolicy,
        initialBackupKind: 'quarantine',
      });
      const drain = row.drain_after_release === 1;
      const toState: PoolSlotState = evalRes.ok ? (drain ? 'disabled' : 'available') : 'quarantined';
      const wsId = typeof meta.workspaceSetId === 'string' ? meta.workspaceSetId : undefined;

      inTransaction(this.db, () => {
        const now = this.nowFn();
        if (toState === 'available') {
          this.db
            .prepare("UPDATE pool_slots SET state = 'available', enabled = 1, drain_after_release = 0, current_lease_id = NULL, last_health_json = ?, updated_at = ? WHERE id = ?")
            .run(JSON.stringify(evalRes.health), now, row.id);
        } else if (toState === 'disabled') {
          this.db
            .prepare("UPDATE pool_slots SET state = 'disabled', enabled = 0, drain_after_release = 0, current_lease_id = NULL, last_health_json = ?, updated_at = ? WHERE id = ?")
            .run(JSON.stringify(evalRes.health), now, row.id);
        } else {
          this.db
            .prepare("UPDATE pool_slots SET state = 'quarantined', enabled = 0, current_lease_id = NULL, last_health_json = ?, updated_at = ? WHERE id = ?")
            .run(JSON.stringify({ ...evalRes.health, reasonCode: evalRes.reasonCode ?? 'reconcile_failed' }), now, row.id);
          if (evalRes.backupId) this.db.prepare("UPDATE pool_backups SET backup_kind = 'quarantine' WHERE id = ?").run(evalRes.backupId);
        }
        this.db
          .prepare("UPDATE resource_leases SET state = 'released', released_at = ?, heartbeat_at = ? WHERE pool_slot_id = ? AND released_at IS NULL")
          .run(now, now, row.id);
        if (wsId) {
          this.db.prepare("UPDATE workspace_sets SET state = 'reconciled_closed', released_at = ?, updated_at = ? WHERE id = ?").run(now, now, wsId);
        }
      });

      const groupHandles = leaseIds.map((id) => GLOBAL_LEASE_HANDLES.get(id)).filter((h): h is LeaseHandle => Boolean(h));
      if (groupHandles.length > 0) {
        try { await this.leaseCoordinator.releaseMany(groupHandles); } catch {}
        for (const h of groupHandles) GLOBAL_LEASE_HANDLES.delete(h.id);
      }

      items.push({
        slotId: row.id,
        fromState: row.state,
        toState,
        ...(evalRes.backupId !== undefined ? { backupId: evalRes.backupId } : {}),
        ...(evalRes.reasonCode !== undefined ? { reasonCode: evalRes.reasonCode } : {}),
      });
    }

    return {
      items,
      availableCount: items.filter((i) => i.toState === 'available').length,
      quarantinedCount: items.filter((i) => i.toState === 'quarantined').length,
    };
  }

  enforcePoolBackupRetention(opts: Omit<RetentionOptions, 'db'> = {}): RetentionReport {
    return enforcePoolBackupRetention({ ...opts, db: this.db });
  }

  listSlotBackups(slotId: string): PoolBackupInspectItem[] {
    return listPoolBackupsForInspect(this.db, slotId);
  }

  inspectPool(opts: { slotId?: string; poolId?: string } = {}): { slots: PoolSlot[]; backups: PoolBackupInspectItem[] } {
    const slots = this.listSlots(opts.poolId !== undefined ? { poolId: opts.poolId } : {}).filter((s) => (opts.slotId ? s.id === opts.slotId : true));
    const backups = opts.slotId
      ? listPoolBackupsForInspect(this.db, opts.slotId)
      : slots.flatMap((s) => listPoolBackupsForInspect(this.db, s.id));
    return { slots, backups };
  }
}
