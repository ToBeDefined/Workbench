import { systemClock, type Clock } from '@wb/contracts/clock';
import { ERROR_CODES } from '@wb/contracts/errors';
import type {
  CommitCommandCallback,
  EffectHandler,
  EffectIntent,
  EffectResult,
  OutboxItemLike,
  OutboxSourcePort,
} from '../ports.js';
import { LANE_NAMES, LaneRegistry } from './lanes.js';

export type DelayFn = (ms: number, signal?: AbortSignal) => Promise<void>;

const defaultDelay: DelayFn = (ms, signal) =>
  new Promise<void>((resolve) => {
    if (signal?.aborted) {
      resolve();
      return;
    }
    const timer = setTimeout(() => {
      cleanup();
      resolve();
    }, ms);
    if (typeof timer === 'object' && timer !== null && 'unref' in timer) {
      (timer as { unref: () => void }).unref();
    }
    const onAbort = () => {
      clearTimeout(timer);
      cleanup();
      resolve();
    };
    const cleanup = () => {
      signal?.removeEventListener('abort', onAbort);
    };
    signal?.addEventListener('abort', onAbort, { once: true });
  });

export interface OutboxDispatcherOptions {
  outbox: OutboxSourcePort;
  handlers: Record<string, EffectHandler>;
  laneConcurrency?: Record<string, number>;
  lanes?: string[];
  workerId?: string;
  clock?: Clock;
  delayFn?: DelayFn;
  leaseMs?: number;
  effectTimeoutMs?: number;
  idleSleepMs?: number;
  commitCommand?: CommitCommandCallback;
  isGenerationCurrent?: (item: OutboxItemLike) => boolean | Promise<boolean>;
  onWarning?: (message: string, meta?: unknown) => void;
  emitSuccessCommands?: boolean;
}

export interface DispatcherMetrics {
  succeeded: number;
  failed: number;
  skippedStale: number;
  ticks: number;
}

export class OutboxDispatcher {
  private readonly opts: OutboxDispatcherOptions;
  private readonly lanes: LaneRegistry;
  private readonly clock: Clock;
  private readonly delayFn: DelayFn;
  private readonly workerId: string;
  private readonly laneNames: string[];
  private readonly inFlight = new Set<Promise<void>>();
  private readonly itemControllers = new Set<AbortController>();
  private readonly laneLoopAbort = new AbortController();
  private readonly laneLoops: Promise<void>[] = [];
  private running = false;

  readonly metrics: DispatcherMetrics = { succeeded: 0, failed: 0, skippedStale: 0, ticks: 0 };

  constructor(opts: OutboxDispatcherOptions) {
    this.opts = opts;
    this.lanes = new LaneRegistry(opts.laneConcurrency);
    this.clock = opts.clock ?? systemClock;
    this.delayFn = opts.delayFn ?? defaultDelay;
    this.workerId = opts.workerId ?? 'dispatcher-1';
    this.laneNames = opts.lanes ? [...opts.lanes] : [...LANE_NAMES];
  }

  get inFlightCount(): number {
    return this.inFlight.size;
  }

  get laneRegistry(): LaneRegistry {
    return this.lanes;
  }

  /** Non-blocking batch starter: launches up to available lane slots and returns their promises. */
  launchBatchOnce(lane?: string): Promise<void>[] {
    this.metrics.ticks++;
    const targetLanes = lane ? [lane] : this.laneNames;
    const launched: Promise<void>[] = [];

    for (const ln of targetLanes) {
      const slots = this.lanes.availableSlots(ln);
      if (slots <= 0) continue;
      const items = this.opts.outbox.claim({
        lane: ln,
        workerId: this.workerId,
        limit: slots,
        leaseMs: this.opts.leaseMs ?? 30_000,
        now: this.clock.now(),
      });

      for (const item of items) {
        if (!this.lanes.tryAcquire(ln)) {
          // Slot vanished unexpectedly (should not happen synchronously); release lease back to pending
          try {
            this.opts.outbox.release?.(item.id, this.workerId);
          } catch {}
          continue;
        }
        const p = this.executeOneSafely(item, ln)
          .catch((err) => {
            this.opts.onWarning?.(`unexpected escaped dispatcher error: ${String(err)}`);
          })
          .finally(() => {
            this.lanes.release(ln);
            this.inFlight.delete(p);
          });
        this.inFlight.add(p);
        launched.push(p);
      }
    }
    return launched;
  }

  async tickOnce(opts?: { lane?: string }): Promise<number> {
    const launched = this.launchBatchOnce(opts?.lane);
    return launched.length;
  }

  async awaitIdle(): Promise<void> {
    while (this.inFlight.size > 0) {
      await Promise.allSettled([...this.inFlight]);
    }
  }

  private async executeOneSafely(item: OutboxItemLike, lane: string): Promise<void> {
    const controller = new AbortController();
    this.itemControllers.add(controller);
    try {
      // Generation fencing pre-check before invoking side effects
      if (this.opts.isGenerationCurrent) {
        const current = await this.opts.isGenerationCurrent(item);
        if (!current) {
          this.metrics.skippedStale++;
          try {
            if (this.opts.outbox.complete) this.opts.outbox.complete(item.id, this.workerId, item.generation);
            else this.opts.outbox.release?.(item.id, this.workerId);
          } catch {}
          return;
        }
      }

      const handler = this.opts.handlers[item.kind];
      if (!handler) {
        await this.reportFailure(item, `no EffectHandler registered for kind '${item.kind}'`, undefined, false);
        return;
      }

      const effectInput: EffectIntent & { outboxId?: string; attempts?: number } = {
        kind: item.kind,
        lane: item.lane,
        dedupeKey: item.dedupeKey,
        generation: item.generation,
        payload: (item.payload && typeof item.payload === 'object' ? (item.payload as Record<string, unknown>) : { value: item.payload }),
        outboxId: item.id,
        attempts: item.attempts,
      };
      if (item.runId) effectInput.runId = item.runId;
      if (item.workUnitId) effectInput.workUnitId = item.workUnitId;

      const timeoutMs = this.opts.effectTimeoutMs ?? 120_000;
      let timedOut = false;
      const timeoutPromise = this.delayFn(timeoutMs, controller.signal).then(() => {
        timedOut = true;
        throw new Error(`effect timeout after ${timeoutMs}ms for outbox ${item.id}`);
      });

      try {
        const result = await Promise.race([handler(effectInput, controller.signal), timeoutPromise]);
        controller.abort(); // stops pending timeout timer immediately
        if (result.ok) {
          try {
            this.opts.outbox.complete?.(item.id, this.workerId, item.generation);
          } catch (e) {
            this.opts.onWarning?.(`completeOutbox failed (stale lease?) for ${item.id}: ${String(e)}`);
          }
          this.metrics.succeeded++;
          if (this.opts.emitSuccessCommands && result.command) {
            await this.safeCommit(result.command.type, {
              ...result.command.payload,
              outboxId: item.id,
              runId: item.runId ?? undefined,
            });
          } else if (result.command) {
            await this.safeCommit(result.command.type, {
              ...result.command.payload,
              outboxId: item.id,
            });
          }
        } else {
          await this.reportFailure(item, result.errorMessage ?? 'effect handler returned ok=false', result.errorCode, result.retryable ?? true, result.reasonCode);
        }
      } catch (err) {
        controller.abort();
        const msg = timedOut ? `effect timeout after ${timeoutMs}ms` : err instanceof Error ? err.message : String(err);
        const retryable = true; // timeouts/retries always reconcile via idempotent command receipts
        await this.reportFailure(item, msg, timedOut ? ERROR_CODES.TIMEOUT : undefined, retryable);
      }
    } catch (outerErr) {
      // Last-resort guard: never allow rejection to escape outbox worker
      this.opts.onWarning?.(`outer guard caught error in outbox worker ${item.id}: ${String(outerErr)}`);
    } finally {
      controller.abort();
      this.itemControllers.delete(controller);
    }
  }

  private async reportFailure(item: OutboxItemLike, errorMessage: string, errorCode?: string, retryable = true, reasonCode?: string): Promise<void> {
    const summary = errorMessage.slice(0, 512);
    this.metrics.failed++;
    try {
      this.opts.outbox.fail?.({
        id: item.id,
        leaseOwner: this.workerId,
        expectedGeneration: item.generation,
        error: summary,
        retryable,
      });
    } catch (e) {
      this.opts.onWarning?.(`outbox.fail call threw (likely stale lease ${item.id}): ${String(e)}`);
    }

    const payload: Record<string, unknown> = {
      outboxId: item.id,
      kind: item.kind,
      dedupeKey: item.dedupeKey,
      error: summary,
      retryable,
    };
    if (item.runId) payload.runId = item.runId;
    if (errorCode) payload.errorCode = errorCode;
    if (reasonCode) payload.reasonCode = reasonCode;

    await this.safeCommit('effect_failed', payload);
  }

  private async safeCommit(type: string, payload: Record<string, unknown>): Promise<void> {
    if (!this.opts.commitCommand) return;
    // Strip undefined values for deterministic payload
    const clean: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(payload)) if (v !== undefined) clean[k] = v;
    try {
      await this.opts.commitCommand({
        commandId: `eff_${type}_${clean.outboxId ?? 'x'}_${this.metrics.failed}_${clean.generation ?? ''}`,
        type,
        payload: clean,
        issuedAt: this.clock.now(),
        principal: 'outbox-dispatcher',
      });
    } catch (err) {
      this.opts.onWarning?.(`commitCommand callback failed for ${type}: ${String(err)}`);
    }
  }

  start(): void {
    if (this.running) return;
    this.running = true;
    for (const lane of this.laneNames) {
      const loop = this.laneLoop(lane);
      this.laneLoops.push(loop);
    }
  }

  private async laneLoop(lane: string): Promise<void> {
    while (this.running && !this.laneLoopAbort.signal.aborted) {
      let batch: Promise<void>[] = [];
      try {
        batch = this.launchBatchOnce(lane);
      } catch (err) {
        this.opts.onWarning?.(`claimOutbox failed for lane ${lane}: ${String(err)}`);
      }
      if (batch.length === 0) {
        await this.delayFn(this.opts.idleSleepMs ?? 20, this.laneLoopAbort.signal).catch(() => {});
      } else {
        await Promise.allSettled(batch);
      }
    }
  }

  async stop(graceMs = 2000): Promise<void> {
    this.running = false;
    this.laneLoopAbort.abort();
    for (const c of this.itemControllers) c.abort();
    await Promise.race([
      Promise.allSettled([...this.laneLoops, ...this.inFlight]).then(() => undefined),
      this.delayFn(graceMs).then(() => undefined),
    ]);
    this.laneLoops.length = 0;
  }
}

export function isEffectResultLike(v: unknown): v is EffectResult {
  return !!v && typeof v === 'object' && typeof (v as { ok?: unknown }).ok === 'boolean';
}
