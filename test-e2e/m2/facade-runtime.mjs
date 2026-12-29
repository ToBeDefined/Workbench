// In-process Facade runtime module loaded by `wb acp-facade` via WB_ACP_FACADE_RUNTIME_MODULE.
// Bridges real ACP stdio traffic to the scripted fake Core over UDS (offline, no paid model calls).
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = process.env.WB_REPO_ROOT || path.resolve(HERE, '..', '..');
const imp = (rel) => import(pathToFileURL(path.join(REPO, rel)).href);

function extractPromptText(params) {
  if (!params || !Array.isArray(params.prompt)) return undefined;
  const parts = [];
  for (const block of params.prompt) {
    if (block && typeof block.text === 'string') parts.push(block.text);
  }
  return parts.join('\n');
}

export async function runFacadeOnStdio(opts) {
  const input = opts.input;
  const output = opts.output;
  const env = opts.env || process.env;
  const coreSocket = env.WB_CORE_TEST_SOCKET || opts.socketPath;
  if (!coreSocket) throw new Error('facade-runtime: missing Core socket path');

  const [
    { UdsClient },
    { AcpFacadeStdioServer },
    { FacadeSessionsManager },
    { PromptTurnEngine },
    { EchoSuppressionRegistry, SteeringEngine },
    { FacadePermissionRouter },
    { ForkSessionEngine },
  ] = await Promise.all([
    imp('packages/protocol/src/uds-client.ts'),
    imp('packages/acp-facade/src/stdio-server.ts'),
    imp('packages/acp-facade/src/sessions.ts'),
    imp('packages/acp-facade/src/prompts.ts'),
    imp('packages/acp-facade/src/steering.ts'),
    imp('packages/acp-facade/src/permissions.ts'),
    imp('packages/acp-facade/src/fork.ts'),
  ]);

  const client = new UdsClient({ socketPath: coreSocket, requestTimeoutMs: 15_000 });
  let connected = false;
  for (let attempt = 0; attempt < 40 && !connected; attempt++) {
    try {
      await client.connect(2_000);
      connected = true;
    } catch {
      await new Promise((r) => setTimeout(r, 100));
    }
  }
  if (!connected) throw new Error('facade-runtime could not connect Core UDS at ' + coreSocket);

  const CONN_ID = 'stdio-facade-conn';
  const defaultDriver = env.WB_FACADE_DRIVER || 'omp-rpc';
  const mirror = new Map();
  const mirrorSubs = new Map();
  const knownThreads = new Map();
  const knownBindings = new Map();
  const seenPerms = new Set();
  const forkSyncQueue = [];
  const audit = (method, params) => {
    void client.request('core.acp_rpc', {
      method,
      sessionId: params && typeof params.sessionId === 'string' ? params.sessionId : undefined,
      text: extractPromptText(params),
      at: Date.now(),
    }, { timeoutMs: 2000 }).catch(() => {});
  };

  const mergeIntoMirror = (ev) => {
    if (!ev || typeof ev !== 'object' || typeof ev.threadId !== 'string') return;
    let m = mirror.get(ev.threadId);
    if (!m) { m = new Map(); mirror.set(ev.threadId, m); }
    const key = typeof ev.eventId === 'string' && ev.eventId ? ev.eventId : 'seq:' + ev.seq;
    m.set(key, ev);
  };

  const refreshMirror = async (threadId) => {
    const existing = mirror.get(threadId);
    if (existing) existing.clear();
    let afterSeq = 0;
    for (let page = 0; page < 20; page++) {
      const res = await client.request('context.events', { threadId, afterSeq, limit: 500 });
      const events = Array.isArray(res && res.events) ? res.events : [];
      for (const ev of events) mergeIntoMirror(ev);
      if (!res || !res.hasMore || events.length === 0) break;
      const next = Number(res.nextAfterSeq);
      if (!Number.isFinite(next) || next <= afterSeq) break;
      afterSeq = next;
    }
  };

  let permRouter = null;
  const notifyPermissionIfNeeded = (ev) => {
    if (!ev || ev.type !== 'permission_requested' || !permRouter) return;
    const p = ev.payload || {};
    const rid = String(p.requestId || ev.eventId || '');
    if (!rid || seenPerms.has(rid)) return;
    seenPerms.add(rid);
    queueMicrotask(() => {
      void permRouter
        .handlePermissionRequest({
          threadId: ev.threadId,
          requestId: rid,
          title: p.title || 'Permission required',
          toolKind: p.toolKind || 'bash',
          ...(p.command !== undefined ? { command: p.command } : {}),
          ...(Array.isArray(p.options) ? { options: p.options } : {}),
        })
        .catch(() => {});
    });
  };

  const ensureMirrorSub = async (threadId) => {
    if (mirrorSubs.has(threadId)) return mirrorSubs.get(threadId);
    const p = (async () => {
      let maxSeq = 0;
      const m = mirror.get(threadId);
      if (m) for (const ev of m.values()) if (typeof ev.seq === 'number' && ev.seq > maxSeq) maxSeq = ev.seq;
      try {
        return await client.subscribe('thread.events', { threadId, afterSeq: maxSeq, limit: 200 }, (ev) => {
          mergeIntoMirror(ev);
          notifyPermissionIfNeeded(ev);
        });
      } catch {
        return null;
      }
    })();
    mirrorSubs.set(threadId, p);
    return p;
  };

  const fakeBrokerPort = {
    openApproval: async (spec) => {
      const meta = spec && typeof spec.meta === 'object' ? spec.meta : {};
      const threadId = spec.threadId || meta.threadId || undefined;
      const res = await client.request('core.gate.open', {
        title: String(spec.title || 'Permission'),
        ...(threadId ? { threadId } : {}),
        ...(Array.isArray(spec.choices) ? { choices: spec.choices } : {}),
        meta,
      });
      const gateId = String(res.gateId);
      let resolveOutcome;
      const outcome = new Promise((resolve) => { resolveOutcome = resolve; });
      return {
        gateId,
        outcome,
        cancel: async (reason) => {
          try { await client.request('core.gate.cancel', { gateId, reason: reason || 'cancelled' }); } catch { /* best effort */ }
          resolveOutcome({ outcome: 'cancelled' });
        },
      };
    },
    completeApproval: async (input) => client.request('core.gate.resolve', { gateId: input.gateId, choice: input.choice }),
    cancelPendingForThread: async (threadId) => {
      try { return await client.request('core.cancel_pending_gates', { threadId }); } catch { return null; }
    },
  };

  const corePort = {
    openOrAttach: async (input) => {
      const threadIdInput = input.threadId || input.sessionId;
      const res = await client.request('core.open', {
        ...(threadIdInput ? { threadId: threadIdInput } : {}),
        cwd: input.cwd || process.cwd(),
        driverKind: input.driverKind || defaultDriver,
        ...(input.resumeSessionId ? { resumeSessionId: input.resumeSessionId } : {}),
      });
      const threadId = String(res.threadId);
      knownThreads.set(threadId, { id: threadId, threadId, cwd: input.cwd || '/tmp', updatedAt: new Date().toISOString(), title: 'WB Fake Session' });
      knownBindings.set(threadId, { threadId, thread_id: threadId, driverKind: input.driverKind || defaultDriver, driver_kind: input.driverKind || defaultDriver });
      await refreshMirror(threadId);
      void ensureMirrorSub(threadId);
      return {
        threadId,
        bindingId: String(res.bindingId || ('bnd_' + threadId)),
        driverKind: String(res.driverKind || input.driverKind || defaultDriver),
        status: res.status || 'open',
      };
    },
    acquireInteractiveLease: () => ({ ok: true, lease: { fencingToken: 1 } }),
    getThreadEvents: ({ threadId, afterSeq = 0, beforeSeq, limit = 200 }) => {
      const m = mirror.get(threadId);
      const all = m ? [...m.values()] : [];
      all.sort((a, b) => (a.seq || 0) - (b.seq || 0));
      const filtered = all.filter((ev) => (ev.seq || 0) > afterSeq && (beforeSeq === undefined || (ev.seq || 0) < beforeSeq));
      const lim = Math.max(1, Math.floor(limit));
      const events = filtered.slice(0, lim);
      return {
        events,
        nextAfterSeq: events.length ? events[events.length - 1].seq : afterSeq,
        hasMore: filtered.length > events.length,
      };
    },
    getThreadHeadSeq: (threadId) => {
      const m = mirror.get(threadId);
      let maxSeq = 0;
      if (m) for (const ev of m.values()) if (typeof ev.seq === 'number' && ev.seq > maxSeq) maxSeq = ev.seq;
      return maxSeq;
    },
    subscribeThreadEvents: ({ threadId, afterSeq = 0, signal }) => ({
      [Symbol.asyncIterator]() {
        return (async function* () {
          const q = [];
          let wake = null;
          let done = false;
          let handle = null;
          const pushWake = () => { if (wake) { const w = wake; wake = null; w(); } };
          const onAbort = () => { done = true; pushWake(); };
          if (signal) {
            if (signal.aborted) done = true;
            else signal.addEventListener('abort', onAbort, { once: true });
          }
          try {
            try {
              handle = await client.subscribe('thread.events', { threadId, afterSeq, limit: 200 }, (ev) => {
                mergeIntoMirror(ev);
                notifyPermissionIfNeeded(ev);
                if (!done) { q.push(ev); pushWake(); }
              });
            } catch {
              return;
            }
            if (done) return;
            while (!done) {
              while (q.length > 0) yield q.shift();
              if (done) break;
              await new Promise((resolve) => { wake = resolve; });
            }
          } finally {
            if (signal) signal.removeEventListener('abort', onAbort);
            done = true;
            if (handle) { try { await handle.unsubscribe(); } catch { /* ignore */ } }
          }
        })();
      },
    }),
    listThreadsInfo: () => ({ threads: [...knownThreads.values()], bindings: [...knownBindings.values()] }),
    prompt: async (input) => {
      const r = await client.request('core.prompt', {
        threadId: input.threadId,
        text: input.text,
        ...(input.localPromptId !== undefined ? { localPromptId: input.localPromptId } : {}),
        ...(input.logicalTurnKey !== undefined ? { logicalTurnKey: input.logicalTurnKey } : {}),
        ...(input.bindingId !== undefined ? { bindingId: input.bindingId } : {}),
      });
      return r && typeof r === 'object' ? r : { localPromptId: input.localPromptId, status: 'sent' };
    },
    interrupt: async (input) => {
      try { return await client.request('core.cancel', { threadId: input.threadId, ...(input.reason ? { reason: input.reason } : {}) }); }
      catch { return { cancelled: true }; }
    },
    steer: async (input) => {
      try { return await client.request('core.steer', { threadId: input.threadId, text: input.text, fallbackToPrompt: false }); }
      catch { return { kind: 'no_active_turn' }; }
    },
    close: async () => {},
  };

  const suppression = new EchoSuppressionRegistry();
  const prompts = new PromptTurnEngine({
    core: corePort,
    suppression,
    onCancelThreadPermissions: async (tid, reason) => { permRouter?.cancelForThread(tid, reason); },
  });
  const steering = new SteeringEngine({ core: corePort, suppression, resolveControllerId: () => undefined });

  const forkStore = {
    persistForkedThreadWithPrefix: (input) => { forkSyncQueue.push(input); },
    updateForkOutcome: () => {},
  };
  const fork = new ForkSessionEngine({ core: corePort, store: forkStore, defaultDriverKind: defaultDriver, preferNativeFork: false });

  let stdioServer = null;
  permRouter = new FacadePermissionRouter({
    policyEvaluator: () => ({ decision: 'ask_user', reasonCode: 'facade_e2e_ask', matchedSummary: 'fake core permission request' }),
    approvalBroker: fakeBrokerPort,
    getOnlineController: () => ({ connId: CONN_ID }),
    sendControllerRequest: (_connId, method, params) => {
      if (method === 'session/request_permission') {
        void client.request('core.perm_wire', {
          sessionId: params && params.sessionId,
          optionsCount: params && Array.isArray(params.options) ? params.options.length : 0,
          at: Date.now(),
        }, { timeoutMs: 2000 }).catch(() => {});
      }
      return stdioServer.requestClient(method, params);
    },
  });

  const sessions = new FacadeSessionsManager({
    core: corePort,
    defaultDriverKind: defaultDriver,
    emitNotification: (_connId, method, params) => { stdioServer?.sendNotification(method, params); },
    shouldSuppressEvent: (ev) => prompts.shouldSuppressEvent(ev),
  });

  const sessionsH = sessions.createHandlers(CONN_ID);
  const promptsH = prompts.createHandlers(CONN_ID);
  const forkH = fork.createHandlers(CONN_ID);

  const handlers = {
    ...sessionsH,
    ...promptsH,
    ...forkH,
    'session/load': async (params, ...rest) => {
      const sid = params && params.sessionId;
      if (typeof sid === 'string' && sid) { await refreshMirror(sid); void ensureMirrorSub(sid); }
      return sessionsH['session/load'](params, ...rest);
    },
    'session/resume': async (params, ...rest) => {
      const sid = params && params.sessionId;
      if (typeof sid === 'string' && sid) { await refreshMirror(sid); void ensureMirrorSub(sid); }
      return sessionsH['session/resume'](params, ...rest);
    },
    'session/fork': async (params, ...rest) => {
      const parentId = params && params.sessionId;
      if (typeof parentId === 'string' && parentId) await refreshMirror(parentId);
      const res = await forkH['session/fork'](params, ...rest);
      const pending = forkSyncQueue.splice(0);
      for (const item of pending) {
        await client.request('core.fork.register', {
          childThreadId: item.childThreadId,
          events: item.prefixEvents || [],
          cwd: item.cwd || process.cwd(),
          driverKind: item.driverKind || defaultDriver,
        });
        await refreshMirror(item.childThreadId);
      }
      return res;
    },
    '_session/steering': (params, ...rest) => steering.handleSteering(CONN_ID, params, ...rest),
  };

  for (const method of ['session/new', 'session/load', 'session/resume', 'session/prompt', 'session/fork', 'session/cancel', '_session/steering']) {
    const fn = handlers[method];
    if (typeof fn !== 'function') continue;
    handlers[method] = (params, ...rest) => {
      audit(method, params);
      return fn(params, ...rest);
    };
  }

  stdioServer = new AcpFacadeStdioServer({
    input,
    output,
    handlers,
    caps: { forkEnabled: true, agentName: 'wb-e2e-facade', version: '0.1.0' },
    logger: { debug: () => {}, error: (m, meta) => process.stderr.write(`[wb-e2e-facade err] ${m} ${JSON.stringify(meta || {})}\n`) },
  });

  let cleanupPromise = null;
  const cleanup = () => {
    if (cleanupPromise) return cleanupPromise;
    cleanupPromise = (async () => {
      for (const p of mirrorSubs.values()) {
        try { const h = await p; if (h) await h.unsubscribe(); } catch { /* ignore */ }
      }
      mirrorSubs.clear();
      try { permRouter?.dispose?.(); } catch { /* ignore */ }
      try { sessions.dispose(); } catch { /* ignore */ }
      try { prompts.dispose(); } catch { /* ignore */ }
      try { await client.close(); } catch { /* ignore */ }
    })();
    return cleanupPromise;
  };

  stdioServer.start();
  const done = stdioServer.closed.then(cleanup);
  let closePromise = null;

  return {
    done,
    close() {
      if (closePromise) return closePromise;
      closePromise = (async () => {
        try { await stdioServer.close('runtime_close'); } catch { /* ignore */ }
        await cleanup();
      })();
      return closePromise;
    },
  };
}

export default { runFacadeOnStdio };
