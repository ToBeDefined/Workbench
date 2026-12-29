import type { DatabaseSync } from 'node:sqlite';
import type {
  DeviceLease,
  DeviceTarget,
  DeviceRequirement,
  DeviceCondition,
  DevicePlatform,
  UiDriver,
  UiDriverKind,
} from '@wb/contracts/devices';
import type { MobileVerifySpec, MobileScenarioSpec } from '@wb/contracts/verification';
import type { VerificationEvidence } from '@wb/contracts/verification';
import type { EvidenceRecordInput } from './evidence-repo.js';

export type {
  DeviceLease,
  DeviceTarget,
  DeviceRequirement,
  DeviceCondition,
  DevicePlatform,
  UiDriver,
  UiDriverKind,
  MobileVerifySpec,
  MobileScenarioSpec,
  VerificationEvidence,
};

export type SqliteDbLike = Pick<DatabaseSync, 'prepare' | 'exec'>;

export interface DeviceLeaseAcquireOwner {
  runnerId?: string | undefined;
  taskId?: string | undefined;
  runId?: string | undefined;
  workUnitId?: string | undefined;
  attemptId?: string | undefined;
  [key: string]: unknown;
}

export interface DeviceLeaseAcquireInput {
  requirement: DeviceRequirement | Record<string, unknown>;
  owner?: DeviceLeaseAcquireOwner | string | undefined;
  ttlMs?: number | undefined;
  priority?: number | undefined;
  waitTimeoutMs?: number | undefined;
  noWait?: boolean | undefined;
}

export interface DeviceLeaseReleaseOptions {
  finalState?: string | undefined;
  fencingToken?: number | undefined;
  reason?: string | undefined;
}

export interface DeviceBrokerPort {
  acquire(input: DeviceLeaseAcquireInput): Promise<DeviceLease>;
  release(leaseId: string, opts?: DeviceLeaseReleaseOptions): Promise<unknown>;
  heartbeat?(leaseId: string, fencingToken: number, ttlMs?: number): Promise<unknown>;
  resolveTarget?(deviceId: string): Promise<DeviceTarget | undefined> | DeviceTarget | undefined;
  getTarget?(deviceId: string): Promise<DeviceTarget | undefined> | DeviceTarget | undefined;
}

export type UiDriverPort = UiDriver;

export interface UiDriverRegistryPort {
  resolve?(target: DeviceTarget): UiDriver;
  forTarget?(target: DeviceTarget): UiDriver;
  getDriver?(kind: UiDriverKind | string): UiDriver;
  select?(platform: DevicePlatform, target: DeviceTarget): UiDriver;
}

export type UiDriverSource =
  | UiDriverRegistryPort
  | UiDriver
  | Record<string, UiDriver>
  | ((target: DeviceTarget) => UiDriver);

export function resolveUiDriverFromSource(source: UiDriverSource, target: DeviceTarget, platform: DevicePlatform): UiDriver {
  if (typeof source === 'function') return source(target);
  const rec = source as unknown as Record<string, unknown>;
  if (typeof rec.observe === 'function' && typeof rec.act === 'function') {
    return source as UiDriver;
  }
  const reg = source as UiDriverRegistryPort;
  if (typeof reg.forTarget === 'function') return reg.forTarget(target);
  if (typeof reg.select === 'function') return reg.select(platform, target);
  if (typeof reg.resolve === 'function') {
    const r = reg.resolve(target);
    if (r) return r;
  }
  if (typeof reg.getDriver === 'function') {
    const preferred: UiDriverKind = platform === 'ios' ? 'baguette' : 'sim-use';
    const d = reg.getDriver(preferred) ?? reg.getDriver(platform === 'ios' ? 'sim-use' : 'baguette');
    if (d) return d;
  }
  const byKey = source as Record<string, UiDriver>;
  if (byKey[platform]) return byKey[platform];
  const kindKey: UiDriverKind = platform === 'ios' ? 'baguette' : 'sim-use';
  if (byKey[kindKey]) return byKey[kindKey];
  throw new Error(`UiDriverSource cannot resolve a UI driver for platform=${platform} kind=${target.kind}`);
}

export interface BuildInstallRequest {
  lease: DeviceLease;
  target: DeviceTarget;
  platform: DevicePlatform;
  artifactPath?: string | undefined;
  bundleId?: string | undefined;
  applicationId?: string | undefined;
  expectedBuildArtifactSha?: string | undefined;
}

export interface BuildInstallResult {
  ok: boolean;
  buildArtifactSha?: string | undefined;
  sha256?: string | undefined;
  summary?: string | undefined;
  error?: string | undefined;
}

export interface BuildInstallPort {
  install?(req: BuildInstallRequest): Promise<BuildInstallResult> | BuildInstallResult;
  resetApp?(req: {
    lease: DeviceLease;
    target: DeviceTarget;
    level: 'L1' | 'L2';
    bundleId?: string | undefined;
    applicationId?: string | undefined;
  }): Promise<void | { ok?: boolean; summary?: string; error?: string }> | void | { ok?: boolean; summary?: string; error?: string };
  computeArtifactSha?(artifactPath: string): Promise<string> | string;
}

export interface EvidenceRepositoryPort {
  saveEvidence(rec: EvidenceRecordInput): unknown;
  insert?(rec: EvidenceRecordInput): unknown;
}

export interface TimerPort {
  setInterval(fn: () => void, ms: number): unknown;
  clearInterval(handle: unknown): void;
}

export interface MobileVerifierDeps {
  broker: DeviceBrokerPort;
  drivers?: UiDriverSource | undefined;
  driverRegistry?: UiDriverSource | undefined;
  build?: BuildInstallPort | undefined;
  evidenceRepo?: EvidenceRepositoryPort | undefined;
  db?: SqliteDbLike | undefined;
  computeTreeHash?: ((worktree?: string) => Promise<string> | string) | undefined;
  getCurrentTreeHash?: (() => Promise<string> | string) | undefined;
  worktreePath?: string | undefined;
  clock?: (() => number) | undefined;
  timer?: TimerPort | undefined;
  leaseTtlMs?: number | undefined;
  heartbeatIntervalMs?: number | undefined;
  leaseRunnerId?: string | undefined;
  conditions?: DeviceCondition[] | undefined;
  now?: (() => number) | undefined;
}

export interface MobileVerifyRunSpec extends MobileVerifySpec {
  conditions?: DeviceCondition[] | undefined;
}
