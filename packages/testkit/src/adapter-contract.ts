import type {
  AgentDriver,
  AgentSessionHandle,
  DriverContext,
  DriverInstanceConfig,
  OpenSessionSpec,
  MessagePage,
} from '@wb/contracts/agent';
import { AgentCapabilitiesSchema, type AgentCapabilities } from '@wb/contracts/capabilities';
import { SteerAckSchema } from '@wb/contracts/agent';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';

export interface ContractTestCase {
  name: string;
  tags: readonly string[];
  run(): Promise<void>;
}

export interface ContractVitestLikeApi {
  describe(name: string, fn: () => void): unknown;
  it(name: string, fn: () => unknown | Promise<unknown>, timeoutMs?: number): unknown;
}

export interface ContractSuite {
  name: string;
  timeoutMs: number;
  tests: ContractTestCase[];
  filterByTags(tags: readonly string[]): ContractSuite;
  findTest(substring: string): ContractTestCase;
  runAll(): Promise<void>;
  register(api: ContractVitestLikeApi): void;
}

export interface RunAgentDriverContractOptions {
  name: string;
  makeDriver: () => AgentDriver | Promise<AgentDriver>;
  capabilities?: Partial<AgentCapabilities>;
  cleanup?: (info: { driver?: AgentDriver; handles: AgentSessionHandle[] }) => void | Promise<void>;
  openSpec?: Partial<OpenSessionSpec>;
  probeInstance?: Partial<DriverInstanceConfig>;
  tags?: readonly string[];
  timeoutMs?: number;
  turnTimeoutMs?: number;
  testReadMessages?: boolean;
  triggerSubagent?: (handle: AgentSessionHandle) => void | Promise<void>;
}

export class ContractViolationError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(`[adapter-contract:${code}] ${message}`);
    this.name = 'ContractViolationError';
    this.code = code;
  }
}

function assertContract(cond: unknown, code: string, message: string): asserts cond {
  if (!cond) throw new ContractViolationError(code, message);
}

async function withTimeout<T>(p: Promise<T>, ms: number, code: string, label: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_resolve, reject) => {
    timer = setTimeout(() => reject(new ContractViolationError(code, `${label} timed out after ${ms}ms`)), ms);
    timer.unref?.();
  });
  try {
    return await Promise.race([p, timeout]);
  } finally {
    if (timer) clearTimeout(timer);
  }
}

const sleep = (ms: number) => new Promise<void>((r) => {
  const t = setTimeout(r, ms);
  t.unref?.();
});

interface LiveCollector {
  events: RuntimeEvent[];
  done: Promise<void>;
  stop(): Promise<void>;
}

function startCollector(handle: AgentSessionHandle): LiveCollector {
  const events: RuntimeEvent[] = [];
  let stopped = false;
  const it = handle.subscribe()[Symbol.asyncIterator]();
  const done = (async () => {
    try {
      for (;;) {
        const r = await it.next();
        if (r.done || stopped) break;
        events.push(r.value);
      }
    } catch {
      // stream ended on close/crash
    }
  })();
  return {
    events,
    done,
    async stop() {
      stopped = true;
      try {
        await handle.close({});
      } catch {
        // ignore close error during teardown
      }
      try {
        await it.return?.();
      } catch {
        // ignore
      }
      await withTimeout(done, 1_500, 'TIMEOUT', 'collector drain on close').catch(() => {});
    },
  };
}

function isDomainLikeError(err: unknown): err is { domainCode?: string; code?: string; reasonCode?: string; message?: string } {
  return typeof err === 'object' && err !== null;
}

function isUnsupportedError(err: unknown): boolean {
  if (!isDomainLikeError(err)) return false;
  const fields = [err.domainCode, err.code, err.reasonCode, err.message].filter(Boolean).join(' ');
  return /UNSUPPORTED_CAPABILITY|unsupported_capability|not supported/i.test(fields);
}

function isSteerUnsupportedAck(ack: unknown): boolean {
  const parsed = SteerAckSchema.safeParse(ack);
  return parsed.success && (parsed.data.kind === 'unsupported' || parsed.data.kind === 'prompt_required');
}

export function runAgentDriverContract(options: RunAgentDriverContractOptions): ContractSuite {
  const timeoutMs = options.timeoutMs ?? 4_000;
  const turnTimeoutMs = options.turnTimeoutMs ?? 6_000;
  const openedInCurrentTest: AgentSessionHandle[] = [];
  let currentDriver: AgentDriver | undefined;

  async function setup(testName: string): Promise<{ driver: AgentDriver; handle: AgentSessionHandle; ctx: DriverContext; abort: AbortController }> {
    const driver = await options.makeDriver();
    currentDriver = driver;
    const abort = new AbortController();
    const openSpec: OpenSessionSpec = {
      cwd: process.cwd(),
      ...options.openSpec,
      metadata: { ...options.openSpec?.metadata, contractTest: testName },
    };
    if (options.capabilities && openSpec.mode === undefined && openSpec.configOptions === undefined) {
      // Do not mutate openSpec with capabilities; capabilities are asserted on handle.
    }
    const handle = await withTimeout(driver.open(openSpec, { principalId: 'adapter-contract', signal: abort.signal }), timeoutMs, 'LIFECYCLE', 'driver.open');
    openedInCurrentTest.push(handle);
    return { driver, handle, ctx: { principalId: 'adapter-contract', signal: abort.signal }, abort };
  }

  async function teardown(): Promise<void> {
    const handles = openedInCurrentTest.splice(0);
    await Promise.all(handles.map((h) => h.close({}).catch(() => {})));
    if (options.cleanup) {
      await options.cleanup({ ...(currentDriver !== undefined ? { driver: currentDriver } : {}), handles });
    }
  }

  function effectiveCaps(handle: AgentSessionHandle): AgentCapabilities {
    return { ...handle.capabilities, ...options.capabilities };
  }

  const allTests: ContractTestCase[] = [
    {
      name: 'probe returns DriverHealth and does not create a session',
      tags: ['lifecycle', 'probe'],
      async run() {
        const driver = await options.makeDriver();
        currentDriver = driver;
        try {
          const inst: DriverInstanceConfig = {
            id: 'contract-probe',
            driverKind: driver.kind,
            ...options.probeInstance,
          };
          const health = await withTimeout(driver.probe(inst), timeoutMs, 'PROBE', 'driver.probe');
          assertContract(health && typeof health === 'object', 'PROBE', 'probe returned non-object');
          assertContract(typeof health.ok === 'boolean', 'PROBE', 'probe health.ok must be boolean');
          assertContract(['healthy', 'degraded', 'unavailable', 'unauthenticated'].includes(health.status), 'PROBE', `unexpected health.status ${String(health.status)}`);
          assertContract(typeof health.checkedAt === 'number' && Number.isFinite(health.checkedAt), 'PROBE', 'probe health.checkedAt must be a finite timestamp');
          const maybeOpened = (driver as unknown as { openedSessionCount?: unknown }).openedSessionCount;
          if (typeof maybeOpened === 'number') {
            assertContract(maybeOpened === 0, 'PROBE', `probe must not create sessions, openedSessionCount=${maybeOpened}`);
          }
        } finally {
          if (options.cleanup) await options.cleanup({ driver, handles: [] });
        }
      },
    },
    {
      name: 'open exposes capabilities and emits strictly monotonic nativeSeq events',
      tags: ['lifecycle', 'events', 'capabilities'],
      async run() {
        try {
          const { handle } = await setup('open-native-seq');
          const parsedCaps = AgentCapabilitiesSchema.safeParse(handle.capabilities);
          assertContract(parsedCaps.success, 'CAPABILITIES', `handle.capabilities invalid: ${parsedCaps.success ? '' : parsedCaps.error.message}`);
          assertContract(typeof handle.bindingId === 'string' && handle.bindingId.length > 0, 'LIFECYCLE', 'handle.bindingId must be non-empty string');

          if (options.capabilities) {
            for (const [k, v] of Object.entries(options.capabilities)) {
              if (v !== undefined) {
                assertContract(JSON.stringify(handle.capabilities[k as keyof AgentCapabilities]) === JSON.stringify(v), 'CAPABILITIES', `capability ${k} mismatch: expected ${JSON.stringify(v)}, got ${JSON.stringify(handle.capabilities[k as keyof AgentCapabilities])}`);
              }
            }
          }
          const driverCaps = (currentDriver as unknown as { capabilities?: AgentCapabilities })?.capabilities;
          if (driverCaps) {
            const p = AgentCapabilitiesSchema.safeParse(driverCaps);
            assertContract(p.success, 'CAPABILITIES', 'driver.capabilities must satisfy AgentCapabilitiesSchema');
          }

          const c = startCollector(handle);
          await withTimeout(handle.send({ text: 'contract nativeSeq probe' }, new AbortController().signal), timeoutMs, 'TURN_LIFECYCLE', 'send');
          await withTimeout((async () => {
            const start = Date.now();
            while (Date.now() - start < turnTimeoutMs) {
              if (c.events.some((e) => e.type === 'session_settled')) return;
              await sleep(15);
            }
            throw new ContractViolationError('TURN_LIFECYCLE', 'no session_settled during nativeSeq probe');
          })(), turnTimeoutMs + 500, 'TIMEOUT', 'wait session_settled');

          assertContract(c.events.length > 0, 'EVENT_SEQ', 'expected at least one RuntimeEvent');
          for (let i = 1; i < c.events.length; i++) {
            assertContract(c.events[i]!.nativeSeq > c.events[i - 1]!.nativeSeq, 'EVENT_SEQ', `nativeSeq not strictly increasing at index ${i}: ${c.events[i - 1]!.nativeSeq} -> ${c.events[i]!.nativeSeq}`);
          }
          await c.stop();
        } finally {
          await teardown();
        }
      },
    },
    {
      name: 'send produces turn_started, complete message_completed and session_settled',
      tags: ['lifecycle', 'events'],
      async run() {
        try {
          const { handle } = await setup('send-turn-settled');
          const c = startCollector(handle);
          const signal = new AbortController().signal;
          const ack = await withTimeout(handle.send({ text: 'contract turn lifecycle prompt', localPromptId: 'contract_lp_1' }, signal), timeoutMs, 'TURN_LIFECYCLE', 'send ack');
          assertContract(ack && typeof ack.localPromptId === 'string' && ack.localPromptId.length > 0, 'TURN_LIFECYCLE', 'send must return PromptAck with non-empty localPromptId');

          const start = Date.now();
          while (Date.now() - start < turnTimeoutMs) {
            if (c.events.some((e) => e.type === 'session_settled')) break;
            await sleep(15);
          }

          const turnStartedIdx = c.events.findIndex((e) => e.type === 'turn_started');
          const msgCompletedIdx = c.events.findIndex((e) => e.type === 'message_completed' && Array.isArray((e as { blocks?: unknown }).blocks));
          const settledIdx = c.events.findIndex((e) => e.type === 'session_settled');

          assertContract(turnStartedIdx >= 0, 'TURN_LIFECYCLE', 'missing turn_started event');
          assertContract(msgCompletedIdx > turnStartedIdx, 'TURN_LIFECYCLE', 'missing complete message_completed after turn_started');
          assertContract(settledIdx > msgCompletedIdx, 'TURN_LIFECYCLE', 'missing session_settled after complete message');
          for (let i = 1; i < c.events.length; i++) {
            assertContract(c.events[i]!.nativeSeq > c.events[i - 1]!.nativeSeq, 'EVENT_SEQ', 'nativeSeq must increase monotonically during turn');
          }
          await c.stop();
        } finally {
          await teardown();
        }
      },
    },
    {
      name: 'steer respects capabilities and idle/active session semantics',
      tags: ['steer'],
      async run() {
        try {
          // Idle steer
          {
            const { handle } = await setup('steer-idle');
            const caps = effectiveCaps(handle);
            const sig = new AbortController().signal;
            let idleAck: unknown;
            let threwUnsupported = false;
            try {
              idleAck = await withTimeout(handle.steer({ text: 'idle steer probe' }, sig), timeoutMs, 'STEER', 'idle steer');
            } catch (err) {
              if (isUnsupportedError(err)) threwUnsupported = true;
              else if (caps.activeSteering === 'none') threwUnsupported = true;
              else throw err;
            }
            if (caps.activeSteering === 'none') {
              assertContract(threwUnsupported || isSteerUnsupportedAck(idleAck), 'STEER', `activeSteering='none' must reject or return unsupported/prompt_required on idle steer, got ${JSON.stringify(idleAck)}`);
            } else if (!threwUnsupported) {
              const parsed = SteerAckSchema.safeParse(idleAck);
              assertContract(parsed.success, 'STEER', `steer returned invalid SteerAck: ${JSON.stringify(idleAck)}`);
            }
            await handle.close({});
          }

          // Active steer
          {
            const { handle } = await setup('steer-active');
            const caps = effectiveCaps(handle);
            const sig = new AbortController().signal;
            const c = startCollector(handle);
            await withTimeout(handle.send({ text: 'active steer target prompt' }, sig), timeoutMs, 'STEER', 'send before steer');

            const steerStart = Date.now();
            while (Date.now() - steerStart < timeoutMs) {
              const hasStarted = c.events.some((e) => e.type === 'turn_started');
              const hasSettled = c.events.some((e) => e.type === 'session_settled');
              if (hasStarted || hasSettled) break;
              await sleep(5);
            }
            const activeAtSteer = c.events.some((e) => e.type === 'turn_started') && !c.events.some((e) => e.type === 'session_settled');
            let steerAck: unknown;
            try {
              steerAck = await withTimeout(handle.steer({ text: 'active steer input' }, sig), timeoutMs, 'STEER', 'active steer');
            } catch (err) {
              if (caps.activeSteering === 'none' && isUnsupportedError(err)) {
                await c.stop();
                return;
              }
              throw err;
            }
            if (caps.activeSteering === 'none' && activeAtSteer) {
              assertContract(isSteerUnsupportedAck(steerAck), 'STEER', `activeSteering='none' must not inject active steer, got ${JSON.stringify(steerAck)}`);
            } else {
              const parsed = SteerAckSchema.safeParse(steerAck);
              assertContract(parsed.success, 'STEER', `active steer returned invalid SteerAck: ${JSON.stringify(steerAck)}`);
            }
            await c.stop();
          }
        } finally {
          await teardown();
        }
      },
    },
    {
      name: 'interrupt is idempotent, settles before resolving, and allows next prompt',
      tags: ['interrupt', 'lifecycle'],
      async run() {
        try {
          const { handle } = await setup('interrupt-settle');
          const sig = new AbortController().signal;
          const c = startCollector(handle);
          await withTimeout(handle.send({ text: 'long running prompt to interrupt' }, sig), timeoutMs, 'INTERRUPT', 'send before interrupt');

          const tStart = Date.now();
          while (Date.now() - tStart < timeoutMs && !c.events.some((e) => e.type === 'turn_started')) {
            await sleep(5);
          }

          await withTimeout(Promise.all([handle.interrupt('contract interrupt A'), handle.interrupt('contract interrupt B')]), timeoutMs, 'INTERRUPT', 'concurrent interrupt calls');

          // Allow microtask drain of already-published session_settled, but never accept a missing/delayed settle.
          const graceDeadline = Date.now() + 50;
          while (!c.events.some((e) => e.type === 'session_settled') && Date.now() < graceDeadline) {
            await sleep(2);
          }
          const settledEvents = c.events.filter((e) => e.type === 'session_settled');
          assertContract(settledEvents.length > 0, 'INTERRUPT', 'interrupt resolved but session_settled was never emitted — callers would prompt an unsettled session');
          const lastSettledSeq = Math.max(...settledEvents.map((e) => e.nativeSeq));

          await handle.interrupt('idle interrupt repeat');

          const ack = await withTimeout(handle.send({ text: 'prompt after interrupt settle' }, sig), timeoutMs, 'INTERRUPT', 'send after interrupt');
          assertContract(ack && typeof ack.localPromptId === 'string', 'INTERRUPT', 'send after interrupt must succeed with PromptAck');

          const t2 = Date.now();
          while (Date.now() - t2 < turnTimeoutMs) {
            if (c.events.some((e) => e.type === 'session_settled' && e.nativeSeq > lastSettledSeq)) break;
            await sleep(15);
          }
          assertContract(c.events.some((e) => e.type === 'turn_started' && e.nativeSeq > lastSettledSeq), 'INTERRUPT', 'prompt after interrupt did not start a new turn after settle');
          assertContract(c.events.some((e) => e.type === 'session_settled' && e.nativeSeq > lastSettledSeq), 'INTERRUPT', 'prompt after interrupt did not settle');
          await c.stop();
        } finally {
          await teardown();
        }
      },
    },
    {
      name: 'close is idempotent and terminates event subscriptions',
      tags: ['close', 'lifecycle'],
      async run() {
        try {
          const { handle } = await setup('close-idempotent');
          await handle.close({});
          await handle.close({});
          await handle.close({ park: true });

          const sub = handle.subscribe();
          const it = sub[Symbol.asyncIterator]();
          const result = await withTimeout((async () => {
            for (let i = 0; i < 200; i++) {
              const r = await it.next();
              if (r.done) return r;
            }
            throw new ContractViolationError('CLOSE', 'subscription after close yielded >200 events without terminating');
          })(), timeoutMs, 'CLOSE', 'subscription completion after close');
          assertContract(result.done === true, 'CLOSE', 'subscription after close must return done=true');
        } finally {
          await teardown();
        }
      },
    },
    {
      name: 'readMessages pagination is consistent when supported',
      tags: ['messages'],
      async run() {
        if (options.testReadMessages === false) return;
        try {
          const { handle } = await setup('read-messages');
          if (typeof handle.readMessages !== 'function') return;

          let full: MessagePage;
          try {
            full = await withTimeout(handle.readMessages(undefined, 100), timeoutMs, 'MESSAGES', 'readMessages full');
          } catch (err) {
            if (isUnsupportedError(err)) return;
            throw err;
          }
          assertContract(full && Array.isArray(full.messages) && typeof full.hasMore === 'boolean', 'MESSAGES', 'MessagePage must have messages[] and hasMore');

          await withTimeout(handle.send({ text: 'pagination msg one' }, new AbortController().signal), timeoutMs, 'MESSAGES', 'send for pagination');
          await sleep(80);

          const pageSize = 1;
          const pagedIds: string[] = [];
          const seenCursors = new Set<string>();
          let cursor: string | undefined = undefined;
          for (let page = 0; page < 50; page++) {
            const p: MessagePage = await withTimeout<MessagePage>(handle.readMessages(cursor, pageSize), timeoutMs, 'MESSAGES', 'readMessages page');
            for (const m of p.messages) {
              pagedIds.push(m.messageId ?? JSON.stringify(m.content));
            }
            if (!p.hasMore) break;
            assertContract(typeof p.nextCursor === 'string' && p.nextCursor.length > 0, 'MESSAGES', 'hasMore=true requires non-empty nextCursor');
            assertContract(!seenCursors.has(p.nextCursor!), 'MESSAGES', `pagination cursor repeated (${p.nextCursor}) — infinite loop risk`);
            seenCursors.add(p.nextCursor!);
            cursor = p.nextCursor;
          }
          assertContract(pagedIds.length > 0, 'MESSAGES', 'expected at least one message after send');
          assertContract(new Set(pagedIds).size === pagedIds.length, 'MESSAGES', 'paginated readMessages returned duplicate messageIds across pages');
        } finally {
          await teardown();
        }
      },
    },
    {
      name: 'subagent events obey schema and announce-before-traffic',
      tags: ['subagent'],
      async run() {
        try {
          const { handle } = await setup('subagent-contract');
          const caps = effectiveCaps(handle);
          const c = startCollector(handle);
          if (options.triggerSubagent) {
            await withTimeout(Promise.resolve(options.triggerSubagent(handle)), turnTimeoutMs, 'SUBAGENT', 'triggerSubagent');
            await sleep(30);
          } else if (caps.subagentObservation !== 'none') {
            await withTimeout(handle.send({ text: 'subagent probe prompt' }, new AbortController().signal), timeoutMs, 'SUBAGENT', 'subagent probe prompt').catch(() => {});
            await sleep(120);
          }

          const announced = new Set<string>();
          for (const ev of c.events) {
            if (ev.type === 'subagent_announced') {
              const sub = ev as RuntimeEvent & { childSessionId: string };
              assertContract(typeof sub.childSessionId === 'string' && sub.childSessionId.length > 0, 'SUBAGENT', 'subagent_announced requires non-empty childSessionId');
              announced.add(sub.childSessionId);
            } else if (ev.type === 'subagent_state_changed' || ev.type === 'subagent_message') {
              const sub = ev as RuntimeEvent & { childSessionId: string };
              assertContract(typeof sub.childSessionId === 'string' && sub.childSessionId.length > 0, 'SUBAGENT', `${ev.type} requires childSessionId`);
              assertContract(announced.has(sub.childSessionId), 'SUBAGENT', `${ev.type} observed for child ${sub.childSessionId} before subagent_announced`);
            }
          }
          if (options.triggerSubagent) {
            assertContract(c.events.some((e) => e.type === 'subagent_announced'), 'SUBAGENT', 'triggerSubagent was provided but no subagent_announced observed');
          }
          await c.stop();
        } finally {
          await teardown();
        }
      },
    },
  ];

  const filterByTags = (tags: readonly string[]): ContractSuite => {
    const want = new Set(tags);
    return buildSuite(allTests.filter((t) => t.tags.some((tag) => want.has(tag))));
  };

  function buildSuite(tests: ContractTestCase[]): ContractSuite {
    return {
      name: options.name,
      timeoutMs: Math.max(timeoutMs, turnTimeoutMs) + 2_000,
      tests,
      filterByTags,
      findTest(substring: string): ContractTestCase {
        const found = tests.find((t) => t.name.includes(substring));
        if (!found) throw new Error(`No contract test matching '${substring}' in suite '${options.name}'`);
        return found;
      },
      async runAll(): Promise<void> {
        for (const t of tests) await t.run();
      },
      register(api: ContractVitestLikeApi): void {
        api.describe(options.name, () => {
          for (const t of tests) {
            api.it(t.name, () => t.run(), Math.max(timeoutMs, turnTimeoutMs) + 2_000);
          }
        });
      },
    };
  }

  return buildSuite(options.tags ? allTests.filter((t) => t.tags.some((tag) => options.tags!.includes(tag))) : allTests);
}
