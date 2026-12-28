import net from 'node:net';
import crypto from 'node:crypto';

export const POLICY_HOOK_TIMEOUT_MS = 1500;
const TIMEOUT_MARGIN_MS = 50;
const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;
const MAX_INFLIGHT = 8;
const TIMEOUT_BLOCK = Object.freeze({ block: true, reason: 'policy_guard_timeout' });

function compact(obj) {
  const out = {};
  for (const [k, v] of Object.entries(obj)) {
    if (v !== undefined) out[k] = v;
  }
  return out;
}

function timeoutResult() {
  return { block: TIMEOUT_BLOCK.block, reason: TIMEOUT_BLOCK.reason };
}

let inflight = 0;
const waiters = [];

function acquireSlot(deadlineAt) {
  if (inflight < MAX_INFLIGHT) {
    inflight += 1;
    return Promise.resolve(true);
  }
  return new Promise((resolve) => {
    const item = { resolve, deadlineAt };
    const timer = setTimeout(() => {
      const idx = waiters.indexOf(item);
      if (idx !== -1) {
        waiters.splice(idx, 1);
        resolve(false);
      }
    }, Math.max(1, deadlineAt - Date.now()));
    timer.unref?.();
    item.timer = timer;
    waiters.push(item);
  });
}

function releaseSlot() {
  inflight = Math.max(0, inflight - 1);
  while (waiters.length) {
    const next = waiters.shift();
    clearTimeout(next.timer);
    if (Date.now() < next.deadlineAt) {
      inflight += 1;
      next.resolve(true);
      break;
    }
    next.resolve(false);
  }
}

function rawBridgeCall(socketPath, message, timeoutMs) {
  return new Promise((resolve) => {
    let socket;
    let settled = false;
    let timer = null;
    let buffer = '';
    const finish = (value) => {
      if (settled) return;
      settled = true;
      if (timer !== null) clearTimeout(timer);
      if (socket) {
        socket.removeAllListeners('data');
        socket.removeAllListeners('error');
        socket.removeAllListeners('close');
        socket.destroy();
      }
      resolve(value);
    };

    timer = setTimeout(() => finish(timeoutResult()), timeoutMs);
    timer.unref?.();

    try {
      socket = net.createConnection({ path: socketPath });
    } catch {
      finish(timeoutResult());
      return;
    }

    socket.on('error', () => finish(timeoutResult()));
    socket.on('close', () => finish(timeoutResult()));
    socket.on('connect', () => {
      try {
        socket.write(JSON.stringify(message) + '\n', 'utf8', (err) => {
          if (err) finish(timeoutResult());
        });
      } catch {
        finish(timeoutResult());
      }
    });
    socket.on('data', (chunk) => {
      buffer += chunk.toString('utf8');
      if (buffer.length > MAX_RESPONSE_BYTES) {
        finish(timeoutResult());
        return;
      }
      const nl = buffer.indexOf('\n');
      if (nl === -1) return;
      const line = buffer.slice(0, nl);
      try {
        const parsed = JSON.parse(line);
        if (parsed && parsed.ok === true && parsed.result && typeof parsed.result === 'object') {
          finish(parsed.result);
        } else {
          finish(timeoutResult());
        }
      } catch {
        finish(timeoutResult());
      }
    });
  });
}

export async function callPolicyBridge(request, options = {}) {
  const socketPath = options.socketPath ?? process.env.WB_POLICY_HOOK_SOCK;
  const nonce = options.nonce ?? process.env.WB_POLICY_HOOK_NONCE ?? '';
  const envTimeout = Number(process.env.WB_POLICY_HOOK_TIMEOUT_MS);
  const configuredTimeout = options.timeoutMs ?? (Number.isFinite(envTimeout) && envTimeout > 0 ? envTimeout : POLICY_HOOK_TIMEOUT_MS);
  const budgetMs = Math.min(POLICY_HOOK_TIMEOUT_MS, Math.max(50, configuredTimeout));
  const deadlineAt = Date.now() + budgetMs;

  if (typeof socketPath !== 'string' || socketPath.length === 0 || typeof nonce !== 'string' || nonce.length === 0) {
    return timeoutResult();
  }

  const gotSlot = await acquireSlot(deadlineAt);
  if (!gotSlot) return timeoutResult();

  try {
    const remainingMs = deadlineAt - Date.now() - TIMEOUT_MARGIN_MS;
    if (remainingMs <= 0) return timeoutResult();
    const id = crypto.randomBytes(8).toString('hex');
    const message = {
      id,
      nonce,
      ...(process.env.WB_POLICY_HOOK_BINDING_ID ? { bindingId: process.env.WB_POLICY_HOOK_BINDING_ID } : {}),
      ...request,
    };
    const result = await rawBridgeCall(socketPath, message, remainingMs);
    return result && typeof result === 'object' ? result : timeoutResult();
  } catch {
    return timeoutResult();
  } finally {
    releaseSlot();
  }
}

export function createPolicyGuardExtension(hookOptions = {}) {
  return function policyGuardExtension(pi) {
    if (!pi || typeof pi.on !== 'function') return;
    const call = hookOptions.callBridge ?? ((req) => callPolicyBridge(req, compact({
      socketPath: hookOptions.socketPath,
      nonce: hookOptions.nonce,
      timeoutMs: hookOptions.timeoutMs,
    })));

    pi.on('tool_call', async (event, ctx) => {
      const toolName = typeof event?.toolName === 'string' ? event.toolName : 'unknown';
      const input = event?.input;
      const cwd = ctx?.cwd ?? (typeof process.cwd === 'function' ? process.cwd() : undefined);
      const payload = compact({
        toolName,
        toolKind: toolName,
        toolCallId: typeof event?.toolCallId === 'string' ? event.toolCallId : undefined,
        input,
        command: input && typeof input.command === 'string' ? input.command : undefined,
        cwd,
        callerKind: ctx?.agent?.kind,
      });
      const result = await call({ type: 'tool_call', payload });
      if (result && result.block === true) {
        return {
          block: true,
          reason: typeof result.reason === 'string' && result.reason.length > 0 ? result.reason : 'blocked_by_workbench_policy',
        };
      }
      return undefined;
    });

    pi.on('before_subagent_spawn', async (event, ctx) => {
      const callerKind = ctx?.agent?.kind ?? event?.callerKind ?? 'main';
      const patterns = Array.isArray(event?.patterns) ? event.patterns : undefined;
      const firstPattern = patterns && patterns.length > 0 ? patterns[0] : undefined;
      const payload = compact({
        agent: typeof event?.agent === 'string' ? event.agent : undefined,
        invocationKind: event?.invocationKind,
        modelRole: event?.modelRole,
        patterns,
        model: event?.model ?? (typeof firstPattern === 'string' ? firstPattern : undefined),
        spawnKey: event?.spawnKey,
        parentToolCallId: event?.parentToolCallId,
        itemIndex: event?.itemIndex,
        depth: typeof event?.depth === 'number' ? event.depth : undefined,
        callerKind,
      });
      const result = await call({ type: 'before_subagent_spawn', payload });
      if (result && result.block === true) {
        return {
          block: true,
          reason: typeof result.reason === 'string' && result.reason.length > 0 ? result.reason : 'subagent_spawn_blocked_by_policy',
        };
      }
      if (result && typeof result.model === 'string' && result.model.length > 0) {
        return compact({
          model: result.model,
          note: typeof result.note === 'string' && result.note.length > 0 ? result.note : undefined,
        });
      }
      return undefined;
    });
  };
}

export default createPolicyGuardExtension();
