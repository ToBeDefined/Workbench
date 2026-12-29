import type { RunnerLabels } from './policy.js';

export type RunnerStatus = 'online' | 'draining' | 'quarantined' | 'offline' | 'reconciling';

export interface RunnerRecord {
  runnerId: string;
  principalId: string;
  status: RunnerStatus;
  labels: RunnerLabels & Record<string, unknown>;
  capabilities?: Record<string, unknown>;
  activeSlots: number;
  maxConcurrentJobs: number;
  runnerGeneration: number;
  lastHeartbeatAt: number;
  lastSeq: number;
  updatedAt: number;
}

export interface RunnerHeartbeatInfo {
  labels?: Partial<RunnerLabels> | undefined;
  runnerGeneration?: number | undefined;
  activeSlots?: number | undefined;
  maxConcurrentJobs?: number | undefined;
  seq?: number | undefined;
  status?: RunnerStatus | undefined;
}

export interface RunnerRegistryOptions {
  now?: (() => number) | undefined;
  onChange?: ((records: RunnerRecord[]) => void) | undefined;
  initialRunners?: RunnerRecord[] | undefined;
}

export class RunnerRegistry {
  private readonly runners = new Map<string, RunnerRecord>();
  private readonly nowFn: () => number;
  private readonly onChange?: ((records: RunnerRecord[]) => void) | undefined;

  constructor(options: RunnerRegistryOptions = {}) {
    this.nowFn = options.now ?? Date.now;
    this.onChange = options.onChange;
    for (const r of options.initialRunners ?? []) {
      this.runners.set(r.runnerId, { ...r, labels: { ...r.labels } });
    }
  }

  get size(): number {
    return this.runners.size;
  }

  private notify(): void {
    this.onChange?.(this.listRunners());
  }

  upsertHeartbeat(principalId: string, info: RunnerHeartbeatInfo): { applied: boolean; reason?: string; runner: RunnerRecord } {
    const existing = this.runners.get(principalId);
    const gen = Number(info.runnerGeneration ?? existing?.runnerGeneration ?? 1);
    const now = this.nowFn();

    if (existing) {
      if (gen < existing.runnerGeneration) {
        return { applied: false, reason: 'stale_generation', runner: { ...existing } };
      }
      if (gen === existing.runnerGeneration && typeof info.seq === 'number' && info.seq < existing.lastSeq) {
        return { applied: false, reason: 'stale_seq', runner: { ...existing } };
      }
    }

    const labels = { ...existing?.labels, ...info.labels } as RunnerLabels & Record<string, unknown>;
    const maxJobs = Number(info.maxConcurrentJobs ?? labels.maxConcurrentJobs ?? existing?.maxConcurrentJobs ?? 1);

    // Heartbeats never clear quarantined/draining/reconciling state implicitly.
    const nextStatus: RunnerStatus = info.status ?? (existing && existing.status !== 'online' ? existing.status : 'online');

    const record: RunnerRecord = {
      runnerId: principalId,
      principalId,
      status: nextStatus,
      labels,
      ...(existing?.capabilities ? { capabilities: existing.capabilities } : {}),
      activeSlots: Math.max(0, Number(info.activeSlots ?? existing?.activeSlots ?? 0)),
      maxConcurrentJobs: Number.isFinite(maxJobs) && maxJobs > 0 ? Math.floor(maxJobs) : 1,
      runnerGeneration: gen,
      lastHeartbeatAt: now,
      lastSeq: Number(info.seq ?? (gen === existing?.runnerGeneration ? (existing?.lastSeq ?? 0) + 1 : 0)),
      updatedAt: now,
    };
    this.runners.set(principalId, record);
    this.notify();
    return { applied: true, runner: { ...record } };
  }

  setStatus(runnerId: string, status: RunnerStatus): boolean {
    const existing = this.runners.get(runnerId) ?? this.findByPrincipal(runnerId);
    if (!existing) return false;
    existing.status = status;
    existing.updatedAt = this.nowFn();
    this.notify();
    return true;
  }

  updateSlots(runnerId: string, activeSlots: number): boolean {
    const existing = this.runners.get(runnerId) ?? this.findByPrincipal(runnerId);
    if (!existing) return false;
    existing.activeSlots = Math.max(0, Math.floor(activeSlots));
    existing.updatedAt = this.nowFn();
    this.notify();
    return true;
  }

  private findByPrincipal(principalId: string): RunnerRecord | undefined {
    for (const r of this.runners.values()) if (r.principalId === principalId) return r;
    return undefined;
  }

  get(runnerId: string): RunnerRecord | undefined {
    const r = this.runners.get(runnerId) ?? this.findByPrincipal(runnerId);
    return r ? { ...r, labels: { ...r.labels } } : undefined;
  }

  listRunners(): RunnerRecord[] {
    return Array.from(this.runners.values()).map((r) => ({ ...r, labels: { ...r.labels } }));
  }

  expireStaleRunners(now = this.nowFn(), ttlMs = 30_000): string[] {
    const expired: string[] = [];
    for (const r of this.runners.values()) {
      if (r.status === 'online' && now - r.lastHeartbeatAt > ttlMs) {
        r.status = 'offline';
        r.updatedAt = now;
        expired.push(r.runnerId);
      }
    }
    if (expired.length > 0) this.notify();
    return expired;
  }
}

export function createRunnerRegistry(options?: RunnerRegistryOptions): RunnerRegistry {
  return new RunnerRegistry(options);
}
