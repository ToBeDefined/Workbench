import type { DatabaseSync } from 'node:sqlite';
import { DeviceBroker } from './leases.js';
import type { DeviceLease } from '@wb/contracts/devices';

export interface ReconcilerPorts {
  now?: () => number;
  isOwnerProcessAlive?: (pid: number, processStartToken: string | null, lease: DeviceLease) => Promise<boolean> | boolean;
  isReferencedByActiveJob?: (lease: DeviceLease) => Promise<boolean> | boolean;
  onReleasingLease?: (lease: DeviceLease, reason: string) => void | Promise<void>;
  cleanupAndFinalize?: (lease: DeviceLease, reason: string) => Promise<'clean' | 'dirty' | 'quarantined'>;
}

export interface ReconcileResult {
  checked: number;
  deferred: Array<{ leaseId: string; reason: string }>;
  markedReleasing: string[];
  released: string[];
  errors: string[];
}

interface ExpiredLeaseRow {
  lease_id: string;
  device_id: string;
  owner_pid: number | null;
  process_start_token: string | null;
  state: string;
}

export class DeviceLeaseReconciler {
  private readonly db: DatabaseSync;
  private readonly broker: DeviceBroker;
  private readonly ports: ReconcilerPorts;
  private readonly inFlight = new Set<string>();

  constructor(db: DatabaseSync, broker?: DeviceBroker, ports: ReconcilerPorts = {}) {
    this.db = db;
    this.broker = broker ?? new DeviceBroker(db, ports.now ? { now: ports.now } : {});
    this.ports = ports;
    this.broker.setReconcilerHook(() => this.reconcile());
  }

  private defaultIsOwnerAlive(pid: number): boolean {
    if (!Number.isInteger(pid) || pid <= 1) return false;
    try {
      process.kill(pid, 0);
      return true;
    } catch (e) {
      return (e as NodeJS.ErrnoException).code === 'EPERM';
    }
  }

  async reconcile(): Promise<ReconcileResult> {
    const now = this.ports.now ? this.ports.now() : Date.now();
    const rows = this.db.prepare(
      "SELECT lease_id, device_id, owner_pid, process_start_token, state FROM device_leases WHERE state IN ('active', 'releasing') AND expires_at < ? ORDER BY expires_at ASC LIMIT 200",
    ).all(now) as unknown as ExpiredLeaseRow[];

    const result: ReconcileResult = {
      checked: rows.length,
      deferred: [],
      markedReleasing: [],
      released: [],
      errors: [],
    };

    for (const r of rows) {
      if (this.inFlight.has(r.lease_id)) {
        result.deferred.push({ leaseId: r.lease_id, reason: 'cleanup_already_in_flight' });
        continue;
      }
      try {
        const raw = this.db.prepare('SELECT * FROM device_leases WHERE lease_id = ?').get(r.lease_id) as Record<string, unknown> | undefined;
        const devRow = this.db.prepare('SELECT platform, kind FROM devices WHERE id = ?').get(r.device_id) as { platform: string; kind: string } | undefined;
        if (!raw) continue;
        if (raw.state !== 'active' && raw.state !== 'releasing') continue;
        if (Number(raw.expires_at) >= now) continue;

        const leaseLike: DeviceLease = {
          leaseId: String(raw.lease_id),
          deviceId: String(raw.device_id),
          nativeId: String(raw.native_id ?? ''),
          platform: ((devRow && devRow.platform) as DeviceLease['platform']) || 'ios',
          kind: ((devRow && devRow.kind) as DeviceLease['kind']) || 'simulator',
          ownedByWorkbench: Number(raw.owned_by_workbench_snapshot) === 1,
          fencingToken: Number(raw.fencing_token),
          status: raw.state === 'releasing' ? 'releasing' : 'active',
          cleanupPolicy: String(raw.cleanup_policy ?? 'L1'),
          expiresAt: Number(raw.expires_at),
          acquiredAt: Number(raw.acquired_at),
          heartbeatAt: Number(raw.heartbeat_at),
          ...(raw.runner_id !== null ? { runnerId: String(raw.runner_id) } : {}),
          ...(raw.task_id !== null ? { taskId: String(raw.task_id) } : {}),
          ...(raw.run_id !== null ? { runId: String(raw.run_id) } : {}),
          ...(raw.work_unit_id !== null ? { workUnitId: String(raw.work_unit_id) } : {}),
          ...(raw.attempt_id !== null ? { attemptId: String(raw.attempt_id) } : {}),
        };

        const ownerPid = r.owner_pid;
        const ownerAlive = ownerPid !== null
          ? this.ports.isOwnerProcessAlive
            ? await this.ports.isOwnerProcessAlive(ownerPid, r.process_start_token, leaseLike)
            : this.defaultIsOwnerAlive(ownerPid)
          : false;

        const referencedByJob = this.ports.isReferencedByActiveJob
          ? await this.ports.isReferencedByActiveJob(leaseLike)
          : this.defaultActiveJobReference(leaseLike);

        // Never clean/erase blindly: live referenced work keeps its device untouched.
        if (ownerAlive && referencedByJob) {
          result.deferred.push({ leaseId: r.lease_id, reason: 'owner_and_job_still_active' });
          continue;
        }
        if (ownerAlive && r.state === 'active' && ownerPid === process.pid) {
          result.deferred.push({ leaseId: r.lease_id, reason: 'owner_process_alive' });
          continue;
        }

        // Mark lease 'releasing' (stops holder heartbeats) and hand off to cleaner outside transaction.
        const changed = this.db.prepare(
          "UPDATE device_leases SET state = 'releasing', heartbeat_at = ? WHERE lease_id = ? AND state = 'active'",
        ).run(now, r.lease_id);
        const isReleasingNow = raw.state === 'releasing' || Number(changed.changes) === 1;
        if (!isReleasingNow) continue;
        if (Number(changed.changes) === 1) result.markedReleasing.push(r.lease_id);

        this.inFlight.add(r.lease_id);
        try {
          if (this.ports.cleanupAndFinalize) {
            const finalDeviceState = await this.ports.cleanupAndFinalize(leaseLike, ownerAlive ? 'lease_expired_unreferenced' : 'owner_gone_lease_expired');
            const released = await this.broker.release(r.lease_id, { finalState: finalDeviceState });
            if (released.status !== 'active') result.released.push(r.lease_id);
          } else if (this.ports.onReleasingLease) {
            await this.ports.onReleasingLease(leaseLike, ownerAlive ? 'lease_expired_unreferenced' : 'owner_gone_lease_expired');
          }
        } finally {
          this.inFlight.delete(r.lease_id);
        }
      } catch (e) {
        result.errors.push(`${r.lease_id}: ${e instanceof Error ? e.message : String(e)}`);
      }
    }

    return result;
  }

  private defaultActiveJobReference(lease: DeviceLease): boolean {
    if (!lease.taskId) return false;
    try {
      const row = this.db.prepare(
        "SELECT count(*) AS c FROM managed_processes WHERE owner_task_id = ? AND ended_at IS NULL",
      ).get(lease.taskId) as { c: number };
      return Number(row.c) > 0;
    } catch {
      return false;
    }
  }
}

export function createDeviceBrokerWithReconciler(db: DatabaseSync, opts?: { now?: () => number }, ports?: ReconcilerPorts): DeviceBroker {
  const broker = new DeviceBroker(db, { ...opts, ...(ports?.now ? { now: ports.now } : {}) });
  const rec = new DeviceLeaseReconciler(db, broker, { ...ports, ...(opts?.now ? { now: opts.now } : {}) });
  broker.setReconcilerHook(() => rec.reconcile());
  return broker;
}
