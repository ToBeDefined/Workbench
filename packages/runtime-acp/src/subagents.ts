import { createHash } from 'node:crypto';
import { RuntimeEventSchema } from '@wb/contracts/runtime-event';
import { AcpChildSessionForbiddenError } from './errors.js';
import {
  isForbiddenChildSessionMethod,
  type AcpSessionControlPort,
  type AcpSessionHandle,
  type RuntimeEventDraft,
} from './session.js';

export type ChildWorkState = 'running' | 'idle' | 'requires_action' | 'unknown';

export interface ChildCapabilities {
  cancel?: boolean;
  [key: string]: unknown;
}

export interface ChildRecord {
  childSessionId: string;
  parentSessionId: string;
  title?: string;
  agentKind?: string;
  state: ChildWorkState;
  capabilities: ChildCapabilities;
  live: boolean;
  stopReason?: string;
  announcedAt: number;
  updatedAt: number;
}

export interface SpillArtifactRef {
  artifactId?: string;
  sha256?: string;
}

export interface SubagentTableOptions {
  rootSessionId?: string;
  maxRawOutputBytes?: number;
  maxPreviewChars?: number;
  maxUnannouncedPerChild?: number;
  spill?: (content: string, meta: { kind: string; childSessionId?: string }) => string | SpillArtifactRef | Promise<string | SpillArtifactRef>;
  onChildrenChanged?: () => void;
  now?: () => number;
}

export function normalizeChildWorkState(raw: unknown): ChildWorkState {
  const s = typeof raw === 'string' ? raw.toLowerCase() : '';
  if (['running', 'in_progress', 'pending', 'active', 'queued'].includes(s)) return 'running';
  if (['idle', 'completed', 'complete', 'done', 'finished', 'cancelled'].includes(s)) return 'idle';
  if (['requires_action', 'awaiting_permission', 'permission', 'blocked', 'needs_input'].includes(s)) return 'requires_action';
  return 'unknown';
}

export function isChildActiveWorkState(state: ChildWorkState): boolean {
  return state === 'running' || state === 'requires_action';
}

export function assertNoChildSessionRpc(table: SubagentTable, method: string, sessionId: string): void {
  if (isForbiddenChildSessionMethod(method) && table.isKnownChild(sessionId)) {
    throw new AcpChildSessionForbiddenError(method, sessionId);
  }
}

export function markHandleAsChildOnly(handle: AcpSessionHandle): void {
  handle.markAsChildSession();
}

export class SubagentTable {
  readonly rootSessionId: string;
  readonly children = new Map<string, ChildRecord>();
  private readonly unannouncedBuffer = new Map<string, Array<Record<string, unknown>>>();
  private readonly unannouncedAlerted = new Set<string>();
  private readonly options: SubagentTableOptions;
  private readonly nowFn: () => number;
  private ctrlPort: AcpSessionControlPort | null = null;
  private changeListener: (() => void) | null = null;
  droppedUnannouncedOverflowCount = 0;

  constructor(options: SubagentTableOptions = {}) {
    this.rootSessionId = options.rootSessionId ?? '';
    this.options = options;
    this.nowFn = options.now ?? (() => Date.now());
  }

  setChangeListener(fn: (() => void) | null): void {
    this.changeListener = fn;
  }

  private notifyChanged(): void {
    this.options.onChildrenChanged?.();
    this.changeListener?.();
  }

  bindControlPort(ctrl: AcpSessionControlPort): void {
    this.ctrlPort = ctrl;
    for (const id of this.children.keys()) ctrl.markChildSession(id);
  }

  get parentSessionId(): string {
    return this.rootSessionId;
  }

  get maxRawOutputBytes(): number {
    return this.options.maxRawOutputBytes ?? 16 * 1024;
  }

  get maxPreviewChars(): number {
    return this.options.maxPreviewChars ?? 2_048;
  }

  isKnownChild(sessionId: string): boolean {
    return this.children.has(sessionId) && sessionId !== this.rootSessionId;
  }

  get(childSessionId: string): ChildRecord | undefined {
    return this.children.get(childSessionId);
  }

  getChildIds(): string[] {
    return [...this.children.keys()];
  }

  getChildren(): ChildRecord[] {
    return [...this.children.values()];
  }

  getBufferedUnannouncedCount(childSessionId: string): number {
    return this.unannouncedBuffer.get(childSessionId)?.length ?? 0;
  }

  announceChild(input: {
    childSessionId: string;
    parentSessionId?: string;
    state?: ChildWorkState;
    capabilities?: ChildCapabilities;
    title?: string;
    agentKind?: string;
    live?: boolean;
    stopReason?: string;
  }): RuntimeEventDraft[] {
    const now = this.nowFn();
    const existing = this.children.get(input.childSessionId);
    const drafts: RuntimeEventDraft[] = [];
    const parentSessionId = input.parentSessionId ?? this.rootSessionId ?? existing?.parentSessionId ?? 'unknown';

    if (!existing) {
      const record: ChildRecord = {
        childSessionId: input.childSessionId,
        parentSessionId,
        ...(input.title !== undefined ? { title: input.title } : {}),
        ...(input.agentKind !== undefined ? { agentKind: input.agentKind } : {}),
        state: input.state ?? 'running',
        capabilities: { ...input.capabilities },
        live: input.live ?? true,
        ...(input.stopReason !== undefined ? { stopReason: input.stopReason } : {}),
        announcedAt: now,
        updatedAt: now,
      };
      this.children.set(record.childSessionId, record);
      // Hard announce-before-traffic: subagent_announced is ALWAYS the first canonical event for this child.
      drafts.push({
        type: 'subagent_announced',
        childSessionId: record.childSessionId,
        ...(parentSessionId ? { parentSessionId } : {}),
        ...(record.title !== undefined ? { title: record.title } : {}),
        ...(record.agentKind !== undefined ? { agentKind: record.agentKind } : {}),
      });
      this.ctrlPort?.markChildSession(record.childSessionId);
    } else {
      existing.updatedAt = now;
      existing.live = input.live ?? existing.live;
      if (input.state !== undefined) existing.state = input.state;
      if (input.capabilities !== undefined) existing.capabilities = { ...existing.capabilities, ...input.capabilities };
      if (input.title !== undefined) existing.title = input.title;
      if (input.agentKind !== undefined) existing.agentKind = input.agentKind;
      if (input.stopReason !== undefined) existing.stopReason = input.stopReason;
      this.ctrlPort?.markChildSession(existing.childSessionId);
    }

    const rec = this.children.get(input.childSessionId)!;
    if (!existing || input.state !== undefined) {
      drafts.push({
        type: 'subagent_state_changed',
        childSessionId: rec.childSessionId,
        state: rec.state,
        cancelable: rec.capabilities.cancel === true && rec.state === 'running',
        capabilities: { live: rec.live },
      });
    }

    // Flush safely cached unannounced traffic AFTER the subagent_announced draft
    const buffered = this.unannouncedBuffer.get(rec.childSessionId);
    if (buffered && buffered.length > 0) {
      this.unannouncedBuffer.delete(rec.childSessionId);
      for (const b of buffered) {
        drafts.push(...this.mapAnnouncedChildPayload(rec.childSessionId, b, rec.live));
      }
    }

    this.notifyChanged();
    return this.validateDrafts(drafts);
  }

  updateChildState(
    childSessionId: string,
    rawState: unknown,
    opts: { stopReason?: string; live?: boolean; capabilities?: ChildCapabilities; isReplay?: boolean } = {},
  ): RuntimeEventDraft[] {
    if (!this.children.has(childSessionId)) {
      // Unannounced traffic never emits child state events before subagent_announced
      return this.cacheUnannounced(childSessionId, { type: 'state', state: rawState, ...opts });
    }
    const rec = this.children.get(childSessionId)!;
    const rawObj = rawState && typeof rawState === 'object' ? rawState as Record<string, unknown> : undefined;
    const st = normalizeChildWorkState(rawObj ? rawObj.state : rawState);
    const effectiveStop = opts.stopReason !== undefined ? opts.stopReason : (rawObj && typeof rawObj.stopReason === 'string' ? rawObj.stopReason : undefined);
    const stopReason = effectiveStop !== undefined
      ? effectiveStop
      : (st === 'idle' && (String(rawObj ? rawObj.state : rawState).toLowerCase() === 'error' || String(rawObj ? rawObj.state : rawState).toLowerCase() === 'failed') ? 'error' : undefined);
    rec.state = st;
    if (opts.live !== undefined) rec.live = opts.live;
    else if (opts.isReplay !== undefined) rec.live = !opts.isReplay;
    if (stopReason !== undefined) rec.stopReason = stopReason;
    else delete rec.stopReason;
    rec.updatedAt = this.nowFn();
    if (opts.capabilities) rec.capabilities = { ...rec.capabilities, ...opts.capabilities };

    const drafts: RuntimeEventDraft[] = [{
      type: 'subagent_state_changed',
      childSessionId,
      state: st,
      cancelable: rec.capabilities.cancel === true && st === 'running',
      capabilities: { live: rec.live },
    }];

    if (st === 'idle' && stopReason && stopReason !== 'end_turn' && stopReason !== 'completed') {
      // Never treat state:idle + stopReason:error as successful completion
      drafts.push({
        type: 'subagent_message',
        childSessionId,
        message: {
          kind: 'subagent_turn_stopped',
          state: st,
          stopReason,
          isError: stopReason === 'error' || stopReason === 'failed',
          success: false,
          live: rec.live,
        },
      });
    }
    this.notifyChanged();
    return this.validateDrafts(drafts);
  }

  /** Handle updates arriving for a child sessionId (outer session/update sessionId or session_message envelope). */
  handleChildSessionTraffic(childSessionId: string, payload: Record<string, unknown>, isReplay = false): RuntimeEventDraft[] {
    if (!this.children.has(childSessionId)) {
      return this.validateDrafts(this.cacheUnannounced(childSessionId, { ...payload, isReplay }));
    }
    const rec = this.children.get(childSessionId)!;
    if (isReplay) rec.live = false;
    return this.validateDrafts(this.mapAnnouncedChildPayload(childSessionId, payload, !isReplay));
  }

  private mapAnnouncedChildPayload(childSessionId: string, payload: Record<string, unknown>, live: boolean): RuntimeEventDraft[] {
    const drafts: RuntimeEventDraft[] = [];
    const recForLive = this.children.get(childSessionId);
    if (recForLive) recForLive.live = live;
    const type = typeof payload.type === 'string' ? payload.type : '';
    if (type === 'state') {
      return this.updateChildState(childSessionId, payload.state, { ...(payload.stopReason ? { stopReason: String(payload.stopReason) } : {}), live });
    }

    const uKind = typeof payload.sessionUpdate === 'string' ? payload.sessionUpdate : '';
    const suKind = uKind || type;
    if (suKind === 'tool_call' || suKind === 'tool_call_update') {
      const toolPayload = this.sanitizeToolPayload(payload);
      drafts.push({
        type: 'subagent_message',
        childSessionId,
        message: { kind: suKind, live, ...toolPayload },
      });
    } else {
      drafts.push({
        type: 'subagent_message',
        childSessionId,
        message: { ...payload, live },
      });
    }
    this.notifyChanged();
    return drafts;
  }



  private cacheUnannounced(childSessionId: string, payload: Record<string, unknown>): RuntimeEventDraft[] {
    const limit = this.options.maxUnannouncedPerChild ?? 100;
    let arr = this.unannouncedBuffer.get(childSessionId);
    if (!arr) {
      arr = [];
      this.unannouncedBuffer.set(childSessionId, arr);
    }
    if (arr.length >= limit) {
      this.droppedUnannouncedOverflowCount += 1;
      return [];
    }
    arr.push(payload);
    if (!this.unannouncedAlerted.has(childSessionId)) {
      this.unannouncedAlerted.add(childSessionId);
      return [{
        type: 'extension_notice',
        method: 'wb/subagent_unannounced_update_buffered',
        payload: { childSessionId, bufferedCount: arr.length, note: 'child traffic buffered until subagent_announced (announce-before-traffic)' },
      }];
    }
    return [];
  }

  handleStandardSubagentUpdate(u: Record<string, unknown>, isReplay = false): RuntimeEventDraft[] {
    const childObj = (u.subagent && typeof u.subagent === 'object' ? u.subagent : undefined) as Record<string, unknown> | undefined;
    // Official ACP SubagentUpdate.sessionId carries the CHILD session id (enclosing notification sessionId is parent).
    const childIdRaw = u.sessionId ?? u.childSessionId ?? u.subagentSessionId ?? u.childId ?? childObj?.sessionId;
    const childId = typeof childIdRaw === 'string' ? childIdRaw : '';
    if (!childId) return [];
    if (childId === this.rootSessionId) return [];

    const subKind = String(u.type ?? u.kind ?? u.event ?? '').toLowerCase();
    const isFirst = !this.children.has(childId);

    // Spec: "The first update for an unknown sessionId announces the child and MUST be sent before any live child traffic".
    if (isFirst) {
      const stateObj = u.state && typeof u.state === 'object' ? u.state as Record<string, unknown> : undefined;
      const rawSt = stateObj ? stateObj.state : (u.state ?? u.status ?? childObj?.state ?? 'running');
      const rawStop = stateObj && typeof stateObj.stopReason === 'string' ? stateObj.stopReason : (typeof u.stopReason === 'string' ? u.stopReason : undefined);
      const capabilitiesRaw = u.capabilities !== undefined ? u.capabilities : childObj?.capabilities;
      return this.announceChild({
        childSessionId: childId,
        parentSessionId: typeof u.parentSessionId === 'string' ? u.parentSessionId : this.rootSessionId,
        state: rawSt === undefined || rawSt === null ? 'unknown' : normalizeChildWorkState(rawSt),
        capabilities: capabilitiesRaw === undefined ? { cancel: false } : this.extractChildCapabilities(capabilitiesRaw),
        ...(typeof (u.title ?? childObj?.title) === 'string' ? { title: String(u.title ?? childObj?.title) } : {}),
        ...(typeof (u.agentKind ?? u.agent ?? u.description) === 'string' ? { agentKind: String(u.agentKind ?? u.agent ?? u.description) } : {}),
        live: !isReplay,
        ...(rawStop !== undefined ? { stopReason: rawStop } : {}),
      });
    }

    if (subKind === 'message' || subKind === 'output' || (u.message !== undefined && u.state === undefined)) {
      return this.validateDrafts(this.mapAnnouncedChildPayload(childId, { sessionUpdate: 'subagent_message', ...u }, !isReplay));
    }

    // Patch semantics: omitted fields keep previous values; null clears them.
    const rec = this.children.get(childId)!;
    rec.live = !isReplay;
    if (u.title !== undefined) {
      if (u.title === null) delete rec.title;
      else if (typeof u.title === 'string') rec.title = u.title;
    }
    if (u.capabilities !== undefined) {
      rec.capabilities = u.capabilities === null ? { cancel: false } : this.extractChildCapabilities(u.capabilities);
    }
    this.ctrlPort?.markChildSession(childId);

    if (u.state !== undefined) {
      if (u.state === null) {
        // Spec: clearing state leaves current activity unset/unconfirmed (conservative unknown, not idle).
        return this.updateChildState(childId, 'unknown', { live: !isReplay });
      }
      const stateObj = u.state && typeof u.state === 'object' ? u.state as Record<string, unknown> : undefined;
      const stVal = stateObj ? stateObj.state : u.state;
      const stopReason = stateObj && typeof stateObj.stopReason === 'string' ? stateObj.stopReason : (typeof u.stopReason === 'string' ? u.stopReason : undefined);
      return this.updateChildState(childId, stVal, {
        ...(stopReason !== undefined ? { stopReason } : {}),
        live: !isReplay,
      });
    }

    if (u.stopReason !== undefined && typeof u.stopReason === 'string') {
      return this.updateChildState(childId, rec.state, { stopReason: u.stopReason, live: !isReplay });
    }

    this.notifyChanged();
    return [];
  }

  private extractChildCapabilities(raw: unknown): ChildCapabilities {
    if (raw === null || raw === undefined || typeof raw !== 'object') return { cancel: false };
    const r = raw as Record<string, unknown>;
    const cancelRaw = r.cancel;
    // ACP schema uses `{}` object marker for SessionCancelCapabilities; support boolean in internal unit inputs too.
    const cancel = cancelRaw === null || cancelRaw === false || cancelRaw === undefined ? false : (cancelRaw === true || typeof cancelRaw === 'object');
    return { ...r, cancel };
  }

  /** Bridges omp `task` tool progress cards (rawOutput.details.progress[]) into canonical child events. */
  applyToolCardUpdate(u: Record<string, unknown>, isReplay = false): RuntimeEventDraft[] {
    const name = typeof u.name === 'string' ? u.name : '';
    const meta = (u._meta && typeof u._meta === 'object' ? u._meta : undefined) as Record<string, unknown> | undefined;
    const claudeMeta = meta?.claudeCode && typeof meta.claudeCode === 'object' ? meta.claudeCode as Record<string, unknown> : undefined;

    if (claudeMeta && (claudeMeta.toolName === 'Task' || u.kind === 'think')) {
      return this.applyClaudeTaskCard(u, claudeMeta, isReplay);
    }
    if (name === 'task' || (u.rawOutput as Record<string, unknown> | undefined)?.details && typeof (u.rawOutput as Record<string, unknown>).details === 'object') {
      const ro = u.rawOutput as Record<string, unknown> | undefined;
      const details = ro?.details && typeof ro.details === 'object' ? ro.details as Record<string, unknown> : undefined;
      if (details && Array.isArray(details.progress)) {
        return this.applyOmpTaskProgress(details.progress as Array<Record<string, unknown>>, details.async, isReplay);
      }
    }
    return [];
  }

  private applyOmpTaskProgress(progress: Array<Record<string, unknown>>, asyncInfo: unknown, isReplay: boolean): RuntimeEventDraft[] {
    const drafts: RuntimeEventDraft[] = [];
    for (const p of progress) {
      if (!p || typeof p.id !== 'string' || p.id.length === 0) continue;
      const childId = p.id;
      const state = normalizeChildWorkState(p.status);
      const isAnnounced = this.children.has(childId);
      if (!isAnnounced) {
        drafts.push(...this.announceChild({
          childSessionId: childId,
          parentSessionId: this.rootSessionId,
          state,
          capabilities: { cancel: false },
          title: typeof p.agent === 'string' ? p.agent : 'task',
          agentKind: typeof p.agent === 'string' ? p.agent : 'task',
          live: !isReplay,
        }));
      } else {
        const prevState = this.children.get(childId)!.state;
        if (prevState !== state || p.status) {
          drafts.push(...this.updateChildState(childId, p.status, { live: !isReplay }));
        }
      }
      const recentOutput = Array.isArray(p.recentOutput) ? p.recentOutput.slice(-2).map((x) => String(x).slice(0, this.maxPreviewChars)) : [];
      if (recentOutput.length > 0 || p.requests !== undefined || state === 'idle') {
        drafts.push({
          type: 'subagent_message',
          childSessionId: childId,
          message: {
            kind: 'task_progress',
            status: p.status ?? state,
            live: !isReplay,
            ...(recentOutput.length > 0 ? { recentOutput } : {}),
            ...(typeof p.toolCount === 'number' ? { toolCount: p.toolCount } : {}),
            ...(typeof p.tokens === 'number' ? { tokens: p.tokens } : {}),
            ...(typeof p.resolvedModel === 'string' ? { model: p.resolvedModel } : {}),
          },
        });
      }
      void asyncInfo;
    }
    return this.validateDrafts(drafts);
  }

  private applyClaudeTaskCard(u: Record<string, unknown>, claudeMeta: Record<string, unknown>, isReplay: boolean): RuntimeEventDraft[] {
    const toolCallId = typeof u.toolCallId === 'string' ? u.toolCallId : '';
    const toolResponse = claudeMeta.toolResponse && typeof claudeMeta.toolResponse === 'object' ? claudeMeta.toolResponse as Record<string, unknown> : undefined;
    const rawInput = (u.rawInput && typeof u.rawInput === 'object' ? u.rawInput : undefined) as Record<string, unknown> | undefined;
    const agentIdRaw = toolResponse?.agentId ?? (u.rawOutput && typeof u.rawOutput === 'object' ? (u.rawOutput as Record<string, unknown>).agentId : undefined);
    const childId = typeof agentIdRaw === 'string' && agentIdRaw.length > 0 ? agentIdRaw : (toolCallId ? `taskcard_${toolCallId}` : '');
    if (!childId) return [];

    const drafts: RuntimeEventDraft[] = [];
    if (!this.children.has(childId)) {
      drafts.push(...this.announceChild({
        childSessionId: childId,
        parentSessionId: this.rootSessionId,
        state: toolResponse?.status === 'completed' ? 'idle' : 'running',
        capabilities: { cancel: false },
        title: typeof rawInput?.description === 'string' ? rawInput.description : (typeof u.title === 'string' ? u.title : 'Task'),
        agentKind: typeof rawInput?.subagent_type === 'string' ? rawInput.subagent_type : 'Task',
        live: !isReplay,
        ...(toolResponse?.status === 'completed' ? { stopReason: 'end_turn' } : {}),
      }));
    }
    if (toolResponse) {
      const status = typeof toolResponse.status === 'string' ? toolResponse.status : 'completed';
      const stopReason = status === 'completed' ? 'end_turn' : (status === 'error' || status === 'failed' ? 'error' : undefined);
      drafts.push(...this.updateChildState(childId, status === 'completed' ? 'idle' : 'running', {
        ...(stopReason ? { stopReason } : {}),
        live: !isReplay,
      }));
      const content = toolResponse.content;
      const text = Array.isArray(content) ? content.map((c) => (c && typeof c === 'object' && 'text' in c ? String((c as { text: unknown }).text) : '')).join('') : typeof content === 'string' ? content : '';
      drafts.push({
        type: 'subagent_message',
        childSessionId: childId,
        message: {
          kind: 'task_result',
          status,
          live: !isReplay,
          text: text.slice(0, this.maxPreviewChars),
          ...(typeof toolResponse.totalDurationMs === 'number' ? { durationMs: toolResponse.totalDurationMs } : {}),
        },
      });
    }
    return this.validateDrafts(drafts);
  }

  canCancelChild(childSessionId: string): boolean {
    const r = this.children.get(childSessionId);
    return Boolean(r && r.capabilities.cancel === true && r.state === 'running');
  }

  async cancelChild(childSessionId: string, ctrl: AcpSessionControlPort): Promise<boolean> {
    if (!this.canCancelChild(childSessionId)) return false;
    await ctrl.notify('session/cancel', { sessionId: childSessionId });
    return true;
  }

  async cancelCancelableChildren(ctrl: AcpSessionControlPort): Promise<{ cancelled: string[]; notCancelable: string[] }> {
    const cancelled: string[] = [];
    const notCancelable: string[] = [];
    for (const childId of this.children.keys()) {
      if (this.canCancelChild(childId)) {
        try {
          await ctrl.notify('session/cancel', { sessionId: childId });
          cancelled.push(childId);
        } catch {
          notCancelable.push(childId);
        }
      } else {
        notCancelable.push(childId);
      }
    }
    return { cancelled, notCancelable };
  }

  resetForReload(): void {
    for (const rec of this.children.values()) {
      rec.live = false;
      rec.state = 'unknown';
      delete rec.stopReason;
    }
    this.unannouncedBuffer.clear();
  }

  clearAll(): void {
    this.children.clear();
    this.unannouncedBuffer.clear();
    this.unannouncedAlerted.clear();
  }

  /** Trims oversized diff/rawOutput payloads with byte cap and spills full text to sink if configured. */
  sanitizeToolPayload(payload: Record<string, unknown>): Record<string, unknown> {
    const out: Record<string, unknown> = {};
    const childIdFromPayload = typeof payload.childSessionId === 'string' ? payload.childSessionId : undefined;
    for (const [k, v] of Object.entries(payload)) {
      if (k === 'isReplay' || k === 'live') continue;
      if (k === 'content' && Array.isArray(v)) {
        out.content = v.map((item) => this.sanitizeContentBlock(item)).filter(Boolean);
        continue;
      }
      if (k === 'rawOutput' && v !== undefined) {
        const serialized = safeStringify(v);
        const bytes = Buffer.byteLength(serialized, 'utf8');
        if (bytes > this.maxRawOutputBytes) {
          const digest = createHash('sha256').update(serialized).digest('hex');
          const head = Buffer.from(serialized).subarray(0, 2_048).toString('utf8');
          const tail = Buffer.from(serialized).subarray(-2_048).toString('utf8');
          let artifactId: string | undefined = digest;
          if (this.options.spill) {
            const res = this.options.spill(serialized, { kind: 'child_tool_raw_output', ...(childIdFromPayload ? { childSessionId: childIdFromPayload } : {}) });
            if (typeof (res as Promise<unknown> | undefined)?.then === 'function') {
              void (res as Promise<string | SpillArtifactRef>).then((r) => {
                void r;
              }).catch(() => {});
            } else if (typeof res === 'string') {
              artifactId = res;
            } else if (res && typeof res === 'object') {
              const obj = res as SpillArtifactRef;
              artifactId = obj.artifactId ?? obj.sha256 ?? digest;
            }
          }
          out.rawOutputTruncated = true;
          out.rawOutputOriginalBytes = bytes;
          out.rawOutputSha256 = digest;
          if (artifactId) out.rawOutputArtifactId = artifactId;
          out.rawOutput = `${head}\n...[${bytes} bytes omitted; sha256=${digest}]...\n${tail}`;
        } else {
          out.rawOutput = v;
        }
        continue;
      }
      if (k === 'message' && typeof v === 'object' && v !== null) {
        out.message = this.sanitizeToolPayload(v as Record<string, unknown>);
        continue;
      }
      out[k] = v;
    }
    return out;
  }

  private sanitizeContentBlock(item: unknown): unknown {
    if (!item || typeof item !== 'object') return item;
    const b = item as Record<string, unknown>;
    if (b.type === 'diff') {
      const oldText = typeof b.oldText === 'string' ? b.oldText : null;
      const newText = typeof b.newText === 'string' ? b.newText : '';
      const maxChars = this.maxPreviewChars;
      return {
        type: 'diff',
        path: typeof b.path === 'string' ? b.path : '',
        oldText: oldText !== null && oldText.length > maxChars ? `${oldText.slice(0, maxChars)}\n...[oldText truncated]` : oldText,
        newText: newText.length > maxChars ? `${newText.slice(0, maxChars)}\n...[newText truncated]` : newText,
      };
    }
    if (b.type === 'content' && b.content && typeof b.content === 'object') {
      const inner = (b.content as Record<string, unknown>).text;
      if (typeof inner === 'string' && inner.length > this.maxPreviewChars) {
        return { type: 'content', content: { type: 'text', text: `${inner.slice(0, this.maxPreviewChars)}...[truncated]` } };
      }
    }
    return item;
  }

  private validateDrafts(drafts: RuntimeEventDraft[]): RuntimeEventDraft[] {
    const valid: RuntimeEventDraft[] = [];
    for (const d of drafts) {
      try {
        RuntimeEventSchema.parse({ ...d, eventId: 'probe', bindingId: 'probe', nativeSeq: 1, occurredAt: 0 });
        valid.push(d);
      } catch {
        // Drop malformed draft rather than crash session stream
      }
    }
    return valid;
  }
}

function safeStringify(v: unknown): string {
  try { return JSON.stringify(v) ?? String(v); } catch { return String(v); }
}

const tablesByBinding = new Map<string, SubagentTable>();

export function getSubagentTableForBinding(bindingId: string, rootSessionId?: string): SubagentTable {
  let t = tablesByBinding.get(bindingId);
  if (!t) {
    t = new SubagentTable(rootSessionId !== undefined ? { rootSessionId } : {});
    tablesByBinding.set(bindingId, t);
  }
  return t;
}

export function clearSubagentTables(): void {
  tablesByBinding.clear();
}
