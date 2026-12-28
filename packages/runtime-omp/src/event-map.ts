import type { RuntimeEventType } from '@wb/contracts/runtime-event';

export type RuntimeEventDraft = { type: RuntimeEventType } & Record<string, unknown>;

function isObj(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function nonNegInt(v: unknown, fallback = 0): number {
  return typeof v === 'number' && Number.isInteger(v) && v >= 0 ? v : fallback;
}

function textSummaryFromToolResult(result: unknown): string | undefined {
  if (!isObj(result)) return undefined;
  const content = result.content;
  if (!Array.isArray(content)) return typeof content === 'string' ? content.slice(0, 500) : undefined;
  const texts: string[] = [];
  for (const b of content) {
    if (isObj(b) && b.type === 'text' && typeof b.text === 'string') texts.push(b.text);
  }
  return texts.length ? texts.join('\n').slice(0, 500) : undefined;
}

function partialDeltaText(partialResult: unknown): string | undefined {
  if (!isObj(partialResult) || !Array.isArray(partialResult.content)) return undefined;
  const texts: string[] = [];
  for (const b of partialResult.content) {
    if (isObj(b) && b.type === 'text' && typeof b.text === 'string') texts.push(b.text);
  }
  return texts.length ? texts.join('') : undefined;
}

function toolKindOf(name: string): string | undefined {
  if (name === 'read' || name === 'grep' || name === 'glob' || name === 'find') return 'read';
  if (name === 'edit' || name === 'write' || name === 'ast_edit') return 'edit';
  if (name === 'bash' || name === 'eval') return 'execute';
  return undefined;
}

function extractLastAssistantUsage(msg: unknown): Record<string, unknown> | undefined {
  if (!isObj(msg) || !isObj(msg.usage)) return undefined;
  return msg.usage;
}

/**
 * Maps non-host-call, non-UI-dialog omp RPC frames into canonical RuntimeEvent drafts.
 * `prompt_result` and `session_settled` lifecycle emission is coordinated with SettleTracker in session.ts
 * via `buildTurnCompleted` / `buildSessionSettled` so logical_idle is never reported early.
 */
export class OmpEventMapper {
  private turnCounter = 0;
  private messageCounter = 0;
  private openTurn: { id: string; hasOwnPromptResult: boolean } | null = null;
  private expectPromptTurn = false;
  private pendingInputPreview: string | undefined;
  private lastAssistantMessageId: string | undefined;
  private lastModel: string | undefined;
  private readonly announcedSubagents = new Set<string>();
  private readonly toolInputs = new Map<string, Record<string, unknown>>();

  notePromptSubmitted(inputPreview?: string): void {
    this.expectPromptTurn = true;
    if (inputPreview !== undefined) this.pendingInputPreview = inputPreview.slice(0, 200);
  }

  noteExternalPromptPreview(preview: string): void {
    if (!this.pendingInputPreview) this.pendingInputPreview = preview.slice(0, 200);
  }

  private nextMessageId(): string {
    this.messageCounter += 1;
    return `msg_auto_${this.messageCounter}`;
  }

  private resolveMessageId(frame: Record<string, unknown>, role: string): string {
    const fromFrame = typeof frame.messageId === 'string' && frame.messageId ? frame.messageId : undefined;
    if (role === 'assistant') {
      const id = fromFrame || this.lastAssistantMessageId || this.nextMessageId();
      this.lastAssistantMessageId = id;
      return id;
    }
    return fromFrame || this.nextMessageId();
  }

  private ensureSubagentAnnounced(childId: string, extra?: { title?: string; agentKind?: string }): RuntimeEventDraft[] {
    if (this.announcedSubagents.has(childId)) return [];
    this.announcedSubagents.add(childId);
    return [{
      type: 'subagent_announced',
      childSessionId: childId,
      ...(extra?.title ? { title: extra.title } : {}),
      ...(extra?.agentKind ? { agentKind: extra.agentKind } : {}),
    }];
  }

  buildRuntimeReady(model?: string, mode?: string, extraMeta?: Record<string, unknown>): RuntimeEventDraft {
    return {
      type: 'runtime_ready',
      ...(model ? { model } : {}),
      ...(mode ? { mode } : {}),
      ...(extraMeta ? { _meta: extraMeta } : {}),
    };
  }

  buildTurnCompleted(stopReason: string, nativeTurnId?: string, usage?: Record<string, unknown>, meta?: Record<string, unknown>): RuntimeEventDraft {
    const turnId = nativeTurnId || this.openTurn?.id;
    if (this.openTurn && (!turnId || this.openTurn.id === turnId)) this.openTurn = null;
    return {
      type: 'turn_completed',
      ...(stopReason ? { stopReason } : {}),
      ...(usage ? { usage } : {}),
      ...(turnId ? { nativeTurnId: turnId } : {}),
      ...(meta ? { _meta: meta } : {}),
    };
  }

  buildSessionSettled(reason?: string, meta?: Record<string, unknown>): RuntimeEventDraft {
    return {
      type: 'session_settled',
      ...(reason ? { reason } : {}),
      ...(meta ? { _meta: meta } : {}),
    };
  }

  mapFrame(frame: Record<string, unknown>): RuntimeEventDraft[] {
    const type = String(frame.type || 'unknown');
    switch (type) {
      case 'agent_start': {
        const id = `turn_${++this.turnCounter}`;
        const hasOwnPromptResult = this.expectPromptTurn;
        this.expectPromptTurn = false;
        this.openTurn = { id, hasOwnPromptResult };
        const preview = this.pendingInputPreview;
        this.pendingInputPreview = undefined;
        return [{ type: 'turn_started', nativeTurnId: id, ...(preview ? { inputPreview: preview } : {}) }];
      }

      case 'agent_end': {
        if (this.openTurn && !this.openTurn.hasOwnPromptResult) {
          const turnId = this.openTurn.id;
          this.openTurn = null;
          return [{ type: 'turn_completed', stopReason: 'end_turn', nativeTurnId: turnId }];
        }
        return [];
      }

      case 'message_start': {
        const msg = isObj(frame.message) ? frame.message : {};
        if (msg.role === 'assistant') this.resolveMessageId(frame, 'assistant');
        return [];
      }

      case 'message_update': {
        const msg = isObj(frame.message) ? frame.message : {};
        if (msg.role && msg.role !== 'assistant') return [];
        const evt = isObj(frame.assistantMessageEvent) ? frame.assistantMessageEvent : null;
        if (!evt) return [];
        const kind = String(evt.type || '');
        if (kind !== 'text_delta' && kind !== 'thinking_delta') return [];
        if (typeof evt.delta !== 'string' || evt.delta.length === 0) return [];
        const messageId = this.resolveMessageId(frame, 'assistant');
        return [{
          type: 'message_delta',
          messageId,
          contentIndex: nonNegInt(evt.contentIndex, 0),
          delta: evt.delta,
          channel: kind === 'thinking_delta' ? 'thinking' : 'text',
        }];
      }

      case 'message_end': {
        const msg = isObj(frame.message) ? frame.message : {};
        const role = typeof msg.role === 'string' ? msg.role : 'unknown';
        const messageId = this.resolveMessageId(frame, role);
        let blocks: unknown[];
        if (Array.isArray(msg.content)) blocks = msg.content;
        else if (typeof msg.content === 'string') blocks = [{ type: 'text', text: msg.content }];
        else blocks = [];
        const drafts: RuntimeEventDraft[] = [{ type: 'message_completed', messageId, role, blocks }];
        const usage = extractLastAssistantUsage(msg);
        if (usage && typeof usage.totalTokens === 'number' && usage.totalTokens >= 0) {
          drafts.push({
            type: 'context_usage',
            usedTokens: usage.totalTokens,
            ...(typeof usage.contextWindow === 'number' ? { maxTokens: usage.contextWindow } : {}),
          });
        }
        if (role === 'assistant' && typeof msg.stopReason === 'string' && this.openTurn && !this.openTurn.hasOwnPromptResult) {
          // Wake/continuation turn end: agent_end will also be handled; keep turn_completed at agent_end for clarity.
        }
        return drafts;
      }

      case 'tool_execution_start': {
        const toolCallId = String(frame.toolCallId || '');
        if (!toolCallId) return [];
        const toolName = String(frame.toolName || 'unknown');
        if (isObj(frame.args)) {
          if (this.toolInputs.size >= 2000) {
            const oldest = this.toolInputs.keys().next().value;
            if (oldest !== undefined) this.toolInputs.delete(oldest);
          }
          this.toolInputs.set(toolCallId, frame.args);
        }
        const kind = toolKindOf(toolName);
        return [{
          type: 'tool_started',
          toolCallId,
          toolName,
          ...(kind ? { kind } : {}),
          ...(frame.args !== undefined ? { input: frame.args } : {}),
        }];
      }

      case 'tool_execution_update': {
        const toolCallId = String(frame.toolCallId || '');
        if (!toolCallId) return [];
        const delta = partialDeltaText(frame.partialResult);
        return [{
          type: 'tool_progress',
          toolCallId,
          ...(frame.toolName !== undefined ? { toolName: String(frame.toolName) } : {}),
          ...(frame.partialResult !== undefined ? { progress: frame.partialResult } : {}),
          ...(delta ? { outputDelta: delta } : {}),
        }];
      }

      case 'tool_stream_update': {
        const toolCallId = String(frame.toolCallId || '');
        if (!toolCallId) return [];
        return [{
          type: 'tool_progress',
          toolCallId,
          ...(frame.toolName !== undefined ? { toolName: String(frame.toolName) } : {}),
          ...(frame.update !== undefined ? { progress: frame.update } : {}),
        }];
      }

      case 'tool_execution_end': {
        const toolCallId = String(frame.toolCallId || '');
        if (!toolCallId) return [];
        const toolName = frame.toolName !== undefined ? String(frame.toolName) : undefined;
        const summary = textSummaryFromToolResult(frame.result);
        const resultObj = isObj(frame.result) ? frame.result : undefined;
        const isError = Boolean(frame.isError === true || (resultObj && resultObj.isError === true));
        const details = resultObj && isObj(resultObj.details) ? resultObj.details : undefined;
        const exitCode = details && typeof details.exitCode === 'number' && Number.isInteger(details.exitCode) ? details.exitCode : undefined;
        const args = this.toolInputs.get(toolCallId);
        this.toolInputs.delete(toolCallId);

        const drafts: RuntimeEventDraft[] = [{
          type: 'tool_completed',
          toolCallId,
          ...(toolName ? { toolName } : {}),
          ...(summary ? { outputSummary: summary } : {}),
          isError,
          ...(exitCode !== undefined ? { exitCode } : {}),
        }];
        if ((toolName === 'edit' || toolName === 'write') && args && typeof args.path === 'string' && args.path.length > 0) {
          drafts.push({ type: 'file_change_observed', path: args.path, changeKind: 'modified' });
        }
        return drafts;
      }

      case 'todo_updated':
      case 'todo_reminder': {
        const todos = Array.isArray(frame.phases) ? frame.phases : (Array.isArray(frame.todos) ? frame.todos : []);
        return [{ type: 'todos_updated', todos }];
      }

      case 'goal_updated': {
        return [{
          type: 'plan_updated',
          entries: frame.goal ? [frame.goal] : [],
          _meta: { source: 'goal_updated', state: frame.state ?? null },
        }];
      }

      case 'auto_compaction_start':
      case 'auto_compaction_end':
      case 'manual_compaction_start':
      case 'manual_compaction_end': {
        const resultObj = isObj(frame.result) ? frame.result : undefined;
        const summary = resultObj && typeof resultObj.summary === 'string' ? resultObj.summary : undefined;
        return [{
          type: 'context_compaction',
          ...(summary ? { summary } : {}),
          _meta: { phase: type, aborted: Boolean(frame.aborted), willRetry: Boolean(frame.willRetry), reason: frame.reason ?? null },
        }];
      }

      case 'subagent_lifecycle': {
        const p = isObj(frame.payload) ? frame.payload : {};
        const childId = String(p.sessionFile || p.id || '');
        if (!childId) return [];
        const status = String(p.status || '');
        const drafts = this.ensureSubagentAnnounced(childId, {
          ...(typeof p.description === 'string' && p.description ? { title: p.description } : {}),
          ...(typeof p.agent === 'string' && p.agent ? { agentKind: p.agent } : {}),
        });
        drafts.push({
          type: 'subagent_state_changed',
          childSessionId: childId,
          state: status === 'started' ? 'running' : 'idle',
          cancelable: status === 'started',
        });
        return drafts;
      }

      case 'subagent_progress': {
        const p = isObj(frame.payload) ? frame.payload : {};
        const childId = String(p.sessionFile || `subagent_${String(p.index ?? 0)}`);
        const drafts = this.ensureSubagentAnnounced(childId, {
          ...(typeof p.task === 'string' && p.task ? { title: p.task.slice(0, 120) } : {}),
          ...(typeof p.agent === 'string' && p.agent ? { agentKind: p.agent } : {}),
        });
        drafts.push({ type: 'subagent_message', childSessionId: childId, message: p.progress ?? p.task ?? p });
        return drafts;
      }

      case 'subagent_event': {
        const p = isObj(frame.payload) ? frame.payload : {};
        const childId = String(p.id || '');
        if (!childId) return [];
        const drafts = this.ensureSubagentAnnounced(childId);
        drafts.push({ type: 'subagent_message', childSessionId: childId, message: p.event ?? p });
        return drafts;
      }

      case 'config_update': {
        const m = isObj(frame.model) ? frame.model : undefined;
        const drafts: RuntimeEventDraft[] = [];
        if (m && typeof m.id === 'string') {
          const modelStr = typeof m.provider === 'string' && m.provider ? `${m.provider}/${m.id}` : m.id;
          const prev = this.lastModel;
          this.lastModel = modelStr;
          drafts.push({ type: 'model_changed', model: modelStr, ...(prev && prev !== modelStr ? { previousModel: prev } : {}) });
        }
        if (frame.thinkingLevel !== undefined) {
          drafts.push({ type: 'extension_notice', method: 'thinking_level_changed', payload: { thinkingLevel: frame.thinkingLevel } });
        }
        return drafts;
      }

      case 'model_changed': {
        if (this.lastModel) return [{ type: 'model_changed', model: this.lastModel }];
        return [{ type: 'extension_notice', method: 'model_changed', payload: frame }];
      }

      case 'prompt_result':
      case 'session_settled':
      case 'extension_ui_request':
      case 'host_tool_call':
      case 'host_tool_cancel':
      case 'host_uri_request':
      case 'host_uri_cancel':
      case 'response':
        // Handled by session settle coordinator / host-calls / request multiplexer.
        return [];

      default: {
        const passthroughNoticeTypes = new Set([
          'notice', 'command_output', 'auto_retry_start', 'auto_retry_end',
          'retry_fallback_applied', 'retry_fallback_succeeded', 'extension_error',
          'rpc_frame_error', 'loop_updated', 'queue_update', 'session_info_update',
          'thinking_level_changed', 'todo_auto_clear', 'todo_reminder',
        ]);
        if (passthroughNoticeTypes.has(type)) {
          return [{ type: 'extension_notice', method: type, payload: frame }];
        }
        return [{ type: 'raw_extension_observed', method: type, payload: frame }];
      }
    }
  }
}
