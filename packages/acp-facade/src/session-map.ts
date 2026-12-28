import type { McpServerSpec } from '@wb/contracts/agent';

export interface DomainEventLike {
  eventId?: string | undefined;
  seq?: number | undefined;
  type: string;
  payload?: Record<string, unknown> | undefined;
  threadId?: string | undefined;
  occurredAt?: number | undefined;
}

export interface SessionNotificationFrame {
  sessionId: string;
  update: Record<string, unknown>;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function str(v: unknown): string | undefined {
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

export function mapAcpMcpServersToCore(raw: unknown): McpServerSpec[] {
  if (!Array.isArray(raw)) return [];
  const out: McpServerSpec[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    const name = str(item.name);
    if (!name) continue;
    if (typeof item.url === 'string' && item.url.length > 0) {
      const headers = kvPairsToRecord(item.headers);
      out.push({
        name,
        type: 'http',
        url: item.url,
        ...(Object.keys(headers).length > 0 ? { headers } : {}),
      });
      continue;
    }
    if (typeof item.command === 'string' && item.command.length > 0) {
      const env = kvPairsToRecord(item.env);
      out.push({
        name,
        type: 'stdio',
        command: item.command,
        args: Array.isArray(item.args) ? item.args.filter((a): a is string => typeof a === 'string') : [],
        ...(Object.keys(env).length > 0 ? { env } : {}),
      });
    }
  }
  return out;
}

function kvPairsToRecord(v: unknown): Record<string, string> {
  const out: Record<string, string> = {};
  if (Array.isArray(v)) {
    for (const e of v) {
      if (isRecord(e) && typeof e.name === 'string' && typeof e.value === 'string') out[e.name] = e.value;
    }
  } else if (isRecord(v)) {
    for (const [k, val] of Object.entries(v)) {
      if (typeof val === 'string') out[k] = val;
    }
  }
  return out;
}

export function summarizeMcpServersSafe(raw: unknown): { count: number; names: string[]; types: string[] } {
  if (!Array.isArray(raw)) return { count: 0, names: [], types: [] };
  const names: string[] = [];
  const types: string[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    if (typeof item.name === 'string') names.push(item.name.slice(0, 80));
    types.push(item.type === 'http' || item.url ? 'http' : 'stdio');
  }
  return { count: names.length, names, types };
}

export function textFromContentLike(input: unknown): string {
  if (typeof input === 'string') return input;
  if (!Array.isArray(input)) return '';
  const parts: string[] = [];
  for (const b of input) {
    if (typeof b === 'string') parts.push(b);
    else if (isRecord(b) && typeof b.text === 'string') parts.push(b.text);
  }
  return parts.join('');
}

export function extractEventText(payload: Record<string, unknown>): string {
  const direct = str(payload.text) ?? str(payload.delta);
  if (direct !== undefined) return direct;
  const fromBlocks = textFromContentLike(payload.blocks);
  if (fromBlocks) return fromBlocks;
  const fromContent = textFromContentLike(payload.content);
  if (fromContent) return fromContent;
  return typeof payload.content === 'string' ? payload.content : '';
}

function mapAcpToolKind(raw: unknown): string {
  const k = typeof raw === 'string' ? raw.toLowerCase() : '';
  if (['read', 'fs.read', 'grep', 'glob', 'search'].includes(k)) return k === 'search' || k === 'grep' || k === 'glob' ? 'search' : 'read';
  if (['edit', 'write', 'apply_patch', 'multi_edit', 'delete'].includes(k)) return k === 'delete' ? 'delete' : 'edit';
  if (['bash', 'shell', 'exec', 'execute', 'terminal', 'command'].includes(k)) return 'execute';
  if (['think', 'reason'].includes(k)) return 'think';
  if (['fetch', 'webfetch'].includes(k)) return 'fetch';
  if (['move', 'rename'].includes(k)) return 'move';
  return 'other';
}

function mapToolStatus(raw: unknown, isError?: boolean): string {
  if (isError === true) return 'failed';
  const s = typeof raw === 'string' ? raw.toLowerCase() : '';
  if (s === 'completed' || s === 'done' || s === 'succeeded' || s === 'success') return 'completed';
  if (s === 'failed' || s === 'error') return 'failed';
  if (s === 'pending') return 'pending';
  return 'in_progress';
}

function normalizePlanPriority(v: unknown): string {
  const s = typeof v === 'string' ? v.toLowerCase() : '';
  if (s === 'high' || s === 'medium' || s === 'low') return s;
  return 'medium';
}

function normalizePlanStatus(v: unknown): string {
  const s = typeof v === 'string' ? v.toLowerCase() : '';
  if (s === 'completed' || s === 'done') return 'completed';
  if (s === 'in_progress' || s === 'in-progress' || s === 'running' || s === 'active') return 'in_progress';
  return 'pending';
}

const NOISE_DOMAIN_TYPES = new Set([
  'run_status_changed',
  'run_started',
  'run_paused',
  'run_resumed',
  'binding_opened',
  'binding_state_changed',
  'binding_closed',
  'prompt_queued',
  'prompt_delivered',
  'prompt_uncertain',
  'prompt_superseded',
  'delivery_prepared',
  'delivery_sent',
  'delivery_delivered',
  'delivery_uncertain',
  'delivery_superseded',
  'budget_reserved',
  'budget_spent',
  'budget_warning',
  'permission_requested',
  'user_input_requested',
  'request_resolved',
  'gate_opened',
  'gate_resolved',
  'gate_expired',
  'gate_cancelled',
  'turn_started',
  'turn_completed',
  'turn_failed',
  'session_settled',
]);

export function mapDomainEventToSessionUpdates(ev: DomainEventLike, acpSessionId: string): SessionNotificationFrame[] {
  const p = ev.payload ?? {};
  const type = ev.type;
  if (NOISE_DOMAIN_TYPES.has(type)) return [];

  if (type === 'prompt_sent' || type === 'user_message' || type === 'user_message_chunk') {
    const text = extractEventText(p);
    if (!text) return [];
    return [{ sessionId: acpSessionId, update: { sessionUpdate: 'user_message_chunk', content: { type: 'text', text } } }];
  }

  if (type === 'message_completed') {
    const text = extractEventText(p);
    if (!text) return [];
    const role = typeof p.role === 'string' ? p.role : 'assistant';
    const sessionUpdate = role === 'user' ? 'user_message_chunk' : role === 'thought' || role === 'thinking' ? 'agent_thought_chunk' : 'agent_message_chunk';
    return [{ sessionId: acpSessionId, update: { sessionUpdate, content: { type: 'text', text } } }];
  }

  if (type === 'message_delta') {
    const text = str(p.delta) ?? str(p.text);
    if (!text) return [];
    const channel = p.channel === 'thinking' ? 'agent_thought_chunk' : 'agent_message_chunk';
    return [{ sessionId: acpSessionId, update: { sessionUpdate: channel, content: { type: 'text', text } } }];
  }

  if (type === 'tool_started') {
    const toolCallId = str(p.toolCallId) ?? str(p.id) ?? ev.eventId ?? 'unknown-tool';
    return [
      {
        sessionId: acpSessionId,
        update: {
          sessionUpdate: 'tool_call',
          toolCallId,
          title: str(p.toolName) ?? str(p.title) ?? 'tool',
          kind: mapAcpToolKind(p.kind ?? p.toolKind ?? p.toolName),
          status: mapToolStatus(p.status, p.isError === true ? true : undefined),
          ...(p.input !== undefined ? { rawInput: p.input } : {}),
        },
      },
    ];
  }

  if (type === 'tool_completed' || type === 'tool_progress') {
    const toolCallId = str(p.toolCallId) ?? str(p.id) ?? ev.eventId ?? 'unknown-tool';
    const isProgress = type === 'tool_progress';
    const text = str(p.outputSummary) ?? str(p.delta) ?? str(p.summary);
    return [
      {
        sessionId: acpSessionId,
        update: {
          sessionUpdate: 'tool_call_update',
          toolCallId,
          status: isProgress ? 'in_progress' : mapToolStatus(p.status, p.isError === true),
          ...(text
            ? { content: [{ type: 'content', content: { type: 'text', text } }] }
            : {}),
        },
      },
    ];
  }

  if (type === 'plan_updated' || type === 'todos_updated') {
    const rawEntries = Array.isArray(p.entries) ? p.entries : Array.isArray(p.todos) ? p.todos : [];
    const entries = rawEntries.slice(0, 500).map((e) => {
      const er = isRecord(e) ? e : {};
      return {
        content: str(er.content) ?? str(er.text) ?? str(er.title) ?? String(e ?? ''),
        priority: normalizePlanPriority(er.priority),
        status: normalizePlanStatus(er.status),
      };
    });
    return [{ sessionId: acpSessionId, update: { sessionUpdate: 'plan', entries } }];
  }

  if (type === 'session_info_update' && (typeof p.title === 'string' || p.title === null)) {
    return [{ sessionId: acpSessionId, update: { sessionUpdate: 'session_info_update', ...(p.title !== null ? { title: p.title } : { title: '' }) } }];
  }

  return [];
}

export function domainEventSeq(ev: DomainEventLike): number | undefined {
  return typeof ev.seq === 'number' && Number.isFinite(ev.seq) ? ev.seq : undefined;
}

export function domainEventKey(ev: DomainEventLike, fallbackIndex?: number): string {
  if (typeof ev.eventId === 'string' && ev.eventId.length > 0) return ev.eventId;
  const s = domainEventSeq(ev);
  if (s !== undefined) return `seq:${s}`;
  return `fallback:${fallbackIndex ?? 0}:${ev.type}`;
}
