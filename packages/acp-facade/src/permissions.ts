import { randomUUID } from 'node:crypto';

export interface PermissionOptionLike {
  optionId: string;
  kind?: string;
  name?: string;
  label?: string;
}

export interface PolicyDecisionLike {
  decision: 'allow' | 'deny' | 'ask_user';
  reasonCode: string;
  matchedSummary?: string;
  riskClass?: 'low' | 'medium' | 'high';
}

export interface PolicyEvaluatorInput {
  toolKind: string;
  toolName?: string;
  command?: string;
  cwd?: string;
  worktreeRoot?: string;
  input?: Record<string, unknown>;
  paths?: string[];
  autonomyProfile?: 'A0' | 'A1' | 'A2' | 'A3' | 'A4';
  metadata?: Record<string, unknown>;
}

export interface PermissionRequestInput {
  requestId?: string;
  threadId: string;
  sessionId?: string;
  bindingId?: string;
  title?: string;
  summary?: string;
  toolCall?: unknown;
  toolKind?: string;
  command?: string;
  cwd?: string;
  input?: Record<string, unknown>;
  options?: PermissionOptionLike[];
  riskClass?: 'low' | 'medium' | 'high';
  gateKey?: string | undefined;
  raw?: unknown;
}

export type CorePermissionResponse =
  | { outcome: 'selected'; optionId: string }
  | { outcome: 'cancelled' };

export interface BrokerOutcomeLike {
  outcome: string;
  choice?: string | undefined;
  optionId?: string | undefined;
  reason?: string | undefined;
  actorPrincipalId?: string | undefined;
}

export interface BrokerHandleLike {
  gateId: string;
  requestId?: string;
  outcome: Promise<BrokerOutcomeLike>;
  cancel?(reason?: string): Promise<void>;
  isSettled?(): boolean;
}

export interface ApprovalBrokerPortLike {
  openApproval(spec: Record<string, unknown> & { title: string }): Promise<BrokerHandleLike>;
  cancelPendingForThread?(threadId: string, reason?: string): Promise<unknown>;
  cancelApproval?(gateId: string, reason?: string): Promise<void>;
  completeApproval?(input: { gateId: string; choice: string; actorPrincipalId?: string; sourceEndpoint?: string; note?: string }): Promise<unknown>;
}

export interface PermissionNotice {
  type: 'auto_allow' | 'auto_deny' | 'ask_controller' | 'inbox_pending' | 'resolved' | 'withdrawn';
  requestId: string;
  threadId: string;
  optionId?: string | undefined;
  reason?: string | undefined;
  message: string;
}

export interface FacadePermissionRouterOptions {
  policyEvaluator?: (input: PolicyEvaluatorInput) => PolicyDecisionLike | Promise<PolicyDecisionLike>;
  policyEngine?: { evaluate(input: PolicyEvaluatorInput): PolicyDecisionLike | Promise<PolicyDecisionLike> };
  approvalBroker?: ApprovalBrokerPortLike;
  getOnlineController?: (threadId: string, request: PermissionRequestInput) => { connId: string; principalId?: string } | undefined;
  sendControllerRequest?: (connId: string, method: string, params: unknown, opts?: { signal?: AbortSignal }) => Promise<unknown>;
  sendControllerNotification?: (connId: string, method: string, params: unknown) => void;
  onNotice?: (notice: PermissionNotice) => void;
  onOutboundSettled?: (record: { requestId: string; threadId: string; response: CorePermissionResponse; reason: string }) => void;
  autoAllowWithoutBroker?: boolean;
}

interface PendingPermissionEntry {
  requestId: string;
  threadId: string;
  sessionId: string;
  gateId: string | null;
  settled: boolean;
  settledReason?: string;
  responseCount: number;
  controllerAbort: AbortController;
  withdrawSent: boolean;
  resolve: (r: CorePermissionResponse) => void;
  promise: Promise<CorePermissionResponse>;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

export function pickAllowOnceOptionId(options: readonly PermissionOptionLike[] | undefined): string | null {
  if (!options || options.length === 0) return null;
  const exact = options.find((o) => o.kind === 'allow_once' && o.optionId && o.optionId !== 'allow_always');
  if (exact) return exact.optionId;
  const fallback = options.find((o) => !o.kind && /^allow_once$/i.test(o.optionId));
  return fallback ? fallback.optionId : null;
}

export function pickRejectOnceOptionId(options: readonly PermissionOptionLike[] | undefined): string | null {
  if (!options || options.length === 0) return null;
  const exact = options.find((o) => o.kind === 'reject_once' && o.optionId);
  return exact ? exact.optionId : null;
}

export function resolveChoiceToOptionId(choice: string, options: readonly PermissionOptionLike[] | undefined): string {
  if (!options || options.length === 0) return choice;
  if (options.some((o) => o.optionId === choice)) return choice;
  const byKind = options.find((o) => o.kind === choice);
  return byKind ? byKind.optionId : choice;
}

export function mapInternalOptionToWire(opt: PermissionOptionLike): { optionId: string; name: string; kind?: string } {
  return {
    optionId: opt.optionId,
    name: opt.name ?? opt.label ?? opt.optionId,
    ...(opt.kind !== undefined ? { kind: opt.kind } : {}),
  };
}

export function unwrapPermissionResponse(raw: unknown): { cancelled: boolean; optionId?: string } {
  if (!isRecord(raw)) return { cancelled: true };
  const out = isRecord(raw.outcome) ? raw.outcome : raw;
  if (out.outcome === 'cancelled') return { cancelled: true };
  if (out.outcome === 'selected' && typeof out.optionId === 'string' && out.optionId.length > 0) {
    return { cancelled: false, optionId: out.optionId };
  }
  return { cancelled: true };
}

export class FacadePermissionRouter {
  private readonly opts: FacadePermissionRouterOptions;
  private readonly pending = new Map<string, PendingPermissionEntry>();
  private readonly completed = new Map<string, { response: CorePermissionResponse; reason: string; responseCount: number }>();

  constructor(options: FacadePermissionRouterOptions) {
    this.opts = options;
  }

  get pendingCount(): number {
    return this.pending.size;
  }

  listPending(): Array<{ requestId: string; threadId: string; gateId: string | null }> {
    return [...this.pending.values()].map((p) => ({ requestId: p.requestId, threadId: p.threadId, gateId: p.gateId }));
  }

  getRequestStats(requestId: string): { responseCount: number; reason: string } | undefined {
    const c = this.completed.get(requestId);
    return c ? { responseCount: c.responseCount, reason: c.reason } : undefined;
  }

  private notice(n: PermissionNotice): void {
    if (this.opts.onNotice) {
      try { this.opts.onNotice(n); } catch { /* isolate callback */ }
    }
  }

  private settleEntry(entry: PendingPermissionEntry, response: CorePermissionResponse, reason: string): boolean {
    if (entry.settled) return false;
    entry.settled = true;
    entry.settledReason = reason;
    entry.responseCount += 1;
    if (!entry.controllerAbort.signal.aborted) entry.controllerAbort.abort(new Error(reason));
    this.pending.delete(entry.requestId);
    this.completed.set(entry.requestId, { response, reason, responseCount: entry.responseCount });
    entry.resolve(response);
    if (this.opts.onOutboundSettled) {
      try {
        this.opts.onOutboundSettled({ requestId: entry.requestId, threadId: entry.threadId, response, reason });
      } catch {
        // ignore callback error
      }
    }
    return true;
  }

  private sendWithdrawalIfNeeded(entry: PendingPermissionEntry, reason: string): void {
    if (entry.withdrawSent) return;
    entry.withdrawSent = true;
    const ctl = this.opts.getOnlineController?.(entry.threadId, { threadId: entry.threadId, requestId: entry.requestId }) ?? undefined;
    if (ctl && this.opts.sendControllerNotification) {
      try {
        this.opts.sendControllerNotification(ctl.connId, '$/cancel_request', { sessionId: entry.sessionId, reason });
      } catch {
        // transport closed
      }
    }
  }

  async handlePermissionRequest(input: PermissionRequestInput): Promise<CorePermissionResponse> {
    const requestId = input.requestId ?? `perm_${randomUUID().slice(0, 12)}`;
    const existingCompleted = this.completed.get(requestId);
    if (existingCompleted) return existingCompleted.response;
    const existingPending = this.pending.get(requestId);
    if (existingPending) return existingPending.promise;

    const sessionId = input.sessionId ?? input.threadId;
    let resolveFn!: (r: CorePermissionResponse) => void;
    const promise = new Promise<CorePermissionResponse>((resolve) => {
      resolveFn = resolve;
    });
    const entry: PendingPermissionEntry = {
      requestId,
      threadId: input.threadId,
      sessionId,
      gateId: null,
      settled: false,
      responseCount: 0,
      controllerAbort: new AbortController(),
      withdrawSent: false,
      resolve: resolveFn,
      promise,
    };
    this.pending.set(requestId, entry);

    const toolKind = input.toolKind ?? inferToolKind(input);
    const policyInput: PolicyEvaluatorInput = {
      toolKind,
      ...(input.toolCall !== undefined ? { toolName: input.title ?? toolKind } : {}),
      ...(input.command !== undefined ? { command: input.command } : {}),
      ...(input.cwd !== undefined ? { cwd: input.cwd } : {}),
      ...(input.input !== undefined ? { input: input.input } : {}),
      metadata: { permissionRequestId: requestId },
    };

    let decision: PolicyDecisionLike;
    try {
      if (this.opts.policyEvaluator) {
        decision = await this.opts.policyEvaluator(policyInput);
      } else if (this.opts.policyEngine) {
        decision = await this.opts.policyEngine.evaluate(policyInput);
      } else {
        decision = { decision: 'ask_user', reasonCode: 'no_policy_engine_configured', matchedSummary: 'fail-closed default ask_user' };
      }
    } catch {
      decision = { decision: 'ask_user', reasonCode: 'policy_evaluation_error', matchedSummary: 'policy engine failed; ask user' };
    }

    if (entry.settled) return promise;

    if (decision.decision === 'allow') {
      const allowOnceId = pickAllowOnceOptionId(input.options);
      if (allowOnceId !== null) {
        const response: CorePermissionResponse = { outcome: 'selected', optionId: allowOnceId };
        this.notice({ type: 'auto_allow', requestId, threadId: input.threadId, optionId: allowOnceId, message: `Auto-allowed once (${decision.reasonCode}) without dialog` });
        this.settleEntry(entry, response, 'policy_auto_allow_once');
        return promise;
      }
      // Only allow_always offered: never auto-pick permanent option; fall through to ask_user
    }

    if (decision.decision === 'deny') {
      const rejectOnce = pickRejectOnceOptionId(input.options);
      const response: CorePermissionResponse = rejectOnce ? { outcome: 'selected', optionId: rejectOnce } : { outcome: 'cancelled' };
      this.notice({ type: 'auto_deny', requestId, threadId: input.threadId, reason: decision.reasonCode, message: `Denied by policy (${decision.reasonCode})` });
      this.settleEntry(entry, response, `policy_deny_${decision.reasonCode}`);
      return promise;
    }

    // ask_user branch
    const broker = this.opts.approvalBroker;
    let brokerHandle: BrokerHandleLike | null = null;
    if (broker) {
      const choices = (input.options ?? []).map((o) => ({ id: o.optionId, label: o.label ?? o.name ?? o.optionId, kind: o.kind }));
      brokerHandle = await broker.openApproval({
        title: input.title ?? input.summary ?? `Permission: ${toolKind}`,
        summary: input.summary ?? input.title ?? `Tool call ${toolKind} requires approval (${decision.reasonCode})`,
        kind: 'permission',
        threadId: input.threadId,
        ...(input.bindingId !== undefined ? { bindingId: input.bindingId } : {}),
        ...(input.gateKey !== undefined ? { gateKey: input.gateKey } : {}),
        requestId,
        choices: choices.length > 0 ? choices : [{ id: 'allow_once', kind: 'allow_once' }, { id: 'reject_once', kind: 'reject_once' }],
        recommended: pickAllowOnceOptionId(input.options) ?? 'allow_once',
        riskClass: input.riskClass ?? decision.riskClass ?? 'medium',
        meta: { permissionRequestId: requestId, toolKind, command: input.command },
      });
      entry.gateId = brokerHandle.gateId;
    }

    const controller = this.opts.getOnlineController?.(input.threadId, input);
    if (controller && this.opts.sendControllerRequest) {
      this.notice({ type: 'ask_controller', requestId, threadId: input.threadId, message: `Routed permission request to online controller ${controller.connId}` });
      const acpOptions = (input.options && input.options.length > 0
        ? input.options.map(mapInternalOptionToWire)
        : [
            { optionId: 'allow_once', name: 'Allow once', kind: 'allow_once' },
            { optionId: 'reject_once', name: 'Reject once', kind: 'reject_once' },
          ]);

      const reqParams: Record<string, unknown> = {
        sessionId,
        options: acpOptions,
        toolCall: buildAcpToolCallForPermission(input, toolKind),
      };

      this.opts
        .sendControllerRequest(controller.connId, 'session/request_permission', reqParams, { signal: entry.controllerAbort.signal })
        .then((rawRes) => {
          if (entry.settled) return;
          const parsed = unwrapPermissionResponse(rawRes);
          if (parsed.cancelled || !parsed.optionId) {
            this.settleEntry(entry, { outcome: 'cancelled' }, 'controller_rejected_or_cancelled');
            void brokerHandle?.cancel?.('controller_cancelled').catch(() => undefined);
          } else {
            const chosen = parsed.optionId;
            this.settleEntry(entry, { outcome: 'selected', optionId: chosen }, 'controller_selected');
            if (broker && broker.completeApproval && brokerHandle) {
              void Promise.resolve(
                broker.completeApproval({
                  gateId: brokerHandle.gateId,
                  choice: chosen,
                  ...(controller.principalId !== undefined ? { actorPrincipalId: controller.principalId } : {}),
                  sourceEndpoint: 'tern-facade-controller',
                })
              ).catch(() => undefined);
            }
          }
        })
        .catch((err: unknown) => {
          if (entry.settled) return;
          // Controller disconnected or aborted: if broker gate still open, fall back to inbox instead of cancelling immediately
          // unless error is our own abort from settlement
          if (entry.controllerAbort.signal.aborted || entry.settled) return;
          const msg = err instanceof Error ? err.message : String(err);
          if (/aborted|AbortError/i.test(msg)) return;
          // Controller transport failed -> leave broker gate pending in inbox (already waiting on brokerHandle.outcome)
        });
    } else {
      this.notice({ type: 'inbox_pending', requestId, threadId: input.threadId, message: 'No online controller; gate kept open in Approval Inbox / Web' });
    }

    if (brokerHandle) {
      void brokerHandle.outcome.then((bo) => {
        if (entry.settled) return;
        if ((bo.outcome === 'allow_once' || bo.outcome === 'reject' || bo.outcome === 'selected') && typeof bo.choice === 'string' && bo.choice.length > 0) {
          const choiceId = resolveChoiceToOptionId(bo.choice, input.options);
          if (!entry.settled) {
            this.settleEntry(entry, { outcome: 'selected', optionId: choiceId }, 'broker_gate_resolved');
            this.sendWithdrawalIfNeeded(entry, 'resolved_elsewhere');
          }
        } else {
          this.settleEntry(entry, { outcome: 'cancelled' }, bo.reason ?? bo.outcome ?? 'broker_cancelled');
          this.sendWithdrawalIfNeeded(entry, 'cancelled');
        }
      }).catch(() => {
        if (!entry.settled) {
          this.settleEntry(entry, { outcome: 'cancelled' }, 'broker_error');
        }
      });
      return promise;
    }

    // No broker configured: cannot hold durable ask_user gate -> cancel safely once (unless controller already handled)
    if (!entry.settled && !controller) {
      this.settleEntry(entry, { outcome: 'cancelled' }, 'ask_user_without_broker_or_controller');
    }
    return promise;
  }

  requestPermission(input: PermissionRequestInput): Promise<CorePermissionResponse> {
    return this.handlePermissionRequest(input);
  }

  async cancelForThread(threadId: string, reason = 'session_cancelled'): Promise<number> {
    let count = 0;
    for (const entry of this.pending.values()) {
      if (entry.threadId !== threadId) continue;
      if (this.settleEntry(entry, { outcome: 'cancelled' }, reason)) {
        count += 1;
        this.sendWithdrawalIfNeeded(entry, reason);
        if (this.opts.approvalBroker?.cancelApproval && entry.gateId) {
          void this.opts.approvalBroker.cancelApproval(entry.gateId, reason).catch(() => undefined);
        }
      }
    }
    if (this.opts.approvalBroker?.cancelPendingForThread) {
      try {
        await this.opts.approvalBroker.cancelPendingForThread(threadId, reason);
      } catch {
        // broker cancellation best-effort alongside local once-only settlement
      }
    }
    return count;
  }

  cancelByThread(threadId: string, reason?: string): Promise<number> {
    return this.cancelForThread(threadId, reason);
  }

  cancelThreadPending(threadId: string, reason?: string): Promise<number> {
    return this.cancelForThread(threadId, reason);
  }

  dispose(): void {
    for (const entry of this.pending.values()) {
      this.settleEntry(entry, { outcome: 'cancelled' }, 'router_disposed');
    }
  }
}

function inferToolKind(input: PermissionRequestInput): string {
  const tc = isRecord(input.toolCall) ? input.toolCall : {};
  return typeof tc.kind === 'string' ? tc.kind : typeof tc.title === 'string' ? 'tool' : 'tool';
}

function buildAcpToolCallForPermission(input: PermissionRequestInput, toolKind: string): Record<string, unknown> {
  const rawTc = isRecord(input.toolCall) ? input.toolCall : {};
  const title = input.title ?? (typeof rawTc.title === 'string' ? rawTc.title : undefined) ?? `Tool: ${toolKind}`;
  const kindMap: Record<string, string> = {
    bash: 'execute', execute: 'execute', shell: 'execute', read: 'read', edit: 'edit', write: 'edit',
    delete: 'delete', search: 'search', grep: 'search', fetch: 'fetch', think: 'think',
  };
  const kind = kindMap[String(rawTc.kind ?? toolKind).toLowerCase()] ?? 'other';
  return {
    toolCallId: typeof rawTc.toolCallId === 'string' ? rawTc.toolCallId : `tc_${input.requestId ?? randomUUID().slice(0, 8)}`,
    title,
    kind,
    status: typeof rawTc.status === 'string' ? rawTc.status : 'pending',
    ...(rawTc.rawInput !== undefined ? { rawInput: rawTc.rawInput } : input.input !== undefined ? { rawInput: input.input } : {}),
  };
}

export function toJsonRpcCancelledResponse(): CorePermissionResponse {
  return { outcome: 'cancelled' };
}

