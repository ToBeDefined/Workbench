import type { Readable, Writable } from 'node:stream';
import { CoreUdsClient } from './core-client.js';
import type { TrackedSubscription } from './core-client.js';
import { AcpFacadeStdioServer } from './stdio-server.js';
import { createStderrLogger } from './server.js';
import { FacadeSessionsManager } from './sessions.js';
import type { FacadeCorePort } from './sessions.js';
import { PromptTurnEngine } from './prompts.js';
import type { PromptCorePort, FacadePromptInput } from './prompts.js';
import { EchoSuppressionRegistry } from './steering.js';
import { unwrapPermissionResponse } from './permissions.js';
import type { DomainEventLike } from './session-map.js';

export interface RunUdsFacadeOptions {
  input: Readable;
  output: Writable;
  socketPath: string;
  driver?: string | undefined;
  env?: Record<string, string | undefined> | undefined;
  requestTimeoutMs?: number | undefined;
  permissionPollMs?: number | undefined;
}

interface GateChoiceLike {
  id: string;
  label?: string;
  kind?: string;
}

interface GateRecordLike {
  id: string;
  kind?: string;
  status: string;
  title: string;
  summary?: string | null;
  workUnitKey?: string;
  gateKey?: string;
  revision?: number;
  choices?: Array<string | GateChoiceLike>;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function gateThreadId(g: GateRecordLike): string | undefined {
  const wuk = typeof g.workUnitKey === 'string' ? g.workUnitKey : '';
  if (wuk.startsWith('thread:')) {
    const id = wuk.slice('thread:'.length);
    if (id) return id;
  }
  return undefined;
}

function normalizeGateChoices(choices: GateRecordLike['choices']): Array<{ optionId: string; name: string; kind?: string }> {
  const out: Array<{ optionId: string; name: string; kind?: string }> = [];
  for (const c of choices ?? []) {
    if (typeof c === 'string') {
      out.push({ optionId: c, name: c });
    } else if (c && typeof c === 'object' && typeof c.id === 'string' && c.id) {
      const item: { optionId: string; name: string; kind?: string } = {
        optionId: c.id,
        name: typeof c.label === 'string' && c.label ? c.label : c.id,
      };
      if (typeof c.kind === 'string' && c.kind) item.kind = c.kind;
      out.push(item);
    }
  }
  return out;
}

export async function runFacadeOnStdio(opts: RunUdsFacadeOptions): Promise<{ done: Promise<unknown>; close(): Promise<void> }> {
  const socketPath = opts.socketPath || opts.env?.WORKBENCH_CORE_SOCKET || process.env.WORKBENCH_CORE_SOCKET || '';
  if (!socketPath) throw new Error('uds-runtime: missing Core socket path');

  const defaultDriverKind = opts.driver || opts.env?.WB_FACADE_DRIVER || 'omp-rpc';
  const logger = createStderrLogger(opts.env?.WB_FACADE_DEBUG === '1' || process.env.WB_FACADE_DEBUG === '1');

  const client = new CoreUdsClient({
    socketPath,
    requestTimeoutMs: opts.requestTimeoutMs ?? 60_000,
    autoReconnect: true,
    reconnect: { maxAttempts: 20, totalBudgetMs: 60_000 },
  });
  await client.connect();

  const mirrors = new Map<string, Map<string, DomainEventLike>>();
  const threadsCache = new Map<string, Record<string, unknown>>();
  const bindingsCache = new Map<string, Record<string, unknown>>();

  function ingestMirror(ev: DomainEventLike): void {
    if (!ev || typeof ev.threadId !== 'string' || !ev.threadId) return;
    let m = mirrors.get(ev.threadId);
    if (!m) {
      m = new Map();
      mirrors.set(ev.threadId, m);
    }
    const key = ev.eventId ? `id:${ev.eventId}` : `seq:${String(ev.seq ?? 0)}`;
    m.set(key, ev);
    if (m.size > 20_000) {
      const sorted = [...m.values()].sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0));
      for (const old of sorted.slice(0, m.size - 10_000)) {
        const k = old.eventId ? `id:${old.eventId}` : `seq:${String(old.seq ?? 0)}`;
        m.delete(k);
      }
    }
  }

  function readMirror(input: { threadId: string; afterSeq?: number; beforeSeq?: number; limit?: number }): {
    events: DomainEventLike[];
    nextAfterSeq: number;
    hasMore: boolean;
  } {
    const afterSeq = input.afterSeq ?? 0;
    const limit = Math.max(1, Math.min(500, Math.floor(input.limit ?? 200)));
    const m = mirrors.get(input.threadId);
    const all = m ? [...m.values()] : [];
    all.sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0));
    const filtered = all.filter(
      (ev) => (ev.seq ?? 0) > afterSeq && (input.beforeSeq === undefined || (ev.seq ?? 0) < input.beforeSeq),
    );
    const events = filtered.slice(0, limit);
    const lastSeq = events.length > 0 ? (events[events.length - 1]!.seq ?? afterSeq) : afterSeq;
    return { events, nextAfterSeq: lastSeq, hasMore: filtered.length > events.length };
  }

  async function prefetchMirror(threadId: string): Promise<void> {
    let afterSeq = 0;
    for (let page = 0; page < 40; page += 1) {
      const res = await client.request<unknown>('context.events', { threadId, afterSeq, limit: 500 });
      const list = Array.isArray(res) ? res : (isRecord(res) && Array.isArray(res.events) ? res.events : []);
      for (const ev of list) {
        if (isRecord(ev) && typeof ev.type === 'string') ingestMirror(ev as unknown as DomainEventLike);
      }
      if (list.length === 0) break;
      if (isRecord(res) && res.hasMore === true) {
        const next = Number(res.nextAfterSeq ?? 0);
        const lastSeq = Number((list[list.length - 1] as Record<string, unknown>)?.seq ?? 0);
        const step = next > afterSeq ? next : lastSeq;
        if (step <= afterSeq) break;
        afterSeq = step;
      } else {
        break;
      }
    }
  }

  async function prefetchThreads(): Promise<void> {
    try {
      const res = await client.request<unknown>('thread.list', { limit: 200 });
      const r = isRecord(res) ? res : {};
      const threads = Array.isArray(r.threads) ? r.threads : [];
      const bindings = Array.isArray(r.bindings) ? r.bindings : [];
      threadsCache.clear();
      bindingsCache.clear();
      for (const t of threads) {
        if (!isRecord(t)) continue;
        const id = String(t.id ?? t.threadId ?? '');
        if (id) threadsCache.set(id, t);
      }
      for (const b of bindings) {
        if (!isRecord(b)) continue;
        const tid = String(b.thread_id ?? b.threadId ?? '');
        if (tid) bindingsCache.set(tid, b);
      }
    } catch {
      // keep last cached list on transient read failure
    }
  }

  const corePort = {
    async openOrAttach(input: Record<string, unknown> & { cwd: string; driverKind: string }): Promise<Record<string, unknown> & { threadId: string; bindingId: string; driverKind: string }> {
      const allowed: Record<string, unknown> = {
        cwd: input.cwd,
        driverKind: input.driverKind || defaultDriverKind,
        mode: input.mode === 'observed' ? 'observed' : 'managed',
      };
      for (const k of ['threadId', 'taskId', 'model', 'profile', 'resumeSessionId', 'resumeSessionFile', 'systemPromptAppend', 'sourceFile', 'sessionId']) {
        if (input[k] !== undefined) allowed[k] = input[k];
      }
      const res = (await client.request('thread.open', allowed)) as Record<string, unknown>;
      const threadId = String(res.threadId);
      await prefetchMirror(threadId).catch(() => undefined);
      return {
        ...res,
        threadId,
        bindingId: String(res.bindingId ?? ''),
        driverKind: String(res.driverKind ?? input.driverKind ?? defaultDriverKind),
      } as Record<string, unknown> & { threadId: string; bindingId: string; driverKind: string };
    },
    acquireInteractiveLease(input: { threadId: string; controllerId: string }) {
      return { ok: true, lease: { threadId: input.threadId, controllerId: input.controllerId, fencingToken: 0 } };
    },
    getThreadEvents: readMirror,
    getThreadHeadSeq(threadId: string): number {
      const m = mirrors.get(threadId);
      if (!m) return 0;
      let max = 0;
      for (const ev of m.values()) {
        if (typeof ev.seq === 'number' && ev.seq > max) max = ev.seq;
      }
      return max;
    },
    subscribeThreadEvents(input: { threadId: string; afterSeq?: number; signal?: AbortSignal }): AsyncIterable<DomainEventLike> {
      const threadId = input.threadId;
      const afterSeq = input.afterSeq ?? 0;
      const signal = input.signal;
      return {
        [Symbol.asyncIterator]() {
          const queue: DomainEventLike[] = [];
          let wake: (() => void) | null = null;
          let done = false;
          const subRef: { current: TrackedSubscription | null } = { current: null };

          const wakeNow = () => {
            const w = wake;
            wake = null;
            if (w) w();
          };
          const onAbort = () => {
            done = true;
            wakeNow();
            const h0 = subRef.current;
            if (h0) void h0.unsubscribe().catch(() => undefined);
          };

          if (signal) {
            if (signal.aborted) done = true;
            else signal.addEventListener('abort', onAbort, { once: true });
          }

          if (!done) {
            client
              .subscribeEvents(
                threadId,
                (ev) => {
                  ingestMirror(ev);
                  if (!done) {
                    queue.push(ev);
                    wakeNow();
                  }
                },
                { afterSeq },
              )
              .then((h) => {
                subRef.current = h;
                if (done) void h.unsubscribe().catch(() => undefined);
              })
              .catch(() => {
                done = true;
                wakeNow();
              });
          }

          return (async function* (): AsyncGenerator<DomainEventLike> {
            try {
              while (!done) {
                if (queue.length > 0) {
                  yield queue.shift()!;
                  continue;
                }
                await new Promise<void>((resolve) => {
                  wake = resolve;
                });
              }
            } finally {
              done = true;
              if (signal) signal.removeEventListener('abort', onAbort);
              const h1 = subRef.current;
              if (h1) await h1.unsubscribe().catch(() => undefined);
            }
          })();
        },
      };
    },
    listThreadsInfo(): { threads: unknown[]; bindings: unknown[] } {
      const bindings = [...threadsCache.keys()].map((tid) => bindingsCache.get(tid) ?? { threadId: tid, thread_id: tid });
      return { threads: [...threadsCache.values()], bindings };
    },
    async prompt(input: FacadePromptInput): Promise<Record<string, unknown>> {
      const src = input as unknown as Record<string, unknown>;
      const params: Record<string, unknown> = { threadId: input.threadId };
      for (const k of ['text', 'bindingId', 'localPromptId', 'logicalTurnKey', 'controllerId', 'mode']) {
        if (src[k] !== undefined) params[k] = src[k];
      }
      if (params.text === undefined && typeof src.prompt === 'string') params.text = src.prompt;
      return client.request<Record<string, unknown>>('thread.prompt', params, { timeoutMs: opts.requestTimeoutMs ?? 60_000 });
    },
    async interrupt(input: { threadId: string; bindingId?: string; reason?: string }): Promise<Record<string, unknown>> {
      const params: Record<string, unknown> = { threadId: input.threadId };
      if (input.bindingId !== undefined) params.bindingId = input.bindingId;
      if (input.reason !== undefined) params.reason = input.reason;
      return client.request<Record<string, unknown>>('thread.cancel', params);
    },
    async steer(input: { threadId: string; text: string; bindingId?: string; controllerId?: string }): Promise<Record<string, unknown>> {
      const params: Record<string, unknown> = { threadId: input.threadId, text: input.text, fallbackToPrompt: true };
      if (input.bindingId !== undefined) params.bindingId = input.bindingId;
      if (input.controllerId !== undefined) params.controllerId = input.controllerId;
      return client.request<Record<string, unknown>>('thread.steer', params);
    },
    async close(input?: unknown): Promise<Record<string, unknown>> {
      const params: Record<string, unknown> = {};
      if (typeof input === 'string') params.threadId = input;
      else if (isRecord(input)) {
        for (const k of ['threadId', 'bindingId', 'park']) if (input[k] !== undefined) params[k] = input[k];
      }
      return client.request<Record<string, unknown>>('thread.close', params);
    },
    controllerLeases: {
      release: (_threadId: string, _controllerId?: string) => true,
    },
  };

  const suppression = new EchoSuppressionRegistry();
  let stdioServer: AcpFacadeStdioServer | null = null;

  const coreAsSessionsPort = corePort as unknown as FacadeCorePort;
  const coreAsPromptPort = corePort as unknown as PromptCorePort;

  const sessions: FacadeSessionsManager = new FacadeSessionsManager({
    core: coreAsSessionsPort,
    defaultDriverKind,
    emitNotification: (_connId, method, params) => {
      stdioServer?.sendNotification(method, params);
    },
    shouldSuppressEvent: (ev): boolean => prompts.shouldSuppressEvent(ev),
    logger: {
      debug: (m, meta) => logger.debug(m, meta),
      warn: (m, meta) => logger.error(m, meta),
    },
  });

  const prompts: PromptTurnEngine = new PromptTurnEngine({
    core: coreAsPromptPort,
    suppression,
    promptTimeoutMs: Number(opts.env?.WB_FACADE_PROMPT_TIMEOUT_MS ?? 30 * 60_000),
    resolveController: (connId, threadId): { allowed: boolean; controllerId?: string | undefined; bindingId?: string | undefined; role?: string | undefined } => {
      const info = sessions.getSessionInfo(connId, threadId);
      if (!info) return { allowed: true, controllerId: undefined, bindingId: undefined, role: undefined };
      return {
        allowed: info.role === 'controller' && !info.detached,
        controllerId: info.controllerId,
        bindingId: info.bindingId,
        role: info.role,
      };
    },
    onCancelThreadPermissions: async (_threadId, _reason) => undefined,
  });

  const CONN_ID = 'uds-stdio-facade';
  const sessionsH = sessions.createHandlers(CONN_ID);
  const promptsH = prompts.createHandlers(CONN_ID);

  const handlers: Record<string, (params: unknown) => Promise<unknown>> = {
    ...sessionsH,
    ...promptsH,
    'session/load': async (params) => {
      const sid = isRecord(params) && typeof params.sessionId === 'string' ? params.sessionId : '';
      if (sid) await prefetchMirror(sid).catch(() => undefined);
      return sessionsH['session/load']!(params);
    },
    'session/resume': async (params) => {
      const sid = isRecord(params) && typeof params.sessionId === 'string' ? params.sessionId : '';
      if (sid) await prefetchMirror(sid).catch(() => undefined);
      return sessionsH['session/resume']!(params);
    },
    'session/list': async (params) => {
      await prefetchThreads();
      return sessionsH['session/list']!(params);
    },
    'session/prompt': async (params) => {
      const sid = isRecord(params) && typeof params.sessionId === 'string' ? params.sessionId : '';
      if (sid) await prefetchMirror(sid).catch(() => undefined);
      return promptsH['session/prompt']!(params);
    },
  };

  stdioServer = new AcpFacadeStdioServer({
    input: opts.input,
    output: opts.output,
    handlers,
    caps: { forkEnabled: false, agentName: 'workbench-core-facade', version: '0.1.0', httpMcp: false, sseMcp: false },
    env: opts.env ? { ...opts.env } : { ...process.env },
    logger,
  });

  const pendingGates = new Map<string, { rpcRequestId: string | null; rejectChoiceId: string | null; actionDigest: string | null }>();
  let pollingGates = false;
  let stopped = false;

  async function resolveCoreGate(gateId: string, choice: string, actionDigest?: string | null): Promise<void> {
    try {
      const params: Record<string, unknown> = {
        gateId,
        choice,
        idempotencyKey: `acp-facade-${gateId}-${choice}`,
      };
      if (actionDigest && actionDigest.length >= 8) params.actionDigest = actionDigest;
      await client.request('gate.resolve', params);
    } catch (err) {
      logger.debug('gate.resolve failed (may already be resolved)', { gateId, err: err instanceof Error ? err.message : String(err) });
    }
  }

  async function pollPermissionGates(): Promise<void> {
    if (pollingGates || stopped || !stdioServer) return;
    pollingGates = true;
    try {
      const res = await client.request<{ gates?: GateRecordLike[] }>('gate.list', { status: 'open', limit: 100 });
      const gates = Array.isArray(res?.gates) ? res.gates : [];
      const seenOpenIds = new Set<string>();

      for (const g of gates) {
        if (!g || g.status !== 'open' || g.kind !== 'permission') continue;
        const tid = gateThreadId(g);
        if (!tid) continue;
        if (!sessions.getSessionInfo(CONN_ID, tid)) continue;
        seenOpenIds.add(g.id);
        if (pendingGates.has(g.id)) continue;

        const options = normalizeGateChoices(g.choices);
        const rejectOpt = options.find((o) => o.kind === 'reject_once' || (!o.kind && /reject/i.test(o.optionId)));
        const rpcIdsBefore = new Set(stdioServer.server.pendingOutboundRequestIds());
        const reqPromise = stdioServer.requestClient('session/request_permission', {
          sessionId: tid,
          options,
          toolCall: {
            toolCallId: String(g.gateKey ?? g.id),
            title: String(g.title ?? 'Permission'),
          },
        });
        const newIds = stdioServer.server.pendingOutboundRequestIds().filter((id) => !rpcIdsBefore.has(id));
        const rawG = g as unknown as Record<string, unknown>;
        const gMeta = rawG.meta && typeof rawG.meta === 'object' ? (rawG.meta as Record<string, unknown>) : {};
        const digestVal = typeof rawG.actionDigest === 'string' && rawG.actionDigest.length >= 8
          ? rawG.actionDigest
          : (typeof gMeta.actionDigest === 'string' && gMeta.actionDigest.length >= 8 ? gMeta.actionDigest : null);
        pendingGates.set(g.id, {
          rpcRequestId: newIds[0] ?? null,
          rejectChoiceId: rejectOpt?.optionId ?? null,
          actionDigest: digestVal,
        });

        void reqPromise
          .then(async (raw) => {
            const un = unwrapPermissionResponse(raw);
            const digestForResolve = pendingGates.get(g.id)?.actionDigest ?? null;
            if (!un.cancelled && un.optionId) {
              await resolveCoreGate(g.id, un.optionId, digestForResolve);
            } else {
              const rejectChoice = pendingGates.get(g.id)?.rejectChoiceId;
              if (rejectChoice) await resolveCoreGate(g.id, rejectChoice, digestForResolve);
            }
          })
          .catch(() => undefined)
          .finally(() => {
            pendingGates.delete(g.id);
          });
      }

      for (const [gateId, entry] of pendingGates) {
        if (seenOpenIds.has(gateId)) continue;
        if (entry.rpcRequestId && stdioServer.server.pendingOutboundRequestIds().includes(entry.rpcRequestId)) {
          stdioServer.server.cancelClientRequest(entry.rpcRequestId, 'gate_resolved_elsewhere');
        }
        pendingGates.delete(gateId);
      }
    } catch {
      // transient UDS error: next tick retries
    } finally {
      pollingGates = false;
    }
  }

  const permTimer = setInterval(() => {
    void pollPermissionGates();
  }, opts.permissionPollMs ?? 1_000);
  permTimer.unref?.();

  stdioServer.start();
  let cleanupPromise: Promise<void> | null = null;
  const cleanup = (): Promise<void> => {
    if (cleanupPromise) return cleanupPromise;
    cleanupPromise = (async () => {
      stopped = true;
      clearInterval(permTimer);
      try { prompts.dispose(); } catch {}
      try { sessions.dispose(); } catch {}
      try { await client.close(); } catch {}
    })();
    return cleanupPromise;
  };

  const done = stdioServer.closed.then(cleanup);
  let closePromise: Promise<void> | null = null;

  return {
    done,
    close() {
      if (closePromise) return closePromise;
      closePromise = (async () => {
        try { await stdioServer!.close('uds_runtime_close'); } catch {}
        await cleanup();
      })();
      return closePromise;
    },
  };
}

export default { runFacadeOnStdio };
