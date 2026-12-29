import { matchesDeviceRequirement, DeviceTargetSchema, DeviceRequirementSchema } from '@wb/contracts/devices';
import type { DeviceTarget, DeviceRequirement } from '@wb/contracts/devices';

export function compareOsVersions(a: string, b: string): number {
  const pa = String(a || '').split('.').map((n) => Number.parseInt(n, 10) || 0);
  const pb = String(b || '').split('.').map((n) => Number.parseInt(n, 10) || 0);
  const len = Math.max(pa.length, pb.length);
  for (let i = 0; i < len; i++) {
    const va = pa[i] ?? 0;
    const vb = pb[i] ?? 0;
    if (va !== vb) return va < vb ? -1 : 1;
  }
  return 0;
}

export function matchesRequirementWithOs(target: DeviceTarget, reqInput: DeviceRequirement | Record<string, unknown>): boolean {
  const requirement = DeviceRequirementSchema.parse(reqInput);
  if (!matchesDeviceRequirement(target, requirement)) return false;
  if (requirement.minOsVersion) {
    if (!target.osVersion || compareOsVersions(target.osVersion, requirement.minOsVersion) < 0) return false;
  }
  if (target.state === 'quarantined' || target.state === 'offline') return false;
  return true;
}

export function selectCandidateDevices(devices: readonly DeviceTarget[], requirementInput: DeviceRequirement | Record<string, unknown>): DeviceTarget[] {
  const requirement = DeviceRequirementSchema.parse(requirementInput);
  const matched = devices
    .map((d) => DeviceTargetSchema.parse(d))
    .filter((d) => matchesRequirementWithOs(d, requirement));

  return matched.sort((a, b) => {
    // Prefer owned WB pool devices, then warm clean devices, then name order for determinism.
    const aOwned = a.ownedByWorkbench ? 0 : 1;
    const bOwned = b.ownedByWorkbench ? 0 : 1;
    if (aOwned !== bOwned) return aOwned - bOwned;
    const aClean = a.state === 'clean' ? 0 : 1;
    const bClean = b.state === 'clean' ? 0 : 1;
    if (aClean !== bClean) return aClean - bClean;
    return a.name.localeCompare(b.name);
  });
}

export interface QueueTicket<TReq = unknown> {
  ticketId: string;
  seq: number;
  priority: number;
  requirement: TReq;
  createdAt: number;
  enqueuedAt: number;
}

export class FairTicketQueue<TReq = unknown, TResult = unknown> {
  private seq = 0;
  private readonly tickets: Array<QueueTicket<TReq> & {
    run: () => Promise<TResult | null>;
    resolve: (value: TResult) => void;
    reject: (err: unknown) => void;
    cancelled: boolean;
  }> = [];
  private draining = false;
  private drainAgain = false;

  enqueue(ticket: Omit<QueueTicket<TReq>, 'seq' | 'createdAt' | 'enqueuedAt'> & { createdAt?: number; enqueuedAt?: number }, run: () => Promise<TResult | null>): { ticket: QueueTicket<TReq>; promise: Promise<TResult>; cancel: () => void } {
    const seq = ++this.seq;
    const fullTicket: QueueTicket<TReq> = {
      ticketId: ticket.ticketId,
      seq,
      priority: ticket.priority ?? 0,
      requirement: ticket.requirement,
      createdAt: ticket.createdAt ?? Date.now(),
      enqueuedAt: Date.now(),
    };
    let cancelFn: () => void = () => {};
    const promise = new Promise<TResult>((resolve, reject) => {
      const entry = {
        ...fullTicket,
        run,
        resolve,
        reject,
        cancelled: false,
      };
      cancelFn = () => {
        entry.cancelled = true;
        const idx = this.tickets.indexOf(entry);
        if (idx >= 0) this.tickets.splice(idx, 1);
        reject(new DeviceQueueCancelledError(fullTicket.ticketId));
      };
      this.tickets.push(entry);
    });
    return { ticket: fullTicket, promise, cancel: cancelFn };
  }

  get size(): number {
    return this.tickets.filter((t) => !t.cancelled).length;
  }

  orderedTicketIds(): string[] {
    return this.tickets
      .filter((t) => !t.cancelled)
      .sort((a, b) => (b.priority !== a.priority ? b.priority - a.priority : a.seq - b.seq))
      .map((t) => t.ticketId);
  }

  remove(ticketId: string): void {
    const idx = this.tickets.findIndex((t) => t.ticketId === ticketId);
    if (idx >= 0) {
      this.tickets[idx].cancelled = true;
      this.tickets.splice(idx, 1);
    }
  }

  async drain(): Promise<void> {
    if (this.draining) {
      this.drainAgain = true;
      return;
    }
    this.draining = true;
    try {
      do {
        this.drainAgain = false;
        const ordered = [...this.tickets]
          .filter((t) => !t.cancelled)
          .sort((a, b) => (b.priority !== a.priority ? b.priority - a.priority : a.seq - b.seq));
        let progressed = false;
        for (const t of ordered) {
          if (t.cancelled) continue;
          let value: TResult | null = null;
          try {
            value = await t.run();
          } catch {
            value = null;
          }
          if (value !== null) {
            this.remove(t.ticketId);
            t.resolve(value);
            progressed = true;
          }
        }
        if (progressed) this.drainAgain = true;
      } while (this.drainAgain);
    } finally {
      this.draining = false;
    }
  }

  rejectAll(err: unknown): void {
    const pending = [...this.tickets];
    this.tickets.length = 0;
    for (const t of pending) {
      t.cancelled = true;
      t.reject(err);
    }
  }
}

export class DeviceQueueCancelledError extends Error {
  readonly ticketId: string;
  constructor(ticketId: string) {
    super(`Device lease ticket ${ticketId} was cancelled`);
    this.name = 'DeviceQueueCancelledError';
    this.ticketId = ticketId;
  }
}

export class DeviceScheduler {
  selectCandidates(devices: readonly DeviceTarget[], requirement: DeviceRequirement | Record<string, unknown>): DeviceTarget[] {
    return selectCandidateDevices(devices, requirement);
  }
}
