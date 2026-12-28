export interface IdleConfirmation {
  isSettled?: boolean;
  hasPendingAsyncWork?: boolean;
  isStreaming?: boolean;
  isCompacting?: boolean;
  queuedMessageCount?: number;
}

export type IdleConfirmFn = () => Promise<IdleConfirmation>;

export interface TrackedPromptState {
  promptId: string;
  localPromptId?: string;
  promptResultSeen: boolean;
  status?: string;
  sessionSettled?: boolean;
  agentInvoked?: boolean;
  settled: boolean;
}

export interface SettleFrameOutcome {
  promptResult?: {
    id?: string;
    status: string;
    sessionSettled: boolean;
    agentInvoked: boolean;
    error?: unknown;
  };
  becameLogicalIdle: boolean;
  settledNow: boolean;
  reason?: string;
}

interface PromptRecord {
  promptId: string;
  localPromptId?: string;
  promptResultSeen: boolean;
  settled: boolean;
  status?: string;
  sessionSettled?: boolean;
}

/**
 * Tracks prompt_result vs session_settled semantics per M0-OMP-01 real-wire spike findings:
 * - `prompt_result` with `sessionSettled === true` settles that prompt immediately (no `session_settled`
 *   frame is guaranteed to follow, e.g. slash commands with `agentInvoked:false`).
 * - `prompt_result` with `sessionSettled === false` keeps the logical turn unsettled until `session_settled`
 *   (optionally verified via `get_state` cross-check so stale frames cannot fake quiescence).
 */
export class SettleTracker {
  private readonly prompts = new Map<string, PromptRecord>();
  private readonly activePromptIds = new Set<string>();
  private logicalIdle = true;
  private idleWaiters = new Set<() => void>();

  get isLogicalIdle(): boolean {
    return this.logicalIdle;
  }

  get activePromptCount(): number {
    return this.activePromptIds.size;
  }

  notePromptTracked(promptId: string, localPromptId?: string): void {
    this.prompts.set(promptId, {
      promptId,
      ...(localPromptId !== undefined ? { localPromptId } : {}),
      promptResultSeen: false,
      settled: false,
    });
    this.activePromptIds.add(promptId);
    this.logicalIdle = false;
  }

  untrackPrompt(promptId: string): void {
    this.prompts.delete(promptId);
    this.activePromptIds.delete(promptId);
    if (this.activePromptIds.size === 0 && this.prompts.size === 0) this.markLogicalIdle();
  }

  /** Marks session active from agent activity (e.g. agent_start or external steer/wake). */
  noteActivityStarted(): void {
    this.logicalIdle = false;
  }

  getTrackedPrompt(promptId: string): TrackedPromptState | undefined {
    const r = this.prompts.get(promptId);
    if (!r) return undefined;
    return {
      promptId: r.promptId,
      ...(r.localPromptId !== undefined ? { localPromptId: r.localPromptId } : {}),
      promptResultSeen: r.promptResultSeen,
      ...(r.status !== undefined ? { status: r.status } : {}),
      settled: r.settled,
      ...(r.sessionSettled !== undefined ? { sessionSettled: r.sessionSettled } : {}),
    } as TrackedPromptState;
  }

  async handleFrame(frame: Record<string, unknown>, confirmIdle?: IdleConfirmFn): Promise<SettleFrameOutcome> {
    if (frame.type === 'agent_start') {
      this.noteActivityStarted();
      return { becameLogicalIdle: false, settledNow: false };
    }

    if (frame.type === 'prompt_result') {
      const id = typeof frame.id === 'string' ? frame.id : undefined;
      const status = typeof frame.status === 'string' ? frame.status : 'completed';
      const sessionSettled = frame.sessionSettled === true;
      const agentInvoked = frame.agentInvoked !== false;

      let rec: PromptRecord | undefined = id ? this.prompts.get(id) : undefined;
      if (!rec && id) {
        rec = { promptId: id, promptResultSeen: false, settled: false };
        this.prompts.set(id, rec);
      }
      if (rec) {
        rec.promptResultSeen = true;
        rec.status = status;
        rec.sessionSettled = sessionSettled;
        if (sessionSettled) {
          rec.settled = true;
          this.activePromptIds.delete(rec.promptId);
        }
      }
      this.logicalIdle = false;

      // Prompt-level settle only transitions the whole logical session to idle if no other
      // tracked active prompts remain pending (and sessionSettled flag is true).
      const becameIdle = sessionSettled && this.activePromptIds.size === 0;
      if (becameIdle) this.markLogicalIdle();

      return {
        promptResult: {
          ...(id !== undefined ? { id } : {}),
          status,
          sessionSettled,
          agentInvoked,
          ...(frame.error !== undefined ? { error: frame.error } : {}),
        },
        becameLogicalIdle: becameIdle,
        settledNow: sessionSettled,
        reason: 'prompt_result',
      };
    }

    if (frame.type === 'session_settled') {
      const wasIdle = this.logicalIdle;
      if (confirmIdle) {
        let confirmed = true;
        try {
          const s = await confirmIdle();
          confirmed = !(
            s.hasPendingAsyncWork === true ||
            s.isStreaming === true ||
            s.isCompacting === true ||
            s.isSettled === false ||
            (typeof s.queuedMessageCount === 'number' && s.queuedMessageCount > 0)
          );
        } catch {
          // If get_state fails because the process is exiting, do not deadlock close/interrupt:
          // accept session_settled frame and let exit handling tear down.
          confirmed = true;
        }
        if (!confirmed) {
          return { becameLogicalIdle: false, settledNow: false, reason: 'session_settled_unconfirmed_by_get_state' };
        }
      }
      for (const p of this.prompts.values()) p.settled = true;
      this.activePromptIds.clear();
      this.markLogicalIdle();
      return { becameLogicalIdle: !wasIdle, settledNow: true, reason: 'session_settled' };
    }

    return { becameLogicalIdle: false, settledNow: false };
  }

  private markLogicalIdle(): void {
    this.logicalIdle = true;
    const waiters = [...this.idleWaiters];
    this.idleWaiters.clear();
    for (const w of waiters) w();
  }

  markAllSettled(_reason: string): void {
    for (const p of this.prompts.values()) p.settled = true;
    this.activePromptIds.clear();
    this.markLogicalIdle();
  }

  /** Resolves once logical session is idle (or timeout elapsed — resolves false on timeout). */
  async waitForIdle(timeoutMs?: number): Promise<boolean> {
    if (this.logicalIdle) return true;
    return new Promise<boolean>((resolve) => {
      let timer: ReturnType<typeof setTimeout> | null = null;
      const finish = () => {
        if (timer) clearTimeout(timer);
        this.idleWaiters.delete(finish);
        resolve(this.logicalIdle);
      };
      this.idleWaiters.add(finish);
      if (timeoutMs !== undefined && timeoutMs > 0) {
        timer = setTimeout(finish, timeoutMs);
        timer.unref?.();
      }
    });
  }

  reset(): void {
    this.prompts.clear();
    this.activePromptIds.clear();
    this.markLogicalIdle();
  }
}


