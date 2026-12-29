import type { DatabaseSync } from 'node:sqlite';
import {
  DeviceCapabilitiesSchema,
  DeviceLeaseSchema,
  DeviceTargetSchema,
  defaultDeviceCapabilities,
  type DeviceLease,
  type DevicePlatform,
  type DeviceTarget,
  type UiDriver,
  type UiDriverKind,
} from '@wb/contracts/devices';
import type { MobileVerifySpec, VerificationEvidence } from '@wb/contracts/verification';
import { BaguetteDriver, type BaguetteDriverOptions } from '@wb/ui-driver/baguette-driver';
import { SimUseDriver, type SimUseDriverOptions } from '@wb/ui-driver/sim-use-driver';
import type { DeviceBroker, AcquireDeviceOptions } from '@wb/devices/leases';
import type {
  DeviceBrokerPort,
  DeviceLeaseAcquireInput,
  DeviceLeaseReleaseOptions,
  EvidenceRepositoryPort,
  UiDriverRegistryPort,
  UiDriverSource,
} from '@wb/verification/ports';
import type { Awaitable, JobInspectResult, JobStepStartRequest, JobStepStartResult, MobileVerifyPort } from '@wb/workflow/ports';
import type { WriterBarrier } from './workflow-ports.js';

type ReleasableDriver = UiDriver & {
  releaseLease?: (lease: DeviceLease) => void;
  onLeaseReleased?: (lease: DeviceLease) => void;
  close?: () => void;
  supports?: (target: DeviceTarget) => boolean;
};

function callReleaseLease(driver: ReleasableDriver | undefined, lease: DeviceLease): void {
  if (!driver) return;
  try {
    if (typeof driver.releaseLease === 'function') driver.releaseLease(lease);
    else if (typeof driver.onLeaseReleased === 'function') driver.onLeaseReleased(lease);
  } catch { /* session cleanup best effort */ }
}

export interface MobileDriverRegistryOptions {
  baguetteDriver?: UiDriver | undefined;
  simUseDriver?: UiDriver | undefined;
  baguetteOptions?: BaguetteDriverOptions | undefined;
  simUseOptions?: SimUseDriverOptions | undefined;
}

export interface MobileDriverRegistry extends UiDriverRegistryPort {
  readonly baguetteDriver: UiDriver;
  readonly simUseDriver: UiDriver;
  forTarget(target: DeviceTarget): UiDriver;
  resolve(target: DeviceTarget): UiDriver;
  select(platform: DevicePlatform, target: DeviceTarget): UiDriver;
  getDriver(kind: UiDriverKind | string): UiDriver;
  close(): void;
}

export function createMobileDriverRegistry(opts: MobileDriverRegistryOptions = {}): MobileDriverRegistry {
  const baguetteDriver: UiDriver = opts.baguetteDriver ?? new BaguetteDriver(opts.baguetteOptions ?? {});
  const simUseDriver: UiDriver = opts.simUseDriver ?? new SimUseDriver(opts.simUseOptions ?? {});

  const pick = (target: DeviceTarget): UiDriver => {
    const isIosSim = target.platform === 'ios' && target.kind === 'simulator';
    if (isIosSim) {
      const b = baguetteDriver as ReleasableDriver;
      const supported = typeof b.supports === 'function' ? b.supports(target) : true;
      if (supported) return baguetteDriver;
    }
    return simUseDriver;
  };

  return {
    baguetteDriver,
    simUseDriver,
    forTarget: pick,
    resolve: pick,
    select: (_platform: DevicePlatform, target: DeviceTarget) => pick(target),
    getDriver: (kind: UiDriverKind | string) => (kind === 'sim-use' ? simUseDriver : baguetteDriver),
    close: () => {
      try {
        (baguetteDriver as ReleasableDriver).close?.();
      } catch { /* ignore */ }
      try {
        (simUseDriver as ReleasableDriver).close?.();
      } catch { /* ignore */ }
    },
  };
}

export function rowToDeviceTarget(row: Record<string, unknown>): DeviceTarget {
  const platform = (row.platform === 'android' ? 'android' : 'ios') as DevicePlatform;
  const kind = (row.kind === 'emulator' || row.kind === 'physical' ? row.kind : 'simulator') as DeviceTarget['kind'];
  const fallbackCaps = defaultDeviceCapabilities(platform, kind);
  let caps: unknown = fallbackCaps;
  try {
    const parsed = row.capabilities_json ? JSON.parse(String(row.capabilities_json)) : {};
    const candidate = { ...fallbackCaps, ...(parsed && typeof parsed === 'object' ? parsed : {}) };
    const ok = DeviceCapabilitiesSchema.safeParse(candidate);
    if (ok.success) caps = ok.data;
  } catch { /* use fallback */ }
  let labels: Record<string, string> = {};
  try {
    const parsed = row.labels_json ? JSON.parse(String(row.labels_json)) : {};
    if (parsed && typeof parsed === 'object') {
      for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
        if (typeof v === 'string') labels[k] = v;
      }
    }
  } catch { /* empty labels */ }

  const rawState = typeof row.state === 'string' ? row.state : 'clean';
  const state = rawState === 'clean' || rawState === 'dirty' || rawState === 'quarantined' || rawState === 'offline' ? rawState : 'clean';
  return DeviceTargetSchema.parse({
    id: String(row.id),
    platform,
    kind,
    nativeId: String(row.native_id),
    name: String(row.name ?? row.native_id),
    osVersion: String(row.os_version ?? ''),
    runtimeOrImage: String(row.runtime_or_image ?? ''),
    modelIdentifier: String(row.model_identifier ?? ''),
    ownedByWorkbench: Number(row.owned_by_workbench ?? 0) === 1,
    poolId: String(row.pool_id ?? 'default'),
    hostRunnerId: String(row.host_runner_id ?? 'local'),
    capabilities: caps,
    labels,
    state,
  });
}

export function queryDeviceTargets(db: DatabaseSync, filter: { platform?: string; poolId?: string } = {}): DeviceTarget[] {
  const clauses: string[] = [];
  const args: Array<string> = [];
  if (filter.platform) {
    clauses.push('platform = ?');
    args.push(filter.platform);
  }
  if (filter.poolId) {
    clauses.push('pool_id = ?');
    args.push(filter.poolId);
  }
  const where = clauses.length > 0 ? `WHERE ${clauses.join(' AND ')}` : '';
  const rows = db.prepare(`SELECT * FROM devices ${where} ORDER BY created_at ASC, id ASC`).all(...args) as Array<Record<string, unknown>>;
  return rows.map(rowToDeviceTarget);
}

export function rowToDeviceLease(row: Record<string, unknown>): DeviceLease | null {
  const obj: Record<string, unknown> = {
    leaseId: String(row.lease_id),
    deviceId: String(row.device_id),
    nativeId: String(row.native_id ?? ''),
    platform: row.platform === 'android' ? 'android' : 'ios',
    kind: row.kind === 'emulator' || row.kind === 'physical' ? row.kind : 'simulator',
    ownedByWorkbench: Number(row.owned_by_workbench_snapshot ?? row.owned_by_workbench ?? 0) === 1,
    fencingToken: Number(row.fencing_token ?? 0),
    status: row.state === 'releasing' || row.state === 'released' || row.state === 'expired' ? row.state : 'active',
    cleanupPolicy: String(row.cleanup_policy ?? 'L1'),
    expiresAt: Number(row.expires_at ?? Date.now()),
  };
  if (row.runner_id !== null && row.runner_id !== undefined) obj.runnerId = String(row.runner_id);
  if (row.task_id !== null && row.task_id !== undefined) obj.taskId = String(row.task_id);
  if (row.run_id !== null && row.run_id !== undefined) obj.runId = String(row.run_id);
  if (row.work_unit_id !== null && row.work_unit_id !== undefined) obj.workUnitId = String(row.work_unit_id);
  if (row.attempt_id !== null && row.attempt_id !== undefined) obj.attemptId = String(row.attempt_id);
  if (row.acquired_at !== null && row.acquired_at !== undefined) obj.acquiredAt = Number(row.acquired_at);
  if (row.heartbeat_at !== null && row.heartbeat_at !== undefined) obj.heartbeatAt = Number(row.heartbeat_at);
  const parsed = DeviceLeaseSchema.safeParse(obj);
  return parsed.success ? parsed.data : null;
}

export function createLeaseAwareDeviceBrokerPort(
  db: DatabaseSync,
  broker: DeviceBroker,
  drivers: { baguetteDriver?: UiDriver | undefined; simUseDriver?: UiDriver | undefined },
): DeviceBrokerPort {
  return {
    async acquire(input: DeviceLeaseAcquireInput): Promise<DeviceLease> {
      const opts: AcquireDeviceOptions = {
        requirement: input.requirement,
        ...(input.owner !== undefined ? { owner: input.owner as unknown as NonNullable<AcquireDeviceOptions['owner']> } : {}),
        ...(input.ttlMs !== undefined ? { ttlMs: input.ttlMs } : {}),
        ...(input.priority !== undefined ? { priority: input.priority } : {}),
        ...(input.waitTimeoutMs !== undefined ? { waitTimeoutMs: input.waitTimeoutMs } : {}),
        ...(input.noWait !== undefined ? { noWait: input.noWait } : {}),
      };
      return broker.acquire(opts);
    },

    async release(leaseId: string, opts?: DeviceLeaseReleaseOptions): Promise<unknown> {
      const row = db
        .prepare('SELECT dl.*, d.platform AS dev_platform, d.kind AS dev_kind FROM device_leases dl LEFT JOIN devices d ON d.id = dl.device_id WHERE dl.lease_id = ?')
        .get(leaseId) as Record<string, unknown> | undefined;
      if (row) {
        const lease = rowToDeviceLease({
          ...row,
          platform: row.dev_platform,
          kind: row.dev_kind,
        });
        if (lease) {
          callReleaseLease(drivers.baguetteDriver as ReleasableDriver | undefined, lease);
          callReleaseLease(drivers.simUseDriver as ReleasableDriver | undefined, lease);
        }
      }
      return broker.release(leaseId, {
        ...(opts?.finalState !== undefined ? { finalState: opts.finalState } : {}),
        ...(opts?.fencingToken !== undefined ? { fencingToken: opts.fencingToken } : {}),
        ...(opts?.reason !== undefined ? { reason: opts.reason } : {}),
      });
    },

    async heartbeat(leaseId: string, fencingToken: number, ttlMs?: number): Promise<unknown> {
      const withHb = broker as unknown as { heartbeat?: (id: string, token: number, ttl?: number) => Promise<unknown> };
      if (typeof withHb.heartbeat === 'function') return withHb.heartbeat(leaseId, fencingToken, ttlMs);
      return { leaseId, fencingToken, renewed: false };
    },

    resolveTarget(deviceId: string): DeviceTarget | undefined {
      const r = db.prepare('SELECT * FROM devices WHERE id = ?').get(deviceId) as Record<string, unknown> | undefined;
      return r ? rowToDeviceTarget(r) : undefined;
    },
    getTarget(deviceId: string): DeviceTarget | undefined {
      const r = db.prepare('SELECT * FROM devices WHERE id = ?').get(deviceId) as Record<string, unknown> | undefined;
      return r ? rowToDeviceTarget(r) : undefined;
    },
  };
}

export interface MobileVerifierLike {
  runWithReport?(spec: MobileVerifySpec): Promise<{ evidence: VerificationEvidence[]; report?: unknown }>;
  run(spec: MobileVerifySpec): Promise<VerificationEvidence[]>;
}

export interface MobileVerifyPortAdapterOptions {
  mobileVerifier: MobileVerifierLike;
  writerBarrier?: WriterBarrier | undefined;
  evidenceRepo?: EvidenceRepositoryPort | undefined;
  releaseDeviceLeaseFn?: ((leaseId: string, reason?: string) => Promise<unknown> | unknown) | undefined;
  fallbackJobRunner?: { start(req: JobStepStartRequest): Awaitable<JobStepStartResult>; cancel(id: string): Awaitable<unknown>; inspect(id: string): Awaitable<JobInspectResult | null | undefined>; wait?(id: string): Awaitable<JobInspectResult> } | undefined;
  resolveThreadKeysForRun?: ((runId: string) => string[]) | undefined;
}

export function createMobileVerifyPort(opts: MobileVerifyPortAdapterOptions): MobileVerifyPort {
  const runs = new Map<string, { status: string; exitCode?: number; output?: unknown; done: Promise<void> }>();
  const delegatedIds = new Set<string>();

  const buildSpec = (req: JobStepStartRequest): MobileVerifySpec | null => {
    const ctx = req.context ?? {};
    const cand = (ctx.mobileVerifySpec ?? ctx.mobileSpec ?? req.input) as Record<string, unknown> | undefined;
    if (cand && typeof cand === 'object' && typeof cand.platform === 'string' && typeof cand.treeHash === 'string' && Array.isArray(cand.scenarios) && cand.scenarios.length > 0) {
      return cand as unknown as MobileVerifySpec;
    }
    return null;
  };

  const inspectFn = async (executionId: string): Promise<JobInspectResult | null | undefined> => {
    if (delegatedIds.has(executionId) && opts.fallbackJobRunner) return opts.fallbackJobRunner.inspect(executionId);
    const e = runs.get(executionId);
    if (!e) return null;
    const out: JobInspectResult = { executionId, jobId: `mvr_${executionId}`, status: e.status };
    if (e.exitCode !== undefined) out.exitCode = e.exitCode;
    if (e.output !== undefined) out.output = e.output;
    return out;
  };

  return {
    async start(req: JobStepStartRequest): Promise<JobStepStartResult> {
      const spec = buildSpec(req);
      if (!spec) {
        if (opts.fallbackJobRunner) {
          delegatedIds.add(req.executionId);
          return opts.fallbackJobRunner.start(req);
        }
        return {
          executionId: req.executionId,
          status: 'failed',
          exitCode: 1,
          output: { error: 'mobile_verify_spec_missing', jobKind: req.jobKind ?? null, commandRef: req.commandRef ?? null },
        };
      }

      const releaseBarrier = opts.writerBarrier
        ? opts.writerBarrier.block(
            [`run:${req.runId}`, ...(req.taskId ? [`task:${req.taskId}`] : []), ...(opts.resolveThreadKeysForRun ? opts.resolveThreadKeysForRun(req.runId) : [])],
            'mobile_verification_running',
          )
        : undefined;

      let resolveDone!: () => void;
      const done = new Promise<void>((r) => { resolveDone = r; });
      const entry: { status: string; exitCode?: number; output?: unknown; done: Promise<void> } = {
        status: 'running',
        done,
      };
      runs.set(req.executionId, entry);

      void (async () => {
        try {
          const out = opts.mobileVerifier.runWithReport
            ? await opts.mobileVerifier.runWithReport(spec)
            : { evidence: await opts.mobileVerifier.run(spec), report: undefined };
          const evidence = Array.isArray(out.evidence) ? out.evidence : [];
          if (opts.evidenceRepo) {
            for (const ev of evidence) {
              try {
                opts.evidenceRepo.saveEvidence(ev as unknown as Parameters<EvidenceRepositoryPort['saveEvidence']>[0]);
              } catch { /* idempotent persistence best effort */ }
            }
          }
          const report = (out.report && typeof out.report === 'object' ? out.report : {}) as Record<string, unknown>;
          const gateVerdict = (report.gateEvaluation as { verdict?: string } | undefined)?.verdict;
          const passed = gateVerdict ? gateVerdict === 'pass' : evidence.length > 0 && evidence.every((e) => e.verdict === 'pass');
          entry.status = passed ? 'succeeded' : 'failed';
          entry.exitCode = passed ? 0 : 1;
          entry.output = {
            passed,
            evidenceIds: evidence.map((e) => e.id),
            verdicts: evidence.map((e) => e.verdict),
            leaseId: report.leaseId ?? null,
            treeHash: spec.treeHash,
          };
        } catch (err) {
          entry.status = 'infrastructure_error';
          entry.exitCode = -1;
          entry.output = { error: String((err as Error)?.message ?? err), treeHash: spec.treeHash };
        } finally {
          releaseBarrier?.();
          resolveDone();
        }
      })();

      return { executionId: req.executionId, jobId: `mvr_${req.executionId}`, status: 'running' };
    },

    async cancel(executionId: string): Promise<unknown> {
      if (delegatedIds.has(executionId) && opts.fallbackJobRunner) return opts.fallbackJobRunner.cancel(executionId);
      const e = runs.get(executionId);
      if (e && e.status === 'running') {
        e.status = 'cancelled';
        e.exitCode = 1;
      }
      return { cancelled: true };
    },

    async inspect(executionId: string): Promise<JobInspectResult | null | undefined> {
      return inspectFn(executionId);
    },

    async wait(executionId: string): Promise<JobInspectResult> {
      if (delegatedIds.has(executionId) && opts.fallbackJobRunner?.wait) return opts.fallbackJobRunner.wait(executionId);
      const e = runs.get(executionId);
      if (!e) return { executionId, status: 'not_found' };
      await e.done;
      return (await inspectFn(executionId)) ?? { executionId, status: e.status, exitCode: e.exitCode ?? 1 };
    },

    async releaseDeviceLease(deviceLeaseId: string, reason?: string): Promise<void> {
      if (opts.releaseDeviceLeaseFn) await opts.releaseDeviceLeaseFn(deviceLeaseId, reason);
    },

    async cancelDeviceSessions(_runId: string): Promise<void> {
      // Driver sessions are closed on lease release by createLeaseAwareDeviceBrokerPort; no-op when no extra sessions tracked here.
    },
  };
}

export type { UiDriverSource };
