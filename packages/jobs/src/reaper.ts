import { isPidAlive, signalGroupSafely, isGroupAlive } from './process-group.js';

export interface ManagedProcessRecord {
  id: string;
  pid: number;
  pgid: number;
  processStartToken?: string;
  startedAt: number;
  timeoutMs: number;
  kind: string;
  /** True only if spawned by THIS live runner instance (safe to signal without cross-boot PID-reuse ambiguity). */
  ownedByThisInstance: boolean;
}

export interface ProcessReaperOptions {
  verifyStartToken?: (pid: number, token: string) => boolean;
  onReap?: (rec: ManagedProcessRecord, reason: string) => void;
}

export class ProcessReaper {
  private readonly records = new Map<string, ManagedProcessRecord>();
  private readonly opts: ProcessReaperOptions;

  constructor(opts: ProcessReaperOptions = {}) {
    this.opts = opts;
  }

  register(rec: ManagedProcessRecord): void {
    this.records.set(rec.id, { ...rec });
  }

  deregister(id: string): void {
    this.records.delete(id);
  }

  activeRecords(): ManagedProcessRecord[] {
    return [...this.records.values()];
  }

  get activeCount(): number {
    return this.records.size;
  }

  async reapOnce(now = Date.now(), graceMs = 300): Promise<{ checked: number; timedOutIds: string[] }> {
    const candidates = [...this.records.values()].filter((r) => now - r.startedAt > r.timeoutMs);
    const timedOutIds: string[] = [];

    for (const rec of candidates) {
      if (!rec.ownedByThisInstance) {
        // For records from a previous daemon lifetime, only signal if start token explicitly verified.
        if (!rec.processStartToken || !this.opts.verifyStartToken || !this.opts.verifyStartToken(rec.pid, rec.processStartToken)) {
          continue;
        }
      }
      if (!isPidAlive(rec.pid) && !isGroupAlive(rec.pgid)) {
        this.records.delete(rec.id);
        continue;
      }

      signalGroupSafely(rec.pgid, 'SIGTERM');
      await new Promise<void>((resolve) => {
        const t = setTimeout(resolve, graceMs);
        t.unref?.();
      });
      if (isGroupAlive(rec.pgid) || isPidAlive(rec.pid)) {
        signalGroupSafely(rec.pgid, 'SIGKILL');
      }
      this.records.delete(rec.id);
      timedOutIds.push(rec.id);
      this.opts.onReap?.(rec, 'timeout_reaper');
    }

    return { checked: this.records.size, timedOutIds };
  }
}
