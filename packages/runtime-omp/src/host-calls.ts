import { PermissionOrUserResponseSchema, type DriverContext, type PermissionOrUserResponse, type PermissionRequestInfo } from '@wb/contracts/agent';
import { PolicyRequestSchema, type PolicyDecision, type PolicyRequest } from '@wb/contracts/policy';
import { redactSecrets, redactStringPatterns } from '@wb/policy/redact';
import type { RuntimeEventType } from '@wb/contracts/runtime-event';
import {
  normalizeUriContentType,
  type HostToolBridge,
  type HostToolResultPayload,
} from './host-port.js';

type EventDraft = { type: RuntimeEventType } & Record<string, unknown>;

const REPLY_REQUIRED_METHODS = new Set(['select', 'confirm', 'input', 'editor', 'ask', 'form']);
const ONEWAY_METHODS = new Set(['cancel', 'notify', 'setStatus', 'setWidget', 'setTitle', 'set_editor_text', 'open_url']);

function isObj(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function safeErrorText(err: unknown): string {
  const raw = err instanceof Error ? err.message : String(err);
  return redactStringPatterns(raw).slice(0, 2000);
}

function isApprovalRequest(req: Record<string, unknown>): boolean {
  return req.method === 'select' && (req.approval === true || (typeof req.title === 'string' && req.title.startsWith('Allow tool:')));
}

export function extractFormFieldNames(html: string): string[] {
  const names = new Set<string>();
  const re = /<(?:input|select|textarea|booldeck)\b[^>]*?\bname\s*=\s*(?:"([^"]+)"|'([^']+)')/gi;
  let m: RegExpExecArray | null;
  while ((m = re.exec(html)) !== null) {
    const name = m[1] || m[2];
    if (name) names.add(name);
  }
  if (names.size === 0) {
    const fallback = /\bname\s*=\s*(?:"([^"]+)"|'([^']+)')/g;
    while ((m = fallback.exec(html)) !== null) {
      const name = m[1] || m[2];
      if (name) names.add(name);
    }
  }
  return [...names];
}

function toStringArray(v: unknown): string[] {
  if (Array.isArray(v)) return v.filter((x): x is string => typeof x === 'string');
  if (typeof v === 'string') return [v];
  return [];
}

function normalizeAskAnswers(req: Record<string, unknown>, response: PermissionOrUserResponse): Record<string, unknown> | null {
  const id = String(req.id);
  const questions = Array.isArray(req.questions) ? req.questions.filter(isObj) : [];
  if (questions.length === 0) return null;

  const makeAnswer = (q: Record<string, unknown>, rawSelected: unknown, rawCustom?: unknown) => {
    const qid = String(q.id);
    const optionLabels = Array.isArray(q.options)
      ? q.options.map((o) => (isObj(o) && typeof o.label === 'string' ? o.label : String(o))).filter(Boolean)
      : [];
    const multi = q.multi === true;
    const seen = new Set<string>();
    let selected = toStringArray(rawSelected).filter((s) => {
      if (!optionLabels.includes(s) || seen.has(s)) return false;
      seen.add(s);
      return true;
    });
    let custom = typeof rawCustom === 'string' && rawCustom.trim().length > 0 ? rawCustom.trim() : undefined;
    if (!multi) {
      selected = selected.slice(0, 1);
      if (selected.length > 0 && custom) custom = undefined;
    }
    return {
      id: qid,
      selectedOptions: selected,
      ...(custom !== undefined ? { customInput: custom } : {}),
    };
  };

  if (response.outcome === 'answered') {
    const v = response.value;
    let items: unknown[] | null = null;
    if (isObj(v) && Array.isArray(v.answers)) items = v.answers;
    else if (Array.isArray(v)) items = v;
    if (items && items.length === questions.length && items.every(isObj)) {
      const answers = questions.map((q, i) => {
        const item = items![i] as Record<string, unknown>;
        return makeAnswer(q, item.selectedOptions, item.customInput);
      });
      // Verify ids align in order
      if (answers.every((a, i) => a.id === String(questions[i]!.id))) {
        return { type: 'extension_ui_response', id, answers };
      }
    }
    if (isObj(v) && !Array.isArray(v)) {
      const answers = questions.map((q) => {
        const key = String(q.id);
        const raw = v[key];
        if (Array.isArray(raw)) return makeAnswer(q, raw);
        if (typeof raw === 'string') {
          const optionLabels = Array.isArray(q.options) ? q.options.map((o) => (isObj(o) ? String(o.label) : String(o))) : [];
          if (optionLabels.includes(raw)) return makeAnswer(q, [raw]);
          return makeAnswer(q, [], raw);
        }
        return makeAnswer(q, []);
      });
      return { type: 'extension_ui_response', id, answers };
    }
    return { type: 'extension_ui_response', id, cancelled: true };
  }

  if (response.outcome === 'selected' && questions.length === 1) {
    const q = questions[0]!;
    const optionLabels = Array.isArray(q.options) ? q.options.map((o) => (isObj(o) ? String(o.label) : String(o))) : [];
    if (optionLabels.includes(response.optionId)) {
      return { type: 'extension_ui_response', id, answers: [makeAnswer(q, [response.optionId])] };
    }
  }
  return { type: 'extension_ui_response', id, cancelled: true };
}

/** Builds exact omp `extension_ui_response` envelope for each reply-required UI method. */
export function buildExtensionUiResponsePayload(req: Record<string, unknown>, rawResponse: PermissionOrUserResponse): Record<string, unknown> {
  const id = String(req.id || '');
  const method = String(req.method || '');
  const parsed = PermissionOrUserResponseSchema.safeParse(rawResponse);
  const response: PermissionOrUserResponse = parsed.success ? parsed.data : { outcome: 'cancelled' };

  if (response.outcome === 'cancelled') {
    return { type: 'extension_ui_response', id, cancelled: true };
  }

  switch (method) {
    case 'select': {
      const options = Array.isArray(req.options) ? req.options.map((x) => String(x)) : [];
      const candidate = response.outcome === 'selected' ? response.optionId : typeof response.value === 'string' ? response.value : '';
      if (options.includes(candidate)) return { type: 'extension_ui_response', id, value: candidate };
      if (options.length === 0 && response.outcome === 'answered' && typeof response.value === 'string') {
        return { type: 'extension_ui_response', id, value: response.value };
      }
      return { type: 'extension_ui_response', id, cancelled: true };
    }
    case 'confirm': {
      if (response.outcome === 'selected') {
        const yes = /^(true|yes|approve|allow|1)$/i.test(response.optionId);
        return { type: 'extension_ui_response', id, confirmed: yes };
      }
      const v = response.value;
      return { type: 'extension_ui_response', id, confirmed: v === true || v === 'true' };
    }
    case 'input':
    case 'editor': {
      const val = response.outcome === 'selected' ? response.optionId : typeof response.value === 'string' ? response.value : String(response.value ?? '');
      return { type: 'extension_ui_response', id, value: val };
    }
    case 'ask':
      return normalizeAskAnswers(req, response) ?? { type: 'extension_ui_response', id, cancelled: true };
    case 'form': {
      const html = typeof req.html === 'string' ? req.html : '';
      const fieldNames = new Set(extractFormFieldNames(html));
      if (response.outcome === 'selected') {
        if (fieldNames.size === 1) {
          const onlyField = [...fieldNames][0]!;
          return { type: 'extension_ui_response', id, data: { [onlyField]: response.optionId } };
        }
        return { type: 'extension_ui_response', id, cancelled: true };
      }
      const rawV = isObj(response.value) && isObj(response.value.data) ? response.value.data : response.value;
      if (!isObj(rawV)) return { type: 'extension_ui_response', id, cancelled: true };
      const data: Record<string, unknown> = {};
      for (const [k, val] of Object.entries(rawV)) {
        if (fieldNames.size > 0 && !fieldNames.has(k)) continue;
        if (typeof val === 'string' || typeof val === 'number' || typeof val === 'boolean') data[k] = val;
        else if (Array.isArray(val) && val.every((x) => typeof x === 'string')) data[k] = val;
      }
      if (Object.keys(data).length === 0) return { type: 'extension_ui_response', id, cancelled: true };
      return { type: 'extension_ui_response', id, data };
    }
    default:
      return { type: 'extension_ui_response', id, cancelled: true };
  }
}

function pickOption(options: unknown, prefer: (o: string) => boolean): string {
  const opts = Array.isArray(options) ? options.map((x) => String(x)) : [];
  return opts.find(prefer) ?? opts[0] ?? '';
}

function inferApprovalTool(title: string): { toolKind: string; command?: string } {
  const m = /^Allow tool:\s*([^\n]+)(?:\nCommand:\s*([\s\S]*))?$/m.exec(title);
  if (m) {
    return { toolKind: m[1]!.trim(), ...(m[2] !== undefined ? { command: m[2].trim() } : {}) };
  }
  return { toolKind: 'unknown' };
}

interface PendingToolEntry {
  controller: AbortController;
  toolCallId: string;
  cancelled: boolean;
}

interface PendingUriEntry {
  controller: AbortController;
  cancelled: boolean;
}

export interface HostCallRouterOptions {
  bindingId: string;
  bridge: HostToolBridge;
  sendInbound: (frame: Record<string, unknown>) => void;
  emitDraft: (draft: EventDraft) => void;
  ctx?: DriverContext;
  policyEngine?: { evaluate(req: PolicyRequest): PolicyDecision };
  cwd?: string;
  worktreeRoot?: string;
}

export class HostCallRouter {
  private readonly opts: HostCallRouterOptions;
  private readonly pendingTools = new Map<string, PendingToolEntry>();
  private readonly pendingUris = new Map<string, PendingUriEntry>();
  private readonly pendingUi = new Map<string, Record<string, unknown>>();
  private readonly resolvedUiIds = new Set<string>();
  private closed = false;

  constructor(options: HostCallRouterOptions) {
    this.opts = options;
  }

  get pendingUiCount(): number {
    return this.pendingUi.size;
  }

  get pendingToolCount(): number {
    return this.pendingTools.size;
  }

  get pendingUriCount(): number {
    return this.pendingUris.size;
  }

  handleFrame(frame: Record<string, unknown>): boolean {
    if (this.closed) {
      return ['host_tool_call', 'host_tool_cancel', 'host_uri_request', 'host_uri_cancel', 'extension_ui_request'].includes(String(frame.type));
    }
    switch (frame.type) {
      case 'host_tool_call':
        void this.runHostTool(frame).catch(() => {});
        return true;
      case 'host_tool_cancel': {
        const targetId = String(frame.targetId || '');
        this.cancelHostToolLocal(targetId);
        try { this.opts.bridge.cancel?.(targetId); } catch {}
        return true;
      }
      case 'host_uri_request':
        void this.runHostUri(frame).catch(() => {});
        return true;
      case 'host_uri_cancel': {
        const targetId = String(frame.targetId || '');
        const entry = this.pendingUris.get(targetId);
        if (entry) {
          entry.cancelled = true;
          entry.controller.abort();
          this.pendingUris.delete(targetId);
        }
        try { this.opts.bridge.cancelUri?.(targetId); } catch {}
        return true;
      }
      case 'extension_ui_request':
        this.handleExtensionUi(frame);
        return true;
      default:
        return false;
    }
  }

  private sendSafe(frame: Record<string, unknown>): void {
    if (this.closed) return;
    try { this.opts.sendInbound(frame); } catch (err) {
      this.opts.ctx?.logger?.warn('Failed to send inbound RPC frame to omp', { message: safeErrorText(err) });
    }
  }

  private sanitizeToolPayload(payload: HostToolResultPayload | undefined | null): HostToolResultPayload {
    const content = payload && Array.isArray(payload.content) && payload.content.length > 0 ? payload.content : [{ type: 'text', text: '' }];
    const out: HostToolResultPayload = { content: redactSecrets(content) as HostToolResultPayload['content'] };
    if (payload && payload.details !== undefined) out.details = redactSecrets(payload.details);
    if (payload && typeof payload.isError === 'boolean') out.isError = payload.isError;
    return out;
  }

  private async runHostTool(frame: Record<string, unknown>): Promise<void> {
    const id = String(frame.id || '');
    const toolCallId = String(frame.toolCallId || '');
    const toolName = String(frame.toolName || 'unknown');
    const args = isObj(frame.arguments) ? frame.arguments : {};
    if (!id) return;

    const entry: PendingToolEntry = { controller: new AbortController(), toolCallId, cancelled: false };
    this.pendingTools.set(id, entry);

    try {
      const result = await this.opts.bridge.call(
        { id, toolCallId, toolName, arguments: args },
        {
          signal: entry.controller.signal,
          bindingId: this.opts.bindingId,
          toolCallId,
          ...(this.opts.ctx?.callerScope !== undefined ? { callerScope: this.opts.ctx.callerScope } : {}),
          onUpdate: (partial) => {
            if (entry.cancelled || this.closed || !this.pendingTools.has(id)) return;
            this.sendSafe({ type: 'host_tool_update', id, partialResult: this.sanitizeToolPayload(partial) });
          },
        },
      );
      if (entry.cancelled || this.closed || entry.controller.signal.aborted) return;
      if (this.pendingTools.get(id) !== entry) return;
      const payload = this.sanitizeToolPayload(result);
      this.sendSafe({
        type: 'host_tool_result',
        id,
        result: payload,
        isError: payload.isError === true,
      });
    } catch (err) {
      if (entry.cancelled || this.closed || entry.controller.signal.aborted) return;
      this.sendSafe({
        type: 'host_tool_result',
        id,
        isError: true,
        result: {
          content: [{ type: 'text', text: safeErrorText(err) }],
          isError: true,
        },
      });
    } finally {
      if (this.pendingTools.get(id) === entry) this.pendingTools.delete(id);
    }
  }

  private cancelHostToolLocal(targetId: string): void {
    const entry = this.pendingTools.get(targetId);
    if (!entry) return;
    entry.cancelled = true;
    entry.controller.abort();
    this.pendingTools.delete(targetId);
  }

  private async runHostUri(frame: Record<string, unknown>): Promise<void> {
    const id = String(frame.id || '');
    const operation: 'read' | 'write' = frame.operation === 'write' ? 'write' : 'read';
    const url = String(frame.url || '');
    const content = typeof frame.content === 'string' ? frame.content : undefined;
    if (!id) return;

    const entry: PendingUriEntry = { controller: new AbortController(), cancelled: false };
    this.pendingUris.set(id, entry);
    try {
      const result = operation === 'read'
        ? await this.opts.bridge.readUri(url, {
          signal: entry.controller.signal,
          bindingId: this.opts.bindingId,
          operation,
          ...(content !== undefined ? { content } : {}),
          ...(this.opts.ctx?.callerScope !== undefined ? { callerScope: this.opts.ctx.callerScope } : {}),
        })
        : (this.opts.bridge.writeUri
          ? await this.opts.bridge.writeUri(url, content ?? '', {
            signal: entry.controller.signal,
            bindingId: this.opts.bindingId,
            operation,
            ...(content !== undefined ? { content } : {}),
            ...(this.opts.ctx?.callerScope !== undefined ? { callerScope: this.opts.ctx.callerScope } : {}),
          })
          : { isError: true, error: 'Host URI scheme is read-only (write not supported by host bridge)' });

      if (entry.cancelled || this.closed || entry.controller.signal.aborted) return;
      if (this.pendingUris.get(id) !== entry) return;

      if (result.isError || (result.error && result.content === undefined)) {
        this.sendSafe({
          type: 'host_uri_result',
          id,
          isError: true,
          error: redactStringPatterns(String(result.error || 'Host URI error')).slice(0, 2000),
        });
        return;
      }

      this.sendSafe({
        type: 'host_uri_result',
        id,
        content: typeof result.content === 'string' ? result.content : '',
        contentType: normalizeUriContentType(result.contentType),
        ...(Array.isArray(result.notes) ? { notes: result.notes.map((n) => String(n)) } : {}),
        ...(typeof result.immutable === 'boolean' ? { immutable: result.immutable } : {}),
        isError: false,
      });
    } catch (err) {
      if (entry.cancelled || this.closed || entry.controller.signal.aborted) return;
      this.sendSafe({ type: 'host_uri_result', id, isError: true, error: safeErrorText(err) });
    } finally {
      if (this.pendingUris.get(id) === entry) this.pendingUris.delete(id);
    }
  }

  private buildPermissionInfo(req: Record<string, unknown>): PermissionRequestInfo {
    const id = String(req.id);
    if (isApprovalRequest(req)) {
      const opts = Array.isArray(req.options) ? req.options.map((o) => ({ optionId: String(o), label: String(o), kind: String(o) === 'Deny' ? 'reject_once' : 'allow_once' })) : [];
      return {
        requestId: id,
        kind: 'tool_approval',
        title: typeof req.title === 'string' ? req.title : undefined,
        ...(typeof req.toolCallId === 'string' ? { toolCallId: req.toolCallId } : {}),
        options: opts,
        riskClass: 'medium',
        raw: req,
      } as PermissionRequestInfo;
    }
    return {
      requestId: id,
      kind: String(req.method || 'user_input'),
      ...(typeof req.title === 'string' ? { title: req.title } : {}),
      ...(Array.isArray(req.questions) ? { questions: req.questions } : {}),
      raw: req,
    } as PermissionRequestInfo;
  }

  private handleExtensionUi(req: Record<string, unknown>): void {
    const id = typeof req.id === 'string' ? req.id : '';
    const method = String(req.method || '');

    if (method === 'cancel') {
      const targetId = typeof req.targetId === 'string' ? req.targetId : '';
      if (targetId && this.pendingUi.delete(targetId)) {
        this.rememberResolved(targetId);
        this.opts.emitDraft({ type: 'request_resolved', requestId: targetId, outcome: 'cancelled_by_agent' });
      }
      return; // One-way notification — never reply
    }

    if (ONEWAY_METHODS.has(method)) {
      this.opts.emitDraft({ type: 'extension_notice', method: method || 'extension_ui', payload: req });
      return; // One-way notification — never reply
    }

    if (!id) return;

    if (!REPLY_REQUIRED_METHODS.has(method)) {
      // Unknown dialog method: Paseo anti-deadlock rule -> reply cancelled and log, never leave omp hanging.
      this.sendSafe({ type: 'extension_ui_response', id, cancelled: true });
      this.rememberResolved(id);
      this.opts.ctx?.logger?.warn(`Cancelling unknown extension_ui_request method "${method}"`, { id });
      this.opts.emitDraft({ type: 'extension_notice', method: 'unknown_ui_method_cancelled', payload: { id, method } });
      return;
    }

    this.pendingUi.set(id, req);

    if (isApprovalRequest(req)) {
      const info = this.buildPermissionInfo(req);
      this.opts.emitDraft({
        type: 'permission_requested',
        requestId: id,
        ...(info.toolCallId ? { toolCallId: info.toolCallId } : {}),
        ...(info.title ? { title: info.title } : {}),
        ...(info.options ? { options: info.options } : {}),
        riskClass: info.riskClass || 'medium',
      });
    } else {
      const schema = method === 'form'
        ? { kind: 'form', html: req.html }
        : method === 'select'
          ? { kind: 'select', options: req.options }
          : undefined;
      this.opts.emitDraft({
        type: 'user_input_requested',
        requestId: id,
        ...(Array.isArray(req.questions) ? { questions: req.questions } : {}),
        ...(typeof req.title === 'string' && req.title ? { title: req.title } : {}),
        ...(schema !== undefined ? { schema } : {}),
      });
    }

    void this.autoResolveUi(id, req, isApprovalRequest(req)).catch(() => {});
  }

  private async autoResolveUi(id: string, req: Record<string, unknown>, isApproval: boolean): Promise<void> {
    if (this.closed || !this.pendingUi.has(id)) return;

    if (isApproval) {
      const policyReq = this.buildPolicyRequest(req);
      let decision: PolicyDecision | undefined;
      try {
        if (this.opts.ctx?.onPolicyCheck) decision = await this.opts.ctx.onPolicyCheck(policyReq);
        else if (this.opts.policyEngine) decision = this.opts.policyEngine.evaluate(policyReq);
      } catch {
        decision = undefined;
      }
      if (decision && this.pendingUi.has(id)) {
        if (decision.decision === 'allow') {
          await this.respondToRequest(id, { outcome: 'selected', optionId: pickOption(req.options, (o) => o === 'Approve' || /^approve|yes|allow/i.test(o)) });
          return;
        }
        if (decision.decision === 'deny') {
          await this.respondToRequest(id, { outcome: 'selected', optionId: pickOption(req.options, (o) => o === 'Deny' || /^deny|reject|no/i.test(o)) });
          return;
        }
        // 'ask_user' falls through to ctx.onRequest or external respondToRequest
      }
    }

    if (this.closed || !this.pendingUi.has(id)) return;
    if (this.opts.ctx?.onRequest) {
      let resp: PermissionOrUserResponse = { outcome: 'cancelled' };
      try {
        resp = await this.opts.ctx.onRequest({
          kind: isApproval ? 'permission' : 'user_input',
          request: this.buildPermissionInfo(req),
        });
      } catch {
        resp = { outcome: 'cancelled' };
      }
      await this.respondToRequest(id, resp);
    }
  }

  private buildPolicyRequest(req: Record<string, unknown>): PolicyRequest {
    const title = typeof req.title === 'string' ? req.title : '';
    const inferred = inferApprovalTool(title);
    const toolCallId = typeof req.toolCallId === 'string' ? req.toolCallId : undefined;
    const base = {
      toolKind: inferred.toolKind,
      toolName: inferred.toolKind,
      ...(inferred.command !== undefined ? { command: inferred.command } : {}),
      ...(this.opts.cwd !== undefined ? { cwd: this.opts.cwd } : {}),
      ...(this.opts.worktreeRoot !== undefined ? { worktreeRoot: this.opts.worktreeRoot } : {}),
      ...(this.opts.ctx?.callerScope !== undefined ? { callerScope: this.opts.ctx.callerScope } : {}),
      bindingId: this.opts.bindingId,
      metadata: {
        ...(toolCallId !== undefined ? { toolCallId } : {}),
        autonomyProfileSource: 'omp_extension_ui_select',
      },
      autonomyProfile: 'A2' as const,
    };
    return PolicyRequestSchema.parse(base);
  }

  async respondToRequest(requestId: string, response: PermissionOrUserResponse): Promise<void> {
    if (this.closed || this.resolvedUiIds.has(requestId)) return;
    const req = this.pendingUi.get(requestId);
    if (!req) return;

    this.pendingUi.delete(requestId);
    this.rememberResolved(requestId);
    const payload = buildExtensionUiResponsePayload(req, response);
    this.sendSafe(payload);
    this.opts.emitDraft({
      type: 'request_resolved',
      requestId,
      outcome: response.outcome === 'cancelled' ? 'cancelled' : response.outcome === 'selected' ? response.optionId : 'answered',
    });
  }

  private rememberResolved(requestId: string): void {
    this.resolvedUiIds.add(requestId);
    if (this.resolvedUiIds.size > 5000) {
      const oldest = this.resolvedUiIds.values().next().value;
      if (oldest !== undefined) this.resolvedUiIds.delete(oldest);
    }
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    for (const entry of this.pendingTools.values()) {
      entry.cancelled = true;
      entry.controller.abort();
    }
    this.pendingTools.clear();
    for (const entry of this.pendingUris.values()) {
      entry.cancelled = true;
      entry.controller.abort();
    }
    this.pendingUris.clear();
    this.pendingUi.clear();
  }
}
