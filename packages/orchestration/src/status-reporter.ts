import type { Clock } from '@wb/contracts/clock';

export type AttentionState = 'working' | 'idle' | 'blocked' | 'done' | 'error';
export type AttentionKind = 'permission' | 'question' | 'auth';

export interface SessionAttentionStatus {
  state: AttentionState;
  kind?: AttentionKind;
  msg?: string;
  progress?: number;
  gateId?: string;
  clearedForGateId?: string;
}

export interface ExternalNotifyIntent {
  type: 'blocked' | 'error' | 'done' | 'cleared';
  threadId?: string | undefined;
  gateId?: string | undefined;
  kind?: AttentionKind | undefined;
  msg?: string | undefined;
  status: SessionAttentionStatus;
}

export interface ReportedStatusEvent {
  status: SessionAttentionStatus;
  osc7501: string;
  cx: { state: AttentionState; options: { kind?: AttentionKind; msg?: string; progress?: number } };
  origin: 'immediate' | 'debounce' | 'flush' | 'cleared';
}

const MAX_MSG_BYTES = 2048;

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

export function cleanAttentionMsg(raw: unknown, maxBytes = MAX_MSG_BYTES): string {
  if (raw === null || raw === undefined) return '';
  const s = String(raw);
  let replaced = '';
  for (const ch of s) {
    const code = ch.codePointAt(0) ?? 0;
    replaced += code < 32 || (code >= 127 && code <= 159) ? ' ' : ch;
  }
  const cleaned = replaced.replace(/\s+/g, ' ').trim();
  const buf = Buffer.from(cleaned, 'utf8');
  if (buf.length <= maxBytes) return cleaned;
  return buf.subarray(0, Math.max(0, maxBytes - 3)).toString('utf8') + '...';
}

function normalizeKind(raw: unknown): AttentionKind {
  const k = typeof raw === 'string' ? raw.toLowerCase() : '';
  if (k === 'question' || k === 'user_input' || k === 'input' || k === 'elicitation' || k === 'choice') return 'question';
  if (k === 'auth' || k === 'authentication' || k === 'login') return 'auth';
  return 'permission';
}

function extractGateInfo(proj: Record<string, unknown>): { gateId?: string; kind?: AttentionKind; msg?: string } | undefined {
  const openGates = Array.isArray(proj.openGates) ? proj.openGates : Array.isArray(proj.pendingGates) ? proj.pendingGates : null;
  if (openGates && openGates.length > 0) {
    const g = isRecord(openGates[0]) ? openGates[0]! : {};
    const gateId = typeof g.gateId === 'string' ? g.gateId : typeof g.id === 'string' ? g.id : undefined;
    const kind = normalizeKind(g.kind ?? g.type ?? 'permission');
    const msg = cleanAttentionMsg(g.summary ?? g.title ?? g.msg ?? g.question ?? 'Approval required');
    return { ...(gateId !== undefined ? { gateId } : {}), kind, msg };
  }
  if (proj.pendingPermission || proj.hasOpenPermission || proj.permissionPending || proj.pendingRequestKind) {
    const p = isRecord(proj.pendingPermission) ? proj.pendingPermission : {};
    const kindRaw = proj.pendingRequestKind ?? p.kind ?? 'permission';
    const gateId = typeof p.requestId === 'string' ? p.requestId : typeof p.gateId === 'string' ? p.gateId : typeof proj.gateId === 'string' ? proj.gateId : undefined;
    const msg = cleanAttentionMsg(p.title ?? p.summary ?? proj.message ?? proj.reason ?? 'Permission requested');
    return { ...(gateId !== undefined ? { gateId } : {}), kind: normalizeKind(kindRaw), msg };
  }
  if (proj.pendingQuestion || proj.hasPendingQuestion) {
    return { kind: 'question', msg: cleanAttentionMsg(proj.question ?? proj.message ?? 'Question requires input') };
  }
  return undefined;
}

export function mapSessionStatus(projection: unknown): SessionAttentionStatus {
  if (!isRecord(projection)) return { state: 'idle' };

  // Already normalized status passthrough (re-clean msg)
  if (typeof projection.state === 'string' && ['working', 'idle', 'blocked', 'done', 'error'].includes(projection.state) && !('status' in projection) && !('turnActive' in projection) && !('openGates' in projection)) {
    const st = projection.state as AttentionState;
    const out: SessionAttentionStatus = { state: st };
    if (st === 'blocked' || st === 'error') {
      if (projection.kind !== undefined) out.kind = normalizeKind(projection.kind);
    }
    const msg = cleanAttentionMsg(projection.msg);
    if (msg) out.msg = msg;
    if (typeof projection.progress === 'number') out.progress = projection.progress;
    if (typeof projection.gateId === 'string' && projection.gateId) out.gateId = projection.gateId;
    if (typeof projection.clearedForGateId === 'string' && projection.clearedForGateId) out.clearedForGateId = projection.clearedForGateId;
    return out;
  }

  const gate = extractGateInfo(projection);
  const rawState = String(projection.state ?? projection.status ?? projection.phase ?? '').toLowerCase();
  const hasError = projection.error !== undefined && projection.error !== null && projection.error !== false;

  if (['error', 'failed', 'crashed', 'errored'].includes(rawState) || (hasError && rawState !== 'running')) {
    const out: SessionAttentionStatus = { state: 'error', msg: cleanAttentionMsg(projection.error ?? projection.msg ?? projection.message ?? 'Session error') };
    if (typeof projection.gateId === 'string' && projection.gateId) out.gateId = projection.gateId;
    return out;
  }

  if (gate || rawState === 'blocked' || rawState === 'waiting_input' || rawState === 'requires_action' || projection.blocked === true) {
    const out: SessionAttentionStatus = {
      state: 'blocked',
      kind: gate?.kind ?? normalizeKind(projection.kind),
      msg: gate?.msg ?? cleanAttentionMsg(projection.msg ?? projection.message ?? 'Waiting for human input'),
    };
    const gid = gate?.gateId ?? (typeof projection.gateId === 'string' ? projection.gateId : undefined);
    if (gid) out.gateId = gid;
    if (typeof projection.progress === 'number') out.progress = projection.progress;
    return out;
  }

  if (rawState === 'done' || rawState === 'completed' || rawState === 'succeeded' || rawState === 'closed' || projection.done === true) {
    const out: SessionAttentionStatus = { state: 'done' };
    const msg = cleanAttentionMsg(projection.msg);
    if (msg) out.msg = msg;
    return out;
  }

  if (projection.turnActive === true || ['working', 'running', 'busy', 'turn_running', 'in_progress'].includes(rawState)) {
    const out: SessionAttentionStatus = { state: 'working' };
    const msg = cleanAttentionMsg(projection.msg);
    if (msg) out.msg = msg;
    if (typeof projection.progress === 'number') out.progress = projection.progress;
    return out;
  }

  return { state: 'idle' };
}

export function toOsc7501Sequence(status: SessionAttentionStatus, appName = 'workbench'): string {
  const stateMap: Record<AttentionState, string> = {
    working: 'working',
    idle: 'idle',
    blocked: 'blocked',
    done: 'done',
    error: 'error',
  };
  const parts: string[] = [`state=${stateMap[status.state] ?? status.state}`];
  if (status.kind && (status.state === 'blocked')) parts.push(`kind=${status.kind}`);
  const safeApp = appName.replace(/[^a-zA-Z0-9_.-]/g, '').slice(0, 32) || 'workbench';
  parts.push(`app=${safeApp}`);
  if (status.msg) {
    const clean = cleanAttentionMsg(status.msg);
    if (clean) {
      const b64 = Buffer.from(clean, 'utf8').toString('base64');
      parts.push(`msg=${b64}`);
    }
  }
  return `\x1b]7501;${parts.join(':')}\x07`;
}

export interface StatusReporterOptions {
  clock?: Clock;
  debounceMs?: number;
  appName?: string;
  threadId?: string;
  onStatus?: (ev: ReportedStatusEvent) => void;
  onNotifyIntent?: (intent: ExternalNotifyIntent) => void;
  setTimer?: (cb: () => void, ms: number) => unknown;
  clearTimer?: (handle: unknown) => void;
}

interface PendingDebounce {
  status: SessionAttentionStatus;
  timer: unknown;
}

export class StatusReporter {
  private readonly opts: StatusReporterOptions;
  private readonly debounceMs: number;
  private readonly listeners = new Set<(ev: ReportedStatusEvent) => void>();
  private pending: PendingDebounce | null = null;
  private lastEmittedFingerprint = '';
  private readonly notifiedGateIds = new Set<string>();
  private readonly clearedGateIds = new Set<string>();
  readonly externalIntents: ExternalNotifyIntent[] = [];
  private disposed = false;

  constructor(options: StatusReporterOptions = {}) {
    this.opts = options;
    this.debounceMs = Math.max(0, options.debounceMs ?? 500);
  }

  get lastStatus(): SessionAttentionStatus | null {
    return this.lastEmittedStatus ?? null;
  }

  private lastEmittedStatus: SessionAttentionStatus | null = null;

  subscribe(listener: (ev: ReportedStatusEvent) => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  onStatus(listener: (ev: ReportedStatusEvent) => void): () => void {
    return this.subscribe(listener);
  }

  report(input: unknown): void {
    if (this.disposed) return;
    const status = mapSessionStatus(input);
    if (status.state === 'idle' || status.state === 'done') {
      this.maybeClearGate(status);
      return;
    }

    if (status.state === 'blocked' && status.kind && (status.kind === 'permission' || status.kind === 'question')) {
      const gateKey = status.gateId ?? `implicit:${status.kind}:${status.msg ?? ''}`;
      if (this.notifiedGateIds.has(gateKey)) {
        return;
      }
      this.notifiedGateIds.add(gateKey);
      this.emitNow({ ...status, gateId: status.gateId ?? gateKey }, 'immediate');
      this.pushExternalIntent({
        type: 'blocked',
        ...(this.opts.threadId !== undefined ? { threadId: this.opts.threadId } : {}),
        gateId: status.gateId ?? gateKey,
        kind: status.kind,
        ...(status.msg !== undefined ? { msg: status.msg } : {}),
        status,
      });
      return;
    }

    this.scheduleDebounced(status);
  }

  reportGateResolved(gateId: string, targetState: 'idle' | 'done' = 'idle'): void {
    if (this.disposed) return;
    const st: SessionAttentionStatus = { state: targetState, clearedForGateId: gateId };
    this.clearedGateIds.add(gateId);
    this.clearPending();
    this.emitNow(st, 'cleared');
    this.pushExternalIntent({
      type: 'cleared',
      ...(this.opts.threadId !== undefined ? { threadId: this.opts.threadId } : {}),
      gateId,
      status: st,
    });
  }

  private maybeClearGate(status: SessionAttentionStatus): void {
    // Clear gates that were notified as blocked and have not yet been cleared
    for (const gateKey of this.notifiedGateIds) {
      if (status.gateId && gateKey !== status.gateId && !gateKey.startsWith('implicit:')) continue;
      if (this.clearedGateIds.has(gateKey)) continue;
      this.clearedGateIds.add(gateKey);
      const st: SessionAttentionStatus = { state: status.state === 'done' ? 'done' : 'idle', clearedForGateId: gateKey };
      if (status.msg) st.msg = status.msg;
      this.clearPending();
      this.emitNow(st, 'cleared');
      this.pushExternalIntent({
        type: 'cleared',
        ...(this.opts.threadId !== undefined ? { threadId: this.opts.threadId } : {}),
        gateId: gateKey,
        status: st,
      });
      return;
    }
    this.scheduleDebounced(status);
  }

  private scheduleDebounced(status: SessionAttentionStatus): void {
    if (this.debounceMs === 0) {
      this.emitNow(status, 'immediate');
      return;
    }
    if (this.pending) {
      this.clearTimer(this.pending.timer);
      this.pending.status = status;
    } else {
      this.pending = { status, timer: null };
    }
    const cb = () => {
      if (!this.pending || this.disposed) return;
      const next = this.pending.status;
      this.pending = null;
      this.emitNow(next, 'debounce');
    };
    const handle = this.opts.setTimer
      ? this.opts.setTimer(cb, this.debounceMs)
      : (() => {
          const t = setTimeout(cb, this.debounceMs);
          t.unref();
          return t;
        })();
    this.pending.timer = handle;
  }

  flush(): void {
    if (!this.pending) return;
    const next = this.pending.status;
    this.clearTimer(this.pending.timer);
    this.pending = null;
    this.emitNow(next, 'flush');
  }

  private clearPending(): void {
    if (this.pending) {
      this.clearTimer(this.pending.timer);
      this.pending = null;
    }
  }

  private clearTimer(handle: unknown): void {
    if (this.opts.clearTimer) this.opts.clearTimer(handle);
    else clearTimeout(handle as NodeJS.Timeout);
  }

  private statusFingerprint(status: SessionAttentionStatus, origin: string): string {
    if (origin === 'cleared') return `cleared:${status.clearedForGateId}:${status.state}`;
    return `${status.state}|${status.kind ?? ''}|${status.msg ?? ''}|${status.progress ?? ''}|${status.gateId ?? ''}`;
  }

  private emitNow(status: SessionAttentionStatus, origin: ReportedStatusEvent['origin']): void {
    if (this.disposed) return;
    const fp = this.statusFingerprint(status, origin);
    if (fp === this.lastEmittedFingerprint && origin !== 'cleared') return;
    this.lastEmittedFingerprint = fp;
    this.lastEmittedStatus = status;

    const osc = toOsc7501Sequence(status, this.opts.appName ?? 'workbench');
    const options: { kind?: AttentionKind; msg?: string; progress?: number } = {};
    if (status.kind !== undefined) options.kind = status.kind;
    if (status.msg !== undefined) options.msg = status.msg;
    if (status.progress !== undefined) options.progress = status.progress;

    const ev: ReportedStatusEvent = {
      status,
      osc7501: osc,
      cx: { state: status.state, options },
      origin,
    };
    if (this.opts.onStatus) {
      try { this.opts.onStatus(ev); } catch { /* isolate */ }
    }
    for (const l of this.listeners) {
      try { l(ev); } catch { /* isolate */ }
    }
  }

  private pushExternalIntent(intent: ExternalNotifyIntent): void {
    this.externalIntents.push(intent);
    if (this.opts.onNotifyIntent) {
      try { this.opts.onNotifyIntent(intent); } catch { /* isolate */ }
    }
  }

  dispose(): void {
    if (this.disposed) return;
    this.clearPending();
    this.disposed = true;
    this.listeners.clear();
  }

  close(): void {
    this.dispose();
  }
}
