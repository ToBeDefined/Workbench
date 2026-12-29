import type { DatabaseSync } from 'node:sqlite';
import type { DeviceTarget } from '@wb/contracts/devices';
import { DeviceRepo } from './device-repo.js';
import type { DeviceBroker } from './leases.js';
import { computeDeviceCapabilities } from './capabilities.js';
import { defaultSimctlExec } from './cleanup-ios.js';
import type { SimctlExecFn } from './cleanup-ios.js';

export interface IosPoolSpec {
  name?: string;
  poolId?: string;
  poolName?: string;
  deviceType?: string;
  runtime?: string;
  maxConcurrentBoots?: number;
  bootConcurrency?: number;
  maxSize?: number;
  allowErase?: boolean;
  cleanTemplateUdid?: string;
  templateUdid?: string;
  [key: string]: unknown;
}

export interface IosPoolDeps {
  db?: DatabaseSync;
  exec?: SimctlExecFn;
  broker?: DeviceBroker;
  baguetteBin?: string;
  healthProbe?: (udid: string) => Promise<{ ok: boolean; reason?: string }>;
  onReplaceStarted?: (deviceId: string) => void;
}

export interface ProvisionIosOptions {
  poolSpec: IosPoolSpec;
  count: number;
}

export interface HealthCheckIosResult {
  udid: string;
  healthy: boolean;
  reason?: string;
  quarantined: boolean;
  replacementStarted: boolean;
}

async function runWithConcurrency<T>(items: readonly T[], limit: number, fn: (item: T) => Promise<void>): Promise<void> {
  let idx = 0;
  const workerCount = Math.max(1, Math.min(limit, items.length));
  const workers = Array.from({ length: workerCount }, async () => {
    while (idx < items.length) {
      const my = idx++;
      await fn(items[my]);
    }
  });
  await Promise.all(workers);
}

export class IosPool {
  private readonly deps: IosPoolDeps;
  private readonly exec: SimctlExecFn;
  private readonly replacements: Promise<void>[] = [];
  private readonly knownNames = new Set<string>();
  private readonly provisionedUdids = new Set<string>();
  private maxConcurrentBoots = 3;

  constructor(deps: IosPoolDeps = {}) {
    this.deps = deps;
    this.exec = deps.exec ?? defaultSimctlExec();
    if (deps.db) {
      try {
        const rows = deps.db.prepare("SELECT name FROM devices WHERE name LIKE 'WB-%'").all() as Array<{ name: string }>;
        for (const r of rows) this.knownNames.add(r.name);
      } catch { /* table may not be migrated yet in pure-memory tests */ }
    }
  }

  private poolLabel(spec: IosPoolSpec): string {
    return spec.poolName ?? spec.name ?? spec.poolId ?? 'default';
  }

  size(): number {
    return this.provisionedUdids.size;
  }

  activeBootConcurrencyLimit(): number {
    return this.maxConcurrentBoots;
  }

  async provision(opts: ProvisionIosOptions): Promise<Array<{ udid: string; name: string }>> {
    const spec = opts.poolSpec ?? {};
    const pool = this.poolLabel(spec);
    const label = pool.replace(/^WB-/i, '').replace(/[^A-Za-z0-9-]/g, '') || 'default';
    const count = Math.max(0, Math.floor(opts.count ?? 0));
    const deviceType = spec.deviceType ?? 'com.apple.CoreSimulator.SimDeviceType.iPhone-16';
    const runtime = spec.runtime ?? 'com.apple.CoreSimulator.SimRuntime.iOS-18-5';
    this.maxConcurrentBoots = Math.max(1, Math.min(8, Math.floor(spec.maxConcurrentBoots ?? spec.bootConcurrency ?? 3)));
    const templateUdid = spec.cleanTemplateUdid ?? spec.templateUdid;

    const out: Array<{ udid: string; name: string }> = [];
    let idx = 0;
    let attempts = 0;
    const maxAttempts = count * 6 + 12;

    while (out.length < count && attempts < maxAttempts) {
      attempts += 1;
      const candidateName = `WB-${label}-${idx}`;
      idx += 1;
      if (this.knownNames.has(candidateName)) continue;

      let createdName = candidateName;
      let udid = '';
      if (templateUdid) {
        const cl = await this.exec(['xcrun', 'simctl', 'clone', templateUdid, candidateName], { timeoutMs: 60_000 });
        if (cl.exitCode === 0) {
          udid = cl.stdout.trim().split(/\s+/)[0] ?? '';
        } else if (/already|exist|duplicate|name/i.test(cl.stderr)) {
          this.knownNames.add(candidateName);
          continue;
        }
      }

      if (!udid) {
        const cr = await this.exec(['xcrun', 'simctl', 'create', candidateName, deviceType, runtime], { timeoutMs: 60_000 });
        if (cr.exitCode !== 0) {
          // Name conflict or transient creation failure: bump suffix and keep provisioning without throwing.
          this.knownNames.add(candidateName);
          continue;
        }
        udid = cr.stdout.trim().split(/\s+/)[0] ?? '';
      }

      if (!udid) continue;
      this.knownNames.add(createdName);
      this.provisionedUdids.add(udid);
      out.push({ udid, name: createdName });
      this.registerDevice(createdName, udid, pool, deviceType, spec.runtime ?? runtime);
    }

    if (out.length < count) {
      throw new Error(`IosPool provision could only create ${out.length}/${count} devices after ${attempts} attempts`);
    }
    return out;
  }

  private registerDevice(name: string, udid: string, pool: string, deviceType: string, runtime: string): void {
    if (!this.deps.db) return;
    const repo = new DeviceRepo(this.deps.db);
    const target: DeviceTarget = {
      id: 'dev_' + udid.replace(/[^A-Za-z0-9_-]/g, '').slice(0, 32),
      platform: 'ios',
      kind: 'simulator',
      nativeId: udid,
      name,
      osVersion: '',
      runtimeOrImage: runtime,
      modelIdentifier: deviceType.split('.').pop() ?? '',
      ownedByWorkbench: true,
      poolId: pool,
      hostRunnerId: 'local',
      capabilities: computeDeviceCapabilities('ios', 'simulator'),
      labels: {},
      state: 'clean',
    };
    repo.upsertInventory([target]);
  }

  async bootMany(udids: readonly string[], opts: { maxConcurrent?: number } = {}): Promise<void> {
    const limit = Math.max(1, Math.min(this.maxConcurrentBoots, opts.maxConcurrent ?? this.maxConcurrentBoots));
    await runWithConcurrency(udids, limit, async (udid) => {
      await this.exec(['xcrun', 'simctl', 'boot', udid], { timeoutMs: 60_000 });
    });
  }

  async healthCheck(udid: string, opts: { autoReplace?: boolean; poolSpec?: IosPoolSpec } = {}): Promise<HealthCheckIosResult> {
    let healthy = true;
    let reason: string | undefined;

    if (this.deps.healthProbe) {
      const h = await this.deps.healthProbe(udid);
      healthy = h.ok;
      reason = h.reason;
    } else {
      const ls = await this.exec(['xcrun', 'simctl', 'list', 'devices', '--json'], { timeoutMs: 15_000 });
      if (ls.exitCode !== 0) {
        healthy = false;
        reason = 'simctl list devices failed during health check';
      } else {
        try {
          const parsed = JSON.parse(ls.stdout) as { devices?: Record<string, Array<{ udid: string; state: string }>> };
          let found: { udid: string; state: string } | undefined;
          for (const arr of Object.values(parsed.devices ?? {})) {
            const hit = (arr as Array<{ udid: string; state: string }>).find((d) => d.udid === udid);
            if (hit) { found = hit; break; }
          }
          if (!found || found.state !== 'Booted') {
            healthy = false;
            reason = `device not Booted (${found?.state ?? 'not-found'})`;
          }
        } catch {
          healthy = false;
          reason = 'simctl list JSON parse failed';
        }
      }

      if (healthy) {
        const bag = await this.exec([this.deps.baguetteBin ?? 'baguette', 'describe-ui', '--udid', udid, '--short'], { timeoutMs: 8000 });
        if (bag.exitCode !== 0) {
          healthy = false;
          reason = `baguette describe-ui probe failed (exit ${bag.exitCode})`;
        }
      }
    }

    if (healthy) return { udid, healthy: true, quarantined: false, replacementStarted: false };

    // Mark quarantined in broker (preferred, handles active lease handoff) and/or devices table directly.
    if (this.deps.broker) {
      this.deps.broker.quarantine(udid, reason ?? 'health check failed');
    } else if (this.deps.db) {
      this.deps.db.prepare("UPDATE devices SET state = 'quarantined', updated_at = ? WHERE native_id = ?").run(Date.now(), udid);
    }
    this.provisionedUdids.delete(udid);

    let replacementStarted = false;
    if (opts.autoReplace !== false) {
      replacementStarted = true;
      this.deps.onReplaceStarted?.(udid);
      const spec = opts.poolSpec ?? { poolId: 'default' };
      const p = this.provision({ poolSpec: spec, count: 1 })
        .then(() => undefined)
        .catch(() => undefined);
      this.replacements.push(p);
    }

    return { udid, healthy: false, ...(reason !== undefined ? { reason } : {}), quarantined: true, replacementStarted };
  }

  async waitForReplacements(): Promise<void> {
    while (this.replacements.length > 0) {
      const pending = this.replacements.splice(0);
      await Promise.all(pending);
    }
  }
}
