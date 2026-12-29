import { describe, expect, it } from 'vitest';
import type { AgentDriver, AgentSessionHandle } from '@wb/contracts/agent';
import { CONSERVATIVE_CAPABILITIES } from '@wb/contracts/capabilities';
import { RunnerSessionHost } from '../src/session-host.js';
import { RunnerReceiptStore } from '../src/receipts.js';
import { EventSpool } from '../src/event-spool.js';
import { RunnerRemoteService } from '../src/service.js';
import { openRunnerLocalDatabase } from '../src/fence.js';
import { collectRunnerInventory } from '../src/recovery/runner-inventory.js';
import { reconcileRunnerState, applyReconcileActions, runReconcileCycle, type ReconcileAction } from '../src/recovery/remote-reconcile.js';
import { RunnerRegistry } from '../src/placement/registry.js';
import { placeRunner, type PlaceableRunner } from '../src/placement/policy.js';

function makeFakeDriver(openCounter?: { count: number }): AgentDriver {
  return {
    kind: 'omp-rpc',
    async probe() { return { ok: true, status: 'healthy', checkedAt: Date.now() }; },
    async open(spec) {
      if (openCounter) openCounter.count += 1;
      const bindingId = spec.bindingId ?? 'b-x';
      const listeners: Array<(e: unknown) => void> = [];
      void listeners;
      const handle: AgentSessionHandle = {
        bindingId,
        nativeRef: { sessionId: `sess-${bindingId}` },
        capabilities: CONSERVATIVE_CAPABILITIES,
        async send(input) { return { localPromptId: input.localPromptId ?? 'lp-1' }; },
        async steer() { return { kind: 'injected' }; },
        async interrupt() { return undefined; },
        async configure() { return { updatedAt: Date.now() }; },
        async respondToRequest() { return undefined; },
        async close() { return undefined; },
        subscribe() {
          return {
            async *[Symbol.asyncIterator]() {
              // Keep stream open until aborted via test driver close; emit one ready event.
              yield { type: 'runtime_ready', eventId: `ev-${bindingId}`, bindingId, nativeSeq: 1, occurredAt: Date.now() } as never;
              await new Promise<never>(() => undefined);
            },
          };
        },
      };
      return handle;
    },
  };
}

describe('runner inventory and Control remote reconcile', () => {
  it('listBindings is read-only and collectRunnerInventory aggregates bindings, receipts and spool ranges', async () => {
    const counter = { count: 0 };
    const host = new RunnerSessionHost({ driverResolver: () => makeFakeDriver(counter), principalId: 'runner-p1', generation: 3 });
    await host.handleMessage({
      type: 'session.open', callId: 'c1', bindingId: 'b-open', generation: 3, driverKind: 'omp-rpc', sessionSpec: { cwd: '/tmp' },
    });
    expect(counter.count).toBe(1);
    expect(host.listBindings().map((b) => b.bindingId)).toEqual(['b-open']);
    expect(host.listBindings()[0]).toMatchObject({ bindingId: 'b-open', sessionId: 'sess-b-open', runnerGeneration: 3 });
    // listBindings never mutates or opens sessions.
    host.listBindings();
    expect(counter.count).toBe(1);

    const db = openRunnerLocalDatabase(':memory:');
    const receipts = new RunnerReceiptStore(db);
    const spool = new EventSpool(db);
    receipts.claimOrGet('cmd-1', 'h1', 1);
    receipts.complete('cmd-1', { ok: true }, 'done');
    spool.append({ eventId: 'e1', channel: 'c', payload: { a: 1 } });
    spool.append({ eventId: 'e2', channel: 'c', payload: { a: 2 } });

    const inv = collectRunnerInventory(host, receipts, spool);
    expect(inv.runnerPrincipalId).toBe('runner-p1');
    expect(inv.runnerGeneration).toBe(3);
    expect(inv.receiptsHighWater).toEqual([{ commandId: 'cmd-1', state: 'done' }]);
    expect(inv.unackedEventRange.count).toBe(2);
    expect(inv.unackedEventRange.minSeq).toBe(1);
    db.close();
    await host.drain();
  });

  it('emits reconcile_receipt + mark_attempt_lost (no prompt rerun) when binding gone but receipt done', () => {
    const inventory = {
      runnerPrincipalId: 'runner-A', runnerGeneration: 2,
      activeBindings: [],
      receiptsHighWater: [{ commandId: 'cmd-finished', state: 'done' }],
      unackedEventRange: { minSeq: 0, maxSeq: 0, count: 0 },
      collectedAt: 1000,
    };
    const actions = reconcileRunnerState({
      controlView: {
        activeTasks: [{ taskId: 't-1', attemptId: 'att-1', bindingId: 'b-gone', commandId: 'cmd-finished', status: 'running' }],
      },
      inventory,
    });
    const types = actions.map((a) => a.type);
    expect(types).toContain('reconcile_receipt');
    expect(types).toContain('mark_attempt_lost');
    expect(types).not.toContain('rerun_prompt');
    expect(actions.some((a) => JSON.stringify(a).includes('resend_prompt'))).toBe(false);
    const mark = actions.find((a) => a.type === 'mark_attempt_lost')!;
    expect(mark.targetStatus).toBe('completed_via_receipt');

    // Without done receipt -> mark_attempt_lost interrupted_unknown without auto-rerun.
    const noReceipt = reconcileRunnerState({
      controlView: { activeTasks: [{ taskId: 't-2', attemptId: 'att-2', bindingId: 'b-lost', status: 'running' }] },
      inventory: { ...inventory, receiptsHighWater: [] },
    });
    expect(noReceipt.map((a) => a.type)).toEqual(['mark_attempt_lost']);
    expect(noReceipt[0].targetStatus).toBe('interrupted_unknown');
  });

  it('closes orphan sessions once, converges to zero actions, and dedupes command receipts on action replay', async () => {
    const db = openRunnerLocalDatabase(':memory:');
    const receipts = new RunnerReceiptStore(db);
    const spool = new EventSpool(db);
    let closeHandlerCalls = 0;

    const host = new RunnerSessionHost({ driverResolver: () => makeFakeDriver(), principalId: 'runner-B', generation: 1 });
    await host.handleMessage({
      type: 'session.open', callId: 'open-orphan', bindingId: 'b-orphan', generation: 1, driverKind: 'omp-rpc', sessionSpec: { cwd: '/tmp' },
    });
    expect(host.listBindings()).toHaveLength(1);

    const service = new RunnerRemoteService({
      receipts, spool,
      handlers: new Map([
        ['session.close', async (params) => {
          closeHandlerCalls += 1;
          const p = params as { bindingId: string };
          await host.closeBinding(p.bindingId, 'reconcile_close_orphan');
          return { closed: true, bindingId: p.bindingId };
        }],
      ]),
    });

    const inventory = collectRunnerInventory(host, receipts, spool);
    const controlView = {
      cancelledTaskIds: ['task-cancelled'],
      activeTasks: [{ taskId: 'task-cancelled', bindingId: 'b-orphan', status: 'cancelled' }],
    };
    const actions = reconcileRunnerState({ controlView, inventory });
    expect(actions.map((a) => a.type)).toEqual(['close_orphan_session']);

    const closeSession = async (action: ReconcileAction, deterministicCommandId: string) => {
      await service.handleCommand({
        commandId: deterministicCommandId,
        method: 'session.close',
        params: { bindingId: action.bindingId },
        payloadHash: action.actionId,
        fencingToken: 1,
      });
    };

    const first = await applyReconcileActions(actions, { closeSession });
    expect(first.appliedCount).toBe(1);
    expect(closeHandlerCalls).toBe(1);
    expect(host.listBindings()).toHaveLength(0);

    // Replay exact same action batch: receipts dedupe -> close handler still 1 call.
    await applyReconcileActions(actions, { closeSession });
    expect(closeHandlerCalls).toBe(1);

    // Recompute after convergence (and spool acked) -> zero actions at all.
    spool.ack(100_000);
    const inventory2 = collectRunnerInventory(host, receipts, spool);
    const nextActions = reconcileRunnerState({ controlView, inventory: inventory2 });
    expect(nextActions).toHaveLength(0);

    db.close();
  });

  it('marks runner reconciling in registry so placement cannot assign work until reconcile completes', async () => {
    let now = 1000;
    const registry = new RunnerRegistry({ now: () => now });
    registry.upsertHeartbeat('runner-C', {
      runnerGeneration: 1,
      labels: { os: 'darwin', platforms: ['ios'], tags: [] } as never,
      activeSlots: 0,
      maxConcurrentJobs: 2,
    });

    const pool: PlaceableRunner[] = registry.listRunners().map((r) => ({
      runnerId: r.runnerId, status: r.status, labels: r.labels, activeSlots: r.activeSlots, maxConcurrentJobs: r.maxConcurrentJobs,
    }));
    expect(pool[0].status).toBe('online');
    expect(placeRunner({ requirement: { os: 'darwin', platforms: ['ios'] }, runners: pool }).decision).toBe('assigned');

    const inventory = {
      runnerPrincipalId: 'runner-C', runnerGeneration: 1,
      activeBindings: [], receiptsHighWater: [], unackedEventRange: { minSeq: 0, maxSeq: 0, count: 0 }, collectedAt: 1000,
    };

    let placementDuring: string | null = null;
    const cycle = await runReconcileCycle({
      controlView: {}, inventory, registry, runnerId: 'runner-C',
      executorCtx: {
        closeSession: () => {
          const cur = registry.get('runner-C')!;
          placementDuring = placeRunner({
            requirement: { os: 'darwin', platforms: ['ios'] },
            runners: [{ runnerId: cur.runnerId, status: cur.status, labels: cur.labels, activeSlots: cur.activeSlots, maxConcurrentJobs: cur.maxConcurrentJobs }],
          }).decision;
        },
      },
    });
    void cycle;
    // Force an action so closeSession callback runs during cycle.
    const orphanInv = { ...inventory, activeBindings: [{ bindingId: 'b-1', sessionId: 's1', state: 'idle' as const, lastBindingSeq: 0 }] };
    await runReconcileCycle({
      controlView: {}, inventory: orphanInv, registry, runnerId: 'runner-C',
      executorCtx: {
        closeSession: () => {
          const cur = registry.get('runner-C')!;
          placementDuring = placeRunner({
            requirement: { os: 'darwin', platforms: ['ios'] },
            runners: [{ runnerId: cur.runnerId, status: cur.status, labels: cur.labels, activeSlots: cur.activeSlots, maxConcurrentJobs: cur.maxConcurrentJobs }],
          }).decision;
        },
      },
    });
    expect(placementDuring).toBe('queued');
    expect(registry.get('runner-C')!.status).toBe('online');
  });

  it('adopts healthy active sessions, emits resend_spooled_events and closes old generation leftovers', () => {
    const baseInv = {
      runnerPrincipalId: 'r-g', runnerGeneration: 5,
      activeBindings: [
        { bindingId: 'b-healthy', sessionId: 's1', state: 'idle', lastBindingSeq: 3 },
        { bindingId: 'b-old-gen', sessionId: 's2', state: 'idle', lastBindingSeq: 1 },
      ],
      receiptsHighWater: [],
      unackedEventRange: { minSeq: 4, maxSeq: 12, count: 5 },
      collectedAt: 1,
    };
    const actions = reconcileRunnerState({
      controlView: {
        activeTasks: [
          { taskId: 't-healthy', bindingId: 'b-healthy', status: 'running', runnerGeneration: 5 },
          { taskId: 't-old', bindingId: 'b-old-gen', status: 'running', runnerGeneration: 4 },
        ],
      },
      inventory: baseInv,
      leaseCheck: ({ bindingId }) => bindingId !== 'b-old-gen',
    });
    expect(actions.some((a) => a.type === 'adopt_session' && a.bindingId === 'b-healthy')).toBe(true);
    expect(actions.some((a) => a.type === 'close_orphan_session' && a.bindingId === 'b-old-gen')).toBe(true);
    expect(actions.some((a) => a.type === 'resend_spooled_events' && a.minSeq === 4 && a.maxSeq === 12 && a.count === 5)).toBe(true);

    // Deterministic actionIds across repeated pure calls.
    const again = reconcileRunnerState({
      controlView: {
        activeTasks: [
          { taskId: 't-healthy', bindingId: 'b-healthy', status: 'running', runnerGeneration: 5 },
          { taskId: 't-old', bindingId: 'b-old-gen', status: 'running', runnerGeneration: 4 },
        ],
      },
      inventory: baseInv,
      leaseCheck: ({ bindingId }) => bindingId !== 'b-old-gen',
    });
    expect(again.map((a) => a.actionId)).toEqual(actions.map((a) => a.actionId));
    
  });
});
