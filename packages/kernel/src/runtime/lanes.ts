export const LANE_NAMES = ['cancel', 'control', 'agent', 'build', 'verify', 'delivery', 'cleanup'] as const;
export type LaneName = (typeof LANE_NAMES)[number];

export const DEFAULT_LANE_CONCURRENCY: Readonly<Record<string, number>> = Object.freeze({
  cancel: 4,
  control: 8,
  agent: 4,
  build: 2,
  verify: 2,
  delivery: 2,
  cleanup: 2,
});

export class LaneRegistry {
  private readonly limits = new Map<string, number>();
  private readonly running = new Map<string, number>();

  constructor(overrides?: Record<string, number>) {
    for (const l of LANE_NAMES) {
      const v = overrides?.[l] ?? DEFAULT_LANE_CONCURRENCY[l] ?? 2;
      this.limits.set(l, Math.max(1, v));
    }
    if (overrides) {
      for (const [k, v] of Object.entries(overrides)) {
        if (!this.limits.has(k)) this.limits.set(k, Math.max(1, v));
      }
    }
  }

  listLanes(): string[] {
    return [...this.limits.keys()];
  }

  limit(lane: string): number {
    return this.limits.get(lane) ?? 2;
  }

  runningCount(lane: string): number {
    return this.running.get(lane) ?? 0;
  }

  availableSlots(lane: string): number {
    return Math.max(0, this.limit(lane) - this.runningCount(lane));
  }

  tryAcquire(lane: string): boolean {
    const avail = this.availableSlots(lane);
    if (avail <= 0) return false;
    this.running.set(lane, this.runningCount(lane) + 1);
    return true;
  }

  release(lane: string): void {
    this.running.set(lane, Math.max(0, this.runningCount(lane) - 1));
  }
}
