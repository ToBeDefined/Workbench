import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';

/**
 * Deterministic scripted AgentDriver for OFFLINE E2E tests ONLY ($0 cost, zero network/model calls).
 * Injected explicitly via WB_RUNNER_TEST_DRIVER_MODULE in test harness; never part of production driver registry.
 */

function appendLog(filePath, entry) {
  if (!filePath) return;
  try {
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    fs.appendFileSync(filePath, JSON.stringify({ ...entry, at: Date.now(), pid: process.pid }) + '\n', 'utf8');
  } catch { /* never crash driver on log write */ }
}

function makeEventQueue() {
  const items = [];
  const waiters = [];
  const wake = () => { for (const w of waiters.splice(0)) w(); };
  return {
    push(ev) { items.push(ev); wake(); },
    end() { items.push(null); wake(); },
    async *[Symbol.asyncIterator]() {
      for (;;) {
        while (items.length === 0) await new Promise((r) => waiters.push(r));
        const v = items.shift();
        if (v === null) return;
        yield v;
      }
    },
  };
}

export function createDriver(options = {}) {
  const defaultTurnMs = options.fakeTurnDurationMs ?? 60;

  return {
    kind: 'omp-rpc',
    async probe() {
      return { ok: true, status: 'healthy', checkedAt: Date.now() };
    },
    async open(spec, ctx) {
      const sharedDir = process.env.WB_FAKE_DRIVER_SHARED_DIR || path.join(spec.cwd || process.cwd(), '.fake-shared');
      const workDir = spec.cwd || process.env.WB_FAKE_DRIVER_WORK_DIR || process.cwd();
      const logFile = path.join(sharedDir, 'driver-events.jsonl');
      const bindingId = spec.bindingId || `fake-${crypto.randomUUID().slice(0, 8)}`;
      const q = makeEventQueue();
      let seq = 0;
      let closed = false;
      const timers = new Set();
      let historyCount = 0;

      const emit = (type, extra = {}) => {
        seq += 1;
        q.push({
          type,
          eventId: `fev-${bindingId}-${seq}`,
          bindingId,
          nativeSeq: seq,
          occurredAt: Date.now(),
          ...extra,
        });
      };

      const resumePath = spec.resumeSessionFile || spec.resumeSessionPath || null;
      if (resumePath && fs.existsSync(resumePath)) {
        try {
          historyCount = fs.readFileSync(resumePath, 'utf8').split('\n').filter((l) => l.trim().length > 0).length;
        } catch { historyCount = 0; }
      }

      appendLog(logFile, { type: 'open', bindingId, resumePath, historyCount });

      const handle = {
        bindingId,
        nativeRef: { sessionId: `fake-native-${bindingId}` },
        capabilities: {
          modelSelection: false, thinkingSelection: false, modes: false,
          activeSteering: 'native', steeringAcceptsImages: false, queuedFollowUp: false,
          interrupt: 'immediate', queuedMessagesNative: false, nativeFork: 'none',
          nativeConversationRewind: false, fileOnlyCheckpointRevertSafeAlone: false,
          persistence: 'session_file', loadWithReplay: true, resumeWithoutReplay: false,
          hostFsTerminal: false, mcpTransports: [], hostTools: false, hostUriSchemes: false,
          subagentObservation: 'none', activeChildCancel: false, goalNativeContinuation: false,
          costReporting: 'none', usageTokensReporting: false, imagePrompt: false,
          embeddedContextPrompt: false, systemPromptAppend: false,
        },
        async send(input) {
          if (closed) throw new Error('fake session closed');
          const text = input?.text ?? input?.prompt ?? '';
          const localPromptId = input?.localPromptId || `lp-${seq}-${crypto.randomUUID().slice(0, 6)}`;
          emit('turn_started', { inputPreview: text.slice(0, 80) });

          if (text.startsWith('@task ')) {
            let directive = {};
            try { directive = JSON.parse(text.slice(6)); } catch { directive = { kind: 'plain' }; }

            if (directive.kind === 'write_file') {
              const relPath = String(directive.relPath || 'out/result.txt');
              const content = String(directive.content ?? 'OK');
              // Log model turn invocation count (each real handle.send model-turn execution).
              appendLog(logFile, { type: 'model_turn', bindingId, relPath, prompt: text.slice(0, 120) });

              const doWrite = () => {
                if (closed) return;
                const abs = path.resolve(workDir, relPath);
                if (abs !== workDir && !abs.startsWith(workDir + path.sep)) {
                  emit('turn_completed', { stopReason: 'path_rejected' });
                  return;
                }
                fs.mkdirSync(path.dirname(abs), { recursive: true });
                fs.appendFileSync(abs, content, 'utf8');
                appendLog(logFile, { type: 'side_effect', bindingId, relPath, content });
                emit('message_completed', { messageId: `m-${seq}`, role: 'assistant', blocks: [{ type: 'text', text: `wrote ${relPath}` }] });
                emit('turn_completed', { stopReason: 'end_turn' });
              };

              if (directive.requestPermission === true && typeof ctx?.onRequest === 'function') {
                const reqId = `req-${crypto.randomUUID()}`;
                // Emit async permission flow in background so send() ACK returns immediately.
                void (async () => {
                  const decision = await ctx.onRequest({
                    kind: 'permission',
                    request: { requestId: reqId, title: `Write file ${relPath}`, riskClass: 'medium' },
                  });
                  if (closed) return;
                  const optionId = decision?.outcome === 'selected' ? String(decision.optionId) : '';
                  if (decision?.outcome === 'selected' && optionId !== 'reject' && !optionId.includes('deny')) {
                    doWrite();
                  } else {
                    appendLog(logFile, { type: 'permission_denied', bindingId, relPath });
                    emit('turn_completed', { stopReason: 'permission_denied' });
                  }
                })();
                return { localPromptId, queued: false };
              }

              doWrite();
              return { localPromptId, queued: false };
            }

            if (directive.kind === 'slow_turn') {
              const durationMs = Math.max(50, Number(directive.durationMs) || 4000);
              const relPath = String(directive.relPath || 'slow-result.txt');
              appendLog(logFile, { type: 'slow_turn_started', bindingId, relPath });
              const t = setTimeout(() => {
                timers.delete(t);
                if (closed) return;
                const abs = path.resolve(workDir, relPath);
                fs.mkdirSync(path.dirname(abs), { recursive: true });
                fs.writeFileSync(abs, `slow-done-${bindingId}\n`, 'utf8');
                appendLog(logFile, { type: 'side_effect', bindingId, relPath });
                emit('turn_completed', { stopReason: 'end_turn' });
              }, durationMs);
              timers.add(t);
              return { localPromptId, queued: false };
            }

            if (directive.kind === 'prompt_counter') {
              appendLog(logFile, { type: 'model_turn', bindingId, tag: directive.tag || 'counter' });
              const t = setTimeout(() => { timers.delete(t); if (!closed) emit('turn_completed', { stopReason: 'end_turn' }); }, defaultTurnMs);
              timers.add(t);
              return { localPromptId, queued: false };
            }
          }

          appendLog(logFile, { type: 'model_turn', bindingId, relPath: null, prompt: text.slice(0, 120) });
          const t = setTimeout(() => {
            timers.delete(t);
            if (closed) return;
            emit('message_completed', { messageId: `m-${seq}`, role: 'assistant', blocks: [{ type: 'text', text: `echo:${text}` }] });
            emit('turn_completed', { stopReason: 'end_turn' });
          }, defaultTurnMs);
          timers.add(t);
          return { localPromptId, queued: false };
        },

        async steer(input) {
          appendLog(logFile, { type: 'steer', bindingId, text: String(input?.text ?? '') });
          emit('extension_notice', { method: 'steer.injected', payload: { text: input?.text ?? '' } });
          return { kind: 'injected' };
        },

        async interrupt(reason) {
          for (const t of timers) clearTimeout(t);
          timers.clear();
          appendLog(logFile, { type: 'interrupt', bindingId, reason });
          emit('session_settled', { reason: reason || 'interrupted' });
          emit('turn_completed', { stopReason: 'interrupted' });
        },

        async configure(patch) {
          return { ...patch, updatedAt: Date.now() };
        },

        async respondToRequest(requestId, response) {
          appendLog(logFile, { type: 'respond', bindingId, requestId, response });
        },

        async close() {
          if (closed) return;
          closed = true;
          for (const t of timers) clearTimeout(t);
          timers.clear();
          appendLog(logFile, { type: 'close', bindingId });
          q.end();
        },

        subscribe() {
          return q;
        },
      };

      emit('runtime_ready', { model: 'fake-scripted-driver' });
      return handle;
    },
  };
}

const sharedSingleton = createDriver();
export const driver = sharedSingleton;
export default sharedSingleton;
