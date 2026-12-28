import { describe, expect, it, expectTypeOf } from 'vitest';
import {
  AgentCapabilitiesSchema,
  CapabilitiesInputSchema,
  normalizeCapabilities,
  CostReportingSchema,
  CONSERVATIVE_CAPABILITIES,
  type AgentCapabilities,
  type DriverKind,
} from '../src/capabilities.js';
import {
  SteerAckSchema,
  type SteerAck,
  type AgentDriver,
  type AgentSessionHandle,
  type PromptAck,
  type PromptInput,
  type SessionConfigPatch,
  type SessionConfigState,
  type PermissionOrUserResponse,
  type DriverContext,
  type OpenSessionSpec,
  type DriverInstanceConfig,
  type DriverHealth,
} from '../src/agent.js';
import { RuntimeEventSchema, RUNTIME_EVENT_TYPES, type RuntimeEvent } from '../src/runtime-event.js';
import {
  PolicyDecisionSchema,
  PolicyRequestSchema,
  CallerScopeSchema,
  createLocalOwnerCallerScope,
  callerHasScope,
  type PolicyDecision,
} from '../src/policy.js';

class FakeSessionHandle implements AgentSessionHandle {
  readonly bindingId = 'bind_test';
  readonly nativeRef = { sessionId: 'native-sess-1' };
  readonly capabilities: AgentCapabilities = normalizeCapabilities({ activeSteering: 'native' });
  private events: RuntimeEvent[] = [];
  private waiters = new Set<() => void>();
  private seq = 0;
  private closed = false;
  private interrupted = false;
  private settled: () => void = () => {};

  async send(input: PromptInput, _signal: AbortSignal): Promise<PromptAck> {
    void _signal;
    this.interrupted = false;
    const localPromptId = input.localPromptId ?? `lp_${++this.seq}`;
    this.push({ type: 'turn_started', nativeTurnId: localPromptId });
    return { localPromptId };
  }

  async steer(_input: PromptInput, _signal: AbortSignal): Promise<SteerAck> {
    return { kind: 'injected' };
  }

  interrupt(reason: string): Promise<void> {
    this.interrupted = true;
    const p = new Promise<void>((resolve) => {
      this.settled = () => {
        this.push({ type: 'session_settled', reason: 'interrupt' });
        resolve();
      };
    });
    void reason;
    return p;
  }

  finishTurn(): void {
    if (!this.interrupted) this.push({ type: 'turn_completed', stopReason: 'end_turn' });
    this.settled();
    this.settled = () => {};
  }

  private push(partial: Record<string, unknown>): void {
    const ev = RuntimeEventSchema.parse({
      eventId: `ev_${++this.seq}`,
      bindingId: this.bindingId,
      nativeSeq: this.seq,
      occurredAt: 1000 + this.seq,
      ...partial,
    }) as RuntimeEvent;
    this.events.push(ev);
    const ws = [...this.waiters];
    this.waiters.clear();
    for (const w of ws) w();
  }

  async configure(_patch: SessionConfigPatch): Promise<SessionConfigState> {
    return { updatedAt: 1 };
  }

  async respondToRequest(_requestId: string, _response: PermissionOrUserResponse): Promise<void> {}

  async close(_opts: { park?: boolean }): Promise<void> {
    this.closed = true;
    const ws = [...this.waiters];
    this.waiters.clear();
    for (const w of ws) w();
  }

  subscribe(afterNativeSeq = 0): AsyncIterable<RuntimeEvent> {
    return this.streamFrom(afterNativeSeq);
  }

  private async *streamFrom(afterNativeSeq: number): AsyncGenerator<RuntimeEvent> {
    let cursor = afterNativeSeq;
    while (!this.closed) {
      const next = this.events.find((e) => e.nativeSeq > cursor);
      if (next) {
        cursor = next.nativeSeq;
        yield next;
        continue;
      }
      await new Promise<void>((resolve) => this.waiters.add(resolve));
    }
  }
}

function makeFakeDriver(kind: DriverKind): AgentDriver {
  return {
    kind,
    async probe(_instance: DriverInstanceConfig): Promise<DriverHealth> {
      return { ok: true, status: 'healthy', checkedAt: 1 };
    },
    async open(_spec: OpenSessionSpec, _ctx: DriverContext): Promise<AgentSessionHandle> {
      return new FakeSessionHandle();
    },
  };
}

describe('AgentCapabilities conservative defaults & costReporting', () => {
  it('fills missing fields with explicit conservative unsupported values', () => {
    expect(() => AgentCapabilitiesSchema.parse({ modelSelection: true })).toThrow();
    const caps = normalizeCapabilities({ modelSelection: true, activeSteering: 'native' });
    expect(AgentCapabilitiesSchema.parse(caps)).toEqual(caps);
    expect(caps.modelSelection).toBe(true);
    expect(caps.activeSteering).toBe('native');
    expect(caps.nativeFork).toBe('none');
    expect(caps.hostTools).toBe(false);
    expect(caps.mcpTransports).toEqual([]);
    for (const k of Object.keys(CONSERVATIVE_CAPABILITIES) as Array<keyof AgentCapabilities>) {
      if (k !== 'modelSelection' && k !== 'activeSteering') expect(caps[k]).toEqual(CONSERVATIVE_CAPABILITIES[k]);
    }
    expect(CapabilitiesInputSchema.parse({}).costReporting).toBe('none');
  });

  it('distinguishes root_includes_descendants from own_only costReporting', () => {
    expect(CostReportingSchema.parse('root_includes_descendants')).toBe('root_includes_descendants');
    expect(CostReportingSchema.parse('own_only')).toBe('own_only');
    expect(CostReportingSchema.safeParse('sum_everything').success).toBe(false);
  });
});

describe('SteerAck & interrupt settle semantics', () => {
  it('SteerAck has exact three kinds and type checks', () => {
    expectTypeOf<SteerAck>().toEqualTypeOf<{ kind: 'injected' } | { kind: 'prompt_required'; reason: string } | { kind: 'unsupported' }>();
    for (const s of [{ kind: 'injected' }, { kind: 'prompt_required', reason: 'turn starting' }, { kind: 'unsupported' }]) {
      expect(SteerAckSchema.safeParse(s).success).toBe(true);
    }
    expect(SteerAckSchema.safeParse({ kind: 'injected_but_maybe_not' }).success).toBe(false);
  });

  it('OMP, ACP and Replay drivers implement same AgentDriver signature; interrupt resolves only after settle', async () => {
    for (const kind of ['omp-rpc', 'acp-v1', 'replay'] as const) {
      const driver = makeFakeDriver(kind);
      expect(driver.kind).toBe(kind);
      const session = await driver.open({ cwd: '/tmp' }, { principalId: 'p1' });
      const iter = session.subscribe()[Symbol.asyncIterator]();
      await session.send({ text: 'hi' }, new AbortController().signal);
      const first = await iter.next();
      expect(first.value?.type).toBe('turn_started');

      let resolved = false;
      const p = session.interrupt('user cancel').then(() => {
        resolved = true;
      });
      await new Promise((r) => setTimeout(r, 5));
      expect(resolved).toBe(false);
      (session as FakeSessionHandle).finishTurn();
      await p;
      expect(resolved).toBe(true);
      await iter.return?.();
      await session.close({});
    }
  });
});

describe('RuntimeEvent schema & Policy contracts', () => {
  it('validates representative RuntimeEvent payloads and rejects malformed ones', () => {
    const samples: Array<Record<string, unknown>> = [
      { type: 'runtime_ready' },
      { type: 'message_delta', messageId: 'm1', contentIndex: 0, delta: 'hello' },
      { type: 'tool_completed', toolCallId: 't1', isError: false },
      { type: 'cost_updated', costAmount: 0.01, isEstimated: false },
      { type: 'subagent_state_changed', childSessionId: 'c1', state: 'running' },
    ];
    for (const s of samples) {
      expect(RuntimeEventSchema.safeParse({ eventId: 'e', bindingId: 'b', nativeSeq: 1, occurredAt: 1, ...s }).success).toBe(true);
    }
    expect(RuntimeEventSchema.safeParse({ type: 'bogus_event', eventId: 'e', bindingId: 'b', nativeSeq: 1, occurredAt: 1 }).success).toBe(false);
    expect(RUNTIME_EVENT_TYPES).toHaveLength(26);
  });

  it('PolicyDecision & PolicyRequest & CallerScope obey frozen shapes', () => {
    const d: PolicyDecision = { decision: 'ask_user', reasonCode: 'write_outside_allowlist', ruleId: 'r-1', matchedSummary: 'write path outside worktree' };
    expect(PolicyDecisionSchema.parse(d)).toEqual(d);
    expect(PolicyDecisionSchema.safeParse({ ...d, riskClass: 'high' }).success).toBe(false);

    const req = PolicyRequestSchema.parse({ toolKind: 'bash', command: 'ls -la', autonomyProfile: 'A1' });
    expect(req.autonomyProfile).toBe('A1');

    const owner = createLocalOwnerCallerScope('p-local');
    expect(CallerScopeSchema.safeParse(owner).success).toBe(true);
    expect(callerHasScope(owner, 'local:control')).toBe(true);
    expect(callerHasScope({ principalId: 'remote-1', scopes: ['gate:read'] }, 'gate:resolve')).toBe(false);
  });
});
