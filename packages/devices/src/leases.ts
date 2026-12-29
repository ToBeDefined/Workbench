import { DeviceLeaseSchema, DeviceRequirementSchema, DeviceTargetStateSchema } from '@wb/contracts/devices';
import type { DeviceLease, DeviceRequirement, DeviceTargetState, DevicePlatform, DeviceKind } from '@wb/contracts/devices';
import type { DatabaseSync } from 'node:sqlite';
import { FairTicketQueue, matchesRequirementWithOs } from './scheduler.js';
import { DeviceTargetSchema } from '@wb/contracts/devices';

export interface LeaseOwner {
  runnerId?: string;
  taskId?: string;
  runId?: string;
  workUnitId?: string;
  attemptId?: string;
  ownerKey?: string;
  ownerPid?: number;
  [key: string]: unknown;
}

export interface AcquireDeviceOptions {
  requirement: DeviceRequirement | Record<string, unknown>;
  owner?: LeaseOwner | string;
  ttlMs?: number;
  priority?: number;
  waitTimeoutMs?: number;
  noWait?: boolean;
}

export interface ReleaseDeviceOptions {
  finalState?: string;
  fencingToken?: number;
  reason?: string;
}

export interface DeviceBrokerOptions {
  now?: () => number;
  defaultTtlMs?: number;
  defaultWaitTimeoutMs?: number;
  defaultCleanupPolicy?: string;
  brokerId?: string;
}

export class DeviceLeaseError extends Error {
  readonly code: string;
  readonly reasonCode: string;
  readonly domainCode?: string;
  constructor(code: string, message: string, domainCode?: string) {
    super(message);
    this.name = 'DeviceLeaseError';
    this.code = code;
    this.reasonCode = code;
    if (domainCode !== undefined) this.domainCode = domainCode;
  }
}

export class DeviceBusyError extends DeviceLeaseError {
  readonly ticketId?: string;
  constructor(message: string, ticketId?: string) {
    super('DEVICE_BUSY', message);
    this.name = 'DeviceBusyError';
    if (ticketId !== undefined) this.ticketId = ticketId;
  }
}

type DbLike = Pick<DatabaseSync, 'prepare' | 'exec'>;

interface DeviceRow {
  id: string;
  platform: string;
  kind: string;
  native_id: string;
  name: string;
  model_identifier?: string;
  os_version: string;
  pool_id: string;
  owned_by_workbench: number;
  capabilities_json: string;
  labels_json: string;
  state: string;
}

interface LeaseRow {
  lease_id: string;
  device_id: string;
  native_id: string;
  fencing_token: number;
  state: string;
  owned_by_workbench_snapshot: number;
  cleanup_policy: string;
  runner_id: string | null;
  task_id: string | null;
  run_id: string | null;
  work_unit_id: string | null;
  attempt_id: string | null;
  owner_pid: number | null;
  process_start_token: string | null;
  metadata_json: string;
  acquired_at: number;
  heartbeat_at: number;
  expires_at: number;
  released_at: number | null;
}

export class DeviceBroker {
  private readonly db: DbLike;
  private readonly opts: Required<Omit<DeviceBrokerOptions, 'brokerId'>> & { brokerId: string };
  private readonly queue: FairTicketQueue<unknown, DeviceLease>;
  private leaseCounter = 0;
  private readonly localTtlByLease = new Map<string, number>();
  private reconcilerHook: (() => Promise<unknown>) | null = null;

  constructor(db: DatabaseSync | DbLike, opts: DeviceBrokerOptions = {}) {
    this.db = db;
    this.opts = {
      now: opts.now ?? Date.now,
      defaultTtlMs: opts.defaultTtlMs ?? 90_000,
      defaultWaitTimeoutMs: opts.defaultWaitTimeoutMs ?? 2_000,
      defaultCleanupPolicy: opts.defaultCleanupPolicy ?? 'L1',
      brokerId: opts.brokerId ?? `broker-${process.pid}`,
    };
    this.queue = new FairTicketQueue<unknown, DeviceLease>();
  }

  setReconcilerHook(fn: (() => Promise<unknown>) | null): void {
    this.reconcilerHook = fn;
  }

  async reconcile(): Promise<unknown> {
    return this.reconcilerHook ? this.reconcilerHook() : { checked: 0 };
  }

  private rowToLease(row: LeaseRow): DeviceLease {
    const dev = this.db.prepare('SELECT platform, kind, native_id FROM devices WHERE id = ?').get(row.device_id) as { platform: string; kind: string; native_id: string } | undefined;
    const platform = (dev?.platform ?? 'ios') as DevicePlatform;
    const kind = (dev?.kind ?? 'simulator') as DeviceKind;
    const obj: Record<string, unknown> = {
      leaseId: row.lease_id,
      deviceId: row.device_id,
      nativeId: row.native_id || dev?.native_id || '',
      platform,
      kind,
      ownedByWorkbench: Number(row.owned_by_workbench_snapshot) === 1,
      fencingToken: Number(row.fencing_token),
      status: row.state === 'releasing' ? 'releasing' : row.state === 'released' ? 'released' : row.state === 'expired' ? 'expired' : 'active',
      cleanupPolicy: row.cleanup_policy || 'L1',
      expiresAt: row.expires_at,
      acquiredAt: row.acquired_at,
      heartbeatAt: row.heartbeat_at,
    };
    if (row.runner_id !== null) obj.runnerId = row.runner_id;
    if (row.task_id !== null) obj.taskId = row.task_id;
    if (row.run_id !== null) obj.runId = row.run_id;
    if (row.work_unit_id !== null) obj.workUnitId = row.work_unit_id;
    if (row.attempt_id !== null) obj.attemptId = row.attempt_id;
    return DeviceLeaseSchema.parse(obj);
  }

  private getLeaseRow(leaseId: string): LeaseRow | undefined {
    return this.db.prepare('SELECT * FROM device_leases WHERE lease_id = ?').get(leaseId) as LeaseRow | undefined;
  }

  private loadCandidateDeviceRows(requirement: DeviceRequirement): DeviceRow[] {
    const rows = this.db.prepare(
      `SELECT * FROM devices
       WHERE state NOT IN ('quarantined', 'offline')
         AND NOT EXISTS (
           SELECT 1 FROM device_leases dl
           WHERE dl.device_id = devices.id AND dl.state IN ('active', 'releasing')
         )`,
    ).all() as unknown as DeviceRow[];

    return rows.filter((r) => {
      const target = DeviceTargetSchema.parse({
        id: r.id,
        platform: r.platform,
        kind: r.kind,
        nativeId: r.native_id,
        name: r.name,
        osVersion: r.os_version ?? '',
        runtimeOrImage: '',
        modelIdentifier: r.model_identifier ?? '',
        ownedByWorkbench: Number(r.owned_by_workbench) === 1,
        poolId: r.pool_id ?? 'default',
        capabilities: JSON.parse(r.capabilities_json || '{}'),
        labels: JSON.parse(r.labels_json || '{}'),
        state: r.state,
      });
      return matchesRequirementWithOs(target, requirement);
    });
  }

  private tryAcquireSync(options: AcquireDeviceOptions): DeviceLease | null {
    const now = this.opts.now();
    const requirement = DeviceRequirementSchema.parse(options.requirement);
    const candidates = this.loadCandidateDeviceRows(requirement);
    if (candidates.length === 0) return null;

    const owner: LeaseOwner = typeof options.owner === 'string'
      ? { ownerKey: options.owner, runnerId: options.owner }
      : options.owner ?? {};
    const ttlMs = options.ttlMs && options.ttlMs > 0 ? options.ttlMs : this.opts.defaultTtlMs;

    for (const candidate of candidates) {
      this.db.exec('BEGIN IMMEDIATE;');
      try {
        const stillFree = this.db.prepare(
          "SELECT count(*) AS c FROM device_leases WHERE device_id = ? AND state IN ('active','releasing')",
        ).get(candidate.id) as { c: number };
        const devState = this.db.prepare('SELECT state, owned_by_workbench FROM devices WHERE id = ?').get(candidate.id) as { state: string; owned_by_workbench: number } | undefined;
        if (!devState || devState.state === 'quarantined' || devState.state === 'offline' || stillFree.c > 0) {
          this.db.exec('COMMIT;');
          continue;
        }

        const maxTok = this.db.prepare('SELECT COALESCE(MAX(fencing_token), 0) AS m FROM device_leases WHERE device_id = ?').get(candidate.id) as { m: number };
        const fencingToken = Number(maxTok.m) + 1;
        this.leaseCounter += 1;
        const leaseId = `dl_${now.toString(36)}_${fencingToken}_${this.leaseCounter}_${Math.random().toString(36).slice(2, 7)}`;
        const metadata: Record<string, unknown> = { ttlMs, owner };
        if (owner.ownerKey) metadata.ownerKey = owner.ownerKey;

        this.db.prepare(
          `INSERT INTO device_leases (lease_id, device_id, native_id, fencing_token, state, owned_by_workbench_snapshot, cleanup_policy, runner_id, task_id, run_id, work_unit_id, attempt_id, owner_pid, metadata_json, acquired_at, heartbeat_at, expires_at)
           VALUES (?,?,?,?, 'active', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        ).run(
          leaseId,
          candidate.id,
          candidate.native_id,
          fencingToken,
          Number(candidate.owned_by_workbench),
          this.opts.defaultCleanupPolicy,
          owner.runnerId ?? this.opts.brokerId,
          owner.taskId ?? null,
          owner.runId ?? null,
          owner.workUnitId ?? null,
          owner.attemptId ?? null,
          owner.ownerPid ?? process.pid,
          JSON.stringify(metadata),
          now,
          now,
          now + ttlMs,
        );

        // Mark device dirty/in-use so non-broker readers also see occupancy via lease rows (state stays clean until release cleanup decides).
        this.db.exec('COMMIT;');
        this.localTtlByLease.set(leaseId, ttlMs);
        return this.rowToLease(this.getLeaseRow(leaseId)!);
      } catch (e) {
        try { this.db.exec('ROLLBACK;'); } catch { /* ignore */ }
        const msg = e instanceof Error ? e.message : String(e);
        if (msg.includes('UNIQUE') && msg.includes('device_leases')) continue;
        throw e;
      }
    }
    return null;
  }

  acquire(input: AcquireDeviceOptions): Promise<DeviceLease>;
  acquire(requirement: DeviceRequirement | Record<string, unknown>, owner?: LeaseOwner | string, ttlMs?: number): Promise<DeviceLease>;
  acquire(
    arg1: AcquireDeviceOptions | DeviceRequirement | Record<string, unknown>,
    arg2?: LeaseOwner | string,
    arg3?: number,
  ): Promise<DeviceLease> {
    const opts: AcquireDeviceOptions = 'requirement' in arg1 && isRecord(arg1.requirement)
      ? (arg1 as AcquireDeviceOptions)
      : (() => {
          const o: AcquireDeviceOptions = { requirement: arg1 as DeviceRequirement };
          if (arg2 !== undefined) o.owner = arg2;
          if (arg3 !== undefined) o.ttlMs = arg3;
          return o;
        })();

    const immediate = this.tryAcquireSync(opts);
    if (immediate) return Promise.resolve(immediate);

    if (opts.noWait || opts.waitTimeoutMs === 0) {
      return Promise.reject(new DeviceBusyError('no matching free device available'));
    }

    const ticketId = `tkt_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}`;
    const waitTimeoutMs = opts.waitTimeoutMs !== undefined ? opts.waitTimeoutMs : this.opts.defaultWaitTimeoutMs;
    const priority = opts.priority ?? 0;
    const queued = this.queue.enqueue(
      { ticketId, priority, requirement: opts.requirement },
      async () => this.tryAcquireSync(opts),
    );

    return new Promise<DeviceLease>((resolve, reject) => {
      let timer: NodeJS.Timeout | null = null;
      if (waitTimeoutMs > 0) {
        timer = setTimeout(() => {
          queued.cancel();
        }, waitTimeoutMs);
        timer.unref?.();
      }
      queued.promise.then(
        (lease) => {
          if (timer) clearTimeout(timer);
          resolve(lease);
        },
        (err: unknown) => {
          if (timer) clearTimeout(timer);
          if (err && (err as { name?: string }).name === 'DeviceQueueCancelledError') {
            reject(new DeviceBusyError(`device acquire did not succeed (timeout/cancelled) for ticket ${ticketId}`, ticketId));
            return;
          }
          reject(err);
        },
      );
    });
  }

  async heartbeat(leaseId: string, fencingToken: number, ttlMs?: number): Promise<DeviceLease> {
    const now = this.opts.now();
    const row = this.getLeaseRow(leaseId);
    if (!row) throw new DeviceLeaseError('LEASE_NOT_FOUND', `device lease ${leaseId} not found`);
    if (Number(row.fencing_token) !== Number(fencingToken)) {
      throw new DeviceLeaseError('STALE_FENCING_TOKEN', `heartbeat fencing token mismatch on lease ${leaseId}: expected ${row.fencing_token}, got ${fencingToken}`);
    }
    if (row.state !== 'active') {
      throw new DeviceLeaseError('LEASE_NOT_ACTIVE', `cannot heartbeat lease ${leaseId} in state '${row.state}'`);
    }

    const storedMeta = JSON.parse(row.metadata_json || '{}') as { ttlMs?: number };
    const ttl = ttlMs && ttlMs > 0 ? ttlMs : this.localTtlByLease.get(leaseId) ?? storedMeta.ttlMs ?? this.opts.defaultTtlMs;
    const res = this.db.prepare(
      "UPDATE device_leases SET heartbeat_at = ?, expires_at = ? WHERE lease_id = ? AND fencing_token = ? AND state = 'active'",
    ).run(now, now + ttl, leaseId, fencingToken);
    if (Number(res.changes) !== 1) {
      throw new DeviceLeaseError('STALE_FENCING_TOKEN', `heartbeat rejected (state changed concurrently) on lease ${leaseId}`);
    }
    return this.rowToLease(this.getLeaseRow(leaseId)!);
  }

  async release(leaseId: string, opts: ReleaseDeviceOptions = {}): Promise<DeviceLease> {
    const now = this.opts.now();
    let releaseState: 'released' | 'expired' = 'released';
    let deviceFinalState: DeviceTargetState | null = null;
    const fsOpt = opts.finalState;
    if (fsOpt === 'expired') {
      releaseState = 'expired';
      deviceFinalState = 'dirty';
    } else if (fsOpt !== undefined) {
      const parsed = DeviceTargetStateSchema.safeParse(fsOpt);
      if (parsed.success && parsed.data !== 'offline') deviceFinalState = parsed.data;
    }

    this.db.exec('BEGIN IMMEDIATE;');
    try {
      const row = this.getLeaseRow(leaseId);
      if (!row) {
        this.db.exec('ROLLBACK;');
        throw new DeviceLeaseError('LEASE_NOT_FOUND', `device lease ${leaseId} not found`);
      }
      if (row.state === 'released' || row.state === 'expired') {
        this.db.exec('COMMIT;');
        return this.rowToLease(row);
      }
      if (opts.fencingToken !== undefined && Number(opts.fencingToken) !== Number(row.fencing_token)) {
        this.db.exec('ROLLBACK;');
        throw new DeviceLeaseError('STALE_FENCING_TOKEN', `release fencing token mismatch on ${leaseId}`);
      }

      const res = this.db.prepare(
        "UPDATE device_leases SET state = ?, released_at = ?, heartbeat_at = ? WHERE lease_id = ? AND state IN ('active', 'releasing')",
      ).run(releaseState, now, now, leaseId);
      if (Number(res.changes) !== 1) {
        this.db.exec('ROLLBACK;');
        throw new DeviceLeaseError('LEASE_STATE_CONFLICT', `lease ${leaseId} release did not apply cleanly`);
      }
      if (deviceFinalState !== null) {
        this.db.prepare('UPDATE devices SET state = ?, updated_at = ? WHERE id = ?').run(deviceFinalState, now, row.device_id);
      }
      this.db.exec('COMMIT;');
    } catch (e) {
      try { this.db.exec('ROLLBACK;'); } catch { /* ignore */ }
      throw e;
    }

    this.localTtlByLease.delete(leaseId);
    await this.queue.drain();
    return this.rowToLease(this.getLeaseRow(leaseId)!);
  }

  quarantine(deviceId: string, reason: string): { ok: boolean; deviceId: string } {
    const now = this.opts.now();
    const dev = this.db.prepare('SELECT id, labels_json FROM devices WHERE id = ? OR native_id = ? LIMIT 1').get(deviceId, deviceId) as { id: string; labels_json: string } | undefined;
    if (!dev) throw new DeviceLeaseError('DEVICE_NOT_FOUND', `device ${deviceId} not found for quarantine`);
    let labels: Record<string, unknown> = {};
    try { labels = JSON.parse(dev.labels_json || '{}'); } catch { labels = {}; }
    labels.quarantineReason = String(reason ?? '');
    labels.quarantinedAt = String(now);
    this.db.prepare("UPDATE devices SET state = 'quarantined', labels_json = ?, updated_at = ? WHERE id = ?").run(JSON.stringify(labels), now, dev.id);

    // Stop active leases from continuing heartbeats by moving them to releasing handoff state.
    this.db.prepare("UPDATE device_leases SET state = 'releasing', heartbeat_at = ? WHERE device_id = ? AND state = 'active'").run(now, dev.id);
    return { ok: true, deviceId: dev.id };
  }

  recoverFromQuarantine(deviceId: string): { ok: boolean } {
    const dev = this.db.prepare("SELECT id, state FROM devices WHERE id = ? OR native_id = ? LIMIT 1").get(deviceId, deviceId) as { id: string; state: string } | undefined;
    if (!dev) throw new DeviceLeaseError('DEVICE_NOT_FOUND', `device ${deviceId} not found`);
    if (dev.state === 'quarantined') {
      this.db.prepare("UPDATE devices SET state = 'clean', updated_at = ? WHERE id = ?").run(this.opts.now(), dev.id);
    }
    void this.queue.drain();
    return { ok: true };
  }

  async waitForIdleQueue(): Promise<void> {
    await this.queue.drain();
  }

  activeLeaseCount(): number {
    const r = this.db.prepare("SELECT count(*) AS c FROM device_leases WHERE state IN ('active','releasing')").get() as { c: number };
    return Number(r.c);
  }

  getQueueDepth(): number {
    return this.queue.size;
  }
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}
