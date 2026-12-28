import { registerAcpSessionExtension, type AcpSessionControlPort } from './session.js';

export interface TurnTrackerOptions {
  unknownChildTimeoutMs?: number;
  now?: () => number;
}

interface ChildActivitySnapshot {
  childSessionId: string;
  state: 'running' | 'idle' | 'requires_action' | 'unknown';
  updatedAt: number;
}

/**
 * Logical idle: parent prompt settled AND active child count == 0 (unknown child state blocks settle
 * conservatively for unknownChildTimeoutMs, then auto-releases so a stuck unknown can never deadlock)
 * AND no unclosed terminal AND no pending permission requests.
 */
export class TurnTracker {
  private parentPromptActive = false;
  private parentSettled = false;
  private readonly childStates = new Map<string, ChildActivitySnapshot>();
  private readonly unknownTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly pendingTerminals = new Set<string>();
  private readonly pendingPermissions = new Set<string>();
  private readonly nowFn: () => number;
  private readonly unknownChildTimeoutMs: number;
  private lastCtrl: AcpSessionControlPort | null = null;

  constructor(options: TurnTrackerOptions = {}) {
    this.nowFn = options.now ?? (() => Date.now());
    this.unknownChildTimeoutMs = options.unknownChildTimeoutMs ?? 30_000;
  }

  get activeChildCount(): number {
    return this.childStates.size;
  }

  childIdsSnapshot(): string[] {
    return [...this.childStates.keys()];
  }

  notePromptStarted(): void {
    this.parentPromptActive = true;
    this.parentSettled = false;
  }

  notePromptSettled(ctrl?: AcpSessionControlPort): void {
    this.parentPromptActive = false;
    this.parentSettled = true;
    if (ctrl) this.lastCtrl = ctrl;
  }

  resetForSessionReload(): void {
    this.childStates.clear();
    for (const t of this.unknownTimers.values()) clearTimeout(t);
    this.unknownTimers.clear();
    this.pendingTerminals.clear();
    this.pendingPermissions.clear();
    this.parentPromptActive = false;
    this.parentSettled = false;
  }

  upsertChildState(childSessionId: string, state: ChildActivitySnapshot['state']): void {
    if (state === 'idle') {
      this.childStates.delete(childSessionId);
      const t = this.unknownTimers.get(childSessionId);
      if (t) { clearTimeout(t); this.unknownTimers.delete(childSessionId); }
      return;
    }
    const prev = this.childStates.get(childSessionId);
    this.childStates.set(childSessionId, {
      childSessionId,
      state,
      updatedAt: state === 'unknown' && prev?.state === 'unknown' ? prev.updatedAt : this.nowFn(),
    });
    if (state === 'unknown' && Number.isFinite(this.unknownChildTimeoutMs) && !this.unknownTimers.has(childSessionId)) {
      const timer = setTimeout(() => {
        this.unknownTimers.delete(childSessionId);
        this.tryReleaseIfIdle();
      }, Math.max(1, this.unknownChildTimeoutMs));
      timer.unref?.();
      this.unknownTimers.set(childSessionId, timer);
    }
  }

  removeChild(childSessionId: string): void {
    this.upsertChildState(childSessionId, 'idle');
  }

  notePermissionRequested(requestId: string): void {
    this.pendingPermissions.add(requestId);
  }

  notePermissionResolved(requestId: string): void {
    this.pendingPermissions.delete(requestId);
  }

  noteTerminalStarted(terminalId: string): void {
    this.pendingTerminals.add(terminalId);
  }

  noteTerminalEnded(terminalId: string): void {
    this.pendingTerminals.delete(terminalId);
  }

  isLogicalIdle(ctrl?: AcpSessionControlPort | null): boolean {
    const c = ctrl ?? this.lastCtrl;
    const parentFinished = c ? (!c.isTurnActive() && this.parentSettled) : (this.parentSettled && !this.parentPromptActive);
    if (!parentFinished) return false;

    const now = this.nowFn();
    for (const ch of this.childStates.values()) {
      if (ch.state === 'running' || ch.state === 'requires_action') return false;
      if (ch.state === 'unknown' && now - ch.updatedAt < this.unknownChildTimeoutMs) return false;
    }
    if (this.pendingTerminals.size > 0 || this.pendingPermissions.size > 0) return false;
    return true;
  }

  applyHoldOrRelease(ctrl?: AcpSessionControlPort | null): boolean {
    const c = ctrl ?? this.lastCtrl;
    if (!c) return false;
    this.lastCtrl = c;
    if (this.isLogicalIdle(c)) {
      c.releaseSettle('turn-tracker');
      return true;
    }
    c.holdSettle('turn-tracker');
    return false;
  }

  tryReleaseIfIdle(ctrl?: AcpSessionControlPort | null): boolean {
    const c = ctrl ?? this.lastCtrl;
    if (!c) return false;
    this.lastCtrl = c;
    if (this.isLogicalIdle(c)) {
      c.releaseSettle('turn-tracker');
      return true;
    }
    return false;
  }
}

const trackersByBinding = new Map<string, TurnTracker>();

export function getTurnTrackerForBinding(bindingId: string, options?: TurnTrackerOptions): TurnTracker {
  let t = trackersByBinding.get(bindingId);
  if (!t) {
    t = new TurnTracker(options);
    trackersByBinding.set(bindingId, t);
  }
  return t;
}

export function clearTurnTrackers(): void {
  trackersByBinding.clear();
}

export function installAcpTurnTrackerExtension(): void {
  registerAcpSessionExtension('turn-tracker', {
    onPromptSettled(_stopReason, ctrl) {
      const t = getTurnTrackerForBinding(ctrl.bindingId);
      t.notePromptSettled(ctrl);
      if (!t.isLogicalIdle(ctrl)) ctrl.holdSettle('turn-tracker');
    },
    onSessionOpened(method, _result, ctrl) {
      if (method === 'session/load' || method === 'session/resume') {
        getTurnTrackerForBinding(ctrl.bindingId).resetForSessionReload();
      }
    },
  });
}

installAcpTurnTrackerExtension();
