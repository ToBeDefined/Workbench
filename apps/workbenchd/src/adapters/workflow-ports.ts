import fs from 'node:fs';
import path from 'node:path';
import type { DomainEvent } from '@wb/contracts/events';
import type { SessionService } from '@wb/orchestration/session-service';
import type { GatesService } from '@wb/orchestration/gates-service';
import type { JobRunner, JobHandle } from '@wb/jobs/runner';
import type { PolicyEngine } from '@wb/policy/engine';
import type {
  AgentInspectResult,
  AgentStepRunnerPort,
  AgentStepStartRequest,
  AgentStepStartResult,
  GatePort,
  JobInspectResult,
  JobStepRunnerPort,
  JobStepStartRequest,
  JobStepStartResult,
  OpenGateRequest,
  WorkspaceStepPort,
} from '@wb/workflow/ports';
import { DomainErrorException } from '../router-loader.js';

export class WriterBarrier {
  private readonly entries = new Map<string, { count: number; reason: string }>();

  block(keys: readonly string[], reason = 'verification_gate_running'): () => void {
    const unique = Array.from(new Set(keys.filter((k) => typeof k === 'string' && k.length > 0)));
    for (const k of unique) {
      const cur = this.entries.get(k);
      this.entries.set(k, { count: (cur?.count ?? 0) + 1, reason });
    }
    let released = false;
    return () => {
      if (released) return;
      released = true;
      for (const k of unique) {
        const cur = this.entries.get(k);
        if (!cur) continue;
        if (cur.count <= 1) this.entries.delete(k);
        else this.entries.set(k, { count: cur.count - 1, reason: cur.reason });
      }
    };
  }

  isBlocked(keys: readonly string[]): boolean {
    return keys.some((k) => this.entries.has(k));
  }

  assertAllowed(keys: readonly string[]): void {
    if (this.isBlocked(keys)) {
      throw new DomainErrorException('WORKTREE_BUSY', 'writer prompt is paused by verification writer barrier until the active gate finishes', {
        reasonCode: 'writer_gate_barrier_active',
        retryable: true,
      });
    }
  }

  snapshot(): Array<{ key: string; count: number; reason: string }> {
    return Array.from(this.entries.entries()).map(([key, v]) => ({ key, count: v.count, reason: v.reason }));
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    t.unref?.();
  });
}

function safeDir(candidate: unknown, fallback: string): string {
  if (typeof candidate === 'string' && candidate.length > 0) {
    const abs = path.resolve(candidate);
    try {
      if (fs.existsSync(abs) && fs.statSync(abs).isDirectory()) return abs;
    } catch { /* fall through */ }
  }
  return fallback;
}

function extractAssistantText(payload: Record<string, unknown>): string {
  const msg = payload.message && typeof payload.message === 'object' ? (payload.message as Record<string, unknown>) : undefined;
  const blocks = Array.isArray(payload.blocks) ? payload.blocks : Array.isArray(msg?.blocks) ? (msg!.blocks as unknown[]) : [];
  const parts: string[] = [];
  for (const b of blocks) {
    if (b && typeof b === 'object') {
      const o = b as Record<string, unknown>;
      if (typeof o.text === 'string') parts.push(o.text);
    }
  }
  if (parts.length === 0 && typeof payload.text === 'string') parts.push(payload.text);
  return parts.join('');
}

export interface AgentAttemptBridgeEntry {
  executionId: string;
  attemptId: string;
  runId: string;
  nodeId: string;
  threadId: string;
  bindingId: string;
  declaredOutcomes: string[];
}

export interface AgentOutcomeBridgeInput {
  attemptId?: string | undefined;
  executionId?: string | undefined;
  threadId?: string | undefined;
  runId?: string | undefined;
  outcome: string;
  output?: unknown;
}

export interface AgentOutcomeBridgeResult {
  handled: boolean;
  accepted?: boolean | undefined;
  runId?: string | undefined;
  attemptId?: string | undefined;
  reason?: string | undefined;
  allowed?: string[] | undefined;
}

export interface AgentStepAdapterOptions {
  sessionService: SessionService;
  writerBarrier?: WriterBarrier | undefined;
  defaultDriverKind?: string | undefined;
  defaultCwd?: string | undefined;
  defaultTimeoutMs?: number | undefined;
  includeCapsuleSummary?: boolean | undefined;
  onAttemptStart?: ((entry: AgentAttemptBridgeEntry) => void) | undefined;
  onOutcomeReport?: ((report: { runId: string; attemptId: string; executionId: string; outcome: string; output?: unknown }) => Promise<unknown> | unknown) | undefined;
}

export interface AgentStepAdapter {
  port: AgentStepRunnerPort;
  bridge: {
    handleOutcomeReport(input: AgentOutcomeBridgeInput): Promise<AgentOutcomeBridgeResult>;
    threadIdsForRun(runId: string): string[];
    keysForThread(threadId: string): string[];
    activeCount(): number;
  };
}

export function createAgentStepRunnerPort(opts: AgentStepAdapterOptions): AgentStepAdapter {
  const ss = opts.sessionService;
  const byExecution = new Map<string, AgentExecEntry>();
  const byAttempt = new Map<string, AgentExecEntry>();
  const byThread = new Map<string, AgentExecEntry>();
  const threadsByRun = new Map<string, Set<string>>();
  const defaultCwd = opts.defaultCwd ?? process.cwd();

  interface AgentExecEntry {
    executionId: string;
    attemptId: string;
    runId: string;
    nodeId: string;
    threadId: string;
    bindingId: string;
    declaredOutcomes: string[];
    settled: boolean;
    settledAt?: number | undefined;
    outcome?: string | undefined;
    output?: unknown;
    lastReply?: string | undefined;
    cancelled?: boolean | undefined;
    timeoutMs: number;
  }

  const keysForEntry = (e: { threadId: string; runId?: string | undefined; taskId?: string | undefined }): string[] => {
    const keys = [`thread:${e.threadId}`];
    if (e.runId) keys.push(`run:${e.runId}`);
    if (e.taskId) keys.push(`task:${e.taskId}`);
    return keys;
  };

  const readLastReply = (threadId: string): string | undefined => {
    try {
      const { events } = ss.getThreadEvents({ threadId, limit: 50 });
      for (let i = events.length - 1; i >= 0; i--) {
        const ev: DomainEvent = events[i];
        if (ev.type !== 'message_completed') continue;
        const t = extractAssistantText(ev.payload);
        if (t.trim()) return t;
      }
    } catch { /* best effort */ }
    return undefined;
  };

  const armSettleWaiter = (entry: AgentExecEntry): void => {
    const timeoutMs = Math.max(500, entry.timeoutMs);
    void ss
      .waitForSettled({ threadId: entry.threadId, bindingId: entry.bindingId, timeoutMs })
      .then(() => {
        entry.settled = true;
        entry.settledAt = entry.settledAt ?? Date.now();
        if (!entry.lastReply) entry.lastReply = readLastReply(entry.threadId);
      })
      .catch(() => {
        entry.settled = true;
        entry.settledAt = entry.settledAt ?? Date.now();
      });
  };

  const port: AgentStepRunnerPort = {
    async start(req: AgentStepStartRequest): Promise<AgentStepStartResult> {
      const ctx = req.context ?? {};
      const taskId = req.taskId ?? (typeof ctx.taskId === 'string' ? ctx.taskId : undefined);
      if (opts.writerBarrier) {
        const preKeys = [`run:${req.runId}`, ...(taskId ? [`task:${taskId}`] : [])];
        opts.writerBarrier.assertAllowed(preKeys);
      }
      const cwd = safeDir(ctx.cwd, safeDir(opts.defaultCwd, safeDir(defaultCwd, process.cwd())));
      const driverKind = typeof ctx.driverKind === 'string' && ctx.driverKind ? ctx.driverKind : (opts.defaultDriverKind ?? 'omp-rpc');
      const timeoutMs = typeof req.timeoutMs === 'number' && req.timeoutMs > 0 ? req.timeoutMs : (opts.defaultTimeoutMs ?? 60_000);

      const instructions = [
        `You are executing workflow node '${req.nodeId}' (role=${req.role ?? 'agent'}).`,
        `Attempt ID: ${req.attemptId}`,
        `Declared outcomes: [${req.outcomes.join(', ')}]`,
        `When done, call wb_outcome_report with attemptId="${req.attemptId}", outcome (one of declared), summary. Do not modify files outside scope.`,
      ].join('\n');

      const opened = await ss.openOrAttach({
        ...(taskId !== undefined ? { taskId } : {}),
        cwd,
        driverKind,
        mode: 'managed',
        reuseExisting: false,
        systemPromptAppend: instructions,
      });

      const entry: AgentExecEntry = {
        executionId: req.executionId,
        attemptId: req.attemptId,
        runId: req.runId,
        nodeId: req.nodeId,
        threadId: opened.threadId,
        bindingId: opened.bindingId,
        declaredOutcomes: [...req.outcomes],
        settled: false,
        timeoutMs,
      };
      byExecution.set(entry.executionId, entry);
      byAttempt.set(entry.attemptId, entry);
      byThread.set(entry.threadId, entry);
      let rSet = threadsByRun.get(entry.runId);
      if (!rSet) {
        rSet = new Set();
        threadsByRun.set(entry.runId, rSet);
      }
      rSet.add(entry.threadId);

      opts.onAttemptStart?.({
        executionId: entry.executionId,
        attemptId: entry.attemptId,
        runId: entry.runId,
        nodeId: entry.nodeId,
        threadId: entry.threadId,
        bindingId: entry.bindingId,
        declaredOutcomes: [...entry.declaredOutcomes],
      });

      const baseText = req.brief && req.brief.trim() ? req.brief : req.prompt;
      const sections: string[] = [];
      if (typeof ctx.task === 'string' && ctx.task.trim() && !baseText.includes(ctx.task.trim().slice(0, 60))) {
        sections.push(`Task request: ${ctx.task.slice(0, 4_000)}`);
      }
      sections.push(baseText);
      sections.push(`Attempt ID: ${entry.attemptId}`);
      sections.push(`Declared outcomes: [${entry.declaredOutcomes.join(', ')}]`);
      if (opts.includeCapsuleSummary !== false) {
        try {
          const summary = ss.getContextSummary(entry.threadId, 8_192);
          const json = JSON.stringify(summary);
          if (json && json !== '{}') sections.push(`Context capsule summary (truncated to 2000 chars): ${json.slice(0, 2_000)}`);
        } catch { /* capsule summary optional */ }
      }

      await ss.prompt({
        threadId: entry.threadId,
        bindingId: entry.bindingId,
        text: sections.join('\n\n'),
        localPromptId: `wf_${entry.executionId}`,
      });
      armSettleWaiter(entry);

      return { executionId: entry.executionId, status: 'running', sessionId: entry.threadId };
    },

    async cancel(executionId: string): Promise<unknown> {
      const entry = byExecution.get(executionId);
      if (!entry) return { cancelled: false };
      entry.cancelled = true;
      entry.settled = true;
      entry.settledAt = Date.now();
      try {
        await ss.interrupt({ threadId: entry.threadId, bindingId: entry.bindingId, reason: 'workflow_cancel' });
      } catch { /* already settled */ }
      return { cancelled: true };
    },

    async inspect(executionId: string): Promise<AgentInspectResult | null> {
      const entry = byExecution.get(executionId);
      if (!entry) return null;
      if (entry.outcome !== undefined) {
        return {
          executionId,
          status: 'succeeded',
          outcome: entry.outcome,
          ...(entry.output !== undefined ? { output: entry.output } : {}),
          turnSettled: entry.settled,
          ...(entry.lastReply !== undefined ? { lastReply: entry.lastReply } : {}),
        };
      }
      if (entry.settled) {
        if (!entry.lastReply) entry.lastReply = readLastReply(entry.threadId);
        return {
          executionId,
          status: 'settled',
          turnSettled: true,
          ...(entry.lastReply !== undefined ? { lastReply: entry.lastReply } : {}),
        };
      }
      return { executionId, status: 'running', turnSettled: false };
    },

    async followUp(executionId: string, promptText: string): Promise<unknown> {
      const entry = byExecution.get(executionId);
      if (!entry) throw new DomainErrorException('NOT_FOUND', `unknown agent execution ${executionId}`);
      opts.writerBarrier?.assertAllowed(keysForEntry({ threadId: entry.threadId, runId: entry.runId }));
      entry.settled = false;
      entry.settledAt = undefined;
      entry.lastReply = undefined;
      await ss.prompt({ threadId: entry.threadId, bindingId: entry.bindingId, text: promptText });
      armSettleWaiter(entry);
      return { ok: true };
    },

    async wait(executionId: string): Promise<AgentInspectResult> {
      const entry = byExecution.get(executionId);
      if (!entry) return { executionId, status: 'not_found' };
      const started = Date.now();
      const hardDeadline = started + entry.timeoutMs + 10_000;
      for (;;) {
        if (entry.outcome !== undefined || entry.cancelled) break;
        if (entry.settled) {
          const sinceSettle = Date.now() - (entry.settledAt ?? started);
          if (sinceSettle >= 40) break;
        }
        if (Date.now() > hardDeadline) {
          return { executionId, status: 'timed_out', turnSettled: entry.settled };
        }
        await sleep(20);
      }
      const res = await port.inspect(executionId);
      return res ?? { executionId, status: entry.settled ? 'settled' : 'running' };
    },
  };

  const bridge: AgentStepAdapter['bridge'] = {
    async handleOutcomeReport(input: AgentOutcomeBridgeInput): Promise<AgentOutcomeBridgeResult> {
      let entry: AgentExecEntry | undefined;
      if (input.attemptId) entry = byAttempt.get(input.attemptId);
      if (!entry && input.executionId) entry = byExecution.get(input.executionId);
      if (!entry && input.threadId) entry = byThread.get(input.threadId);
      if (!entry) return { handled: false, reason: 'unknown_attempt' };

      if (entry.declaredOutcomes.length > 0 && !entry.declaredOutcomes.includes(input.outcome)) {
        return { handled: true, accepted: false, reason: 'invalid_outcome', allowed: [...entry.declaredOutcomes], runId: entry.runId, attemptId: entry.attemptId };
      }

      entry.outcome = input.outcome;
      if (input.output !== undefined) entry.output = input.output;
      entry.settled = true;
      entry.settledAt = Date.now();

      if (opts.onOutcomeReport) {
        await opts.onOutcomeReport({
          runId: input.runId ?? entry.runId,
          attemptId: entry.attemptId,
          executionId: entry.executionId,
          outcome: input.outcome,
          ...(input.output !== undefined ? { output: input.output } : {}),
        });
      }
      return { handled: true, accepted: true, runId: entry.runId, attemptId: entry.attemptId };
    },
    threadIdsForRun(runId: string): string[] {
      return Array.from(threadsByRun.get(runId) ?? []);
    },
    keysForThread(threadId: string): string[] {
      const e = byThread.get(threadId);
      return [`thread:${threadId}`, ...(e ? [`run:${e.runId}`] : [])];
    },
    activeCount(): number {
      let n = 0;
      for (const e of byExecution.values()) if (!e.settled) n++;
      return n;
    },
  };

  return { port, bridge };
}

export interface JobStepAdapterOptions {
  jobRunner: JobRunner;
  policyEngine?: PolicyEngine | undefined;
  writerBarrier?: WriterBarrier | undefined;
  autoApproveMediumRiskJobs?: boolean | undefined;
  defaultTimeoutMs?: number | undefined;
  resolveThreadKeysForJob?: ((req: JobStepStartRequest) => string[]) | undefined;
  onJobEvidence?: ((info: { req: JobStepStartRequest; jobId: string; exitCode: number | null; status: string; summary: string; cwd: string }) => Promise<void> | void) | undefined;
}

interface JobEntry {
  executionId: string;
  jobId: string;
  status: string;
  exitCode?: number | null | undefined;
  output?: unknown;
  error?: unknown;
  handle?: JobHandle | undefined;
  done: Promise<void>;
  req: JobStepStartRequest;
}

export function createJobStepRunnerPort(opts: JobStepAdapterOptions): JobStepRunnerPort & { entriesCount(): number } {
  const entries = new Map<string, JobEntry>();

  const resolveArgv = (req: JobStepStartRequest): string[] | undefined => {
    if (Array.isArray(req.argv) && req.argv.length > 0) return req.argv;
    if (req.spec && Array.isArray(req.spec.argv) && req.spec.argv.length > 0) return req.spec.argv;
    const ctxCommands = req.context?.commands;
    if (req.commandRef && ctxCommands && typeof ctxCommands === 'object') {
      const found = (ctxCommands as Record<string, unknown>)[req.commandRef];
      if (Array.isArray(found) && found.every((x) => typeof x === 'string' && x.length > 0) && found.length > 0) {
        return found as string[];
      }
    }
    return undefined;
  };

  const recordImmediate = (req: JobStepStartRequest, patch: { status: string; exitCode?: number | null; output?: unknown; error?: unknown }): JobStepStartResult => {
    const entry: JobEntry = {
      executionId: req.executionId,
      jobId: `job_${req.executionId}`,
      status: patch.status,
      exitCode: patch.exitCode ?? null,
      ...(patch.output !== undefined ? { output: patch.output } : {}),
      ...(patch.error !== undefined ? { error: patch.error } : {}),
      req,
      done: Promise.resolve(),
    };
    entries.set(entry.executionId, entry);
    const out: JobStepStartResult = { executionId: entry.executionId, jobId: entry.jobId, status: entry.status };
    if (patch.exitCode !== undefined && patch.exitCode !== null) out.exitCode = patch.exitCode;
    if (patch.output !== undefined) out.output = patch.output;
    if (patch.error !== undefined) out.error = patch.error;
    return out;
  };

  const port = {
    async start(req: JobStepStartRequest): Promise<JobStepStartResult> {
      if (req.jobKind === 'workflow_halt' || req.commandRef === 'workflow:fail') {
        return recordImmediate(req, { status: 'failed', exitCode: 1, output: { halted: true, reason: req.context?.haltReason ?? 'workflow_halt' } });
      }

      const cwd = safeDir(req.cwd, safeDir(req.context?.cwd, process.cwd()));
      const argv = resolveArgv(req);
      if (!argv || argv.length === 0) {
        return recordImmediate(req, { status: 'failed', exitCode: 127, output: { error: 'command_not_configured', commandRef: req.commandRef ?? null, jobKind: req.jobKind ?? null } });
      }

      if (opts.policyEngine) {
        let decision: { decision: string; reasonCode?: string };
        try {
          decision = opts.policyEngine.evaluate({
            toolKind: 'shell',
            toolName: req.jobKind ?? 'verify',
            command: argv.join(' '),
            argv,
            cwd,
            autonomyProfile: 'A2',
            role: 'verifier',
            ...(req.taskId !== undefined ? { taskId: req.taskId } : {}),
          });
        } catch (err) {
          return recordImmediate(req, { status: 'failed', exitCode: 126, output: { error: 'policy_evaluate_failed', detail: String((err as Error)?.message ?? err) } });
        }
        if (decision.decision === 'deny') {
          return recordImmediate(req, { status: 'failed', exitCode: 126, output: { error: 'policy_denied', reasonCode: decision.reasonCode ?? null } });
        }
        if (decision.decision === 'ask_user' && opts.autoApproveMediumRiskJobs === false) {
          return recordImmediate(req, { status: 'failed', exitCode: 126, output: { error: 'policy_approval_required', reasonCode: decision.reasonCode ?? null } });
        }
      }

      const isVerifyGate =
        req.jobKind === 'verify' ||
        req.jobKind === 'static_gate' ||
        req.jobKind === 'full_regression' ||
        Boolean(req.commandRef && (req.commandRef.startsWith('verify:') || req.commandRef.startsWith('static:')));
      const taskId = req.taskId ?? (typeof req.context?.taskId === 'string' ? (req.context.taskId as string) : undefined);
      const barrierKeys: string[] = [`run:${req.runId}`, ...(taskId ? [`task:${taskId}`] : []), ...(opts.resolveThreadKeysForJob ? opts.resolveThreadKeysForJob(req) : [])];
      const releaseBarrier = isVerifyGate && opts.writerBarrier ? opts.writerBarrier.block(barrierKeys, 'verification_job_running') : undefined;

      const timeoutMs = req.spec?.timeoutMs ?? opts.defaultTimeoutMs ?? 120_000;
      const jobId = req.spec?.id ?? `job_${req.executionId}`;
      let handle: JobHandle;
      try {
        handle = opts.jobRunner.start({
          id: jobId,
          kind: req.jobKind ?? 'verify',
          argv,
          cwd,
          timeoutMs,
          ...(req.taskId !== undefined ? { ownerTaskId: req.taskId } : {}),
        });
      } catch (err) {
        releaseBarrier?.();
        return recordImmediate(req, { status: 'spawn_error', exitCode: -1, error: String((err as Error)?.message ?? err) });
      }

      let resolveDone!: () => void;
      const done = new Promise<void>((r) => { resolveDone = r; });
      const entry: JobEntry = {
        executionId: req.executionId,
        jobId: handle.id,
        status: 'running',
        handle,
        done,
        req,
      };
      entries.set(entry.executionId, entry);

      void handle.done
        .then(async (res) => {
          entry.status = res.status;
          entry.exitCode = res.exitCode;
          entry.output = { summary: res.headTailSummary, exitCode: res.exitCode, durationMs: res.durationMs };
          if (res.error !== undefined) entry.error = res.error;
          if (opts.onJobEvidence) {
            try {
              await opts.onJobEvidence({
                req,
                jobId: handle.id,
                exitCode: res.exitCode,
                status: res.status,
                summary: res.headTailSummary,
                cwd: res.cwd,
              });
            } catch { /* evidence hook best effort */ }
          }
        })
        .catch((err) => {
          entry.status = 'failed';
          entry.exitCode = -1;
          entry.error = String((err as Error)?.message ?? err);
        })
        .finally(() => {
          releaseBarrier?.();
          resolveDone();
        });

      return { executionId: req.executionId, jobId: handle.id, status: 'running' };
    },

    async cancel(executionId: string): Promise<unknown> {
      const entry = entries.get(executionId);
      if (!entry?.handle) return { cancelled: false };
      await entry.handle.cancel('workflow_cancel');
      return { cancelled: true };
    },

    async inspect(executionId: string): Promise<JobInspectResult | null> {
      const entry = entries.get(executionId);
      if (!entry) return null;
      const out: JobInspectResult = { executionId, jobId: entry.jobId, status: entry.status };
      if (entry.exitCode !== undefined) out.exitCode = entry.exitCode;
      if (entry.output !== undefined) out.output = entry.output;
      if (entry.error !== undefined) out.error = entry.error;
      return out;
    },

    async wait(executionId: string): Promise<JobInspectResult> {
      const entry = entries.get(executionId);
      if (!entry) return { executionId, status: 'not_found' };
      await entry.done;
      const res = await port.inspect(executionId);
      return res ?? { executionId, status: entry.status, exitCode: entry.exitCode ?? null };
    },

    entriesCount(): number {
      return entries.size;
    },
  };

  return port;
}

export interface WorkspaceStepAdapterOptions {
  defaultCwd?: string | undefined;
  onProvision?: ((req: JobStepStartRequest) => Promise<Record<string, unknown>> | Record<string, unknown>) | undefined;
}

export function createWorkspaceStepPort(opts: WorkspaceStepAdapterOptions = {}): WorkspaceStepPort {
  const results = new Map<string, { status: string; exitCode: number; output: Record<string, unknown> }>();

  return {
    async start(req: JobStepStartRequest): Promise<JobStepStartResult> {
      const cwd = safeDir(req.cwd, safeDir(req.context?.workspaceRoot, safeDir(req.context?.cwd, opts.defaultCwd ?? process.cwd())));
      if (opts.onProvision) {
        const extra = await opts.onProvision(req);
        const entry = { status: 'succeeded', exitCode: 0, output: { workspaceRoot: cwd, ...extra } };
        results.set(req.executionId, entry);
        return { executionId: req.executionId, jobId: `ws_${req.executionId}`, status: 'succeeded', exitCode: 0, output: entry.output };
      }
      const isDelivery = req.jobKind === 'delivery_prep' || Boolean(req.commandRef && req.commandRef.startsWith('delivery:'));
      const exists = fs.existsSync(cwd);
      const output: Record<string, unknown> = isDelivery
        ? { workspaceRoot: cwd, deliveryPrepared: exists, localOnly: true, pushed: false, nodeId: req.nodeId }
        : { workspaceRoot: cwd, provisioned: exists, nodeId: req.nodeId, treeHash: req.context?.treeHash ?? null };
      const entry = { status: exists ? 'succeeded' : 'failed', exitCode: exists ? 0 : 1, output };
      results.set(req.executionId, entry);
      return { executionId: req.executionId, jobId: `ws_${req.executionId}`, status: entry.status, exitCode: entry.exitCode, output };
    },
    async cancel(executionId: string): Promise<unknown> {
      return { cancelled: results.has(executionId) };
    },
    async inspect(executionId: string): Promise<JobInspectResult | null> {
      const r = results.get(executionId);
      return r ? { executionId, jobId: `ws_${executionId}`, ...r } : null;
    },
    async wait(executionId: string): Promise<JobInspectResult> {
      const r = results.get(executionId);
      return r ? { executionId, jobId: `ws_${executionId}`, ...r } : { executionId, status: 'not_found' };
    },
  };
}

function normalizeRiskClass(riskClass?: string | undefined): 'low' | 'medium' | 'high' | undefined {
  if (riskClass === 'low' || riskClass === 'medium' || riskClass === 'high') return riskClass;
  return undefined;
}

export interface WorkflowGatePortBridge extends GatePort {
  handleGateEvent(ev: { gateId: string; status?: string; gate?: { id?: string; status?: string; resolution?: { choice?: string | null } | null } }): { internalGateId: string; choice: string } | null;
}

export function createWorkflowGatePort(gatesService: GatesService): WorkflowGatePortBridge {
  const internalByExternal = new Map<string, string>();
  const externalByInternal = new Map<string, string>();

  return {
    async openGate(req: OpenGateRequest) {
      const rec = await gatesService.openGate({
        taskId: null,
        runId: req.runId,
        workUnitKey: `wf:${req.runId}`,
        gateKey: `${req.gateId}:${req.nodeId}:${req.attemptId}`.slice(0, 180),
        kind: 'workflow_gate',
        title: req.title ?? req.gateId,
        choices: req.choices.length > 0 ? req.choices : ['abort'],
        ...(req.recommended !== undefined ? { recommended: req.recommended } : {}),
        ...(normalizeRiskClass(req.riskClass) !== undefined ? { riskClass: normalizeRiskClass(req.riskClass) } : {}),
        ...(req.timeoutMs !== undefined ? { timeoutMs: req.timeoutMs } : {}),
        ...(req.expiresAt !== undefined ? { expiresAt: req.expiresAt } : {}),
        source: 'workflow',
        meta: { workflowGate: true, internalGateId: req.gateId, nodeId: req.nodeId, attemptId: req.attemptId },
      });
      internalByExternal.set(rec.id, req.gateId);
      externalByInternal.set(req.gateId, rec.id);
      return {
        gateId: req.gateId,
        status: rec.status,
        ...(rec.resolution?.choice !== undefined && rec.resolution.choice !== null ? { choice: rec.resolution.choice } : {}),
        ...(rec.resolution ? { resolution: rec.resolution } : {}),
      };
    },

    async inspect(gateId: string) {
      const extId = externalByInternal.get(gateId) ?? gateId;
      const g = await gatesService.getGate(extId);
      if (!g) return null;
      return {
        gateId,
        status: g.status,
        choice: g.resolution?.choice ?? undefined,
        resolution: g.resolution ?? undefined,
      };
    },

    async cancel(gateId: string, reason?: string) {
      const extId = externalByInternal.get(gateId) ?? gateId;
      return gatesService.cancelGate(extId, reason ?? 'workflow_cancel', 'workflow');
    },

    handleGateEvent(ev) {
      const internalGateId = internalByExternal.get(ev.gateId);
      if (!internalGateId) return null;
      const status = ev.gate?.status ?? ev.status;
      if (status !== 'resolved') return null;
      const choice = ev.gate?.resolution?.choice;
      if (typeof choice !== 'string' || choice.length === 0) return null;
      return { internalGateId, choice };
    },
  };
}
