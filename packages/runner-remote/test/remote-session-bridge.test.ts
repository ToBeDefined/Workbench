import { afterEach, describe, expect, it } from 'vitest';
import type {
  AgentDriver,
  AgentSessionHandle,
  DriverContext,
  DriverHealth,
  DriverInstanceConfig,
  OpenSessionSpec,
  PermissionOrUserResponse,
  PermissionRequestInfo,
  PromptAck,
  PromptInput,
  SessionConfigPatch,
  SessionConfigState,
  SteerAck,
} from '@wb/contracts/agent';
import type { AgentCapabilities, DriverKind } from '@wb/contracts/capabilities';
import { CONSERVATIVE_CAPABILITIES } from '@wb/contracts/capabilities';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import { RunnerSessionHost } from '../src/session-host.js';
import { RemoteAgentSessionHandle, openRemoteAgentSession } from '../src/remote-session-handle.js';
import { createMemoryHostChannelPair } from '../src/host-protocol.js';
import type { MemoryHostLink } from '../src/host-protocol.js';

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

interface PushQueue<T> {
  push(item: T): void;
  fail(err: Error): void;
  end(): void;
  iterable: AsyncIterable<T>;
}

function createPushQueue<T>(): PushQueue<T> {
  const items: Array<T | { err: Error } | null> = [];
  const waiters: Array<() => void> = [];
  const wake = () => {
    for (const w of waiters.splice(0)) w();
  };
  return {
    push(item) { items.push(item); wake(); },
    fail(err) { items.push({ err }); wake(); },
    end() { items.push(null); wake(); },
    iterable: {
      async *[Symbol.asyncIterator]() {
        for (;;) {
          while (items.length === 0) {
            await new Promise<void>((r) => waiters.push(r));
          }
          const next = items.shift()!;
          if (next === null) return;
          if (typeof next === 'object' && 'err' in next) throw (next as { err: Error }).err;
          yield next as T;
        }
      },
    },
  };
}

const TEST_CAPABILITIES: AgentCapabilities = {
  ...CONSERVATIVE_CAPABILITIES,
  activeSteering: 'native',
  interrupt: 'immediate',
  modelSelection: true,
  persistence: 'session_id',
  nativeFork: 'none',
};

class FakeSessionHandle implements AgentSessionHandle {
  readonly bindingId: string;
  readonly nativeRef = { sessionId: 'native-sess-1' };
  readonly capabilities = TEST_CAPABILITIES;
  readonly queue = createPushQueue<RuntimeEvent>();
  readonly timeline: string[] = [];
  nativeSeqCounter = 0;
  steerResponse: SteerAck = { kind: 'injected' };
  interruptDelayMs = 0;
  hangNextSend = false;
  private readonly ctx: DriverContext;
  private closed = false;

  constructor(bindingId: string, ctx: DriverContext) {
    this.bindingId = bindingId;
    this.ctx = ctx;
  }

  emit(partial: Record<string, unknown> & { type: RuntimeEvent['type'] }): void {
    this.nativeSeqCounter += 1;
    const ev = {
      eventId: `evt-${this.nativeSeqCounter}`,
      bindingId: this.bindingId,
      nativeSeq: this.nativeSeqCounter,
      occurredAt: Date.now(),
      ...partial,
    } as RuntimeEvent;
    this.queue.push(ev);
  }

  async send(input: PromptInput, _signal: AbortSignal): Promise<PromptAck> {
    const text = input.text ?? input.prompt ?? '';
    if (this.hangNextSend) {
      this.timeline.push('send:hang');
      return new Promise<PromptAck>(() => undefined);
    }
    this.timeline.push(`send:${text}`);
    this.emit({ type: 'turn_started', inputPreview: text });
    return { localPromptId: input.localPromptId ?? `lp-${this.nativeSeqCounter + 1}`, nativePromptId: `np-${this.nativeSeqCounter + 1}`, queued: false };
  }

  async steer(_input: PromptInput, _signal: AbortSignal): Promise<SteerAck> {
    this.timeline.push('steer');
    return this.steerResponse;
  }

  async interrupt(reason: string): Promise<void> {
    this.timeline.push('interrupt:start');
    if (this.interruptDelayMs > 0) {
      await sleep(this.interruptDelayMs);
    }
    this.timeline.push('interrupt:settled');
    this.emit({ type: 'session_settled', reason });
    this.emit({ type: 'turn_completed', stopReason: 'interrupted' });
  }

  async configure(patch: SessionConfigPatch): Promise<SessionConfigState> {
    this.timeline.push('configure');
    return { ...patch, updatedAt: Date.now() } as SessionConfigState;
  }

  async respondToRequest(_requestId: string, _response: PermissionOrUserResponse): Promise<void> {
    return undefined;
  }

  async close(_opts: { park?: boolean }): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    this.timeline.push('close');
    this.queue.end();
  }

  subscribe(): AsyncIterable<RuntimeEvent> {
    return this.queue.iterable;
  }

  askPermission(info: PermissionRequestInfo): Promise<PermissionOrUserResponse> {
    if (!this.ctx.onRequest) throw new Error('no onRequest handler injected');
    return this.ctx.onRequest({ kind: 'permission', request: info });
  }

  crash(message = 'agent subprocess killed by SIGKILL'): void {
    this.timeline.push('crashed');
    this.queue.fail(new Error(message));
  }
}

class FakeAgentDriver implements AgentDriver {
  readonly kind: DriverKind = 'omp-rpc';
  readonly opened: FakeSessionHandle[] = [];

  async probe(_instance: DriverInstanceConfig): Promise<DriverHealth> {
    return { ok: true, status: 'healthy', checkedAt: Date.now() };
  }

  async open(spec: OpenSessionSpec, ctx: DriverContext): Promise<AgentSessionHandle> {
    const h = new FakeSessionHandle(spec.bindingId ?? 'b1', ctx);
    this.opened.push(h);
    h.emit({ type: 'runtime_ready' });
    return h;
  }
}

describe('RunnerSessionHost & RemoteAgentSessionHandle bridge', () => {
  const cleanups: Array<() => Promise<void> | void> = [];
  afterEach(async () => {
    while (cleanups.length > 0) {
      const fn = cleanups.pop()!;
      await fn();
    }
  });

  async function setup(overrides?: { permissionTimeoutMs?: number; principalId?: string; onHostRequest?: ConstructorParameters<typeof RemoteAgentSessionHandle>[0]['onHostRequest'] }) {
    const link: MemoryHostLink = createMemoryHostChannelPair();
    const driver = new FakeAgentDriver();
    const host = new RunnerSessionHost({
      driverResolver: () => driver,
      channel: link.host,
      generation: 1,
      ...(overrides?.permissionTimeoutMs !== undefined ? { permissionTimeoutMs: overrides.permissionTimeoutMs } : {}),
    });
    const principalId = overrides?.principalId ?? 'principal-alice';
    const remote = await openRemoteAgentSession(link.control, {
      bindingId: 'bind-1',
      driverKind: 'omp-rpc',
      sessionSpec: { cwd: '/tmp/fake-workspace' },
      generation: 1,
      principalId,
      ...(overrides?.onHostRequest ? { onHostRequest: overrides.onHostRequest } : {}),
    });
    cleanups.push(async () => {
      try { await remote.close({ park: false }); } catch { /* ignore */ }
      await host.drain();
    });
    return { link, driver, host, remote, local: driver.opened[0] };
  }

  it('satisfies AgentSessionHandle type and passes through steer prompt_required without swallowing', async () => {
    const { remote, local } = await setup();
    const asContract: AgentSessionHandle = remote;
    const signal = new AbortController().signal;

    local.steerResponse = { kind: 'prompt_required', reason: 'turn already running; prompt required for follow-up' };
    const ack1 = await asContract.steer({ text: 'follow up' }, signal);
    expect(ack1).toEqual({ kind: 'prompt_required', reason: 'turn already running; prompt required for follow-up' });

    local.steerResponse = { kind: 'injected' };
    const ack2 = await asContract.steer({ text: 'nudge' }, signal);
    expect(ack2).toEqual({ kind: 'injected' });

    local.steerResponse = { kind: 'unsupported' };
    const ack3 = await asContract.steer({ text: 'nudge' }, signal);
    expect(ack3).toEqual({ kind: 'unsupported' });
  });

  it('waits for interrupt settle before resolving and never lets subsequent send overtake it', async () => {
    const { remote, local } = await setup();
    local.interruptDelayMs = 200;

    let interruptResolved = false;
    const t0 = Date.now();
    const pInt = remote.interrupt('user pressed stop').then(() => { interruptResolved = true; });
    const pSend = remote.send({ text: 'next-prompt-after-stop' }, new AbortController().signal);

    await sleep(60);
    expect(interruptResolved).toBe(false);

    await Promise.all([pInt, pSend]);
    expect(interruptResolved).toBe(true);
    expect(Date.now() - t0).toBeGreaterThanOrEqual(180);

    const settledIdx = local.timeline.indexOf('interrupt:settled');
    const sendIdx = local.timeline.indexOf('send:next-prompt-after-stop');
    expect(settledIdx).toBeGreaterThanOrEqual(0);
    expect(sendIdx).toBeGreaterThan(settledIdx);
  });

  it('rejects pending send/steer with clear error and emits session.closed on runner crash', async () => {
    const { link, remote, local } = await setup();
    const closedFrames: Array<{ reason: string }> = [];
    const offClosed = remote.onClosed((reason) => closedFrames.push({ reason }));
    void offClosed;

    // Observe raw protocol frames on control channel to assert session.closed wire frame arrives.
    const rawTypes: string[] = [];
    const unsubRaw = link.control.onMessage((f) => {
      rawTypes.push((f as { type: string }).type);
    });
    cleanups.push(() => unsubRaw());

    local.hangNextSend = true;
    const pendingSend = remote.send({ text: 'will hang until crash' }, new AbortController().signal);
    const sendOutcome = pendingSend.then(() => ({ ok: true as const }), (err: unknown) => ({ ok: false as const, err }));
    const pendingSteer = remote.steer({ text: 'steer-hang' }, new AbortController().signal);
    const steerOutcome = pendingSteer.then(() => ({ ok: true as const }), (err: unknown) => ({ ok: false as const, err }));

    await sleep(20);
    local.crash();

    const sendRes = await sendOutcome;
    const steerRes = await steerOutcome;
    expect(sendRes.ok).toBe(false);
    if (!sendRes.ok) {
      expect(sendRes.err).toBeInstanceOf(Error);
      expect((sendRes.err as { code?: string }).code).toBe('SESSION_CLOSED');
    }
    expect(steerRes.ok).toBe(false);
    expect(closedFrames.some((c) => c.reason === 'crashed')).toBe(true);
    expect(rawTypes).toContain('session.closed');

    // Subsequent calls reject immediately instead of hanging forever.
    await expect(remote.send({ text: 'after-crash' }, new AbortController().signal)).rejects.toThrow(/closed|SESSION_CLOSED/i);
  });

  it('routes permission request to Control respondToRequest, rejects wrong principal injection and cancels on timeout', async () => {
    const { link, remote, local } = await setup({ permissionTimeoutMs: 150, principalId: 'principal-alice' });
    const respondCalls: Array<{ requestId: string; response: PermissionOrUserResponse }> = [];
    (remote as unknown as { opts: { onRespondToRequest?: (id: string, r: PermissionOrUserResponse) => void } }).opts.onRespondToRequest = (requestId, response) => {
      respondCalls.push({ requestId, response });
    };

    const requestSeen = new Promise<void>((resolve) => {
      remote.onRequest((req) => {
        if (req.requestId === 'perm-1') resolve();
      });
    });

    const driverAnswer = local.askPermission({ requestId: 'perm-1', title: 'Allow force push?', riskClass: 'high' });
    await requestSeen;

    // Attacker injects respond with wrong principalId via transport directly.
    link.control.send({
      type: 'session.respond',
      callId: 'spoof-1',
      bindingId: 'bind-1',
      generation: 1,
      requestId: 'perm-1',
      response: { outcome: 'selected', optionId: 'allow-always' },
      principalId: 'principal-mallory',
    });

    let answered = false;
    const tracked = driverAnswer.then((r) => { answered = true; return r; });
    await sleep(30);
    expect(answered).toBe(false);

    await remote.respondToRequest('perm-1', { outcome: 'selected', optionId: 'allow-once' });
    const res = await tracked;
    expect(res).toEqual({ outcome: 'selected', optionId: 'allow-once' });
    expect(respondCalls).toEqual([{ requestId: 'perm-1', response: { outcome: 'selected', optionId: 'allow-once' } }]);

    // Timeout safety: unanswered permission auto-cancels (never hangs turn indefinitely).
    const secondAsk = local.askPermission({ requestId: 'perm-timeout', title: 'delete?', riskClass: 'high' });
    const timeoutRes = await secondAsk;
    expect(timeoutRes).toEqual({ outcome: 'cancelled' });
  });

  it('supports configure RPC and dedupes replayed bindingSeq events', async () => {
    const { remote } = await setup();
    const cfg = await remote.configure({ model: 'claude-test', thinkingLevel: 'high' });
    expect(cfg.model).toBe('claude-test');

    const received: number[] = [];
    const sub = remote.subscribe()[Symbol.asyncIterator]();
    const collector = (async () => {
      for (let i = 0; i < 2; i += 1) {
        const n = await sub.next();
        if (!n.done) received.push(n.value.nativeSeq);
      }
    })();

    const mkEv = (bindingSeq: number) => ({
      type: 'session.event' as const,
      bindingId: 'bind-1',
      generation: 1,
      bindingSeq,
      event: { type: 'model_changed', eventId: `m-${bindingSeq}`, bindingId: 'bind-1', nativeSeq: bindingSeq, occurredAt: Date.now(), model: 'x' },
    });
    remote.handleFrame(mkEv(50));
    remote.handleFrame(mkEv(50)); // duplicate bindingSeq dropped
    remote.handleFrame(mkEv(51));
    await collector;
    expect(received).toEqual([50, 51]);
    await sub.return?.();
  });
});
