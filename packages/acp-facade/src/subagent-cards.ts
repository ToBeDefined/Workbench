import { randomUUID } from 'node:crypto';

export interface AcpSessionUpdateEnvelope {
  sessionId: string;
  update: Record<string, unknown>;
  _meta?: Record<string, unknown>;
}

export interface SubagentCardState {
  virtualChildId: string;
  ownerThreadId: string;
  nativeSubagentId: string;
  title?: string;
  description?: string;
  announced: boolean;
  cancelable: boolean;
  state: 'running' | 'idle' | 'requires_action' | 'unknown';
  stopReason?: string;
}

export type CancelTarget =
  | { kind: 'subagent'; virtualChildId: string; ownerThreadId: string; nativeSubagentId: string }
  | { kind: 'main'; threadId: string };

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function str(v: unknown): string | undefined {
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function textOfMessage(raw: unknown): string {
  if (typeof raw === 'string') return raw;
  if (isRecord(raw)) {
    if (typeof raw.text === 'string') return raw.text;
    if (typeof raw.message === 'string') return raw.message;
    if (Array.isArray(raw.content)) {
      const parts: string[] = [];
      for (const b of raw.content) if (isRecord(b) && typeof b.text === 'string') parts.push(b.text);
      return parts.join('');
    }
    if (Array.isArray(raw.blocks)) {
      const parts: string[] = [];
      for (const b of raw.blocks) if (isRecord(b) && typeof b.text === 'string') parts.push(b.text);
      return parts.join('');
    }
  }
  return '';
}

export function mapSubagentAcpState(raw: unknown, stopReasonRaw?: unknown, cancelable?: boolean):
  { state: 'running' | 'idle' | 'requires_action' | 'unknown'; stopReason?: string } {
  const s = typeof raw === 'string' ? raw : 'unknown';
  const sr = typeof stopReasonRaw === 'string' ? stopReasonRaw : undefined;
  if (s === 'running') return { state: 'running' };
  if (s === 'requires_action') return { state: 'requires_action' };
  if (s === 'idle') {
    const allowed = new Set(['end_turn', 'max_tokens', 'max_turn_requests', 'refusal', 'cancelled', 'error']);
    const reason = sr && allowed.has(sr) ? sr : sr === 'interrupted' || (cancelable === false && sr === 'abort') ? 'cancelled' : 'end_turn';
    return { state: 'idle', stopReason: reason };
  }
  if (sr === 'cancelled') return { state: 'idle', stopReason: 'cancelled' };
  return { state: 'unknown' };
}

export class SubagentCardTracker {
  private readonly byKey = new Map<string, SubagentCardState>();
  private readonly byVirtualId = new Map<string, SubagentCardState>();
  private msgCounter = 0;

  private keyOf(ownerThreadId: string, nativeSubagentId: string): string {
    return `${ownerThreadId}::${nativeSubagentId}`;
  }

  getOrCreateCard(ownerThreadId: string, nativeSubagentId: string, hints: { title?: string; description?: string; cancelable?: boolean } = {}): SubagentCardState {
    const key = this.keyOf(ownerThreadId, nativeSubagentId);
    let card = this.byKey.get(key);
    if (!card) {
      card = {
        virtualChildId: randomUUID(),
        ownerThreadId,
        nativeSubagentId,
        announced: false,
        cancelable: hints.cancelable ?? false,
        state: 'running',
        ...(hints.title !== undefined ? { title: hints.title } : {}),
        ...(hints.description !== undefined ? { description: hints.description } : {}),
      };
      this.byKey.set(key, card);
      this.byVirtualId.set(card.virtualChildId, card);
    } else {
      if (hints.title !== undefined) card.title = hints.title;
      if (hints.description !== undefined) card.description = hints.description;
      if (hints.cancelable !== undefined) card.cancelable = hints.cancelable;
    }
    return card;
  }

  lookupByVirtualChildId(virtualChildId: string): SubagentCardState | undefined {
    return this.byVirtualId.get(virtualChildId);
  }

  lookupCancelTarget(sessionId: string, fallbackThreadId?: string): CancelTarget {
    const card = this.byVirtualId.get(sessionId);
    if (card) {
      return {
        kind: 'subagent',
        virtualChildId: card.virtualChildId,
        ownerThreadId: card.ownerThreadId,
        nativeSubagentId: card.nativeSubagentId,
      };
    }
    return { kind: 'main', threadId: sessionId || fallbackThreadId || sessionId };
  }

  isSubagentSessionId(sessionId: string): boolean {
    return this.byVirtualId.has(sessionId);
  }

  buildAnnounceOrPatchUpdate(card: SubagentCardState, forceFullAnnounce: boolean): AcpSessionUpdateEnvelope {
    const st: Record<string, unknown> = { state: card.state };
    if (card.state === 'idle' && card.stopReason !== undefined) st.stopReason = card.stopReason;

    const update: Record<string, unknown> = {
      sessionUpdate: 'subagent_update',
      sessionId: card.virtualChildId,
      state: st,
    };
    if (card.title !== undefined || forceFullAnnounce) update.title = card.title ?? 'Subagent';
    if (card.description !== undefined || forceFullAnnounce) update.description = card.description ?? '';
    if (card.cancelable || forceFullAnnounce) {
      update.capabilities = card.cancelable ? { cancel: {} } : {};
    }
    return { sessionId: card.ownerThreadId, update };
  }

  ensureAnnounced(ownerThreadId: string, nativeSubagentId: string, hints: { title?: string; description?: string; cancelable?: boolean } = {}): AcpSessionUpdateEnvelope[] {
    const card = this.getOrCreateCard(ownerThreadId, nativeSubagentId, hints);
    if (card.announced) return [];
    card.announced = true;
    card.state = card.state === 'unknown' ? 'running' : card.state;
    return [this.buildAnnounceOrPatchUpdate(card, true)];
  }

  applyLifecycleEvent(ownerThreadId: string, rawType: string, payload: Record<string, unknown>): AcpSessionUpdateEnvelope[] {
    const nativeId = str(payload.childSessionId) ?? str(payload.subagentId) ?? str(payload.childId);
    if (!nativeId) return [];
    const type = rawType === 'subagent_announced' || rawType === 'subagent_state_changed' || rawType === 'subagent_message'
      ? rawType
      : str(payload.runtimeType) ?? rawType;

    const title = str(payload.title) ?? str(payload.agentKind) ?? str(payload.agentName);
    const description = str(payload.description) ?? str(payload.task) ?? str(payload.prompt);
    const cancelableRaw = payload.cancelable;
    const cancelable = typeof cancelableRaw === 'boolean' ? cancelableRaw : undefined;

    if (type === 'subagent_announced') {
      const card = this.getOrCreateCard(ownerThreadId, nativeId, {
        ...(title !== undefined ? { title } : {}),
        ...(description !== undefined ? { description } : {}),
        cancelable: cancelable ?? true,
      });
      card.state = 'running';
      card.announced = true;
      return [this.buildAnnounceOrPatchUpdate(card, true)];
    }

    if (type === 'subagent_state_changed') {
      const stateObj = mapSubagentAcpState(payload.state, payload.stopReason, cancelable);
      const card = this.getOrCreateCard(ownerThreadId, nativeId, {
        ...(title !== undefined ? { title } : {}),
        ...(description !== undefined ? { description } : {}),
        cancelable: cancelable ?? (stateObj.state === 'running'),
      });
      card.state = stateObj.state;
      if (stateObj.stopReason !== undefined) card.stopReason = stateObj.stopReason;
      if (!card.announced) {
        card.announced = true;
        return [this.buildAnnounceOrPatchUpdate(card, true)];
      }
      return [this.buildAnnounceOrPatchUpdate(card, false)];
    }

    // subagent_message -> session_message card on parent envelope
    const announce = this.ensureAnnounced(ownerThreadId, nativeId, {
      ...(title !== undefined ? { title } : {}),
      ...(description !== undefined ? { description } : {}),
      cancelable: cancelable ?? true,
    });
    const card = this.getOrCreateCard(ownerThreadId, nativeId);
    const text = textOfMessage(payload.message ?? payload.content ?? payload.text);
    const direction = str(payload.direction) ?? (payload.fromParent === true ? 'parent_to_child' : 'child_to_parent');
    const messageId = str(payload.messageId) ?? `sm_${card.virtualChildId.slice(0, 8)}_${String(++this.msgCounter)}`;
    const fromParent = direction === 'parent_to_child';
    const update: Record<string, unknown> = {
      sessionUpdate: 'session_message',
      messageId,
      senderSessionId: fromParent ? ownerThreadId : card.virtualChildId,
      recipientSessionId: fromParent ? card.virtualChildId : ownerThreadId,
      ...(text.length > 0 ? { content: [{ type: 'text', text }] } : {}),
    };
    return [...announce, { sessionId: ownerThreadId, update }];
  }

  handleCancelMark(sessionId: string): AcpSessionUpdateEnvelope[] {
    const card = this.byVirtualId.get(sessionId);
    if (!card) return [];
    card.state = 'idle';
    card.stopReason = 'cancelled';
    card.cancelable = false;
    return [this.buildAnnounceOrPatchUpdate(card, false)];
  }

  toString(): string {
    return `[SubagentCardTracker cards=${this.byKey.size}]`;
  }
}
