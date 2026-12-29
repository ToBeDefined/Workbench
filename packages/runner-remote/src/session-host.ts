import { randomUUID } from 'node:crypto';
import type { AgentDriver, AgentSessionHandle, DriverContext, PermissionOrUserResponse, PromptInput } from '@wb/contracts/agent';
import { cancelledResponse } from '@wb/contracts/agent';
import type { DriverKind } from '@wb/contracts/capabilities';
import { CONSERVATIVE_CAPABILITIES } from '@wb/contracts/capabilities';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import { toDomainError } from '@wb/contracts/errors';
import { asDomainErrorInstance, domainLikeToError } from './host-protocol.js';
import type { DomainError } from '@wb/contracts/errors';
import {
  parseHostMessage,
  type HostProtocolMessage,
  type SessionHostChannel,
  type SessionOpenMessage,
} from './host-protocol.js';

export interface SpoolLike {
  append(input: { eventId?: string; channel: string; payload: unknown; critical?: boolean }): unknown;
}

export interface RunnerSessionHostOptions {
  driverResolver: (kind: DriverKind | string) => AgentDriver;
  channel?: SessionHostChannel | undefined;
  send?: ((frame: HostProtocolMessage) => void | Promise<void>) | undefined;
  generation?: number | undefined;
  principalId?: string | undefined;
  runnerId?: string | undefined;
  permissionTimeoutMs?: number | undefined;
  interruptTimeoutMs?: number | undefined;
  eventLogLimit?: number | undefined;
  spool?: SpoolLike | undefined;
  onSessionClosed?: ((info: { bindingId: string; reason: string; generation: number }) => void) | undefined;
}

interface PendingPermission {
  resolve: (r: PermissionOrUserResponse) => void;
  timer: ReturnType<typeof setTimeout>;
  expectedPrincipalId: string;
  kind: 'permission' | 'user_input' | 'policy_check';
}

interface HostBindingState {
  bindingId: string;
  handle: AgentSessionHandle;
  driver: AgentDriver;
  generation: number;
  principalId: string;
  openTurn: boolean;
  lastEventSeq: number;
  minBufferedBindingSeq: number;
  eventLog: Array<{ bindingSeq: number; event: RuntimeEvent }>;
  closed: boolean;
  closedEmitted: boolean;
  closedReason: string | null;
  opChain: Promise<unknown>;
  pendingPermissions: Map<string, PendingPermission>;
  terminationPromise: Promise<never>;
  rejectTermination: (err: Error) => void;
  nativeSeqCounter: number;
  currentTurnId?: string | undefined;
}

export interface ActiveBindingSummary {
  bindingId: string;
  sessionId: string;
  state: 'running' | 'idle' | 'closed';
  currentTurnId?: string | undefined;
  lastBindingSeq: number;
  runnerGeneration: number;
}

export interface RunnerSessionHostStats {
  bindingId: string;
  openTurn: boolean;
  lastEventSeq: number;
  closed: boolean;
  pendingPermissions: number;
}

export class RunnerSessionHost {
  private readonly opts: RunnerSessionHostOptions;
  private readonly generation: number;
  private readonly bindings = new Map<string, HostBindingState>();
  private readonly unsubChannel?: (() => void) | undefined;
  private draining = false;

  constructor(options: RunnerSessionHostOptions) {
    this.opts = options;
    this.generation = options.generation ?? 1;
    if (options.channel) {
      this.unsubChannel = options.channel.onMessage((raw) => {
        void this.handleMessage(raw).catch(() => undefined);
      });
    }
  }

  getBindingStats(bindingId: string): RunnerSessionHostStats | undefined {
    const b = this.bindings.get(bindingId);
    if (!b) return undefined;
    return {
      bindingId: b.bindingId,
      openTurn: b.openTurn,
      lastEventSeq: b.lastEventSeq,
      closed: b.closed,
      pendingPermissions: b.pendingPermissions.size,
    };
  }

  get openBindingCount(): number {
    let count = 0;
    for (const b of this.bindings.values()) if (!b.closed) count += 1;
    return count;
  }

  private emit(frame: HostProtocolMessage): void {
    if (this.opts.channel) {
      void this.opts.channel.send(frame);
    } else if (this.opts.send) {
      void this.opts.send(frame);
    }
  }

  private requireBinding(bindingId: string, generation?: number): HostBindingState {
    const b = this.bindings.get(bindingId);
    if (!b || b.closed) throw asDomainErrorInstance('SESSION_CLOSED', `session binding ${bindingId} is closed or unknown`);
    if (generation !== undefined && b.generation !== generation) {
      throw asDomainErrorInstance('STALE_GENERATION', `binding generation mismatch: expected ${b.generation}, got ${generation}`);
    }
    return b;
  }

  async handleMessage(raw: unknown): Promise<unknown> {
    let msg: HostProtocolMessage;
    try {
      msg = parseHostMessage(raw);
    } catch (err) {
      return { accepted: false, reason: 'INVALID_FRAME', error: String(err) };
    }

    switch (msg.type) {
      case 'session.open':
        return this.handleOpen(msg);
      case 'session.send':
        return this.handleSend(msg.callId, msg.bindingId, msg.generation, msg.input as PromptInput);
      case 'session.steer':
        return this.handleSteer(msg.callId, msg.bindingId, msg.generation, msg.input as PromptInput);
      case 'session.interrupt':
        return this.handleInterrupt(msg.callId, msg.bindingId, msg.generation, msg.reason);
      case 'session.respond':
        return this.handleRespond(msg);
      case 'session.close':
        return this.handleClose(msg.callId, msg.bindingId, msg.park ?? false, 'closed');
      case 'session.call':
        return this.handleCall(msg.callId, msg.bindingId, msg.generation, msg.method, msg.args ?? []);
      default:
        return { handled: false, type: msg.type };
    }
  }

  private async handleOpen(msg: SessionOpenMessage): Promise<void> {
    const gen = msg.generation ?? this.generation;
    const existing = this.bindings.get(msg.bindingId);
    if (existing && !existing.closed && existing.generation === gen) {
      this.emit({
        type: 'session.opened',
        callId: msg.callId,
        bindingId: existing.bindingId,
        generation: existing.generation,
        ok: true,
        nativeRef: { ...existing.handle.nativeRef },
        capabilities: existing.handle.capabilities as unknown as Record<string, unknown>,
      });
      if (msg.afterBindingSeq !== undefined) {
        this.replayBufferedEvents(existing, msg.afterBindingSeq);
      }
      return;
    }

    try {
      const driver = this.opts.driverResolver(msg.driverKind as DriverKind);
      const principalId = msg.principalId ?? this.opts.principalId ?? 'principal-local-owner';
      let bindingRef: HostBindingState | undefined;

      const driverCtx: DriverContext = {
        principalId,
        runnerId: this.opts.runnerId ?? 'runner-local',
        ...(typeof msg.sessionSpec.cwd === 'string' ? { worktreeRoot: msg.sessionSpec.cwd } : {}),
        onRequest: async (req) => {
          if (!bindingRef) return cancelledResponse();
          return this.requestFromHost(bindingRef, req);
        },
      };

      const handle = await driver.open({ ...msg.sessionSpec, bindingId: (msg.sessionSpec.bindingId as string | undefined) ?? msg.bindingId } as never, driverCtx);
      let rejectTermination!: (err: Error) => void;
      const terminationPromise = new Promise<never>((_res, rej) => { rejectTermination = rej; });
      terminationPromise.catch(() => undefined);

      const state: HostBindingState = {
        bindingId: msg.bindingId,
        handle,
        driver,
        generation: gen,
        principalId,
        openTurn: false,
        lastEventSeq: 0,
        minBufferedBindingSeq: 1,
        eventLog: [],
        closed: false,
        closedEmitted: false,
        closedReason: null,
        opChain: Promise.resolve(),
        pendingPermissions: new Map(),
        terminationPromise,
        rejectTermination,
        nativeSeqCounter: 0,
      };
      bindingRef = state;
      this.bindings.set(msg.bindingId, state);

      this.emit({
        type: 'session.opened',
        callId: msg.callId,
        bindingId: state.bindingId,
        generation: state.generation,
        ok: true,
        nativeRef: { ...handle.nativeRef },
        capabilities: (handle.capabilities ?? CONSERVATIVE_CAPABILITIES) as unknown as Record<string, unknown>,
      });

      void this.pumpLocalEvents(state);
    } catch (err) {
      const derr = toDomainError(err, 'INTERNAL_ERROR');
      this.emit({
        type: 'session.opened',
        callId: msg.callId,
        bindingId: msg.bindingId,
        generation: gen,
        ok: false,
        error: derr,
      });
    }
  }

  private async pumpLocalEvents(b: HostBindingState): Promise<void> {
    try {
      for await (const rawEv of b.handle.subscribe()) {
        if (b.closed) break;
        const ev: RuntimeEvent = {
          ...rawEv,
          bindingId: rawEv.bindingId || b.bindingId,
          eventId: rawEv.eventId || `ev-${b.bindingId}-${b.lastEventSeq + 1}`,
          nativeSeq: typeof rawEv.nativeSeq === 'number' ? rawEv.nativeSeq : (b.nativeSeqCounter += 1),
          occurredAt: typeof rawEv.occurredAt === 'number' ? rawEv.occurredAt : Date.now(),
        } as RuntimeEvent;

        if (ev.type === 'turn_started') {
          b.openTurn = true;
          const turnId = (ev as { nativeTurnId?: unknown }).nativeTurnId;
          if (typeof turnId === 'string' && turnId) b.currentTurnId = turnId;
        } else if (ev.type === 'turn_completed' || ev.type === 'session_settled') {
          b.openTurn = false;
          b.currentTurnId = undefined;
        }

        this.recordAndEmitEvent(b, ev);

        if (ev.type === 'runtime_exited' && Number((ev as { exitCode?: number | null }).exitCode ?? 1) !== 0) {
          await this.markClosed(b, 'crashed', `runtime exited with code ${(ev as { exitCode?: number }).exitCode}`, false);
          return;
        }
      }
      if (!b.closed) {
        await this.markClosed(b, b.closedReason ?? 'exited', 'local event stream ended', false);
      }
    } catch (err) {
      if (!b.closed) {
        await this.markClosed(b, 'crashed', err instanceof Error ? err.message : String(err), false);
      }
    }
  }

  private recordAndEmitEvent(b: HostBindingState, event: RuntimeEvent): void {
    const bindingSeq = b.lastEventSeq + 1;
    b.lastEventSeq = bindingSeq;
    b.eventLog.push({ bindingSeq, event });
    const limit = this.opts.eventLogLimit ?? 2000;
    if (b.eventLog.length > limit) {
      const removed = b.eventLog.splice(0, b.eventLog.length - limit);
      if (removed.length > 0) b.minBufferedBindingSeq = removed[removed.length - 1].bindingSeq + 1;
    }

    const frame: HostProtocolMessage = {
      type: 'session.event',
      bindingId: b.bindingId,
      generation: b.generation,
      bindingSeq,
      event: event as unknown as Record<string, unknown> & { type: string },
    };
    if (this.opts.spool) {
      this.opts.spool.append({
        eventId: `session-event:${b.bindingId}:${bindingSeq}`,
        channel: 'runner.session.event',
        critical: false,
        payload: frame,
      });
    }
    this.emit(frame);
  }

  private replayBufferedEvents(b: HostBindingState, afterBindingSeq: number): void {
    if (afterBindingSeq < b.minBufferedBindingSeq - 1) {
      this.emit({
        type: 'session.closed',
        bindingId: b.bindingId,
        generation: b.generation,
        reason: 'session.lost',
        code: 'SESSION_LOST',
        detail: `requested afterBindingSeq ${afterBindingSeq} older than buffered floor ${b.minBufferedBindingSeq}`,
      });
      return;
    }
    for (const item of b.eventLog) {
      if (item.bindingSeq <= afterBindingSeq) continue;
      this.emit({
        type: 'session.event',
        bindingId: b.bindingId,
        generation: b.generation,
        bindingSeq: item.bindingSeq,
        event: item.event as unknown as Record<string, unknown> & { type: string },
      });
    }
  }

  private requestFromHost(b: HostBindingState, req: { kind: 'permission' | 'user_input' | 'policy_check'; request: unknown }): Promise<PermissionOrUserResponse> {
    if (b.closed) return Promise.resolve(cancelledResponse());
    const rawReq = (req.request ?? {}) as Record<string, unknown>;
    const requestId = typeof rawReq.requestId === 'string' && rawReq.requestId ? rawReq.requestId : `req-${randomUUID()}`;
    const timeoutMs = this.opts.permissionTimeoutMs ?? 30_000;

    return new Promise<PermissionOrUserResponse>((resolve) => {
      const timer = setTimeout(() => {
        b.pendingPermissions.delete(requestId);
        resolve(cancelledResponse());
      }, timeoutMs);
      timer.unref?.();
      b.pendingPermissions.set(requestId, { resolve, timer, expectedPrincipalId: b.principalId, kind: req.kind });

      this.emit({
        type: 'session.request',
        bindingId: b.bindingId,
        generation: b.generation,
        requestId,
        kind: req.kind,
        request: rawReq,
        principalId: b.principalId,
        timeoutMs,
      });
    });
  }

  handleRespond(msg: { requestId: string; bindingId: string; response: PermissionOrUserResponse; principalId?: string | undefined }): { accepted: boolean; reason?: string } {
    const b = this.bindings.get(msg.bindingId);
    if (!b || b.closed) return { accepted: false, reason: 'SESSION_CLOSED' };
    const pending = b.pendingPermissions.get(msg.requestId);
    if (!pending) return { accepted: false, reason: 'UNKNOWN_OR_EXPIRED_REQUEST' };
    if (msg.principalId !== undefined && msg.principalId !== pending.expectedPrincipalId) {
      // Reject spoofed cross-principal response; keep legitimate request pending until timeout/correct answer.
      return { accepted: false, reason: 'PRINCIPAL_MISMATCH' };
    }
    clearTimeout(pending.timer);
    b.pendingPermissions.delete(msg.requestId);
    pending.resolve(msg.response);
    return { accepted: true };
  }

  private enqueueOp<T>(b: HostBindingState, fn: () => Promise<T>): Promise<T> {
    const run = b.opChain.then(fn, fn);
    b.opChain = run.then(() => undefined, () => undefined);
    return Promise.race([run, b.terminationPromise]);
  }

  private static wireError(err: unknown, fallback: string): DomainError {
    const e = domainLikeToError(err, fallback);
    const raw = err && typeof err === 'object' ? (err as Record<string, unknown>) : {};
    return toDomainError({
      code: e.code,
      message: e.message,
      ...(typeof raw.retryable === 'boolean' ? { retryable: raw.retryable } : {}),
    }, fallback);
  }

  private async handleSend(callId: string, bindingId: string, generation: number, input: PromptInput): Promise<void> {
    try {
      const b = this.requireBinding(bindingId, generation);
      const ack = await this.enqueueOp(b, () => b.handle.send(input, new AbortController().signal));
      this.emit({ type: 'session.send_ack', callId, bindingId, generation: b.generation, ok: true, ack });
    } catch (err) {
      this.emit({ type: 'session.send_ack', callId, bindingId, generation, ok: false, error: RunnerSessionHost.wireError(err, 'SESSION_CLOSED') });
    }
  }

  private async handleSteer(callId: string, bindingId: string, generation: number, input: PromptInput): Promise<void> {
    try {
      const b = this.requireBinding(bindingId, generation);
      const ack = await this.enqueueOp(b, () => b.handle.steer(input, new AbortController().signal));
      this.emit({ type: 'session.steer_ack', callId, bindingId, generation: b.generation, ok: true, ack });
    } catch (err) {
      this.emit({ type: 'session.steer_ack', callId, bindingId, generation, ok: false, error: RunnerSessionHost.wireError(err, 'SESSION_CLOSED') });
    }
  }

  private async handleInterrupt(callId: string, bindingId: string, generation: number, reason: string): Promise<void> {
    try {
      const b = this.requireBinding(bindingId, generation);
      const timeoutMs = this.opts.interruptTimeoutMs ?? 15_000;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const timeoutPromise = new Promise<never>((_res, rej) => {
        timer = setTimeout(() => rej(asDomainErrorInstance('TIMEOUT', `interrupt did not settle within ${timeoutMs}ms`)), timeoutMs);
      });
      try {
        await this.enqueueOp(b, () => Promise.race([b.handle.interrupt(reason), timeoutPromise]));
      } finally {
        if (timer) clearTimeout(timer);
      }
      this.emit({ type: 'session.interrupt_settled', callId, bindingId, generation: b.generation, ok: true, settledAt: Date.now() });
    } catch (err) {
      this.emit({ type: 'session.interrupt_settled', callId, bindingId, generation, ok: false, error: RunnerSessionHost.wireError(err, 'INTERNAL_ERROR') });
    }
  }

  private async handleCall(callId: string, bindingId: string, generation: number, method: 'configure' | 'compact' | 'handoff' | 'fork' | 'readMessages', args: unknown[]): Promise<void> {
    try {
      const b = this.requireBinding(bindingId, generation);
      const fn = (b.handle as unknown as Record<string, (...a: unknown[]) => unknown>)[method];
      if (typeof fn !== 'function') {
        throw asDomainErrorInstance('UNSUPPORTED_CAPABILITY', `method ${method} not exposed by driver`);
      }
      const result = await this.enqueueOp(b, async () => fn.apply(b.handle, args));
      this.emit({ type: 'session.call_result', callId, bindingId, generation: b.generation, ok: true, result });
    } catch (err) {
      this.emit({ type: 'session.call_result', callId, bindingId, generation, ok: false, error: RunnerSessionHost.wireError(err, 'INTERNAL_ERROR') });
    }
  }

  private async handleClose(callId: string, bindingId: string, park: boolean, reason: string): Promise<void> {
    const b = this.bindings.get(bindingId);
    if (!b) {
      this.emit({ type: 'session.close_ack', callId, bindingId, generation: this.generation, ok: true });
      return;
    }
    try {
      await b.handle.close({ park });
      await this.markClosed(b, reason, undefined, false);
      this.emit({ type: 'session.close_ack', callId, bindingId, generation: b.generation, ok: true });
    } catch (err) {
      await this.markClosed(b, reason, undefined, false);
      this.emit({ type: 'session.close_ack', callId, bindingId, generation: b.generation, ok: false, error: RunnerSessionHost.wireError(err, 'INTERNAL_ERROR') });
    }
  }

  private async markClosed(b: HostBindingState, reason: string, detail?: string, closeLocal = true): Promise<void> {
    if (b.closed) return;
    b.closed = true;
    b.closedReason = reason;
    b.openTurn = false;

    for (const pending of b.pendingPermissions.values()) {
      clearTimeout(pending.timer);
      pending.resolve(cancelledResponse());
    }
    b.pendingPermissions.clear();

    if (closeLocal) {
      try { await b.handle.close({ park: false }); } catch { /* already exiting */ }
    }
    b.rejectTermination(asDomainErrorInstance('SESSION_CLOSED', `session closed: ${reason}`));

    if (!b.closedEmitted) {
      b.closedEmitted = true;
      this.emit({
        type: 'session.closed',
        bindingId: b.bindingId,
        generation: b.generation,
        reason,
        code: reason === 'crashed' ? 'SESSION_CRASHED' : 'SESSION_CLOSED',
        ...(detail !== undefined ? { detail } : {}),
      });
      this.opts.onSessionClosed?.({ bindingId: b.bindingId, reason, generation: b.generation });
    }
  }

  async closeBinding(bindingId: string, reason = 'closed'): Promise<void> {
    const b = this.bindings.get(bindingId);
    if (!b) return;
    await this.markClosed(b, reason, undefined, true);
  }

  async drain(): Promise<void> {
    this.draining = true;
    const jobs: Promise<void>[] = [];
    for (const b of this.bindings.values()) {
      if (!b.closed) jobs.push(this.closeBinding(b.bindingId, 'drain'));
    }
    await Promise.all(jobs);
  }

  get isDraining(): boolean {
    return this.draining;
  }

  listBindings(options: { includeClosed?: boolean } = {}): ActiveBindingSummary[] {
    const out: ActiveBindingSummary[] = [];
    for (const b of this.bindings.values()) {
      if (!options.includeClosed && b.closed) continue;
      out.push({
        bindingId: b.bindingId,
        sessionId: b.handle.nativeRef?.sessionId ?? b.bindingId,
        state: b.closed ? 'closed' : (b.openTurn ? 'running' : 'idle'),
        ...(b.currentTurnId !== undefined ? { currentTurnId: b.currentTurnId } : {}),
        lastBindingSeq: b.lastEventSeq,
        runnerGeneration: b.generation,
      });
    }
    return out.sort((a, b) => a.bindingId.localeCompare(b.bindingId));
  }

  getRunnerGeneration(): number {
    return this.generation;
  }

  getRunnerPrincipalId(): string {
    return this.opts.principalId ?? 'runner-local';
  }

  dispose(): void {
    this.unsubChannel?.();
    void this.drain();
  }
}

export function createRunnerSessionHost(options: RunnerSessionHostOptions): RunnerSessionHost {
  return new RunnerSessionHost(options);
}
