import { SubagentCardTracker } from './subagent-cards.js';
import { buildConfigOptionUpdateNotification, buildSessionConfigOptions } from './config-options.js';
import type { SessionConfigOptionObject } from './config-options.js';
import type { AcpSessionUpdateEnvelope } from './subagent-cards.js';
import type { DomainEventLike } from './session-map.js';
import { textFromContentLike } from './session-map.js';

export type { AcpSessionUpdateEnvelope };
export type AcpSessionNotification = AcpSessionUpdateEnvelope;

const DEFAULT_MAX_TEXT_BYTES = 24 * 1024;
const DEFAULT_MAX_DIFF_BYTES = 32 * 1024;
const DEFAULT_MAX_RAW_JSON_BYTES = 16 * 1024;
const DEFAULT_CONTEXT_WINDOW = 200_000;

export function truncateUtf8(text: string, maxBytes: number): string {
  if (typeof text !== 'string' || text.length === 0 || maxBytes <= 0) return '';
  const buf = Buffer.from(text, 'utf8');
  if (buf.length <= maxBytes) return text;
  const marker = '…[truncated]';
  const markerBytes = Buffer.byteLength(marker, 'utf8');
  const budget = Math.max(0, maxBytes - markerBytes);
  return buf.subarray(0, budget).toString('utf8') + marker;
}

export function sanitizeBoundedJson(value: unknown, maxBytes: number): unknown {
  let json: string;
  try {
    json = JSON.stringify(value) ?? 'null';
  } catch {
    return { __truncated: true, preview: '[unserializable]' };
  }
  if (Buffer.byteLength(json, 'utf8') <= maxBytes) return value;
  return { __truncated: true, bytes: Buffer.byteLength(json, 'utf8'), preview: truncateUtf8(json, Math.max(32, maxBytes)) };
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function str(v: unknown): string | undefined {
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

export function mapAcpToolKindLocal(raw: unknown): string {
  const k = typeof raw === 'string' ? raw.toLowerCase() : '';
  if (k === 'read' || k === 'fs.read') return 'read';
  if (['edit', 'write', 'apply_patch', 'multi_edit'].includes(k)) return 'edit';
  if (k === 'delete') return 'delete';
  if (['move', 'rename'].includes(k)) return 'move';
  if (['grep', 'glob', 'search', 'find'].includes(k)) return 'search';
  if (['bash', 'shell', 'exec', 'execute', 'terminal', 'command'].includes(k)) return 'execute';
  if (['think', 'reason'].includes(k)) return 'think';
  if (['fetch', 'webfetch', 'http'].includes(k)) return 'fetch';
  if (['switch_mode', 'mode'].includes(k)) return 'switch_mode';
  return 'other';
}

export function mapAcpToolStatusLocal(raw: unknown, isError?: boolean): string {
  if (isError === true) return 'failed';
  const s = typeof raw === 'string' ? raw.toLowerCase() : '';
  if (['completed', 'done', 'succeeded', 'success'].includes(s)) return 'completed';
  if (['failed', 'error'].includes(s)) return 'failed';
  if (s === 'pending') return 'pending';
  if (s === 'cancelled') return 'completed';
  return 'in_progress';
}

export interface ToolContentMapLimits {
  maxTextBytes: number;
  maxDiffBytes: number;
}

function toTextContentBlock(raw: unknown, maxTextBytes: number): Record<string, unknown> {
  if (isRecord(raw) && raw.type === 'image' && typeof raw.data === 'string' && typeof raw.mimeType === 'string') {
    return { type: 'image', data: raw.data, mimeType: raw.mimeType };
  }
  const text = isRecord(raw) && typeof raw.text === 'string' ? raw.text : typeof raw === 'string' ? raw : String(raw ?? '');
  return { type: 'text', text: truncateUtf8(text, maxTextBytes) };
}

export function mapToolContentBlocks(raw: unknown, limits: ToolContentMapLimits): Array<Record<string, unknown>> {
  if (!Array.isArray(raw)) return [];
  const out: Array<Record<string, unknown>> = [];
  for (const b of raw) {
    if (typeof b === 'string') {
      if (b.length > 0) out.push({ type: 'content', content: toTextContentBlock(b, limits.maxTextBytes) });
      continue;
    }
    if (!isRecord(b)) continue;
    if (b.type === 'diff' || (typeof b.path === 'string' && ('newText' in b || 'oldText' in b) && b.type !== 'content')) {
      const path = String(b.path ?? '');
      if (!path) continue;
      out.push({
        type: 'diff',
        path,
        oldText: b.oldText === null || b.oldText === undefined ? null : truncateUtf8(String(b.oldText), limits.maxDiffBytes),
        newText: truncateUtf8(String(b.newText ?? ''), limits.maxDiffBytes),
      });
      continue;
    }
    if (b.type === 'terminal' || typeof b.terminalId === 'string') {
      const terminalId = str(b.terminalId);
      if (terminalId) out.push({ type: 'terminal', terminalId });
      continue;
    }
    if (b.type === 'content' && b.content !== undefined) {
      out.push({ type: 'content', content: toTextContentBlock(b.content, limits.maxTextBytes) });
      continue;
    }
    if (b.type === 'text' || typeof b.text === 'string') {
      const tb = toTextContentBlock(b, limits.maxTextBytes);
      if (isRecord(tb) && typeof tb.text === 'string' && tb.text.length === 0) continue;
      out.push({ type: 'content', content: tb });
    }
  }
  return out;
}

function textFromBlocksLike(payload: Record<string, unknown>): string {
  const direct = str(payload.text) ?? str(payload.delta);
  if (direct !== undefined) return direct;
  const a = textFromContentLike(payload.blocks);
  if (a) return a;
  const b = textFromContentLike(payload.content);
  if (b) return b;
  return typeof payload.content === 'string' ? payload.content : '';
}

function normalizePlanEntries(p: Record<string, unknown>) {
  const list = Array.isArray(p.entries) ? p.entries : Array.isArray(p.todos) ? p.todos : [];
  return list.slice(0, 200).map((e) => {
    const r = isRecord(e) ? e : {};
    const pr = typeof r.priority === 'string' && ['high', 'medium', 'low'].includes(r.priority) ? r.priority : 'medium';
    const stRaw = typeof r.status === 'string' ? r.status.toLowerCase() : '';
    const st = stRaw === 'completed' || stRaw === 'done'
      ? 'completed'
      : stRaw === 'in_progress' || stRaw === 'in-progress' || stRaw === 'running' ? 'in_progress' : 'pending';
    return {
      content: str(r.content) ?? str(r.text) ?? str(r.title) ?? '',
      priority: pr,
      status: st,
    };
  });
}

function mapCompactionStatus(raw: unknown): string {
  const s = typeof raw === 'string' ? raw.toLowerCase() : '';
  if (s === 'in_progress' || s === 'running' || s === 'started' || s === 'compacting') return 'in_progress';
  if (s === 'failed' || s === 'error') return 'failed';
  if (s === 'cancelled') return 'cancelled';
  return 'completed';
}

export interface CanonicalMapperOptions {
  maxTextBytes?: number;
  maxDiffBytes?: number;
  maxRawJsonBytes?: number;
  subagentTracker?: SubagentCardTracker;
  defaultContextWindowSize?: number;
}

export class CanonicalEventMapper {
  readonly subagentTracker: SubagentCardTracker;
  private readonly maxTextBytes: number;
  private readonly maxDiffBytes: number;
  private readonly maxRawJsonBytes: number;
  private readonly defaultWindowSize: number;
  private readonly lastTextMessageId = new Map<string, string>();
  private readonly lastThoughtMessageId = new Map<string, string>();
  private readonly lastUsage = new Map<string, { used: number; size: number }>();

  constructor(options: CanonicalMapperOptions = {}) {
    this.subagentTracker = options.subagentTracker ?? new SubagentCardTracker();
    this.maxTextBytes = options.maxTextBytes ?? DEFAULT_MAX_TEXT_BYTES;
    this.maxDiffBytes = options.maxDiffBytes ?? DEFAULT_MAX_DIFF_BYTES;
    this.maxRawJsonBytes = options.maxRawJsonBytes ?? DEFAULT_MAX_RAW_JSON_BYTES;
    this.defaultWindowSize = options.defaultContextWindowSize ?? DEFAULT_CONTEXT_WINDOW;
  }

  map(event: DomainEventLike | Record<string, unknown>, opts: { threadId?: string } = {}): AcpSessionNotification[] {
    if (!isRecord(event)) return [];
    const threadId = opts.threadId ?? str(event.threadId) ?? str(event.sessionId) ?? 'unknown-session';
    const payload = isRecord(event.payload) ? { ...event, ...event.payload } : event;
    const type = str(event.type) === 'runtime_event' || str(event.type) === 'domain_event'
      ? str(payload.runtimeType) ?? str(event.type) ?? ''
      : str(event.type) ?? str(payload.runtimeType) ?? '';

    if (type === 'subagent_announced' || type === 'subagent_state_changed' || type === 'subagent_message' ||
        payload.runtimeType === 'subagent_announced' || payload.runtimeType === 'subagent_state_changed' || payload.runtimeType === 'subagent_message') {
      return this.subagentTracker.applyLifecycleEvent(threadId, type, payload);
    }

    const nativeChildId = str(payload.childSessionId) ?? str(payload.subagentId);
    let outerSessionId = threadId;
    const preFrames: AcpSessionNotification[] = [];
    if (nativeChildId) {
      const childTitleHint = str(payload.agentKind);
      const announceHints: { title?: string } = {};
      if (childTitleHint !== undefined) announceHints.title = childTitleHint;
      preFrames.push(...this.subagentTracker.ensureAnnounced(threadId, nativeChildId, announceHints));
      const card = this.subagentTracker.getOrCreateCard(threadId, nativeChildId);
      outerSessionId = card.virtualChildId;
    }

    const contentFrames = this.mapContent(type, payload, outerSessionId, event);
    return [...preFrames, ...contentFrames];
  }

  private messageIdFor(map: Map<string, string>, key: string, provided?: string): string {
    if (provided && provided.length > 0) {
      map.set(key, provided);
      return provided;
    }
    const cur = map.get(key);
    if (cur) return cur;
    const created = `msg_${key.slice(0, 16)}_${this.lastTextMessageId.size + this.lastThoughtMessageId.size + 1}_${Math.random().toString(36).slice(2, 6)}`;
    map.set(key, created);
    return created;
  }

  private toolContentField(p: Record<string, unknown>): Array<Record<string, unknown>> | undefined {
    const limits = { maxTextBytes: this.maxTextBytes, maxDiffBytes: this.maxDiffBytes };
    const fromArr = mapToolContentBlocks(p.content, limits);
    if (fromArr.length > 0) return fromArr;
    if (isRecord(p.diff)) {
      const diffBlocks = mapToolContentBlocks([{ ...p.diff, type: 'diff' }], limits);
      if (diffBlocks.length > 0) return diffBlocks;
    }
    if (typeof p.terminalId === 'string' && p.terminalId.length > 0) {
      return [{ type: 'terminal', terminalId: p.terminalId }];
    }
    const text = str(p.outputSummary) ?? str(p.summary) ?? str(p.delta);
    if (text !== undefined) {
      return [{ type: 'content', content: { type: 'text', text: truncateUtf8(text, this.maxTextBytes) } }];
    }
    return undefined;
  }

  private mapContent(type: string, p: Record<string, unknown>, sessionId: string, rawEv: Record<string, unknown>): AcpSessionNotification[] {
    switch (type) {
      case 'message_delta': {
        const channel = p.channel === 'thinking' || p.channel === 'thought' ? 'thought' : 'text';
        const text = truncateUtf8(str(p.delta) ?? str(p.text) ?? '', this.maxTextBytes);
        if (!text) return [];
        const map = channel === 'thought' ? this.lastThoughtMessageId : this.lastTextMessageId;
        const mid = this.messageIdFor(map, `${sessionId}:${channel}`, str(p.messageId));
        return [{ sessionId, update: { sessionUpdate: channel === 'thought' ? 'agent_thought_chunk' : 'agent_message_chunk', messageId: mid, content: { type: 'text', text } } }];
      }
      case 'message_completed': {
        const text = truncateUtf8(textFromBlocksLike(p), this.maxTextBytes);
        if (!text) return [];
        const role = str(p.role) ?? 'assistant';
        if (role === 'user') {
          return [{ sessionId, update: { sessionUpdate: 'user_message_chunk', ...(str(p.messageId) !== undefined ? { messageId: str(p.messageId) } : {}), content: { type: 'text', text } } }];
        }
        const mid = this.messageIdFor(this.lastTextMessageId, `${sessionId}:text`, str(p.messageId));
        return [{ sessionId, update: { sessionUpdate: 'agent_message_chunk', messageId: mid, content: { type: 'text', text } } }];
      }
      case 'tool_started': {
        const toolCallId = str(p.toolCallId) ?? str(p.id) ?? str(rawEv.eventId) ?? 'tool-unknown';
        const content = this.toolContentField(p);
        return [
          {
            sessionId,
            update: {
              sessionUpdate: 'tool_call',
              toolCallId,
              title: truncateUtf8(str(p.toolName) ?? str(p.title) ?? 'tool', 256),
              kind: mapAcpToolKindLocal(p.kind ?? p.toolKind ?? p.toolName),
              status: mapAcpToolStatusLocal(p.status ?? 'in_progress', p.isError === true),
              ...(p.input !== undefined ? { rawInput: sanitizeBoundedJson(p.input, this.maxRawJsonBytes) } : {}),
              ...(content !== undefined ? { content } : {}),
            },
          },
        ];
      }
      case 'tool_progress': {
        const toolCallId = str(p.toolCallId) ?? str(p.id) ?? 'tool-unknown';
        const content = this.toolContentField(p);
        return [
          {
            sessionId,
            update: {
              sessionUpdate: 'tool_call_update',
              toolCallId,
              status: 'in_progress',
              ...(content !== undefined ? { content } : {}),
            },
          },
        ];
      }
      case 'tool_completed': {
        const toolCallId = str(p.toolCallId) ?? str(p.id) ?? 'tool-unknown';
        const content = this.toolContentField(p);
        const rawOut = p.rawOutput !== undefined ? p.rawOutput : p.output;
        return [
          {
            sessionId,
            update: {
              sessionUpdate: 'tool_call_update',
              toolCallId,
              status: mapAcpToolStatusLocal(p.status ?? (p.isError === true ? 'failed' : 'completed'), p.isError === true),
              ...(content !== undefined ? { content } : {}),
              ...(rawOut !== undefined ? { rawOutput: sanitizeBoundedJson(rawOut, this.maxRawJsonBytes) } : {}),
            },
          },
        ];
      }
      case 'plan_updated':
      case 'todos_updated': {
        return [{ sessionId, update: { sessionUpdate: 'plan', entries: normalizePlanEntries(p) } }];
      }
      case 'context_usage': {
        const used = typeof p.usedTokens === 'number' ? Math.max(0, Math.floor(p.usedTokens)) : typeof p.used === 'number' ? Math.max(0, Math.floor(p.used)) : 0;
        const size = typeof p.maxTokens === 'number' && p.maxTokens > 0 ? Math.floor(p.maxTokens) : this.lastUsage.get(sessionId)?.size ?? this.defaultWindowSize;
        this.lastUsage.set(sessionId, { used, size });
        return [{ sessionId, update: { sessionUpdate: 'usage_update', used, size } }];
      }
      case 'cost_updated': {
        const scope = str(p.scopeKind) ?? 'root';
        const amountRaw = typeof p.costAmount === 'number' ? p.costAmount : Number(p.costAmount ?? 0);
        const amount = Number.isFinite(amountRaw) && amountRaw >= 0 ? amountRaw : 0;
        const currency = str(p.currency) ?? 'USD';
        const u = this.lastUsage.get(sessionId) ?? { used: 0, size: this.defaultWindowSize };
        if (scope === 'child') {
          // Child cost goes to child outer sessionId only, never added to parent root cost
          return [
            {
              sessionId,
              update: {
                sessionUpdate: 'usage_update',
                used: u.used,
                size: u.size,
                cost: { amount, currency },
              },
              _meta: { costScope: 'child' },
            },
          ];
        }
        return [
          {
            sessionId,
            update: {
              sessionUpdate: 'usage_update',
              used: u.used,
              size: u.size,
              cost: { amount, currency },
            },
            _meta: { costScope: 'root' },
          },
        ];
      }
      case 'context_compaction': {
        const compactionId = str(p.compactionId) ?? `cmp_${str(rawEv.eventId) ?? String(p.nativeSeq ?? Date.now())}`;
        const summary = str(p.summary);
        return [
          {
            sessionId,
            update: {
              sessionUpdate: 'compaction_update',
              compactionId,
              status: mapCompactionStatus(p.status),
              ...(summary !== undefined ? { summary: [{ type: 'text', text: truncateUtf8(summary, this.maxTextBytes) }] } : {}),
            },
          },
        ];
      }
      case 'config_option_update': {
        if (Array.isArray(p.configOptions) && p.configOptions.length > 0) {
          return [buildConfigOptionUpdateNotification(sessionId, p.configOptions as SessionConfigOptionObject[])];
        }
        const cfgModel = str(p.model);
        const cfgMode = str(p.mode);
        const opts = buildSessionConfigOptions({ ...(cfgModel !== undefined ? { model: cfgModel } : {}), ...(cfgMode !== undefined ? { mode: cfgMode } : {}) });
        if (opts.length > 0) return [buildConfigOptionUpdateNotification(sessionId, opts)];
        return [];
      }
      case 'model_changed':
      case 'mode_changed': {
        const title = type === 'model_changed' ? 'Model changed' : 'Mode changed';
        const val = type === 'model_changed' ? str(p.model) : str(p.mode);
        return [
          {
            sessionId,
            update: {
              sessionUpdate: 'notice',
              severity: 'info',
              title,
              ...(val !== undefined ? { description: truncateUtf8(val, 512) } : {}),
            },
          },
        ];
      }
      case 'extension_notice': {
        const sev = p.severity === 'warning' || p.severity === 'error' ? p.severity : 'info';
        const title = str(p.title) ?? str(p.method) ?? 'Extension notice';
        const desc = typeof p.description === 'string' ? p.description : p.payload !== undefined ? JSON.stringify(sanitizeBoundedJson(p.payload, 4096)) : undefined;
        return [
          {
            sessionId,
            update: {
              sessionUpdate: 'notice',
              severity: sev,
              title: truncateUtf8(title, 256),
              ...(desc !== undefined ? { description: truncateUtf8(desc, 4096) } : {}),
            },
          },
        ];
      }
      default:
        return [];
    }
  }
}

export function mapRuntimeEventToAcp(
  event: DomainEventLike | Record<string, unknown>,
  opts: { threadId?: string; mapper?: CanonicalEventMapper } = {}
): AcpSessionNotification[] {
  const mapper = opts.mapper ?? new CanonicalEventMapper();
  const mapOpts: { threadId?: string } = {};
  if (opts.threadId !== undefined) mapOpts.threadId = opts.threadId;
  return mapper.map(event, mapOpts);
}

export async function routeSubagentAwareSessionCancel(
  params: unknown,
  deps: {
    tracker: SubagentCardTracker;
    cancelSubagentRpc: (rpcPayload: { type: 'cancel_subagent'; subagentId: string }) => Promise<unknown> | unknown;
    interruptMainThread: (threadId: string) => Promise<unknown> | unknown;
  }
): Promise<{ kind: 'subagent' | 'main'; threadId: string; updates: AcpSessionNotification[] }> {
  const p = isRecord(params) ? params : {};
  const sessionId = str(p.sessionId);
  if (!sessionId) throw new Error('session/cancel requires sessionId');
  const target = deps.tracker.lookupCancelTarget(sessionId);
  if (target.kind === 'subagent') {
    await deps.cancelSubagentRpc({ type: 'cancel_subagent', subagentId: target.nativeSubagentId });
    const updates = deps.tracker.handleCancelMark(target.virtualChildId);
    return { kind: 'subagent', threadId: target.ownerThreadId, updates };
  }
  await deps.interruptMainThread(target.threadId);
  return { kind: 'main', threadId: target.threadId, updates: [] };
}
