import type { SessionUpdate } from '@agentclientprotocol/sdk';
import {
  registerAcpSessionExtension,
  type AcpSessionControlPort,
  type AcpSessionRuntimeContext,
  type RuntimeEventDraft,
} from './session.js';
import {
  getSubagentTableForBinding,
  SubagentTable,
} from './subagents.js';
import { getTurnTrackerForBinding, TurnTracker } from './turn-tracker.js';
import './steering.js';

function scheduleRelease(tracker: TurnTracker): void {
  queueMicrotask(() => { tracker.tryReleaseIfIdle(); });
}

function syncTrackerFromTable(table: SubagentTable, tracker: TurnTracker): void {
  const currentIds = new Set<string>();
  for (const child of table.getChildren()) {
    currentIds.add(child.childSessionId);
    tracker.upsertChildState(child.childSessionId, child.state);
  }
  for (const prevId of tracker.childIdsSnapshot()) {
    if (!currentIds.has(prevId)) tracker.removeChild(prevId);
  }
}

function extractTextFromContent(content: unknown): string {
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) {
    const parts: string[] = [];
    for (const item of content) {
      if (item && typeof item === 'object') {
        const r = item as Record<string, unknown>;
        if (typeof r.text === 'string') parts.push(r.text);
        else if (r.content && typeof r.content === 'object' && typeof (r.content as { text?: unknown }).text === 'string') parts.push((r.content as { text: string }).text);
      }
    }
    return parts.join('');
  }
  if (content && typeof content === 'object' && typeof (content as { text?: unknown }).text === 'string') return (content as { text: string }).text;
  return '';
}

function extractNumber(v: unknown): number | undefined {
  return typeof v === 'number' && Number.isFinite(v) ? v : undefined;
}

/**
 * Extracts root-only cost amount from usage/cost update payload. Never sums child cost into root.
 */
export function extractRootCostAmount(u: Record<string, unknown>, isChild: boolean): number | null {
  if (isChild) return null;
  const costObj = u.cost && typeof u.cost === 'object' ? (u.cost as Record<string, unknown>) : undefined;
  const direct = extractNumber(u.costAmount) ?? extractNumber(costObj?.amount) ?? extractNumber(costObj?.totalCostUsd) ?? extractNumber(u.totalCostUsd);
  return direct !== undefined && direct >= 0 ? direct : null;
}

/**
 * Full SessionUpdate branch mapper. Returns null to delegate to session.ts built-in mapping for branches
 * that maintain internal turn text accumulation / config state / root context_usage bookkeeping.
 */
export function mapSessionUpdateToEvents(
  update: SessionUpdate,
  sctx: AcpSessionRuntimeContext,
  deps: { table: SubagentTable; tracker: TurnTracker },
): RuntimeEventDraft[] | null {
  const u = update as unknown as Record<string, unknown>;
  const kind = typeof u.sessionUpdate === 'string' ? u.sessionUpdate : '';
  const { table, tracker } = deps;

  // Inner sessionId on update carrying child traffic (non-root)
  const innerSid = typeof u.sessionId === 'string' ? u.sessionId : undefined;
  const isChildInner = Boolean(innerSid && innerSid !== sctx.nativeSessionId && (table.isKnownChild(innerSid) || kind === 'subagent_update'));

  // Cost accounting: ONLY root session cost is mapped to cost_updated (scopeKind:'root'); child cost never added.
  if (kind === 'usage_update' || kind === 'cost_update' || kind === 'cost_updated') {
    const rootCost = extractRootCostAmount(u, isChildInner);
    if (rootCost !== null) {
      sctx.emit({
        type: 'cost_updated',
        costAmount: rootCost,
        currency: typeof u.currency === 'string' ? u.currency : 'USD',
        isEstimated: u.isEstimated === true,
        scopeKind: 'root',
      });
    }
    if (kind === 'usage_update') {
      if (isChildInner) {
        if (innerSid) {
          for (const d of table.handleChildSessionTraffic(innerSid, { sessionUpdate: 'usage', used: u.used, size: u.size }, sctx.isReplaying)) sctx.emit(d);
        }
        return [];
      }
      scheduleRelease(tracker);
      return null; // built-in maps context_usage correctly
    }
    return [];
  }

  if (kind === 'subagent_update') {
    const drafts = table.handleStandardSubagentUpdate(u, sctx.isReplaying);
    scheduleRelease(tracker);
    return drafts;
  }

  if (kind === 'session_message' || kind === 'session_message_chunk') {
    const routes = (sctx.pipelineState.__msgRoutes ??= new Map<string, string>()) as Map<string, string>;
    let targetSid = typeof (u.sessionId ?? u.recipientSessionId ?? u.senderSessionId ?? u.targetSessionId) === 'string'
      ? String(u.sessionId ?? u.recipientSessionId ?? u.senderSessionId ?? u.targetSessionId)
      : '';
    if (!targetSid && typeof u.messageId === 'string') targetSid = routes.get(u.messageId) ?? '';
    if (targetSid && typeof u.messageId === 'string') routes.set(u.messageId, targetSid);
    if (!targetSid || targetSid === sctx.nativeSessionId) {
      const txt = extractTextFromContent(u.content ?? u.message);
      return txt ? [{ type: 'message_delta', messageId: String(u.messageId ?? `${sctx.nativeSessionId}_sm`), contentIndex: 0, delta: txt, channel: 'text' }] : [];
    }
    const inner = (u.update && typeof u.update === 'object' ? u.update : { sessionUpdate: 'message', content: u.content ?? u.message ?? u }) as Record<string, unknown>;
    const drafts = table.handleChildSessionTraffic(targetSid, inner, sctx.isReplaying);
    scheduleRelease(tracker);
    return drafts;
  }

  // Root vs child direct update traffic (when caller passes update with explicit child sessionId)
  if (innerSid && innerSid !== sctx.nativeSessionId && table.isKnownChild(innerSid)) {
    const drafts = table.handleChildSessionTraffic(innerSid, u, sctx.isReplaying);
    scheduleRelease(tracker);
    return drafts;
  }

  switch (kind) {
    case 'agent_message_chunk':
    case 'agent_thought_chunk':
    case 'user_message_chunk':
      return null; // delegate to session.ts turn text accumulator & delta emitter
    case 'config_option_update':
    case 'current_mode_update':
      return null; // delegate to session.ts state + confirmation waiter maintenance
    case 'tool_call': {
      const rootDraft: RuntimeEventDraft | null = typeof u.toolCallId === 'string' && u.toolCallId
        ? {
            type: 'tool_started',
            toolCallId: u.toolCallId,
            toolName: (typeof u.name === 'string' && u.name) || (typeof u.title === 'string' && u.title) || 'tool',
            ...(typeof u.kind === 'string' ? { kind: u.kind } : {}),
            ...(u.rawInput !== undefined ? { input: u.rawInput } : {}),
          }
        : null;
      const childDrafts = table.applyToolCardUpdate(u, sctx.isReplaying);
      scheduleRelease(tracker);
      if (childDrafts.length > 0) {
        // Root tool card plus canonical child events (child subagent_announced precedes any child traffic)
        return [...(rootDraft ? [rootDraft] : []), ...childDrafts];
      }
      return rootDraft ? [rootDraft] : [];
    }
    case 'tool_call_update': {
      const tcId = typeof u.toolCallId === 'string' ? u.toolCallId : '';
      if (!tcId) return [];
      const status = typeof u.status === 'string' ? u.status : '';
      const childDrafts = table.applyToolCardUpdate(u, sctx.isReplaying);
      let rootDrafts: RuntimeEventDraft[] = [];
      if (status === 'completed' || status === 'failed') {
        const summary = extractTextFromContent(u.content ?? u.rawOutput);
        rootDrafts = [{
          type: 'tool_completed',
          toolCallId: tcId,
          isError: status === 'failed',
          ...(summary ? { outputSummary: summary.slice(0, 4096) } : {}),
        }];
      } else {
        const outText = extractTextFromContent(u.content);
        if (outText || status) rootDrafts = [{ type: 'tool_progress', toolCallId: tcId, ...(outText ? { outputDelta: outText } : {}), ...(status ? { progress: { status } } : {}) }];
      }
      scheduleRelease(tracker);
      if (childDrafts.length > 0) return [...rootDrafts, ...childDrafts];
      return rootDrafts;
    }
    case 'plan':
      return [{ type: 'plan_updated', entries: Array.isArray(u.entries) ? u.entries : [] }];
    case 'compaction':
    case 'compaction_update':
    case 'context_compaction': {
      const summaryText = typeof u.summary === 'string' ? u.summary : extractTextFromContent(u.summary);
      const summary = summaryText || (typeof u.error === 'string' ? u.error : undefined);
      return [{ type: 'context_compaction', ...(summary !== undefined ? { summary } : {}), ...(extractNumber(u.tokensBefore) !== undefined ? { tokensBefore: extractNumber(u.tokensBefore)! } : {}), ...(extractNumber(u.tokensAfter) !== undefined ? { tokensAfter: extractNumber(u.tokensAfter)! } : {}) }];
    }
    case 'compaction_summary_chunk': {
      return [{ type: 'context_compaction', summary: extractTextFromContent(u.content) }];
    }
    case 'notice': {
      const title = typeof u.title === 'string' ? u.title : '';
      const desc = typeof u.description === 'string' ? u.description : (typeof u.message === 'string' ? u.message : '');
      return [{ type: 'extension_notice', method: 'session/notice', payload: { severity: u.severity ?? u.level ?? 'info', title, description: desc } }];
    }
    case 'session_info_update': {
      return [{ type: 'extension_notice', method: 'session/session_info_update', payload: { title: u.title ?? null } }];
    }
    case 'available_commands_update':
      return [];
    default:
      return null;
  }
}

export interface HandleSessionNotificationExtrasOptions {
  table: SubagentTable;
  tracker: TurnTracker;
  nativeSessionId: string;
}

/**
 * Handles a full SessionNotification including outer params.sessionId (useful for replayers and tests
 * where child updates arrive with outer sessionId = childSessionId).
 */
export function mapSessionNotificationParams(
  params: { sessionId: string; update: SessionUpdate },
  isReplay: boolean,
  opts: HandleSessionNotificationExtrasOptions,
): RuntimeEventDraft[] {
  const u = params.update as unknown as Record<string, unknown>;
  if (params.sessionId && params.sessionId !== opts.nativeSessionId) {
    const drafts = opts.table.handleChildSessionTraffic(params.sessionId, u, isReplay);
    return drafts;
  }
  const fakeCtx: AcpSessionRuntimeContext = {
    nativeSessionId: opts.nativeSessionId,
    bindingId: 'notification-map',
    isReplaying: isReplay,
    pipelineState: {},
    configOptions: [],
    emit: () => {},
  };
  return mapSessionUpdateToEvents(params.update, fakeCtx, { table: opts.table, tracker: opts.tracker }) ?? [];
}

function getWiredDeps(bindingId: string, nativeSessionId: string): { table: SubagentTable; tracker: TurnTracker } {
  const table = getSubagentTableForBinding(bindingId, nativeSessionId);
  const tracker = getTurnTrackerForBinding(bindingId);
  table.setChangeListener(() => {
    syncTrackerFromTable(table, tracker);
    // Emit canonical child drafts synchronously first, then release logical settle in a microtask so
    // session_settled always follows subagent_state_changed(idle) in canonical nativeSeq order.
    scheduleRelease(tracker);
  });
  return { table, tracker };
}

export function installAcpEventMapExtension(): void {
  registerAcpSessionExtension('event-map', {
    onSessionUpdate(update, sctx) {
      const { table, tracker } = getWiredDeps(sctx.bindingId, sctx.nativeSessionId);
      return mapSessionUpdateToEvents(update, sctx, { table, tracker });
    },
    onExtensionNotification(method, params, sctx) {
      const p = (params && typeof params === 'object' ? params : {}) as Record<string, unknown>;
      const looksSubagent = /subagent/i.test(method) || (typeof p.sessionUpdate === 'string' && p.sessionUpdate === 'subagent_update');
      if (!looksSubagent) return false;
      const { table, tracker } = getWiredDeps(sctx.bindingId, sctx.nativeSessionId);
      const payload = (p.update && typeof p.update === 'object' ? p.update : p) as Record<string, unknown>;
      const drafts = table.handleStandardSubagentUpdate({ sessionUpdate: 'subagent_update', ...payload }, sctx.isReplaying);
      for (const d of drafts) sctx.emit(d);
      scheduleRelease(tracker);
      return true;
    },
    onSessionOpened(_method, _result, ctrl: AcpSessionControlPort) {
      const { table, tracker } = getWiredDeps(ctrl.bindingId, ctrl.nativeSessionId);
      table.bindControlPort(ctrl);
      tracker.resetForSessionReload();
      syncTrackerFromTable(table, tracker);
    },
    onPromptSettled(_stopReason, ctrl: AcpSessionControlPort) {
      // Sync all discovered child session ids into handle outbound guard before releasing turn settle
      const table = getSubagentTableForBinding(ctrl.bindingId, ctrl.nativeSessionId);
      for (const id of table.getChildIds()) ctrl.markChildSession(id);
    },
  });
}

installAcpEventMapExtension();
