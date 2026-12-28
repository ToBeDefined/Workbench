import fs from 'node:fs';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { spawn, type SpawnOptions } from 'node:child_process';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import type { RootSetInput } from './paths.js';
import { extractRootStrings, sessionCwdOf, validatePathInRoots } from './paths.js';
import type { HostPolicyEnginePort } from './policy-gate.js';
import { makeRpcError, type RpcErrorShape, type RpcReply } from './fs-handler.js';
import { buildTerminalEnv, redactEnvEntriesForAudit, redactSecretsInEnvValues } from './env-sanitize.js';
import { TerminalStore, TerminalByteRingBuffer, type TerminalRecord } from './terminal-store.js';

export interface TerminalHostContext {
  rootSet: RootSetInput;
  sessionId: string;
  policy?: HostPolicyEnginePort;
  cwd?: string;
  protectedPaths?: readonly string[];
  autonomyProfile?: PolicyRequest['autonomyProfile'];
  /** Session-level cancel signal: aborting cancels running terminals of this session. */
  sessionCancelSignal?: AbortSignal;
}

export type SpawnLike = (command: string, args: readonly string[], options: SpawnOptions) => ReturnType<typeof spawn>;

export interface TerminalHostOptions {
  defaultOutputByteLimit?: number;
  killGraceMs?: number;
  defaultWaitTimeoutMs?: number;
  now?: () => number;
  spawnImpl?: SpawnLike;
  onAudit?: (event: Record<string, unknown>) => void;
}

interface SessionCancelRecord {
  controller: AbortController;
  listenersInstalled: number;
}

const liveTerminalPgids = new Set<number>();
let processExitHookInstalled = false;
function ensureProcessExitHook(): void {
  if (processExitHookInstalled) return;
  processExitHookInstalled = true;
  process.once('exit', () => {
    for (const pgid of liveTerminalPgids) {
      try { process.kill(-pgid, 'SIGKILL'); } catch {}
    }
  });
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function defaultSessionCwd(rootSet: RootSetInput, explicitCwd?: string): string | undefined {
  if (explicitCwd && explicitCwd.length > 0) return explicitCwd;
  const fromRs = sessionCwdOf(rootSet);
  if (fromRs) return fromRs;
  return extractRootStrings(rootSet, 'write')[0] ?? extractRootStrings(rootSet, 'read')[0];
}

export class TerminalHost {
  readonly store = new TerminalStore();
  private readonly options: TerminalHostOptions;
  private readonly nowFn: () => number;
  private readonly spawnImpl: SpawnLike;
  private readonly sessionControllers = new Map<string, SessionCancelRecord>();

  constructor(options: TerminalHostOptions = {}) {
    this.options = options;
    this.nowFn = options.now ?? (() => Date.now());
    this.spawnImpl = options.spawnImpl ?? ((cmd, args, opts) => spawn(cmd, args as string[], opts));
    if (options.defaultOutputByteLimit !== undefined) this.defaultLimit = options.defaultOutputByteLimit;
  }

  private readonly defaultLimit: number = 1024 * 1024;

  get defaultOutputByteLimit(): number {
    return this.options.defaultOutputByteLimit ?? this.defaultLimit;
  }

  private sessionAbortController(sessionId: string, externalSignal?: AbortSignal): AbortController {
    const existing = this.sessionControllers.get(sessionId);
    if (existing) {
      if (externalSignal && !existing.listenersInstalled) {
        existing.listenersInstalled = 1;
        externalSignal.addEventListener('abort', () => existing.controller.abort(), { once: true });
      }
      return existing.controller;
    }
    const controller = new AbortController();
    const rec: SessionCancelRecord = { controller, listenersInstalled: 0 };
    if (externalSignal) {
      rec.listenersInstalled = 1;
      if (externalSignal.aborted) controller.abort();
      else externalSignal.addEventListener('abort', () => controller.abort(), { once: true });
    }
    this.sessionControllers.set(sessionId, rec);
    return controller;
  }

  private audit(event: Record<string, unknown>): void {
    if (!this.options.onAudit) return;
    try { this.options.onAudit(event); } catch {}
  }

  private signalGroup(pgid: number, sig: NodeJS.Signals): void {
    try {
      if (process.platform !== 'win32' && pgid > 0) process.kill(-pgid, sig);
      else process.kill(pgid, sig);
    } catch {
      // process already exited
    }
  }

  private killRecord(record: TerminalRecord, graceMs: number): void {
    if (record.exitedAt !== null) return;
    const { pgid } = record;
    this.signalGroup(pgid, 'SIGKILL');
    // Escalation safety for platforms without negative pgid kill semantics
    const t = setTimeout(() => {
      if (record.exitedAt === null) this.signalGroup(pgid, 'SIGKILL');
    }, graceMs);
    t.unref?.();
  }

  async handle(method: string, params: unknown, ctx: TerminalHostContext): Promise<RpcReply> {
    try {
      if (typeof ctx?.sessionId !== 'string' || ctx.sessionId.length === 0 || !ctx.rootSet) {
        return { error: makeRpcError(-32602, 'terminal handler requires sessionId and rootSet context', 'INVALID_PARAMS', 'invalid_terminal_context') };
      }
      this.sessionAbortController(ctx.sessionId, ctx.sessionCancelSignal);
      if (ctx.sessionCancelSignal?.aborted) {
        this.cancelSession(ctx.sessionId);
        return { error: makeRpcError(-32000, 'session is already cancelled', 'CANCELLED', 'session_cancelled') };
      }

      switch (method) {
        case 'terminal/create': return await this.handleCreate(params, ctx);
        case 'terminal/output': return this.handleOutput(params, ctx);
        case 'terminal/wait_for_exit': return await this.handleWaitForExit(params, ctx);
        case 'terminal/kill': return this.handleKill(params, ctx);
        case 'terminal/release': return await this.handleRelease(params, ctx);
        default:
          return { error: { code: -32601, message: `Method not found: ${String(method).slice(0, 80)}`, data: { domainCode: 'METHOD_NOT_FOUND', reasonCode: 'unknown_terminal_method' } } };
      }
    } catch (err) {
      return {
        error: makeRpcError(-32603, 'internal terminal handler error', 'INTERNAL_ERROR', 'unhandled_terminal_error', {
          detail: redactSecretsInEnvValues(err instanceof Error ? err.message : String(err)).slice(0, 200),
        }),
      };
    }
  }

  private async handleCreate(params: unknown, ctx: TerminalHostContext): Promise<RpcReply> {
    if (!isRecord(params)) return { error: this.invalidParams('params_must_be_object', 'params must be an object') };
    const sidErr = this.checkSessionParam(params, ctx);
    if (sidErr) return { error: sidErr };

    if (typeof params.command !== 'string' || params.command.length === 0 || params.command.includes('\0')) {
      return { error: this.invalidParams('invalid_command', 'command must be a non-empty string without NUL bytes') };
    }
    const command = params.command;
    const argsRaw = params.args ?? [];
    if (!Array.isArray(argsRaw) || argsRaw.some((a) => typeof a !== 'string' || a.includes('\0'))) {
      return { error: this.invalidParams('invalid_args', 'args must be string[] without NUL bytes') };
    }
    const args = argsRaw as string[];

    const envResult = buildTerminalEnv(params.env);
    if (!envResult.ok) return { error: this.invalidParams(envResult.reasonCode, envResult.message) };

    const defaultCwd = defaultSessionCwd(ctx.rootSet, ctx.cwd);
    const targetCwd = params.cwd !== undefined && params.cwd !== null ? params.cwd : defaultCwd;
    if (typeof targetCwd !== 'string' || !targetCwd) {
      return { error: this.invalidParams('session_cwd_unavailable', 'no cwd provided and no session default cwd configured') };
    }

    const pathCheck = validatePathInRoots(targetCwd, ctx.rootSet, { mode: 'read', mustExist: true });
    if (!pathCheck.ok) {
      return { error: this.policyDenied(pathCheck.reasonCode, pathCheck.message) };
    }
    const resolvedCwd = pathCheck.resolvedPath;
    if (!fs.statSync(resolvedCwd).isDirectory()) {
      return { error: this.invalidParams('cwd_not_directory', 'terminal cwd is not a directory') };
    }


    // PolicyEngine shell/terminal check (fail-closed on policy throw or deny/ask_user without approval)
    if (ctx.policy) {
      const req: PolicyRequest = {
        toolKind: 'shell',
        toolName: 'terminal/create',
        command: [command, ...args].join(' '),
        argv: [command, ...args],
        cwd: resolvedCwd,
        worktreeRoot: ctx.cwd ?? extractRootStrings(ctx.rootSet, 'write')[0] ?? resolvedCwd,
        writeRoots: extractRootStrings(ctx.rootSet, 'write').map((r) => path.resolve(r)),
        sessionId: ctx.sessionId,
        autonomyProfile: ctx.autonomyProfile ?? 'A2',
      };
      let decision: PolicyDecision;
      try {
        decision = ctx.policy.evaluate(req);
      } catch (err) {
        return { error: this.policyDenied('terminal_policy_error', `policy error (fail-closed): ${redactSecretsInEnvValues(err instanceof Error ? err.message : String(err)).slice(0, 120)}`) };
      }
      if (decision.decision !== 'allow') {
        return {
          error: this.policyDenied(decision.reasonCode, `policy ${decision.decision}: ${decision.matchedSummary}`),
        };
      }
    }

    const limitRaw = params.outputByteLimit ?? (params as Record<string, unknown>).output_byte_limit;
    const byteLimit = limitRaw === undefined || limitRaw === null
      ? this.defaultOutputByteLimit
      : (typeof limitRaw === 'number' && Number.isFinite(limitRaw) && limitRaw >= 64 ? Math.floor(limitRaw) : NaN);
    if (!Number.isFinite(byteLimit)) {
      return { error: this.invalidParams('invalid_output_byte_limit', 'outputByteLimit must be a number >= 64') };
    }

    const terminalId = `term_${randomUUID()}`;

    let child: ReturnType<typeof spawn>;
    try {
      child = this.spawnImpl(command, args, {
        cwd: resolvedCwd,
        env: envResult.env,
        shell: false,
        detached: process.platform !== 'win32',
        stdio: ['ignore', 'pipe', 'pipe'],
        windowsHide: true,
      });
    } catch (err) {
      return { error: makeRpcError(-32000, `terminal spawn failed: ${redactSecretsInEnvValues(err instanceof Error ? err.message : String(err))}`, 'INFRA_ERROR', 'spawn_failed') };
    }

    const pid = child.pid ?? -1;
    const pgid = pid;
    if (pgid > 0) {
      liveTerminalPgids.add(pgid);
      ensureProcessExitHook();
    }

    const record: TerminalRecord = {
      terminalId,
      sessionId: ctx.sessionId,
      cwd: resolvedCwd,
      command,
      args,
      pid,
      pgid,
      child,
      ring: new TerminalByteRingBuffer(byteLimit),
      state: 'running',
      exitCode: null,
      signal: null,
      released: false,
      createdAt: this.nowFn(),
      exitedAt: null,
      exitListeners: new Set(),
      releaseListeners: new Set(),
    };
    this.store.add(record);

    const sessionController = this.sessionAbortController(ctx.sessionId, ctx.sessionCancelSignal);
    const onSessionAbort = () => {
      this.killRecord(record, this.options.killGraceMs ?? 300);
    };
    if (sessionController.signal.aborted) onSessionAbort();
    else sessionController.signal.addEventListener('abort', onSessionAbort, { once: true });

    child.stdout?.on('data', (d: Buffer) => {
      if (!record.released) record.ring.append(d);
    });
    child.stderr?.on('data', (d: Buffer) => {
      if (!record.released) record.ring.append(d);
    });
    child.on('error', (err) => {
      record.ring.append(`\n[spawn error: ${redactSecretsInEnvValues(err.message)}]\n`);
      this.store.markExited(terminalId, 'spawn_error', 127, null, this.nowFn());
      liveTerminalPgids.delete(pgid);
    });
    child.on('exit', (code, sig) => {
      this.store.markExited(terminalId, sig ? 'killed' : 'exited', code, sig, this.nowFn());
      liveTerminalPgids.delete(pgid);
    });

    this.audit({
      type: 'terminal/create',
      terminalId,
      sessionId: ctx.sessionId,
      command,
      cwd: resolvedCwd,
      env: redactEnvEntriesForAudit(params.env),
      outputByteLimit: byteLimit,
    });

    return { result: { terminalId } };
  }

  private getOwnedTerminal(params: unknown, ctx: TerminalHostContext): { ok: true; record: TerminalRecord } | { ok: false; error: RpcErrorShape } {
    if (!isRecord(params)) return { ok: false, error: this.invalidParams('params_must_be_object', 'params must be an object') };
    const sidErr = this.checkSessionParam(params, ctx);
    if (sidErr) return { ok: false, error: sidErr };
    if (typeof params.terminalId !== 'string' || !params.terminalId) {
      return { ok: false, error: this.invalidParams('terminal_id_required', 'terminalId must be a non-empty string') };
    }
    const record = this.store.get(params.terminalId);
    if (!record) return { ok: false, error: makeRpcError(-32000, 'terminal not found', 'NOT_FOUND', 'terminal_not_found') };
    if (record.sessionId !== ctx.sessionId) {
      return { ok: false, error: this.policyDenied('terminal_cross_session_forbidden', 'terminal belongs to another session') };
    }
    return { ok: true, record };
  }

  private handleOutput(params: unknown, ctx: TerminalHostContext): RpcReply {
    const got = this.getOwnedTerminal(params, ctx);
    if (!got.ok) return { error: got.error };
    const r = got.record;
    if (r.released) {
      return { error: makeRpcError(-32000, 'terminal has been released', 'NOT_FOUND', 'terminal_released') };
    }
    const snap = r.ring.snapshot();
    return {
      result: {
        output: snap.output,
        truncated: snap.truncated,
        ...(r.exitedAt !== null
          ? { exitStatus: { exitCode: r.exitCode, signal: r.signal } }
          : {}),
      },
    };
  }

  private handleWaitForExit(params: unknown, ctx: TerminalHostContext): Promise<RpcReply> {
    const got = this.getOwnedTerminal(params, ctx);
    if (!got.ok) return Promise.resolve({ error: got.error });
    const r = got.record;

    if (r.exitedAt !== null) {
      return Promise.resolve({ result: { exitCode: r.exitCode, signal: r.signal } });
    }

    return new Promise<RpcReply>((resolve) => {
      let settled = false;
      const cleanup = () => {
        r.exitListeners.delete(onExit);
        r.releaseListeners.delete(onReleaseOrCancel);
        clearTimeout(timer);
        sessionController.signal.removeEventListener('abort', onReleaseOrCancel);
      };
      const finish = (reply: RpcReply) => {
        if (settled) return;
        settled = true;
        cleanup();
        resolve(reply);
      };
      const onExit = () => finish({ result: { exitCode: r.exitCode, signal: r.signal } });
      const onReleaseOrCancel = () => {
        if (sessionController.signal.aborted) {
          finish({ error: makeRpcError(-32000, 'session cancelled while waiting for terminal exit', 'CANCELLED', 'session_cancelled') });
        } else if (r.exitedAt !== null) {
          finish({ result: { exitCode: r.exitCode, signal: r.signal } });
        } else {
          finish({ error: makeRpcError(-32000, 'terminal released while waiting for exit', 'CANCELLED', 'terminal_released') });
        }
      };

      const timeoutMs = this.options.defaultWaitTimeoutMs ?? 30 * 60 * 1_000;
      const timer = setTimeout(() => {
        finish({ error: makeRpcError(-32000, `wait_for_exit timed out after ${timeoutMs}ms`, 'TIMEOUT', 'wait_for_exit_timeout') });
      }, timeoutMs);
      timer.unref?.();

      const sessionController = this.sessionAbortController(ctx.sessionId, ctx.sessionCancelSignal);
      r.exitListeners.add(onExit);
      r.releaseListeners.add(onReleaseOrCancel);
      sessionController.signal.addEventListener('abort', onReleaseOrCancel, { once: true });
      if (sessionController.signal.aborted) onReleaseOrCancel();
    });
  }

  private handleKill(params: unknown, ctx: TerminalHostContext): RpcReply {
    const got = this.getOwnedTerminal(params, ctx);
    if (!got.ok) return { error: got.error };
    const r = got.record;
    if (r.released) return { error: makeRpcError(-32000, 'terminal has been released', 'NOT_FOUND', 'terminal_released') };
    if (r.exitedAt === null) this.killRecord(r, this.options.killGraceMs ?? 300);
    // kill does NOT release the terminal (ACP semantics)
    return { result: {} };
  }

  private handleRelease(params: unknown, ctx: TerminalHostContext): Promise<RpcReply> {
    const got = this.getOwnedTerminal(params, ctx);
    if (!got.ok) return Promise.resolve({ error: got.error });
    const r = got.record;
    if (r.released) return Promise.resolve({ result: {} });
    return this.releaseRecord(r).then(() => ({ result: {} }));
  }

  private async releaseRecord(r: TerminalRecord): Promise<void> {
    if (r.exitedAt === null) {
      this.killRecord(r, this.options.killGraceMs ?? 300);
      await new Promise<void>((res) => {
        const done = () => res();
        r.exitListeners.add(done);
        setTimeout(() => { r.exitListeners.delete(done); res(); }, 500).unref?.();
      });
      // Final hard kill if still alive after grace
      if (r.exitedAt === null) this.signalGroup(r.pgid, 'SIGKILL');
    }
    this.store.markReleased(r.terminalId);
    liveTerminalPgids.delete(r.pgid);
  }

  /** Session-level cancel: rejects pending session waits and kills running process groups (terminals stay inspectable until released). */
  cancelSession(sessionId: string): void {
    const ctrl = this.sessionControllers.get(sessionId)?.controller;
    ctrl?.abort();
    for (const r of this.store.runningForSession(sessionId)) {
      this.killRecord(r, this.options.killGraceMs ?? 300);
    }
  }

  /** Session close cleanup: kills and releases every terminal owned by session so no orphans survive session end. */
  async closeSession(sessionId: string): Promise<{ killedAndReleased: number }> {
    this.cancelSession(sessionId);
    const all = this.store.listForSession(sessionId);
    const unreleased = all.filter((r) => !r.released);
    await Promise.all(unreleased.map((r) => this.releaseRecord(r)));
    this.sessionControllers.delete(sessionId);
    this.audit({ type: 'terminal/session_close_cleanup', sessionId, releasedCount: unreleased.length });
    return { killedAndReleased: unreleased.length };
  }

  private checkSessionParam(params: Record<string, unknown>, ctx: TerminalHostContext): RpcErrorShape | undefined {
    if (params.sessionId !== undefined && params.sessionId !== ctx.sessionId) {
      return this.invalidParams('session_id_mismatch', 'params.sessionId does not match terminal host session context');
    }
    return undefined;
  }

  private invalidParams(reasonCode: string, message: string): RpcErrorShape {
    return makeRpcError(-32602, message, 'INVALID_PARAMS', reasonCode);
  }

  private policyDenied(reasonCode: string, message: string): RpcErrorShape {
    return makeRpcError(-32000, message, 'POLICY_DENIED', reasonCode);
  }
}

let defaultHost: TerminalHost | null = null;

export function getDefaultTerminalHost(): TerminalHost {
  if (!defaultHost) defaultHost = new TerminalHost();
  return defaultHost;
}

export async function handleTerminalRequest(
  method: string,
  params: unknown,
  ctx: TerminalHostContext,
  host?: TerminalHost,
): Promise<RpcReply> {
  return (host ?? getDefaultTerminalHost()).handle(method, params, ctx);
}

export function isGroupAlive(pgid: number): boolean {
  if (pgid <= 0) return false;
  try {
    process.kill(-pgid, 0);
    return true;
  } catch {
    return false;
  }
}
