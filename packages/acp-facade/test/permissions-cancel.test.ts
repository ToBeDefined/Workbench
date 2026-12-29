import { PassThrough, Readable, Writable } from 'node:stream';
import { afterEach, describe, expect, it } from 'vitest';
import { client, ndJsonStream } from '@agentclientprotocol/sdk';
import {
  FacadePermissionRouter,
  pickAllowOnceOptionId,
} from '../src/permissions.js';
import type {
  ApprovalBrokerPortLike,
  BrokerHandleLike,
  BrokerOutcomeLike,
  PermissionNotice,
  PermissionOptionLike,
} from '../src/permissions.js';
import { PromptTurnEngine } from '../src/prompts.js';
import { AcpFacadeStdioServer } from '../src/stdio-server.js';

class FakeApprovalBroker implements ApprovalBrokerPortLike {
  handles: Array<{
    gateId: string;
    resolveOutcome: (o: BrokerOutcomeLike) => void;
    cancelledWith: string[];
  }> = [];
  completeCalls: Array<{ gateId: string; choice: string; sourceEndpoint?: string }> = [];
  cancelThreadCalls: Array<{ threadId: string; reason?: string }> = [];
  private seq = 0;

  async openApproval(spec: Record<string, unknown> & { title: string }): Promise<BrokerHandleLike> {
    this.seq += 1;
    const gateId = `gate_fake_${this.seq}`;
    let resolveOutcome!: (o: BrokerOutcomeLike) => void;
    const outcome = new Promise<BrokerOutcomeLike>((r) => { resolveOutcome = r; });
    const cancelledWith: string[] = [];
    const rec = { gateId, resolveOutcome, cancelledWith };
    this.handles.push(rec);
    return {
      gateId,
      requestId: spec.requestId as string | undefined,
      outcome,
      isSettled: () => false,
      cancel: async (reason?: string) => {
        cancelledWith.push(reason ?? 'cancelled');
      },
    };
  }

  resolveFromWeb(gateId: string, choice: string): void {
    const h = this.handles.find((x) => x.gateId === gateId);
    h?.resolveOutcome({ outcome: /allow/.test(choice) ? 'allow_once' : 'reject', choice, actorPrincipalId: 'web-user' });
  }

  async completeApproval(input: { gateId: string; choice: string; sourceEndpoint?: string }): Promise<unknown> {
    this.completeCalls.push({ gateId: input.gateId, choice: input.choice, ...(input.sourceEndpoint !== undefined ? { sourceEndpoint: input.sourceEndpoint } : {}) });
    return { ok: true };
  }

  async cancelPendingForThread(threadId: string, reason?: string): Promise<unknown> {
    this.cancelThreadCalls.push({ threadId, ...(reason !== undefined ? { reason } : {}) });
    return { cancelled: 1 };
  }
}

const cleanups: Array<() => void | Promise<void>> = [];
afterEach(async () => {
  while (cleanups.length) await cleanups.pop()!();
});

const STD_OPTS: PermissionOptionLike[] = [
  { optionId: 'opt-always', kind: 'allow_always', name: 'Always allow' },
  { optionId: 'opt-once', kind: 'allow_once', name: 'Allow once' },
  { optionId: 'opt-rej-always', kind: 'reject_always', name: 'Reject always' },
  { optionId: 'opt-rej', kind: 'reject_once', name: 'Reject once' },
];

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

describe('M2-FAC-03 Facade permission routing & once-only settlement', () => {
  it('policy allow auto-responds allow_once with notice and no dialog, never allow_always; policy deny picks reject_once or cancelled', async () => {
    const notices: PermissionNotice[] = [];
    const broker = new FakeApprovalBroker();
    const router = new FacadePermissionRouter({
      policyEvaluator: (req) => ({ decision: req.toolKind === 'danger' ? 'deny' : req.toolKind === 'read' ? 'allow' : 'ask_user', reasonCode: 'test_rule' }),
      approvalBroker: broker,
      getOnlineController: () => ({ connId: 'ctrl-online' }),
      sendControllerRequest: async () => { throw new Error('popup must NOT be called for auto allow/deny'); },
      onNotice: (n) => notices.push(n),
    });
    cleanups.push(() => router.dispose());

    const r1 = await router.handlePermissionRequest({ threadId: 't1', toolKind: 'read', options: STD_OPTS });
    expect(r1).toEqual({ outcome: 'selected', optionId: 'opt-once' });
    expect(notices[0]!.type).toBe('auto_allow');

    expect(pickAllowOnceOptionId(STD_OPTS)).toBe('opt-once');
    expect(pickAllowOnceOptionId([{ optionId: 'a', kind: 'allow_always' }])).toBeNull();

    const rDeny = await router.handlePermissionRequest({ threadId: 't1', toolKind: 'danger', options: STD_OPTS });
    expect(rDeny).toEqual({ outcome: 'selected', optionId: 'opt-rej' });
    const rDenyOnlyAlways = await router.handlePermissionRequest({
      threadId: 't1',
      toolKind: 'danger',
      options: [{ optionId: 'ra', kind: 'reject_always' }],
    });
    expect(rDenyOnlyAlways).toEqual({ outcome: 'cancelled' });

    // allow but ONLY allow_always offered -> does NOT auto-pick allow_always; falls through to ask_user path (here no broker handle? broker exists -> pending)
    const brokerCountBefore = broker.handles.length;
    void router.handlePermissionRequest({
      threadId: 't1',
      toolKind: 'read',
      options: [{ optionId: 'only-always', kind: 'allow_always' }],
    });
    await sleep(20);
    expect(broker.handles.length).toBe(brokerCountBefore + 1);
    expect(notices.some((n) => n.type === 'auto_allow' && n.optionId === 'only-always')).toBe(false);
  });

  it('ask_user to online controller via real ACP session/request_permission over stdio validates against official client schema and syncs broker gate', async () => {
    const c2s = new PassThrough();
    const s2c = new PassThrough();
    cleanups.push(() => { c2s.destroy(); s2c.destroy(); });

    const stdio = new AcpFacadeStdioServer({ input: c2s, output: s2c });
    stdio.start();
    cleanups.push(() => stdio.close());

    const receivedReqs: unknown[] = [];
    const cApp = client().onRequest('session/request_permission', (ctx) => {
      receivedReqs.push(ctx.params);
      return { outcome: { outcome: 'selected', optionId: 'opt-once' } };
    });
    const conn = cApp.connect(ndJsonStream(
      Writable.toWeb(c2s) as unknown as import('node:stream/web').WritableStream<Uint8Array>,
      Readable.toWeb(s2c) as unknown as import('node:stream/web').ReadableStream<Uint8Array>
    ));
    cleanups.push(() => conn.close());
    await conn.agent.request('initialize', { protocolVersion: 1, clientCapabilities: {} });

    const broker = new FakeApprovalBroker();
    const router = new FacadePermissionRouter({
      policyEvaluator: () => ({ decision: 'ask_user', reasonCode: 'medium_risk', riskClass: 'medium' }),
      approvalBroker: broker,
      getOnlineController: () => ({ connId: 'facade-ctrl-1', principalId: 'user-tern' }),
      sendControllerRequest: (_connId, method, params, _opts) => stdio.requestClient(method, params),
    });
    cleanups.push(() => router.dispose());

    const result = await router.handlePermissionRequest({
      threadId: 't-wire',
      toolKind: 'bash',
      title: 'Bash ls',
      command: 'ls',
      options: STD_OPTS,
    });
    expect(result).toEqual({ outcome: 'selected', optionId: 'opt-once' });
    expect(receivedReqs).toHaveLength(1);
    expect(broker.completeCalls).toHaveLength(1);
    expect(broker.completeCalls[0]).toMatchObject({ choice: 'opt-once', sourceEndpoint: 'tern-facade-controller' });

    conn.close();
    await stdio.close();
  });

  it('Web resolves first then Tern late response cannot overwrite; outbound settled exactly once and withdrawal sent', async () => {
    const broker = new FakeApprovalBroker();
    const notices: PermissionNotice[] = [];
    const settledCalls: string[] = [];
    const withdrawNotifs: Array<{ method: string; params: unknown }> = [];
    const controllerResolvers: Array<(r: unknown) => void> = [];

    const router = new FacadePermissionRouter({
      policyEvaluator: () => ({ decision: 'ask_user', reasonCode: 'ask' }),
      approvalBroker: broker,
      getOnlineController: () => ({ connId: 'ctrl-A' }),
      sendControllerRequest: (_c, _m, _p, opts) =>
        new Promise((resolve, reject) => {
          controllerResolvers.push(resolve);
          opts?.signal?.addEventListener('abort', () => reject(new Error('aborted')), { once: true });
        }),
      sendControllerNotification: (_c, method, params) => withdrawNotifs.push({ method, params }),
      onNotice: (n) => notices.push(n),
      onOutboundSettled: (s) => settledCalls.push(`${s.requestId}:${s.reason}`),
    });
    cleanups.push(() => router.dispose());

    const reqP = router.handlePermissionRequest({ requestId: 'req-web-first', threadId: 't1', title: 'Push?', options: STD_OPTS });
    await sleep(20);
    expect(controllerResolvers).toHaveLength(1);
    expect(broker.handles).toHaveLength(1);

    // Web resolves first
    broker.resolveFromWeb(broker.handles[0]!.gateId, 'allow_once');
    const first = await reqP;
    expect(first).toEqual({ outcome: 'selected', optionId: 'opt-once' });

    // Tern late response with different option arrives after Web already settled
    controllerResolvers[0]!({ outcome: { outcome: 'selected', optionId: 'opt-rej' } });
    await sleep(20);

    expect(router.getRequestStats('req-web-first')).toEqual({ responseCount: 1, reason: 'broker_gate_resolved' });
    expect(settledCalls).toHaveLength(1);
    expect(withdrawNotifs.some((w) => w.method === '$/cancel_request')).toBe(true);
  });

  it('Tern controller resolves first -> Web outcome cannot settle again and broker gate completed once', async () => {
    const broker = new FakeApprovalBroker();
    const settledReasons: string[] = [];
    const controllerResolvers: Array<(r: unknown) => void> = [];

    const router = new FacadePermissionRouter({
      policyEvaluator: () => ({ decision: 'ask_user', reasonCode: 'ask' }),
      approvalBroker: broker,
      getOnlineController: () => ({ connId: 'ctrl-B' }),
      sendControllerRequest: () => new Promise((resolve) => controllerResolvers.push(resolve)),
      onOutboundSettled: (s) => settledReasons.push(s.reason),
    });
    cleanups.push(() => router.dispose());

    const p = router.handlePermissionRequest({ requestId: 'req-tern-first', threadId: 't2', options: STD_OPTS });
    await sleep(20);
    controllerResolvers[0]!({ outcome: { outcome: 'selected', optionId: 'opt-once' } });
    expect(await p).toEqual({ outcome: 'selected', optionId: 'opt-once' });

    // Simulate duplicate broker event arriving anyway
    broker.handles[0]!.resolveOutcome({ outcome: 'allow_once', choice: 'opt-rej' });
    await sleep(20);
    expect(router.getRequestStats('req-tern-first')?.responseCount).toBe(1);
    expect(settledReasons).toEqual(['controller_selected']);
    expect(broker.completeCalls).toHaveLength(1);
  });

  it('offline controller leaves gate pending in Approval Inbox until Web resolves it later', async () => {
    const broker = new FakeApprovalBroker();
    const notices: string[] = [];
    const router = new FacadePermissionRouter({
      policyEvaluator: () => ({ decision: 'ask_user', reasonCode: 'ask' }),
      approvalBroker: broker,
      getOnlineController: () => undefined,
      onNotice: (n) => notices.push(n.type),
    });
    cleanups.push(() => router.dispose());

    let done = false;
    const p = router.handlePermissionRequest({ requestId: 'req-inbox', threadId: 't3', title: 'Need approval', options: STD_OPTS }).then((r) => { done = true; return r; });
    await sleep(30);
    expect(done).toBe(false);
    expect(router.pendingCount).toBe(1);
    expect(notices).toContain('inbox_pending');

    broker.resolveFromWeb(broker.handles[0]!.gateId, 'opt-rej');
    expect(await p).toEqual({ outcome: 'selected', optionId: 'opt-rej' });
    expect(router.getRequestStats('req-inbox')?.responseCount).toBe(1);
  });

  it('session/cancel cancels pending permissions + ApprovalBroker and replies cancelled outcome once without settle', async () => {
    const broker = new FakeApprovalBroker();
    const router = new FacadePermissionRouter({
      policyEvaluator: () => ({ decision: 'ask_user', reasonCode: 'ask' }),
      approvalBroker: broker,
      getOnlineController: () => ({ connId: 'ctrl-C' }),
      sendControllerRequest: (_c, _m, _p, opts) =>
        new Promise((resolve, reject) => {
          opts?.signal?.addEventListener('abort', () => reject(new Error('aborted')), { once: true });
        }),
      sendControllerNotification: () => undefined,
    });
    cleanups.push(() => router.dispose());

    const core = {
      async prompt() { return { status: 'sent' }; },
      async interrupt(input: { threadId: string }) { interruptLog.push(input.threadId); return { ok: true }; },
      getThreadEvents() { return { events: [], nextAfterSeq: 0, hasMore: false }; },
      getThreadHeadSeq() { return 0; },
      subscribeThreadEvents(): AsyncIterable<never> {
        return { [Symbol.asyncIterator]() { return { async next() { return new Promise<never>(() => undefined); } }; } };
      },
    };
    const interruptLog: string[] = [];
    const promptEngine = new PromptTurnEngine({ core, permissions: router });
    cleanups.push(() => promptEngine.dispose());

    const permP = router.handlePermissionRequest({ requestId: 'req-cancel-1', threadId: 'tc-cancel', title: 'Perm', options: STD_OPTS });
    const turnP = promptEngine.handlePrompt('c1', { sessionId: 'tc-cancel', prompt: 'do work' });
    await sleep(25);
    expect(router.pendingCount).toBe(1);
    expect(promptEngine.pendingCount).toBe(1);

    const cancelRes = await promptEngine.handleSessionCancel({ sessionId: 'tc-cancel' });
    expect(cancelRes.cancelled).toBe(1);
    expect(await permP).toEqual({ outcome: 'cancelled' });
    expect(await turnP).toEqual({ stopReason: 'cancelled' });
    expect(interruptLog).toContain('tc-cancel');
    expect(broker.cancelThreadCalls.length).toBeGreaterThanOrEqual(1);
    expect(router.getRequestStats('req-cancel-1')).toMatchObject({ responseCount: 1, reason: 'session_cancelled' });

    await promptEngine.handleSessionCancel({ sessionId: 'tc-cancel' });
    expect(router.getRequestStats('req-cancel-1')?.responseCount).toBe(1);
  });
});
