// Scripted offline Core UDS server for M2 E2E acceptance.
// Serves both the ACP Facade bridge RPCs and the Luau stdio-bridge RPCs over real UDS framing.
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, '..', '..');
const { UdsServer } = await import(pathToFileURL(path.join(REPO, 'packages/protocol/src/uds-server.ts')).href);

function isRecord(v) {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function shortTagOf(text, fallback) {
  const m = /WB_TAG_([A-Za-z0-9]+)/.exec(String(text || ''));
  return m ? m[1] : String(fallback);
}

export async function createFakeCore({ socketPath }) {
  const state = {
    threads: new Map(),
    promptLog: [],
    steerLog: [],
    cancelLog: [],
    forceSteerRefusal: false,
    eventReads: 0,
    acpRpcLog: [],
    wirePermissionRequests: [],
    resolveCalls: [],
    gates: new Map(),
    subscriptions: new Set(),
    threadCounter: 0,
    agentCounter: 0,
    gateCounter: 0,
    eventUid: 0,
    closed: false,
    server: null,
  };

  const threadsAll = () => [...state.threads.values()];

  function emit(thread, type, payload) {
    if (state.closed) return null;
    const ev = {
      eventId: 'evt_' + ++state.eventUid + '_' + thread.seq,
      seq: ++thread.seq,
      threadId: thread.threadId,
      type,
      payload: payload || {},
      occurredAt: Date.now(),
    };
    thread.events.push(ev);
    for (const sub of state.subscriptions) {
      if (!sub.closed && (sub.kind === 'all' || sub.threadId === thread.threadId)) sub.push(ev);
    }
    return ev;
  }

  function ensureThread(threadId, cwd = '/tmp', driverKind = 'omp-rpc') {
    if (state.threads.has(threadId)) return state.threads.get(threadId);
    const t = {
      threadId,
      bindingId: 'bnd_' + threadId,
      cwd,
      driverKind,
      title: 'WB Fake Session',
      events: [],
      seq: 0,
      agent: { id: 'fake-agent-' + ++state.agentCounter, running: true, promptCount: 0, startedAt: Date.now() },
      currentTurn: null,
      timers: new Set(),
    };
    state.threads.set(threadId, t);
    emit(t, 'session_info_update', { title: t.title });
    return t;
  }

  function clearTimers(thread) {
    for (const id of thread.timers) clearTimeout(id);
    thread.timers.clear();
  }

  function later(thread, ms, fn) {
    const id = setTimeout(() => {
      thread.timers.delete(id);
      if (!state.closed) fn();
    }, ms);
    thread.timers.add(id);
    id.unref?.();
  }

  function finishTurn(thread, extra = {}) {
    const turn = thread.currentTurn;
    if (!turn) return;
    clearTimers(thread);
    thread.currentTurn = null;
    emit(thread, 'session_settled', {
      localPromptId: turn.localPromptId,
      logicalTurnKey: turn.logicalTurnKey,
      ...extra,
    });
  }

  function startTurn(thread, text, localPromptId, logicalTurnKey) {
    if (thread.currentTurn) clearTimers(thread);
    const turn = { localPromptId, logicalTurnKey, cancelled: false, steeredTexts: [], startedAt: Date.now() };
    thread.currentTurn = turn;
    const n = ++thread.agent.promptCount;
    const short = shortTagOf(text, n);

    if (text.includes('PERM')) {
      later(thread, 160, () => {
        if (thread.currentTurn !== turn) return;
        turn.awaitingPermission = true;
        emit(thread, 'permission_requested', {
          requestId: 'perm_' + localPromptId,
          title: 'Allow safe command execution?',
          toolKind: 'bash',
          command: 'echo wb-test',
          options: [
            { optionId: 'allow_once', kind: 'allow_once', name: 'Allow once' },
            { optionId: 'reject_once', kind: 'reject_once', name: 'Reject once' },
          ],
        });
      });
      return;
    }

    if (text.includes('TOOL')) {
      later(thread, 90, () => {
        if (thread.currentTurn !== turn) return;
        emit(thread, 'tool_started', {
          toolCallId: 'tc_' + localPromptId,
          toolName: 'ReadFile',
          kind: 'read',
          status: 'in_progress',
          input: { path: 'README.md' },
        });
      });
      later(thread, 200, () => {
        if (thread.currentTurn !== turn) return;
        emit(thread, 'tool_completed', { toolCallId: 'tc_' + localPromptId, status: 'completed', outputSummary: 'WB_TOOL_DONE_4242' });
      });
      const reply = 'WB_TOOL_REPLY_' + short + '_OK';
      later(thread, 290, () => { if (thread.currentTurn === turn) emit(thread, 'message_delta', { delta: reply.slice(0, 8) }); });
      later(thread, 350, () => { if (thread.currentTurn === turn) emit(thread, 'message_delta', { delta: reply.slice(8) }); });
      later(thread, 420, () => finishTurn(thread));
      return;
    }

    if (text.includes('LONG')) {
      later(thread, 90, () => {
        if (thread.currentTurn !== turn) return;
        emit(thread, 'message_delta', { delta: 'WB_LONG_RUNNING_' + short });
      });
      return;
    }

    const reply = 'WB_REPLY_' + short + '_OK';
    later(thread, 80, () => { if (thread.currentTurn === turn) emit(thread, 'message_delta', { delta: reply.slice(0, 7) }); });
    later(thread, 150, () => { if (thread.currentTurn === turn) emit(thread, 'message_delta', { delta: reply.slice(7) }); });
    later(thread, 230, () => finishTurn(thread));
  }

  function gateRecord(g) {
    const resolved = g.status === 'resolved' || g.status === 'cancelled';
    return {
      id: g.gateId,
      taskId: g.taskId ?? null,
      runId: null,
      workUnitKey: 'wu-m2e2e',
      gateKey: 'gk-' + g.gateId,
      kind: 'permission',
      status: resolved ? (g.status === 'cancelled' ? 'cancelled' : 'resolved') : 'open',
      title: g.title || 'Gate',
      summary: g.summary || g.title || 'fake core gate',
      choices: ['approve', 'reject'],
      recommended: 'approve',
      riskClass: g.riskClass || 'A2',
      timeoutPolicy: { timeoutAction: 'pause_safe' },
      expiresAt: null,
      resolution: resolved ? { choice: g.choice || 'approve' } : null,
      openedAt: g.openedAt || Date.now() - 5000,
      resolvedAt: resolved ? (g.resolvedAt || Date.now()) : null,
      revision: g.revision || 1,
    };
  }

  function settleGate(g, choice, isCancel) {
    g.status = isCancel ? 'cancelled' : 'resolved';
    g.choice = choice;
    g.resolvedAt = Date.now();
    g.revision = (g.revision || 1) + 1;
    const tid = g.threadId || null;
    const t = tid ? state.threads.get(tid) : null;
    if (t && t.currentTurn) {
      const marker = !isCancel && String(choice).startsWith('allow') ? 'WB_PERM_APPROVED_OK' : 'WB_PERM_REJECTED_OK';
      emit(t, 'message_delta', { delta: marker });
      finishTurn(t, { permissionChoice: choice });
    }
  }

  function makeEventStream(threadIdFilter, afterSeq, ctx, kind) {
    const connId = ctx && ctx.connectionId;
    return (async function* () {
      const q = [];
      let wake = null;
      const sub = {
        threadId: threadIdFilter,
        kind,
        connId,
        closed: false,
        push: (ev) => {
          if (sub.closed) return;
          if (q.length > 2000) q.shift();
          q.push(ev);
          if (wake) { const w = wake; wake = null; w(); }
        },
        close: () => {
          sub.closed = true;
          if (wake) { const w = wake; wake = null; w(); }
        },
      };
      state.subscriptions.add(sub);
      try {
        if (threadIdFilter) {
          const t = state.threads.get(threadIdFilter);
          if (t) for (const ev of t.events) if (ev.seq > afterSeq) q.push(ev);
        }
        while (!sub.closed && !state.closed) {
          if (q.length === 0) {
            await new Promise((r) => { wake = r; });
          }
          while (q.length > 0 && !sub.closed) yield q.shift();
        }
      } finally {
        sub.closed = true;
        state.subscriptions.delete(sub);
      }
    })();
  }

  const router = {
    async handleRequest(id, method, params, ctx) {
      if (state.closed) return { error: { code: -32000, message: 'fake core closed' } };
      const p = isRecord(params) ? params : {};

      switch (method) {
        case 'system.health':
        case 'ping':
          return { result: { ok: true } };

        case 'core.acp_rpc':
          state.acpRpcLog.push(p);
          return { result: { ok: true } };

        case 'core.perm_wire':
          state.wirePermissionRequests.push(p);
          return { result: { ok: true } };

        case 'task.list': {
          const gates = [...state.gates.values()].map(gateRecord);
          return {
            result: {
              version: 1,
              tasks: [
                {
                  id: 't-m2e2e-1',
                  title: 'Mission Control E2E fixture task',
                  goal: 'Offline scripted acceptance task',
                  status: 'running',
                  cwd: '/tmp/wb-e2e-workspace',
                  updatedAt: new Date().toISOString(),
                },
              ],
              gates,
            },
          };
        }

        case 'gate.list':
          return { result: { gates: [...state.gates.values()].map(gateRecord) } };

        case 'gate.get': {
          const g = state.gates.get(String(p.gateId || p.id || ''));
          return { result: { gate: g ? gateRecord(g) : null } };
        }

        case 'gate.resolve':
        case 'core.gate.resolve': {
          const gateId = String(p.gateId || '');
          let g = state.gates.get(gateId);
          if (!g) {
            g = { gateId, status: 'open', title: 'Gate ' + gateId, riskClass: 'A2', threadId: p.threadId || null, openedAt: Date.now() };
            state.gates.set(gateId, g);
          }
          const choice = String(p.choice || 'approve');
          state.resolveCalls.push({ gateId, choice, at: Date.now(), idempotencyKey: p.idempotencyKey ?? null, method });
          settleGate(g, choice, false);
          const rec = gateRecord(g);
          return { result: { gateId, status: 'resolved', resolution: rec.resolution, choice, gate: rec } };
        }

        case 'gate.cancel':
        case 'core.gate.cancel': {
          const gateId = String(p.gateId || '');
          const g = state.gates.get(gateId);
          if (g && g.status === 'open') settleGate(g, String(p.choice || 'reject_once'), true);
          return { result: { ok: true, gateId, status: g ? g.status : 'cancelled' } };
        }

        case 'core.cancel_pending_gates':
          return { result: { ok: true, cancelled: 0 } };

        case 'events.subscribe':
          return makeEventStream(null, Number(p.afterSeq || 0), ctx, 'all');

        case 'thread.events':
          return makeEventStream(String(p.threadId || ''), Number(p.afterSeq || 0), ctx, 'thread');

        case 'core.open': {
          const requested = p.threadId || p.sessionId;
          const threadId = requested
            ? String(requested)
            : 'th_' + ++state.threadCounter + '_' + Math.random().toString(36).slice(2, 6);
          const existed = state.threads.has(threadId);
          const t = ensureThread(threadId, p.cwd || '/tmp', p.driverKind || 'omp-rpc');
          return {
            result: {
              threadId: t.threadId,
              bindingId: t.bindingId,
              driverKind: t.driverKind,
              status: 'open',
              reused: existed,
              agentId: t.agent.id,
            },
          };
        }

        case 'core.prompt': {
          const t = ensureThread(String(p.threadId), '/tmp', 'omp-rpc');
          const localPromptId = p.localPromptId || 'lp_' + Date.now().toString(36);
          const logicalTurnKey = p.logicalTurnKey || 'lt_' + localPromptId;
          const text = String(p.text || '');
          state.promptLog.push({ threadId: t.threadId, text, localPromptId, logicalTurnKey, at: Date.now() });
          emit(t, 'prompt_sent', { text, localPromptId, logicalTurnKey });
          startTurn(t, text, localPromptId, logicalTurnKey);
          return { result: { localPromptId, logicalTurnKey, status: 'sent' } };
        }

        case 'core.steer': {
          const tid = String(p.threadId || '');
          const text = String(p.text || '');
          const t = state.threads.get(tid);
          if (state.forceSteerRefusal || !t || !t.currentTurn || t.currentTurn.cancelled) {
            state.steerLog.push({ threadId: tid, text, outcome: 'refused_promptRequired', at: Date.now() });
            if (t && t.currentTurn && state.forceSteerRefusal) later(t, 110, () => finishTurn(t));
            return { result: { kind: 'no_active_turn', status: 'idle' } };
          }
          t.currentTurn.steeredTexts.push(text);
          state.steerLog.push({ threadId: tid, text, outcome: 'injected', at: Date.now() });
          emit(t, 'message_delta', { delta: ' [WB_STEER_ACK:' + text + '] ' });
          later(t, 170, () => finishTurn(t));
          return { result: { status: 'steered', kind: 'injected' } };
        }

        case 'core.cancel': {
          const tid = String(p.threadId || '');
          state.cancelLog.push({ threadId: tid, reason: p.reason || '', at: Date.now() });
          const t = state.threads.get(tid);
          if (t && t.currentTurn) finishTurn(t, { cancelled: true });
          return { result: { cancelled: true } };
        }

        case 'core.gate.open': {
          const gateId = String(p.id || p.gateId || 'g_' + ++state.gateCounter);
          state.gates.set(gateId, {
            gateId,
            threadId: p.threadId || (isRecord(p.meta) && p.meta.threadId ? String(p.meta.threadId) : null),
            title: String(p.title || 'Permission'),
            status: 'open',
            choice: null,
            riskClass: isRecord(p.meta) && p.meta.riskClass ? String(p.meta.riskClass) : 'A2',
            choices: p.choices || [],
            openedAt: Date.now(),
            revision: 1,
          });
          return { result: { gateId } };
        }

        case 'core.fork.register': {
          const childId = String(p.childThreadId || p.threadId || '');
          const t = ensureThread(childId, p.cwd || '/tmp', p.driverKind || 'omp-rpc');
          t.events = [];
          t.seq = 0;
          for (const ev of Array.isArray(p.events) ? p.events : []) {
            t.events.push({
              eventId: 'fke_' + childId + '_' + (t.seq + 1),
              seq: ++t.seq,
              threadId: childId,
              type: ev.type,
              payload: ev.payload || {},
              occurredAt: ev.occurredAt || Date.now(),
            });
          }
          return { result: { ok: true, count: t.events.length } };
        }

        case 'context.events': {
          state.eventReads += 1;
          const t = state.threads.get(String(p.threadId || ''));
          const afterSeq = Number(p.afterSeq || 0);
          if (!t) return { result: { events: [], nextAfterSeq: afterSeq, hasMore: false } };
          const beforeSeq = typeof p.beforeSeq === 'number' ? p.beforeSeq : undefined;
          const limit = Math.max(1, Math.min(500, Number(p.limit || 100)));
          const filtered = t.events.filter((e) => e.seq > afterSeq && (beforeSeq === undefined || e.seq < beforeSeq));
          const slice = filtered.slice(0, limit);
          return {
            result: {
              events: slice,
              nextAfterSeq: slice.length ? slice[slice.length - 1].seq : afterSeq,
              hasMore: filtered.length > slice.length,
            },
          };
        }

        default:
          return { error: { code: -32601, message: 'unknown fake core method ' + method, data: { domainCode: 'METHOD_NOT_FOUND' } } };
      }
    },
  };

  const server = new UdsServer({ socketPath, router });
  state.server = server;
  server.events.on('disconnect', (connId) => {
    for (const sub of state.subscriptions) {
      if (sub.connId === connId) sub.close();
    }
  });
  await server.start();

  return {
    socketPath,
    state,
    threadsAll,
    close: async () => {
      if (state.closed) return;
      state.closed = true;
      for (const t of state.threads.values()) clearTimers(t);
      for (const sub of state.subscriptions) sub.close();
      state.subscriptions.clear();
      await server.close();
    },
  };
}
