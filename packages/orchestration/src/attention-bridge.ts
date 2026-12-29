import { execFile } from 'node:child_process';
import { StatusReporter } from './status-reporter.js';
import type { ExternalNotifyIntent, ReportedStatusEvent, StatusReporterOptions } from './status-reporter.js';

export interface AttentionBridgeEvent {
  type: string;
  threadId?: string;
  payload?: Record<string, unknown>;
  [k: string]: unknown;
}

export interface AttentionBridgeOptions {
  reporter?: StatusReporter;
  reporterOptions?: Omit<StatusReporterOptions, 'onNotifyIntent'>;
  systemNotifyEnabled?: boolean;
  osascriptBin?: string;
  execFileImpl?: (file: string, args: string[], cb: (err: unknown) => void) => { on?(ev: string, cb: (e: unknown) => void): unknown } | void;
  debugLog?: (message: string, meta?: Record<string, unknown>) => void;
  onExternalIntent?: (intent: ExternalNotifyIntent) => void;
  onReport?: (ev: ReportedStatusEvent) => void;
}

function escapeAppleScriptString(s: string): string {
  return s.replace(/\\/g, '\\\\').replace(/"/g, '\\"').replace(/[\r\n]+/g, ' ');
}

export function buildOsascriptNotificationArgs(title: string, body: string): string[] {
  const safeTitle = escapeAppleScriptString(title).slice(0, 200);
  const safeBody = escapeAppleScriptString(body).slice(0, 1000);
  return ['-e', `display notification "${safeBody}" with title "${safeTitle}"`];
}

function mapDomainEventToProjection(ev: AttentionBridgeEvent): unknown | null {
  const t = ev.type;
  const p = ev.payload ?? {};
  const rid = typeof p.requestId === 'string' ? p.requestId : typeof p.gateId === 'string' ? p.gateId : undefined;

  if (t === 'permission_requested' || t === 'user_input_requested') {
    const kind = t === 'user_input_requested' ? 'question' : (typeof p.kind === 'string' ? p.kind : 'permission');
    const gateId = typeof p.gateId === 'string' ? p.gateId : rid;
    return {
      status: 'blocked',
      openGates: [
        {
          ...(gateId !== undefined ? { id: gateId } : {}),
          kind,
          title: p.title ?? p.question ?? 'Permission required',
          summary: p.summary ?? p.title ?? p.description ?? 'Approval required',
        },
      ],
      ...(gateId !== undefined ? { gateId } : {}),
    };
  }

  if (t === 'gate_opened') {
    return {
      status: 'blocked',
      openGates: [
        {
          ...(typeof p.gateId === 'string' ? { id: p.gateId } : {}),
          kind: p.kind ?? 'permission',
          title: p.title ?? 'Gate open',
          summary: p.summary ?? p.title ?? 'Approval required',
        },
      ],
      ...(typeof p.gateId === 'string' ? { gateId: p.gateId } : {}),
    };
  }

  if (t === 'gate_resolved' || t === 'gate_expired' || t === 'gate_cancelled' || t === 'request_resolved') {
    return {
      status: 'idle',
      openGates: [],
      ...(typeof p.gateId === 'string' ? { gateId: p.gateId } : rid !== undefined ? { gateId: rid } : {}),
      resolvedSignal: true,
      resolutionGateId: typeof p.gateId === 'string' ? p.gateId : rid,
    };
  }

  if (t === 'prompt_sent' || t === 'turn_started' || t === 'run_resumed' || t === 'delivery_sent') {
    return { status: 'working', turnActive: true };
  }

  if (t === 'session_settled' || t === 'run_completed' || t === 'turn_completed' || t === 'run_status_changed') {
    if (p.status === 'failed' || p.outcome === 'failed') {
      return { status: 'error', error: p.error ?? p.summary ?? 'Turn failed' };
    }
    if (t === 'run_completed') return { status: 'done', msg: 'Run completed' };
    return { status: 'idle', openGates: [] };
  }

  if (t === 'turn_failed' || t === 'run_failed' || t === 'runtime_exited') {
    return { status: 'error', error: p.error ?? p.message ?? 'Agent runtime failed' };
  }

  if (t === 'context_usage' || t === 'cost_updated') return null;
  return null;
}

export class AttentionBridge {
  readonly reporter: StatusReporter;
  private readonly opts: AttentionBridgeOptions;
  private unsubscribeSource: (() => void) | null = null;
  private readonly explicitResolvedGates = new Set<string>();

  constructor(options: AttentionBridgeOptions = {}) {
    this.opts = options;
    const userOnReport = options.onReport;
    this.reporter = options.reporter ?? new StatusReporter({
      ...options.reporterOptions,
      onStatus: (ev) => {
        userOnReport?.(ev);
      },
      onNotifyIntent: (intent) => {
        this.handleExternalIntent(intent);
      },
    });
    if (options.reporter) {
      // Wrap via internal hook chain by subscribing to status events when custom reporter supplied
      this.reporter.subscribe((ev) => userOnReport?.(ev));
    }
  }

  start(eventSource?: { subscribe(listener: (ev: AttentionBridgeEvent) => void): () => void }): void {
    if (eventSource && !this.unsubscribeSource) {
      this.unsubscribeSource = eventSource.subscribe((ev) => this.ingestEvent(ev));
    }
  }

  ingestEvent(ev: AttentionBridgeEvent): void {
    try {
      const proj = mapDomainEventToProjection(ev) as Record<string, unknown> | null;
      if (!proj) return;
      if (proj.resolvedSignal === true) {
        const gid = typeof proj.resolutionGateId === 'string' ? proj.resolutionGateId : undefined;
        if (gid && !this.explicitResolvedGates.has(gid)) {
          this.explicitResolvedGates.add(gid);
          this.reporter.reportGateResolved(gid, 'idle');
          return;
        }
        if (!gid) {
          this.reporter.report({ status: 'idle', openGates: [] });
          return;
        }
      }
      this.reporter.report(proj);
    } catch (err) {
      this.opts.debugLog?.('attention bridge ingest failed (non-fatal)', { message: err instanceof Error ? err.message : String(err) });
    }
  }

  reportProjection(projection: unknown): void {
    try {
      this.reporter.report(projection);
    } catch (err) {
      this.opts.debugLog?.('attention bridge projection failed (non-fatal)', { message: err instanceof Error ? err.message : String(err) });
    }
  }

  async subscribeStream(stream: AsyncIterable<AttentionBridgeEvent>): Promise<void> {
    try {
      for await (const ev of stream) this.ingestEvent(ev);
    } catch (err) {
      this.opts.debugLog?.('attention bridge stream ended with error (non-fatal)', { message: err instanceof Error ? err.message : String(err) });
    }
  }

  private handleExternalIntent(intent: ExternalNotifyIntent): void {
    this.opts.onExternalIntent?.(intent);
    if (intent.type !== 'blocked') return;
    if (this.opts.systemNotifyEnabled !== true) return;

    const title = intent.kind === 'question' ? 'Workbench needs your answer' : 'Workbench needs approval';
    const body = intent.msg ?? 'A task is waiting for your input';
    this.fireOsascript(title, body);
  }

  private fireOsascript(title: string, body: string): void {
    const bin = this.opts.osascriptBin ?? 'osascript';
    const args = buildOsascriptNotificationArgs(title, body);
    const cb = (err: unknown) => {
      if (err) {
        this.opts.debugLog?.('system notification failed (non-fatal)', { error: err instanceof Error ? err.message : String(err) });
      }
    };
    try {
      if (this.opts.execFileImpl) {
        const child = this.opts.execFileImpl(bin, args, cb);
        child?.on?.('error', (e) => cb(e));
        return;
      }
      const child = execFile(bin, args, (err) => cb(err));
      child.on('error', (err) => cb(err));
      child.unref();
    } catch (err) {
      this.opts.debugLog?.('system notification spawn failed (non-fatal)', { message: err instanceof Error ? err.message : String(err) });
    }
  }

  close(): void {
    if (this.unsubscribeSource) {
      try { this.unsubscribeSource(); } catch { /* ignore */ }
      this.unsubscribeSource = null;
    }
    this.reporter.dispose();
  }

  dispose(): void {
    this.close();
  }
}

export function createAttentionBridge(options: AttentionBridgeOptions = {}): AttentionBridge {
  return new AttentionBridge(options);
}
