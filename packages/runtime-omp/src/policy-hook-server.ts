import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import crypto from 'node:crypto';
import type { Server, Socket } from 'node:net';
import { PolicyRequestSchema } from '@wb/contracts/policy';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import { createPolicyEngine } from '@wb/policy/engine';
import { evaluatePolicy } from '@wb/policy/evaluate';
import { redactSecrets } from '@wb/policy/redact';

export interface PolicyHookBindingContext {
  cwd?: string;
  worktreeRoot?: string;
  autonomyProfile?: PolicyRequest['autonomyProfile'];
  agentKind?: 'main' | 'sub' | 'writer';
  taskId?: string;
  sessionId?: string;
  protectedPaths?: string[];
}

export interface PolicyHookEvalContext {
  bindingId?: string;
  bindingContext: PolicyHookBindingContext;
  type: 'tool_call' | 'before_subagent_spawn';
}

export interface PolicyHookAuditEntry {
  ts: number;
  type: string;
  toolName?: string;
  block: boolean;
  decision?: string;
  reasonCode: string;
  reason: string;
  bindingId?: string;
  agentKind?: string;
  durationMs: number;
  summary: string;
}

export interface PolicyHookServerOptions {
  socketPath: string;
  nonce?: string;
  context?: PolicyHookBindingContext;
  bindings?: Array<{ bindingId: string; nonce?: string; context?: PolicyHookBindingContext }>;
  policyEngine?: { evaluate(req: PolicyRequest): PolicyDecision | Promise<PolicyDecision> };
  evaluate?: (req: PolicyRequest, ctx: PolicyHookEvalContext) => PolicyDecision | Promise<PolicyDecision>;
  onAskUser?: 'block' | 'defer';
  evaluateTimeoutMs?: number;
  maxDepth?: number;
  maxDepthForSubagentParent?: number;
  maxConcurrentSubagents?: number;
  subagentReservationTtlMs?: number;
  allowedSubagentModels?: string[];
  fallbackSubagentModel?: string;
  subagentModelMap?: Record<string, string>;
  onAudit?: (entry: PolicyHookAuditEntry) => void;
}

export interface PolicyHookResultPayload {
  block: boolean;
  reason?: string;
  decision?: string;
  reasonCode?: string;
  model?: string;
  note?: string;
}

interface BindingEntry {
  bindingId?: string;
  nonce: string;
  context: PolicyHookBindingContext;
}


function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function safeNonceEqual(a: string, b: string): boolean {
  const ab = Buffer.from(a, 'utf8');
  const bb = Buffer.from(b, 'utf8');
  if (ab.length !== bb.length) return false;
  return crypto.timingSafeEqual(ab, bb);
}

function pickString(...vals: unknown[]): string | undefined {
  for (const v of vals) if (typeof v === 'string' && v.length > 0) return v;
  return undefined;
}

function extractPaths(input: unknown): string[] | undefined {
  if (!isRecord(input)) return undefined;
  const out: string[] = [];
  for (const k of ['path', 'filePath', 'file_path', 'target_path', 'notebook_path']) {
    const v = input[k];
    if (typeof v === 'string' && v.length > 0 && !out.includes(v)) out.push(v);
  }
  if (Array.isArray(input.paths)) {
    for (const p of input.paths) if (typeof p === 'string' && p.length > 0 && !out.includes(p)) out.push(p);
  }
  return out.length ? out : undefined;
}

function severityRank(decision: PolicyDecision['decision']): number {
  if (decision === 'deny') return 2;
  if (decision === 'ask_user') return 1;
  return 0;
}

export function combineHookPolicyDecisions(a: PolicyDecision, b: PolicyDecision): PolicyDecision {
  return severityRank(a.decision) >= severityRank(b.decision) ? a : b;
}

export function createDefaultHookEvaluator(): (req: PolicyRequest) => PolicyDecision {
  const baseEngine = createPolicyEngine();
  return (req: PolicyRequest) => {
    const base = baseEngine.evaluate(req);
    const strict = evaluatePolicy(req, req.autonomyProfile);
    return combineHookPolicyDecisions(base, strict);
  };
}

async function withTimeout<T>(fn: () => Promise<T> | T, ms: number, fallback: () => T): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | null = null;
  try {
    return await Promise.race([
      Promise.resolve().then(fn),
      new Promise<T>((resolve) => {
        timer = setTimeout(() => resolve(fallback()), ms);
        timer.unref();
      }),
    ]);
  } finally {
    if (timer !== null) clearTimeout(timer);
  }
}

export class PolicyHookServer {
  readonly socketPath: string;
  readonly nonce: string;
  private readonly opts: PolicyHookServerOptions;
  private readonly nonceIndex = new Map<string, BindingEntry>();
  private readonly byBindingId = new Map<string, BindingEntry>();
  private readonly defaultEvaluator: (req: PolicyRequest) => PolicyDecision | Promise<PolicyDecision>;
  private readonly defaultContext: PolicyHookBindingContext;
  private readonly reservations = new Map<string, Map<string, number>>();
  private server: Server | null = null;
  private readonly sockets = new Set<Socket>();
  private listenPromise: Promise<void> | null = null;
  private closePromise: Promise<void> | null = null;
  private ownedSocketFile = false;

  constructor(options: PolicyHookServerOptions) {
    if (!options.socketPath || !path.isAbsolute(options.socketPath)) {
      throw new Error(`PolicyHookServer socketPath must be absolute: ${options.socketPath}`);
    }
    this.opts = options;
    this.socketPath = path.resolve(options.socketPath);
    this.nonce = options.nonce ?? crypto.randomBytes(32).toString('hex');
    this.defaultContext = options.context ?? {};
    this.defaultEvaluator = options.evaluate
      ? (req) => options.evaluate!(req, { bindingContext: this.defaultContext, type: 'tool_call' })
      : options.policyEngine
        ? (req) => options.policyEngine!.evaluate(req)
        : this.createDefaultEval();

    if (options.nonce !== undefined || options.bindings === undefined || options.bindings.length === 0) {
      this.addBindingEntry({
        nonce: this.nonce,
        context: this.defaultContext,
      });
    }
    for (const b of options.bindings ?? []) {
      this.registerBinding({ bindingId: b.bindingId, ...(b.nonce !== undefined ? { nonce: b.nonce } : {}), ...(b.context !== undefined ? { context: b.context } : {}) });
    }
  }

  private createDefaultEval(): (req: PolicyRequest) => PolicyDecision {
    return createDefaultHookEvaluator();
  }

  private addBindingEntry(entry: BindingEntry): BindingEntry {
    this.nonceIndex.set(entry.nonce, entry);
    if (entry.bindingId !== undefined) this.byBindingId.set(entry.bindingId, entry);
    return entry;
  }

  registerBinding(input: { bindingId: string; nonce?: string; context?: PolicyHookBindingContext }): { bindingId: string; nonce: string } {
    const existing = this.byBindingId.get(input.bindingId);
    if (existing) {
      if (input.context) existing.context = { ...existing.context, ...input.context };
      return { bindingId: input.bindingId, nonce: existing.nonce };
    }
    const nonce = input.nonce ?? crypto.randomBytes(32).toString('hex');
    const entry = this.addBindingEntry({ bindingId: input.bindingId, nonce, context: input.context ?? {} });
    return { bindingId: entry.bindingId!, nonce: entry.nonce };
  }

  removeBinding(bindingId: string): boolean {
    const entry = this.byBindingId.get(bindingId);
    if (!entry) return false;
    this.byBindingId.delete(bindingId);
    this.nonceIndex.delete(entry.nonce);
    return true;
  }

  get listening(): boolean {
    return this.server?.listening === true;
  }

  async start(): Promise<void> {
    if (this.listenPromise) return this.listenPromise;
    this.listenPromise = this.startInternal();
    return this.listenPromise;
  }

  private async startInternal(): Promise<void> {
    const dir = path.dirname(this.socketPath);
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
    const dirMode = fs.statSync(dir).mode & 0o777;
    if (dirMode !== 0o700) fs.chmodSync(dir, 0o700);

    if (fs.existsSync(this.socketPath)) {
      await this.ensureStaleSocketOrThrow();
      try { fs.rmSync(this.socketPath, { force: true }); } catch { /* ignore */ }
    }

    const server = net.createServer((conn) => this.onConnection(conn));
    this.server = server;
    server.on('error', () => {});

    await new Promise<void>((resolve, reject) => {
      const onErr = (err: Error) => {
        server.off('listening', onListening);
        reject(err);
      };
      const onListening = () => {
        server.off('error', onErr);
        resolve();
      };
      server.once('error', onErr);
      server.once('listening', onListening);
      server.listen(this.socketPath);
    });

    fs.chmodSync(this.socketPath, 0o600);
    this.ownedSocketFile = true;
  }

  private ensureStaleSocketOrThrow(): Promise<void> {
    return new Promise((resolve, reject) => {
      const probe = net.createConnection({ path: this.socketPath });
      let settled = false;
      const timer = setTimeout(() => {
        if (settled) return;
        settled = true;
        probe.destroy();
        resolve();
      }, 300);
      timer.unref();
      probe.once('connect', () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        probe.destroy();
        reject(new Error(`Policy hook socket already in use by a live server: ${this.socketPath}`));
      });
      probe.once('error', () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        probe.destroy();
        resolve();
      });
    });
  }

  private onConnection(conn: Socket): void {
    this.sockets.add(conn);
    conn.setNoDelay(true);
    conn.setTimeout(10_000, () => conn.destroy());
    conn.on('error', () => {
      this.sockets.delete(conn);
    });
    conn.on('close', () => {
      this.sockets.delete(conn);
    });

    let buffer = '';
    conn.on('data', (chunk) => {
      buffer += chunk.toString('utf8');
      if (buffer.length > 4 * 1024 * 1024) {
        conn.destroy();
        return;
      }
      let nl: number;
      while ((nl = buffer.indexOf('\n')) !== -1) {
        const line = buffer.slice(0, nl);
        buffer = buffer.slice(nl + 1);
        if (!line.trim()) continue;
        void this.handleLine(conn, line);
      }
    });
  }

  private writeResponse(conn: Socket, payload: unknown): void {
    if (conn.destroyed || !conn.writable) return;
    try {
      conn.write(JSON.stringify(payload) + '\n', 'utf8');
    } catch {
      conn.destroy();
    }
  }

  private auditSafe(entry: PolicyHookAuditEntry): void {
    if (!this.opts.onAudit) return;
    try {
      this.opts.onAudit(entry);
    } catch {
      // audit callback must never crash socket server
    }
  }

  private resolveEntry(msg: Record<string, unknown>): { entry: BindingEntry | null; rawNonce: string } {
    const rawNonce = typeof msg.nonce === 'string' ? msg.nonce : '';
    if (!rawNonce) {
      const dummy = crypto.randomBytes(32).toString('hex');
      safeNonceEqual(dummy, crypto.randomBytes(32).toString('hex'));
      return { entry: null, rawNonce };
    }
    const candidate = this.nonceIndex.get(rawNonce) ?? null;
    if (candidate && !safeNonceEqual(candidate.nonce, rawNonce)) {
      return { entry: null, rawNonce };
    }
    if (!candidate) {
      safeNonceEqual(rawNonce, crypto.randomBytes(32).toString('hex'));
      return { entry: null, rawNonce };
    }
    return { entry: candidate, rawNonce };
  }

  async handleLine(conn: Socket | null, line: string): Promise<void> {
    let msg: unknown;
    try {
      msg = JSON.parse(line);
    } catch {
      if (conn) this.writeResponse(conn, { id: null, ok: false, error: { code: 'INVALID_JSON', message: 'invalid JSON' } });
      return;
    }
    const id = isRecord(msg) && (typeof msg.id === 'string' || typeof msg.id === 'number') ? msg.id : null;
    if (!isRecord(msg)) {
      if (conn) this.writeResponse(conn, { id, ok: true, result: { block: true, reason: 'policy_guard_malformed_request' } });
      return;
    }

    const start = Date.now();
    const { entry } = this.resolveEntry(msg);
    if (!entry) {
      this.auditSafe({
        ts: start,
        type: String(msg.type ?? 'unknown'),
        block: true,
        reasonCode: 'policy_hook_unauthorized',
        reason: 'nonce verification failed',
        durationMs: Date.now() - start,
        summary: 'request rejected: invalid binding nonce',
      });
      if (conn) this.writeResponse(conn, { id, ok: true, result: { block: true, reason: 'policy_hook_unauthorized' } });
      return;
    }

    const bindingId = entry.bindingId ?? (typeof msg.bindingId === 'string' ? msg.bindingId : undefined);
    const type = msg.type === 'before_subagent_spawn' ? 'before_subagent_spawn' : msg.type === 'tool_call' ? 'tool_call' : 'unknown';
    const payload = isRecord(msg.payload) ? msg.payload : {};

    let result: PolicyHookResultPayload;
    if (type === 'tool_call') {
      result = await this.handleToolCall(payload, entry.context, bindingId);
    } else if (type === 'before_subagent_spawn') {
      result = await this.handleSubagentSpawn(payload, msg, entry.context, bindingId);
    } else {
      result = { block: true, reason: 'policy_guard_unknown_request_type' };
    }

    const durationMs = Date.now() - start;
    const reason = result.reason ?? '';
    const redactedReason = String(redactSecrets(reason)).slice(0, 512);
    const redactedSummary = String(redactSecrets(JSON.stringify(payload.input ?? payload.model ?? payload.command ?? ''))).slice(0, 512);
    this.auditSafe({
      ts: start,
      type,
      ...(typeof payload.toolName === 'string' ? { toolName: payload.toolName } : {}),
      block: result.block,
      ...(result.decision !== undefined ? { decision: result.decision } : {}),
      reasonCode: result.reasonCode ?? (result.block ? 'blocked' : 'allow'),
      reason: redactedReason,
      ...(bindingId !== undefined ? { bindingId } : {}),
      ...(typeof payload.callerKind === 'string' ? { agentKind: payload.callerKind } : {}),
      durationMs,
      summary: redactedSummary,
    });

    if (conn) this.writeResponse(conn, { id, ok: true, result });
  }

  async handleToolCall(
    payload: Record<string, unknown>,
    bindingContext: PolicyHookBindingContext = this.defaultContext,
    bindingId?: string
  ): Promise<PolicyHookResultPayload> {
    const toolName = pickString(payload.toolName, payload.toolKind) ?? 'unknown';
    const input = payload.input;
    const inputObj = isRecord(input) ? input : undefined;
    const command = pickString(payload.command, inputObj?.command);
    const cwd = pickString(payload.cwd, bindingContext.cwd) ?? process.cwd();
    const callerKind = pickString(payload.callerKind, bindingContext.agentKind === 'sub' ? 'sub' : undefined) ?? 'main';
    const paths = extractPaths(input);
    const autonomyProfile = bindingContext.autonomyProfile ?? 'A2';
    const worktreeRoot = bindingContext.worktreeRoot ?? cwd;

    const reqObj: Record<string, unknown> = {
      toolKind: toolName,
      toolName,
      cwd,
      worktreeRoot,
      readRoots: [worktreeRoot],
      writeRoots: [worktreeRoot],
      autonomyProfile,
      agentKind: callerKind === 'sub' ? 'sub' : bindingContext.agentKind === 'writer' ? 'writer' : 'main',
    };
    if (command !== undefined) reqObj.command = command;
    if (paths !== undefined) reqObj.paths = paths;
    if (input !== undefined) reqObj.input = input;
    if (bindingContext.protectedPaths !== undefined) reqObj.protectedPaths = bindingContext.protectedPaths;
    if (bindingContext.taskId !== undefined) reqObj.taskId = bindingContext.taskId;
    if (bindingId !== undefined) reqObj.bindingId = bindingId;
    if (bindingContext.sessionId !== undefined) reqObj.sessionId = bindingContext.sessionId;

    const req = PolicyRequestSchema.parse(reqObj);
    const timeoutMs = this.opts.evaluateTimeoutMs ?? 1200;

    let decision: PolicyDecision;
    try {
      if (this.opts.evaluate) {
        decision = await withTimeout(
          () => this.opts.evaluate!(req, { ...(bindingId !== undefined ? { bindingId } : {}), bindingContext, type: 'tool_call' }),
          timeoutMs,
          () => ({ decision: 'ask_user', reasonCode: 'policy_evaluator_timeout', ruleId: 'hook-eval-timeout', matchedSummary: 'policy evaluator timed out (fail-closed)' }) as PolicyDecision
        );
      } else if (this.opts.policyEngine) {
        decision = await withTimeout(
          () => this.opts.policyEngine!.evaluate(req),
          timeoutMs,
          () => ({ decision: 'ask_user', reasonCode: 'policy_evaluator_timeout', ruleId: 'hook-eval-timeout', matchedSummary: 'policy evaluator timed out (fail-closed)' }) as PolicyDecision
        );
      } else {
        decision = await withTimeout(
          () => this.defaultEvaluator(req),
          timeoutMs,
          () => ({ decision: 'ask_user', reasonCode: 'policy_evaluator_timeout', ruleId: 'hook-eval-timeout', matchedSummary: 'policy evaluator timed out (fail-closed)' }) as PolicyDecision
        );
      }
    } catch {
      decision = { decision: 'ask_user', reasonCode: 'policy_evaluator_error', ruleId: 'hook-eval-error', matchedSummary: 'policy evaluator threw (fail-closed)' };
    }

    if (decision.decision === 'allow') {
      return { block: false, decision: 'allow', reasonCode: decision.reasonCode, reason: decision.matchedSummary };
    }
    if (decision.decision === 'deny') {
      const reason = `${decision.reasonCode}: ${decision.matchedSummary}`.slice(0, 1024);
      return { block: true, decision: 'deny', reasonCode: decision.reasonCode, reason };
    }
    const onAsk = this.opts.onAskUser ?? 'block';
    if (onAsk === 'defer') {
      return { block: false, decision: 'ask_user', reasonCode: decision.reasonCode, reason: decision.matchedSummary };
    }
    return {
      block: true,
      decision: 'ask_user',
      reasonCode: decision.reasonCode,
      reason: `policy_approval_required(${decision.reasonCode}): ${decision.matchedSummary}`.slice(0, 1024),
    };
  }

  private pruneReservations(now: number): void {
    for (const [key, map] of this.reservations) {
      for (const [sk, exp] of map) {
        if (exp <= now) map.delete(sk);
      }
      if (map.size === 0) this.reservations.delete(key);
    }
  }

  async releaseSubagentSlot(reservationKey: string, spawnKey?: string): Promise<void> {
    const map = this.reservations.get(reservationKey);
    if (!map) return;
    if (spawnKey === undefined) map.clear();
    else map.delete(spawnKey);
    if (map.size === 0) this.reservations.delete(reservationKey);
  }

  private async handleSubagentSpawn(
    payload: Record<string, unknown>,
    envelope: Record<string, unknown>,
    bindingContext: PolicyHookBindingContext,
    bindingId?: string
  ): Promise<PolicyHookResultPayload> {
    const meta = isRecord(envelope.meta) ? envelope.meta : {};
    const callerKind = pickString(payload.callerKind, meta.callerKind, meta.agentKind) ?? 'main';
    const depth = typeof payload.depth === 'number' && Number.isFinite(payload.depth) ? payload.depth : callerKind === 'sub' ? 2 : 1;
    const maxDepth = this.opts.maxDepth ?? 2;
    const maxDepthForSubagentParent = this.opts.maxDepthForSubagentParent ?? 1;

    if (depth > maxDepth) {
      return { block: true, reason: 'subagent_depth_limit', reasonCode: 'subagent_depth_limit' };
    }
    if (callerKind === 'sub' && depth > maxDepthForSubagentParent) {
      return { block: true, reason: 'subagent_nested_spawn_forbidden_by_depth', reasonCode: 'subagent_depth_limit_sub_caller' };
    }

    const modelRole = pickString(payload.modelRole);
    const patterns = Array.isArray(payload.patterns) ? payload.patterns.filter((x): x is string => typeof x === 'string') : [];
    const requestedModel = pickString(payload.model, patterns[0], modelRole);

    const modelMap = this.opts.subagentModelMap ?? {};
    for (const key of [modelRole, ...patterns, requestedModel]) {
      if (key && modelMap[key] !== undefined) {
        const mapped = modelMap[key]!;
        if (mapped && mapped !== requestedModel) {
          return { block: false, model: mapped, note: 'subagent model constrained by Workbench policy' };
        }
      }
    }

    const allowedModels = this.opts.allowedSubagentModels;
    if (allowedModels && allowedModels.length > 0) {
      const matched = (requestedModel !== undefined && allowedModels.includes(requestedModel)) ||
        patterns.some((p) => allowedModels.includes(p));
      if (!matched) {
        if (this.opts.fallbackSubagentModel) {
          return { block: false, model: this.opts.fallbackSubagentModel, note: 'subagent model replaced to policy allowlist' };
        }
        return { block: true, reason: 'subagent_model_not_allowed', reasonCode: 'subagent_model_not_allowed' };
      }
    }

    const now = Date.now();
    this.pruneReservations(now);
    const concurrencyKey = pickString(bindingId, meta.bindingId, payload.sessionId, meta.sessionId, bindingContext.sessionId, callerKind) ?? 'default';
    const maxConcurrent = this.opts.maxConcurrentSubagents ?? 4;
    const spawnKey = pickString(payload.spawnKey) ?? `spawn_${crypto.randomBytes(6).toString('hex')}`;
    let map = this.reservations.get(concurrencyKey);
    if (!map) {
      map = new Map();
      this.reservations.set(concurrencyKey, map);
    }
    if (!map.has(spawnKey) && map.size >= maxConcurrent) {
      return { block: true, reason: 'subagent_concurrency_limit', reasonCode: 'subagent_concurrency_limit' };
    }

    const policyReq = PolicyRequestSchema.parse({
      toolKind: 'subagent_spawn',
      cwd: pickString(payload.cwd, bindingContext.cwd) ?? process.cwd(),
      autonomyProfile: bindingContext.autonomyProfile ?? 'A2',
      agentKind: callerKind === 'sub' ? 'sub' : 'main',
      input: { model: requestedModel ?? null, agent: payload.agent ?? null },
    });

    const timeoutMs = this.opts.evaluateTimeoutMs ?? 1200;
    let policyDecision: PolicyDecision | null = null;
    try {
      const evalFn = this.opts.evaluate
        ? () => this.opts.evaluate!(policyReq, { ...(bindingId !== undefined ? { bindingId } : {}), bindingContext, type: 'before_subagent_spawn' })
        : this.opts.policyEngine
          ? () => this.opts.policyEngine!.evaluate(policyReq)
          : () => this.defaultEvaluator(policyReq);
      policyDecision = await withTimeout(evalFn, timeoutMs, () => ({ decision: 'ask_user', reasonCode: 'policy_evaluator_timeout', ruleId: 'hook', matchedSummary: '' }) as PolicyDecision);
    } catch {
      policyDecision = null;
    }
    if (policyDecision && policyDecision.decision === 'deny') {
      return { block: true, reason: `subagent_policy_denied(${policyDecision.reasonCode})`, reasonCode: policyDecision.reasonCode };
    }

    map.set(spawnKey, now + (this.opts.subagentReservationTtlMs ?? 600_000));
    return { block: false, reason: 'subagent_spawn_allowed' };
  }

  async close(): Promise<void> {
    if (this.closePromise) return this.closePromise;
    this.closePromise = (async () => {
      for (const s of this.sockets) s.destroy();
      this.sockets.clear();
      const server = this.server;
      this.server = null;
      if (server) {
        await new Promise<void>((resolve) => {
          if (!server.listening) {
            resolve();
            return;
          }
          server.close(() => resolve());
        });
      }
      if (this.ownedSocketFile) {
        try {
          if (fs.existsSync(this.socketPath)) fs.rmSync(this.socketPath, { force: true });
        } catch {
          // ignore unlink errors on close
        }
        this.ownedSocketFile = false;
      }
    })();
    return this.closePromise;
  }

  stop(): Promise<void> {
    return this.close();
  }
}

export function createPolicyHookServer(options: PolicyHookServerOptions): PolicyHookServer {
  return new PolicyHookServer(options);
}
