#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { pathToFileURL } from 'node:url';
import type {
  AgentDriver,
  AgentSessionHandle,
  DriverContext,
  DriverHealth,
  DriverInstanceConfig,
  OpenSessionSpec,
  PermissionOrUserResponse,
  PromptAck,
  PromptInput,
  SessionConfigPatch,
  SessionConfigState,
  SteerAck,
} from '@wb/contracts/agent';
import type { DriverKind } from '@wb/contracts/capabilities';
import { CONSERVATIVE_CAPABILITIES } from '@wb/contracts/capabilities';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import { loadOrCreateDeviceKey } from '@wb/protocol/key-store';
import { computeReconnectDelay } from '@wb/protocol/reconnect-machine';
import { TokenBucketLimiter } from '@wb/protocol/rate-limit';
import { RunnerSessionHost } from '@wb/runner-remote/session-host';
import { EventSpool } from '@wb/runner-remote/event-spool';
import { openRunnerLocalDatabase } from '@wb/runner-remote/fence';
import { parseRunnerArgs, readEnrollTokenFile, initRunnerStateDir, type RunnerConfig } from './config.js';
import { collectRunnerLabels, type RunnerLabels } from './labels.js';
import {
  appendRunnerAudit,
  assertCwdWithinAllowedRoots,
  assertRunnerAudience,
  dialControlOnce,
  isRunnerMethodAllowed,
  RunnerSecurityError,
  type DialSession,
} from './dial.js';

function makeLocalEventQueue() {
  const items: Array<RuntimeEvent | null> = [];
  const waiters: Array<() => void> = [];
  const wake = () => { for (const w of waiters.splice(0)) w(); };
  return {
    push(ev: RuntimeEvent) { items.push(ev); wake(); },
    end() { items.push(null); wake(); },
    async *[Symbol.asyncIterator]() {
      for (;;) {
        while (items.length === 0) await new Promise<void>((r) => waiters.push(r));
        const v = items.shift()!;
        if (v === null) return;
        yield v;
      }
    },
  };
}

class LoopbackSessionHandle implements AgentSessionHandle {
  readonly bindingId: string;
  readonly nativeRef: { sessionId: string };
  readonly capabilities = { ...CONSERVATIVE_CAPABILITIES, activeSteering: 'native' as const };
  private readonly q = makeLocalEventQueue();
  private readonly turnMs: number;
  private seq = 0;
  private turnTimer: ReturnType<typeof setTimeout> | undefined;
  private closed = false;

  constructor(bindingId: string, turnMs: number) {
    this.bindingId = bindingId;
    this.nativeRef = { sessionId: `loopback-${bindingId}` };
    this.turnMs = turnMs;
    this.emit('runtime_ready', {});
  }

  private emit(type: string, extra: Record<string, unknown>) {
    this.seq += 1;
    this.q.push({ type, eventId: `ev-${this.bindingId}-${this.seq}`, bindingId: this.bindingId, nativeSeq: this.seq, occurredAt: Date.now(), ...extra } as RuntimeEvent);
  }

  async send(input: PromptInput, _signal: AbortSignal): Promise<PromptAck> {
    if (this.closed) throw new Error('session closed');
    const text = input.text ?? input.prompt ?? '';
    this.emit('turn_started', { inputPreview: text.slice(0, 80) });
    if (this.turnTimer) clearTimeout(this.turnTimer);
    this.turnTimer = setTimeout(() => {
      this.turnTimer = undefined;
      if (this.closed) return;
      this.emit('message_completed', { messageId: `m-${this.seq}`, role: 'assistant', blocks: [{ type: 'text', text: `echo: ${text}` }] });
      this.emit('turn_completed', { stopReason: 'end_turn' });
    }, this.turnMs);
    return { localPromptId: input.localPromptId ?? `lp-${this.seq}`, nativePromptId: `np-${this.seq}`, queued: false };
  }

  async steer(_input: PromptInput, _signal: AbortSignal): Promise<SteerAck> {
    return { kind: 'injected' };
  }

  async interrupt(_reason: string): Promise<void> {
    if (this.turnTimer) {
      clearTimeout(this.turnTimer);
      this.turnTimer = undefined;
    }
    this.emit('session_settled', { reason: 'interrupted' });
    this.emit('turn_completed', { stopReason: 'interrupted' });
  }

  async configure(patch: SessionConfigPatch): Promise<SessionConfigState> {
    return { ...patch, updatedAt: Date.now() };
  }

  async respondToRequest(_requestId: string, _response: PermissionOrUserResponse): Promise<void> {
    return undefined;
  }

  async close(_opts: { park?: boolean }): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    if (this.turnTimer) clearTimeout(this.turnTimer);
    this.q.end();
  }

  subscribe(): AsyncIterable<RuntimeEvent> {
    return this.q;
  }
}

export class LoopbackAgentDriver implements AgentDriver {
  readonly kind: DriverKind = 'omp-rpc';
  readonly turnMs: number;

  constructor(turnMs = 120) {
    this.turnMs = turnMs;
  }

  async probe(_instance: DriverInstanceConfig): Promise<DriverHealth> {
    return { ok: true, status: 'healthy', checkedAt: Date.now() };
  }

  async open(spec: OpenSessionSpec, _ctx: DriverContext): Promise<AgentSessionHandle> {
    return new LoopbackSessionHandle(spec.bindingId ?? `b-${crypto.randomUUID().slice(0, 8)}`, this.turnMs);
  }
}

export interface RunnerProcessHandle {
  runnerId: string;
  stateDir: string;
  labels: RunnerLabels;
  config: RunnerConfig;
  ready: Promise<DialSession>;
  isDraining(): boolean;
  handleInboundMessage(msg: Record<string, unknown>): Promise<void>;
  drain(): Promise<void>;
}

export interface StartRunnerProcessOptions {
  config: RunnerConfig;
  driverResolver?: ((kind: string) => AgentDriver) | undefined;
  exitProcess?: boolean | undefined;
  installSignalHandlers?: boolean | undefined;
  onReady?: ((info: { runnerId: string; session: DialSession }) => void) | undefined;
}

function sleepDelay(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

export async function startRunnerProcess(options: StartRunnerProcessOptions): Promise<RunnerProcessHandle> {
  const config = options.config;
  const stateDir = initRunnerStateDir(config.stateDir);
  const normalizedConfig: RunnerConfig = { ...config, stateDir };
  const keyDir = path.join(stateDir, 'keys');
  const deviceKey = loadOrCreateDeviceKey(keyDir, config.deviceName);
  const runnerId = config.runnerId ?? `r-${deviceKey.fingerprint.slice(0, 20)}`;
  const runnerGeneration = Date.now();

  const labels = await collectRunnerLabels({
    overrides: config.labels,
    allowedProjectRoots: config.allowedProjectRoots,
  });
  labels.tags = Array.from(new Set([...labels.tags, ...config.labelTags]));

  const db = openRunnerLocalDatabase(path.join(stateDir, 'runner-local.db'));
  const spool = new EventSpool(db);
  const inboundLimiter = new TokenBucketLimiter({ ratePerSecond: 80, burst: 160 });

  const defaultDriver = new LoopbackAgentDriver(config.fakeTurnDurationMs);
  let driverResolver: (kind: string) => AgentDriver = options.driverResolver ?? (() => defaultDriver);
  // Test-only explicit module injection via env (never registered into any production driver table).
  const testDriverModule = process.env.WB_RUNNER_TEST_DRIVER_MODULE;
  if (!options.driverResolver && typeof testDriverModule === 'string' && testDriverModule.length > 0) {
    const mod = await import(pathToFileURL(path.resolve(testDriverModule)).href) as {
      createDriver?: (opts: { fakeTurnDurationMs: number }) => AgentDriver;
      default?: AgentDriver;
      driver?: AgentDriver;
    };
    const resolved = typeof mod.createDriver === 'function'
      ? mod.createDriver({ fakeTurnDurationMs: config.fakeTurnDurationMs })
      : (mod.default ?? mod.driver);
    if (resolved && typeof resolved.open === 'function') {
      driverResolver = () => resolved;
    }
  }

  let activeSession: DialSession | null = null;
  let draining = false;
  let stopped = false;
  const knownBindingIds = new Set<string>();
  const processedCommandIds = new Set<string>();

  const sendToControl = (frame: unknown) => {
    if (activeSession) activeSession.sendJson(frame as Record<string, unknown>);
  };

  const sessionHost = new RunnerSessionHost({
    driverResolver,
    generation: runnerGeneration,
    send: (frame) => {
      const f = frame as unknown as { type?: string; bindingId?: string; ok?: boolean };
      if (f.type === 'session.opened' && f.bindingId && f.ok) knownBindingIds.add(f.bindingId);
      sendToControl(frame);
    },
    spool: {
      append(input) {
        spool.append(input);
      },
    },
  });

  const audit = (event: string, extra: Record<string, unknown> = {}) => {
    appendRunnerAudit(stateDir, { event, runnerId, ...extra });
  };

  const rejectOpen = (callId: string, bindingId: string, code: string, message: string) => {
    sendToControl({
      type: 'session.opened',
      callId,
      bindingId,
      generation: runnerGeneration,
      ok: false,
      error: { code, message },
    });
  };

  const handleInboundMessage = async (msg: Record<string, unknown>): Promise<void> => {
    if (!msg || typeof msg !== 'object') return;
    const rateCheck = inboundLimiter.check('runner-inbound');
    if (!rateCheck.allowed) {
      audit('reject_rate_limit');
      return;
    }

    const rawType = String(msg.type ?? msg.kind ?? '');
    if (rawType === 'ping') {
      sendToControl({ type: 'pong', ts: Date.now() });
      return;
    }

    const commandIdRaw = typeof msg.commandId === 'string' && msg.commandId ? msg.commandId : null;
    if (commandIdRaw) {
      if (processedCommandIds.has(commandIdRaw)) {
        // Idempotent retry: acknowledge without re-executing session creation or side effects.
        sendToControl({ type: 'command_ack', commandId: commandIdRaw, deduped: true });
        return;
      }
      if (processedCommandIds.size > 10_000) {
        const first = processedCommandIds.values().next().value;
        if (first !== undefined) processedCommandIds.delete(first);
      }
    }

    // Explicit command envelope with method field -> strict method/audience checks.
    if (typeof msg.method === 'string' && !rawType.startsWith('session.')) {
      const method = msg.method;
      try {
        assertRunnerAudience(msg.aud, runnerId);
      } catch (err) {
        audit('reject_audience', { aud: msg.aud, reason: err instanceof Error ? err.message : String(err) });
        sendToControl({ type: 'command_rejected', commandId: commandIdRaw, code: 'AUDIENCE_MISMATCH', reason: 'audience mismatch' });
        return;
      }
      if (!isRunnerMethodAllowed(method)) {
        audit('reject_method', { method });
        sendToControl({ type: 'command_rejected', commandId: commandIdRaw, code: 'METHOD_NOT_ALLOWED', reason: `method ${method} not allowed on Runner` });
        return;
      }

      const params = (msg.params && typeof msg.params === 'object' ? msg.params : msg) as Record<string, unknown>;
      if (method === 'session.open') {
        const callId = commandIdRaw ?? `cmd-${crypto.randomUUID()}`;
        const bindingId = String(params.bindingId ?? (params.sessionSpec as Record<string, unknown> | undefined)?.bindingId ?? `bind-${callId}`);
        if (draining) {
          audit('reject_draining', { method });
          rejectOpen(callId, bindingId, 'RUNNER_DRAINING', 'Runner is draining and refusing new sessions');
          return;
        }
        let safeCwd: string;
        try {
          const specObj = params.sessionSpec as Record<string, unknown> | undefined;
          safeCwd = assertCwdWithinAllowedRoots(params.cwd ?? specObj?.cwd, config.allowedProjectRoots);
        } catch (err) {
          const code = err instanceof RunnerSecurityError ? err.code : 'CWD_FORBIDDEN';
          audit('reject_cwd', { method, code, cwd: params.cwd });
          rejectOpen(callId, bindingId, code, err instanceof Error ? err.message : String(err));
          return;
        }
        if (commandIdRaw) processedCommandIds.add(commandIdRaw);
        const specIn = (params.sessionSpec && typeof params.sessionSpec === 'object' ? params.sessionSpec : {}) as Record<string, unknown>;
        await sessionHost.handleMessage({
          type: 'session.open',
          callId,
          bindingId,
          generation: runnerGeneration,
          driverKind: String(params.driverKind ?? 'local-loopback'),
          sessionSpec: { ...specIn, cwd: safeCwd },
          ...(typeof params.principalId === 'string' ? { principalId: params.principalId } : {}),
        });
        return;
      }

      if (commandIdRaw) processedCommandIds.add(commandIdRaw);
      const callId = commandIdRaw ?? `call-${crypto.randomUUID()}`;
      const bindingId = String(params.bindingId ?? '');
      const gen = runnerGeneration;
      if (method === 'session.send') {
        await sessionHost.handleMessage({ type: 'session.send', callId, bindingId, generation: gen, input: (params.input ?? params.prompt ?? { text: String(params.text ?? '') }) as Record<string, unknown> });
      } else if (method === 'session.interrupt') {
        await sessionHost.handleMessage({ type: 'session.interrupt', callId, bindingId, generation: gen, reason: String(params.reason ?? 'control interrupt') });
      } else if (method === 'session.close') {
        await sessionHost.handleMessage({ type: 'session.close', callId, bindingId, generation: gen, park: Boolean(params.park) });
      } else if (method === 'session.respond') {
        await sessionHost.handleMessage({
          type: 'session.respond',
          callId,
          bindingId,
          generation: gen,
          requestId: String(params.requestId ?? ''),
          response: (params.response ?? { outcome: 'cancelled' }) as { outcome: 'cancelled' },
          ...(typeof params.principalId === 'string' ? { principalId: params.principalId } : {}),
        });
      }
      return;
    }

    // Direct host-protocol frames: apply audience, draining and cwd fences too.
    if (rawType.startsWith('session.')) {
      try {
        assertRunnerAudience(msg.aud, runnerId);
      } catch {
        audit('reject_audience', { aud: msg.aud, type: rawType });
        return;
      }
      if (rawType === 'session.open') {
        const spec = (msg.sessionSpec && typeof msg.sessionSpec === 'object' ? msg.sessionSpec : {}) as Record<string, unknown>;
        const callId = String(msg.callId ?? commandIdRaw ?? `open-${crypto.randomUUID()}`);
        const bindingId = String(msg.bindingId ?? `bind-${callId}`);
        if (draining) {
          audit('reject_draining', { type: rawType });
          rejectOpen(callId, bindingId, 'RUNNER_DRAINING', 'Runner is draining and refusing new sessions');
          return;
        }
        try {
          assertCwdWithinAllowedRoots(spec.cwd, config.allowedProjectRoots);
        } catch (err) {
          const code = err instanceof RunnerSecurityError ? err.code : 'CWD_FORBIDDEN';
          audit('reject_cwd', { type: rawType, code, cwd: spec.cwd });
          rejectOpen(callId, bindingId, code, err instanceof Error ? err.message : String(err));
          return;
        }
        if (commandIdRaw) processedCommandIds.add(commandIdRaw);
      }
      const cleanHostFrame: Record<string, unknown> = { ...msg, generation: runnerGeneration };
      delete cleanHostFrame.commandId;
      delete cleanHostFrame.aud;
      await sessionHost.handleMessage(cleanHostFrame);
    }
  };

  let enrollToken: string | undefined;
  if (config.enrollTokenFile && fs.existsSync(config.enrollTokenFile)) {
    try {
      enrollToken = readEnrollTokenFile(config.enrollTokenFile);
      audit('enroll_token_loaded', {});
    } catch {
      audit('enroll_token_read_failed', {});
    }
  }

  let resolveFirstReady!: (s: DialSession) => void;
  let rejectFirstReady!: (err: unknown) => void;
  const ready = new Promise<DialSession>((res, rej) => { resolveFirstReady = res; rejectFirstReady = rej; });
  ready.catch(() => undefined);

  let notifyCurrentConnectionClosed: (() => void) | null = null;

  const connectLoop = (async () => {
    let failures = 0;
    let everConnected = false;
    while (!stopped && !draining) {
      try {
        const session = await dialControlOnce({
          config: normalizedConfig,
          deviceKey,
          runnerId,
          labels,
          runnerGeneration,
          ...(enrollToken ? { enrollToken } : {}),
          onMessage: (msg) => {
            if (msg.type === 'event_ack' && typeof msg.ackedSeq === 'number') {
              spool.ack(Number(msg.ackedSeq));
            } else {
              void handleInboundMessage(msg);
            }
          },
          onClose: () => {
            if (activeSession === session) activeSession = null;
            notifyCurrentConnectionClosed?.();
          },
        });

        failures = 0;
        activeSession = session;
        // One-shot enroll token consumed; never resend indefinitely.
        enrollToken = undefined;

        const closedSignal = new Promise<void>((resolve) => {
          notifyCurrentConnectionClosed = resolve;
        });
        session.sendJson({
          type: 'runner.labels',
          runnerId,
          generation: runnerGeneration,
          labels,
          drainState: draining ? 'draining' : 'ready',
        });

        // Resume unsent spooled events (bounded batch per reconnect).
        const pending = spool.pendingAfter(0, 100);
        if (pending.length > 0) {
          session.sendJson({ type: 'runner.spool_replay', runnerId, events: pending.map((p) => ({ seq: p.seq, eventId: p.eventId, channel: p.channel, payload: p.payload })) });
        }

        audit('connected', { generation: runnerGeneration });
        if (!everConnected) {
          everConnected = true;
          resolveFirstReady(session);
          options.onReady?.({ runnerId, session });
        }
        await closedSignal;
        audit('disconnected', {});
      } catch (err) {
        failures += 1;
        audit('connect_failed', { attempt: failures, code: (err as { code?: string })?.code ?? 'CONNECT_ERROR' });
        if (!everConnected && failures >= 5) {
          // Keep retrying in background; surface first failure info via audit while process stays alive.
          rejectFirstReady(err);
        }
      }

      if (stopped || draining) break;
      const delay = computeReconnectDelay(Math.max(1, failures), {
        baseDelayMs: config.reconnectBaseDelayMs,
        maxDelayMs: config.reconnectMaxDelayMs,
        jitterRatio: 0.1,
      });
      await sleepDelay(delay);
    }
    return null;
  })();
  void connectLoop.catch(() => undefined);

  const keepAliveTimer = setInterval(() => undefined, 30_000);

  const heartbeatTimer = config.heartbeatMs > 0 ? setInterval(() => {
    if (activeSession && !stopped) {
      activeSession.sendJson({
        type: 'runner.heartbeat',
        runnerId,
        ts: Date.now(),
        draining,
        knownBindings: knownBindingIds.size,
        spoolPending: spool.stats().pendingRows,
      });
    }
  }, config.heartbeatMs) : undefined;

  const countOpenTurns = (): number => {
    let open = 0;
    for (const id of knownBindingIds) {
      const st = sessionHost.getBindingStats(id);
      if (st && !st.closed && st.openTurn) open += 1;
    }
    return open;
  };

  let drainPromise: Promise<void> | null = null;
  const removeSignalHandlers = () => {
    if (options.installSignalHandlers !== false) {
      process.off('SIGTERM', onSignal);
      process.off('SIGINT', onSignal);
    }
  };

  const drain = (): Promise<void> => {
    if (drainPromise) return drainPromise;
    drainPromise = (async () => {
      draining = true;
      stopped = true;
      if (heartbeatTimer) clearInterval(heartbeatTimer);
      clearInterval(keepAliveTimer);
      audit('drain_start', { activeTurns: countOpenTurns() });
      if (activeSession) {
        activeSession.sendJson({ type: 'runner.draining', runnerId, ts: Date.now(), drainTimeoutMs: config.drainTimeoutMs });
      }

      const deadline = Date.now() + config.drainTimeoutMs;
      while (countOpenTurns() > 0 && Date.now() < deadline) {
        await new Promise((r) => setTimeout(r, 25));
      }

      // If turns are still open after timeout, interrupt them explicitly before closing.
      for (const id of knownBindingIds) {
        const st = sessionHost.getBindingStats(id);
        if (st && !st.closed && st.openTurn) {
          try {
            await sessionHost.handleMessage({ type: 'session.interrupt', callId: `drain-int-${id}`, bindingId: id, generation: runnerGeneration, reason: 'runner drain timeout' });
          } catch { /* ignore */ }
        }
      }

      await sessionHost.drain();
      try { spool.close(); } catch { /* ignore */ }
      try { db.close(); } catch { /* ignore */ }
      if (activeSession) activeSession.close(1000, 'drain_complete');
      activeSession = null;
      removeSignalHandlers();
      audit('drain_complete', {});

      if (options.exitProcess !== false) {
        process.exit(0);
      }
    })();
    return drainPromise;
  };

  function onSignal(): void {
    void drain();
  }

  if (options.installSignalHandlers !== false) {
    process.on('SIGTERM', onSignal);
    process.on('SIGINT', onSignal);
  }

  return {
    runnerId,
    stateDir,
    labels,
    config: normalizedConfig,
    ready,
    isDraining: () => draining,
    handleInboundMessage,
    drain,
  };
}

function isDirectEntrypoint(): boolean {
  const entry = process.argv[1];
  if (!entry) return false;
  try {
    return import.meta.url === pathToFileURL(fs.realpathSync(entry)).href;
  } catch {
    return import.meta.url === pathToFileURL(path.resolve(entry)).href;
  }
}

if (isDirectEntrypoint()) {
  (async () => {
    try {
      const config = parseRunnerArgs(process.argv.slice(2));
      await startRunnerProcess({ config, exitProcess: true, installSignalHandlers: true });
    } catch (err) {
      process.stderr.write(`workbench-runner fatal startup error: ${err instanceof Error ? err.message : String(err)}\n`);
      process.exit(1);
    }
  })();
}
