import { RequestError } from '@agentclientprotocol/sdk';
import { textFromContentLike } from './session-map.js';
import type { DomainEventLike } from './session-map.js';

export interface EchoSuppressionEntry {
  threadId: string;
  logicalTurnKey?: string;
  localPromptId?: string;
  text?: string;
  mode?: 'prompt' | 'steer';
  expiresAt: number;
  consumed: boolean;
}

export class EchoSuppressionRegistry {
  private entries: EchoSuppressionEntry[] = [];
  private readonly ttlMs: number;

  constructor(ttlMs = 15_000) {
    this.ttlMs = ttlMs;
  }

  registerPrompt(opts: { threadId: string; logicalTurnKey?: string; localPromptId?: string; text?: string }): void {
    this.prune();
    this.entries.push({
      threadId: opts.threadId,
      ...(opts.logicalTurnKey !== undefined ? { logicalTurnKey: opts.logicalTurnKey } : {}),
      ...(opts.localPromptId !== undefined ? { localPromptId: opts.localPromptId } : {}),
      ...(opts.text !== undefined ? { text: opts.text } : {}),
      mode: 'prompt',
      expiresAt: Date.now() + this.ttlMs,
      consumed: false,
    });
  }

  registerSteer(opts: { threadId: string; text: string }): EchoSuppressionEntry {
    this.prune();
    const entry: EchoSuppressionEntry = {
      threadId: opts.threadId,
      text: opts.text,
      mode: 'steer',
      expiresAt: Date.now() + this.ttlMs,
      consumed: false,
    };
    this.entries.push(entry);
    return entry;
  }

  remove(entry: EchoSuppressionEntry): void {
    entry.consumed = true;
    const idx = this.entries.indexOf(entry);
    if (idx !== -1) this.entries.splice(idx, 1);
  }

  removeByLogicalTurnKey(logicalTurnKey: string): void {
    for (const e of this.entries) {
      if (e.logicalTurnKey === logicalTurnKey) e.consumed = true;
    }
    this.prune();
  }

  shouldSuppress(ev: DomainEventLike): boolean {
    this.prune();
    if (!ev || ev.type !== 'prompt_sent') return false;
    const p = ev.payload ?? {};
    const logicalTurnKey = typeof p.logicalTurnKey === 'string' ? p.logicalTurnKey : undefined;
    const localPromptId = typeof p.localPromptId === 'string' ? p.localPromptId : undefined;
    const text = typeof p.text === 'string' ? p.text : undefined;

    for (const e of this.entries) {
      if (e.consumed || e.expiresAt <= Date.now()) continue;
      if (e.threadId !== ev.threadId && typeof ev.threadId === 'string') continue;
      if (e.mode === 'steer') {
        const isSteerEvent = p.mode === 'steer' || p.steerOutcome === 'injected';
        if (isSteerEvent && (e.text === undefined || text === undefined || e.text === text)) {
          e.consumed = true;
          return true;
        }
      } else {
        const byTurnKey = logicalTurnKey !== undefined && e.logicalTurnKey !== undefined && logicalTurnKey === e.logicalTurnKey;
        const byLocalId = localPromptId !== undefined && e.localPromptId !== undefined && localPromptId === e.localPromptId;
        if (byTurnKey || byLocalId) {
          e.consumed = true;
          return true;
        }
      }
    }
    return false;
  }

  prune(now = Date.now()): void {
    this.entries = this.entries.filter((e) => !e.consumed && e.expiresAt > now);
  }

  size(): number {
    this.prune();
    return this.entries.length;
  }
}

export interface SteeringCorePort {
  steer(input: { threadId: string; text: string; controllerId?: string; bindingId?: string; fallbackToPrompt?: boolean }): Promise<unknown>;
}

export interface SteeringEngineOptions {
  core: SteeringCorePort;
  suppression: EchoSuppressionRegistry;
  resolveControllerId?: (connId: string, threadId: string) => string | undefined;
}

export interface SteeringResponse {
  outcome: 'injected' | 'promptRequired';
  reason?: string;
}

export function parseSteeringRequest(params: unknown): { sessionId: string; prompt: string; queue?: string } {
  const p = params && typeof params === 'object' ? (params as Record<string, unknown>) : {};
  if (typeof p.sessionId !== 'string' || p.sessionId.length === 0) {
    throw new RequestError(-32602, 'Invalid params: sessionId required');
  }
  let text = '';
  if (typeof p.prompt === 'string') text = p.prompt;
  else if (Array.isArray(p.prompt)) text = textFromContentLike(p.prompt);
  if (!text.trim()) {
    throw new RequestError(-32602, 'Invalid params: prompt must contain non-empty text');
  }
  const meta = p._meta && typeof p._meta === 'object' ? (p._meta as Record<string, unknown>) : {};
  const steeringMeta = meta.steering && typeof meta.steering === 'object' ? (meta.steering as Record<string, unknown>) : {};
  const queue = typeof steeringMeta.queue === 'string' ? steeringMeta.queue : undefined;
  return { sessionId: p.sessionId, prompt: text, ...(queue !== undefined ? { queue } : {}) };
}

export class SteeringEngine {
  private readonly opts: SteeringEngineOptions;

  constructor(options: SteeringEngineOptions) {
    this.opts = options;
  }

  async handleSteering(connId: string, params: unknown): Promise<SteeringResponse> {
    const parsed = parseSteeringRequest(params);
    if (parsed.queue === 'followUp' || parsed.queue === 'follow-up' || parsed.queue === 'followup') {
      return { outcome: 'promptRequired', reason: 'noRunningTurn' };
    }

    const controllerId = this.opts.resolveControllerId?.(connId, parsed.sessionId);
    const supEntry = this.opts.suppression.registerSteer({ threadId: parsed.sessionId, text: parsed.prompt });
    try {
      const res = await this.opts.core.steer({
        threadId: parsed.sessionId,
        text: parsed.prompt,
        ...(controllerId !== undefined ? { controllerId } : {}),
        fallbackToPrompt: false,
      });
      const r = res && typeof res === 'object' ? (res as Record<string, unknown>) : {};
      const kind = typeof r.kind === 'string' ? r.kind : undefined;
      const status = typeof r.status === 'string' ? r.status : undefined;
      if (kind === 'injected' || status === 'steered' || status === 'injected') {
        return { outcome: 'injected' };
      }
      this.opts.suppression.remove(supEntry);
      return { outcome: 'promptRequired', reason: 'noRunningTurn' };
    } catch {
      this.opts.suppression.remove(supEntry);
      return { outcome: 'promptRequired', reason: 'noRunningTurn' };
    }
  }

  steer(connId: string, params: unknown): Promise<SteeringResponse> {
    return this.handleSteering(connId, params);
  }
}
