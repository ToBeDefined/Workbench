import { CoreBridgeClient } from './core-bridge-client.js';
import { renderMissionPane, type MissionPaneHandlers } from './mission-pane.js';
import type { MissionEvidenceItem, MissionGateItem, MissionTab, MissionViewInput } from './mission-view-model.js';
import { startPoolPane } from './pool-pane.js';
import { startTspPane, type TspPaneHandle } from './runtime.js';
import type { PaneEvent } from './view-model.js';

interface RpcLike {
  request<T = unknown>(method: string, params?: Record<string, unknown>, opts?: { timeoutMs?: number }): Promise<T>;
  close(): Promise<void>;
}

export interface StartMissionPaneOptions {
  rpc?: RpcLike | undefined;
  socketPath?: string | undefined;
  taskId?: string | undefined;
  connectImpl?: Parameters<typeof startTspPane>[0]['connectImpl'] | undefined;
  pollIntervalMs?: number | undefined;
}

interface MissionEntryState {
  tasks: Array<Record<string, unknown>>;
  gates: MissionGateItem[];
  evidence: MissionEvidenceItem[];
  activeTab: MissionTab;
  selectedTaskId?: string | undefined;
  loading: boolean;
  error?: string | undefined;
}

function asArrayPayload(res: unknown, key: string): Array<Record<string, unknown>> {
  if (Array.isArray(res)) return res as Array<Record<string, unknown>>;
  if (res && typeof res === 'object') {
    const v = (res as Record<string, unknown>)[key];
    if (Array.isArray(v)) return v as Array<Record<string, unknown>>;
  }
  return [];
}

function mapGate(g: Record<string, unknown>): MissionGateItem {
  const rawChoices = Array.isArray(g.choices) ? g.choices : [];
  const choices = rawChoices
    .map((c) => {
      if (typeof c === 'string') return { id: c, label: c };
      if (c && typeof c === 'object') {
        const o = c as Record<string, unknown>;
        const id = String(o.id ?? o.choice ?? o.value ?? '');
        return id ? { id, label: String(o.label ?? o.title ?? id) } : null;
      }
      return null;
    })
    .filter((c): c is { id: string; label: string } => c !== null);
  return {
    id: String(g.id ?? ''),
    title: String(g.title ?? g.kind ?? g.gateKey ?? '审批门'),
    risk: String(g.riskClass ?? g.risk ?? 'low'),
    summary: String(g.summary ?? ''),
    status: String(g.status ?? 'open'),
    choices: choices.length > 0 ? choices : [{ id: 'approve', label: '批准' }, { id: 'deny', label: '拒绝' }],
  };
}

function mapEvidence(e: Record<string, unknown>, taskTreeHash: Map<string, string>): MissionEvidenceItem {
  const taskId = typeof e.taskId === 'string' ? e.taskId : undefined;
  const currentHash = taskId ? taskTreeHash.get(taskId) : undefined;
  const treeHash = String(e.treeHash ?? '');
  const expiresAt = typeof e.expiresAt === 'number' ? e.expiresAt : undefined;
  const stale = (currentHash !== undefined && treeHash !== currentHash) || (expiresAt !== undefined && Date.now() >= expiresAt);
  return {
    platform: String(e.kind ?? e.platform ?? 'verify'),
    device: String(e.deviceId ?? e.runnerId ?? e.kind ?? 'runner'),
    verdict: String(e.verdict ?? e.status ?? 'unknown'),
    treeHashLabel: treeHash ? treeHash.slice(0, 10) : '—',
    stale,
  };
}

export function buildMissionViewInput(state: MissionEntryState): MissionViewInput {
  const openGates = state.gates.filter((g) => g.status === 'open').length;
  const running = state.tasks.filter((t) => String(t.status ?? '') === 'running').length;
  const passed = state.evidence.filter((e) => !e.stale && /pass/i.test(e.verdict)).length;
  const passRateText = state.evidence.length > 0 ? `${Math.round((passed / state.evidence.length) * 100)}%` : '—';

  const selected =
    state.tasks.find((t) => String(t.id) === state.selectedTaskId) ??
    state.tasks[0];

  let selectedTask: MissionViewInput['selectedTask'];
  if (selected) {
    const spec = (selected.spec && typeof selected.spec === 'object' ? selected.spec : {}) as Record<string, unknown>;
    const cwd = typeof spec.cwd === 'string' ? spec.cwd : (typeof selected.cwd === 'string' ? selected.cwd : '');
    const status = String(selected.status ?? 'ready');
    selectedTask = {
      id: String(selected.id ?? ''),
      title: String(selected.title ?? spec.title ?? selected.id ?? '未命名任务'),
      workspaceModeText: cwd ? `cwd: ${cwd} · ${status}` : `状态 ${status}`,
      compositeOrTreeHash: String(selected.treeHash ?? selected.compositeHash ?? status),
    };
  }

  const input: MissionViewInput = {
    loading: state.loading,
    activeTab: state.activeTab,
    summary: {
      running,
      pendingGates: openGates,
      passRateText,
      costText: '$0.00',
    },
    repos: [],
    gates: state.gates,
    evidence: state.evidence,
  };
  if (state.error) input.error = state.error;
  if (selectedTask) input.selectedTask = selectedTask;
  return input;
}

export async function startMissionPane(opts: StartMissionPaneOptions = {}): Promise<TspPaneHandle | null> {
  let bridge: CoreBridgeClient | null = null;
  let rpc: RpcLike = opts.rpc as RpcLike;
  if (!rpc) {
    const socketPath = opts.socketPath ?? process.env.WORKBENCH_CORE_SOCKET ?? process.env.WB_CORE_SOCKET ?? process.env.WB_SOCKET_PATH;
    if (!socketPath) throw new Error('startMissionPane requires rpc or socketPath (--socket / WORKBENCH_CORE_SOCKET)');
    bridge = new CoreBridgeClient({ socketPath, autoReconnect: true });
    await bridge.connect();
    rpc = bridge;
  }

  const state: MissionEntryState = {
    tasks: [],
    gates: [],
    evidence: [],
    activeTab: 'overview',
    ...(opts.taskId !== undefined ? { selectedTaskId: opts.taskId } : {}),
    loading: true,
  };

  let handleRef: TspPaneHandle | null = null;
  let cleanup: () => Promise<void> = async () => {};
  let closed = false;
  let pollTimer: ReturnType<typeof setInterval> | null = null;
  let refreshDebounce: ReturnType<typeof setTimeout> | null = null;
  let inflight: Promise<void> | null = null;

  const renderNow = () => {
    if (handleRef && !handleRef.isClosed) {
      handleRef.render(renderMissionPane(buildMissionViewInput(state), buildHandlers()));
    }
  };

  const refresh = (): Promise<void> => {
    if (inflight) return inflight;
    inflight = (async () => {
      try {
        const [tasksRes, gatesRes, evRes] = await Promise.all([
          rpc.request('task.list', { limit: 50 }, { timeoutMs: 15_000 }),
          rpc.request('gate.list', { limit: 100 }, { timeoutMs: 15_000 }),
          rpc.request('evidence.list', { limit: 50 }, { timeoutMs: 10_000 }).catch(() => null),
        ]);
        if (closed) return;
        const tasks = asArrayPayload(tasksRes, 'tasks');
        state.tasks = tasks;
        state.gates = asArrayPayload(gatesRes, 'gates').map(mapGate);
        const hashByTask = new Map<string, string>();
        for (const t of tasks) {
          if (typeof t.id === 'string' && typeof t.treeHash === 'string') hashByTask.set(t.id, t.treeHash);
        }
        state.evidence = evRes ? asArrayPayload(evRes, 'evidence').map((e) => mapEvidence(e, hashByTask)) : [];
        state.loading = false;
        state.error = undefined;
      } catch (err) {
        state.loading = false;
        state.error = err instanceof Error ? err.message : String(err);
      }
      renderNow();
    })().finally(() => {
      inflight = null;
    });
    return inflight;
  };

  function scheduleRefresh(): void {
    if (refreshDebounce) return;
    refreshDebounce = setTimeout(() => {
      refreshDebounce = null;
      void refresh();
    }, 300);
    refreshDebounce.unref?.();
  }

  function buildHandlers(): MissionPaneHandlers {
    return {
      onSelectTab: (tab) => {
        state.activeTab = tab;
        renderNow();
      },
      onSelectTask: (taskId) => {
        if (state.tasks.some((t) => String(t.id) === taskId)) {
          state.selectedTaskId = taskId;
          renderNow();
        }
      },
      onResolveGate: (_gateId, _choiceId) => {
        void (async () => {
          try {
            await rpc.request('gate.resolve', {
              gateId: _gateId,
              choice: _choiceId,
              idempotencyKey: `tsp-gate-${_gateId}-${Date.now()}`,
            }, { timeoutMs: 15_000 });
          } catch (err) {
            state.error = err instanceof Error ? err.message : String(err);
            renderNow();
            state.error = undefined;
          }
          await refresh();
        })();
      },
      onAction: (action) => {
        if (action === 'refresh' || action === 'retry' || action === 'new_task') void refresh();
      },
    };
  }

  const handle = await startTspPane({
    app: 'workbench-mission',
    mode: 'screen',
    title: 'Workbench Mission Control',
    font: 'sans',
    closable: true,
    onEvent: (_ev: PaneEvent) => undefined,
    onExit: () => {
      void cleanup();
    },
    ...(opts.connectImpl !== undefined ? { connectImpl: opts.connectImpl } : {}),
  });

  if (!handle) {
    await refresh().catch(() => undefined);
    process.stdout.write(`[Workbench Mission Control] tasks=${state.tasks.length} openGates=${state.gates.filter((g) => g.status === 'open').length} (non-TSP terminal)\n`);
    if (bridge) await bridge.close().catch(() => undefined);
    return null;
  }

  handleRef = handle;
  cleanup = async () => {
    if (closed) return;
    closed = true;
    if (pollTimer) clearInterval(pollTimer);
    if (refreshDebounce) clearTimeout(refreshDebounce);
    if (bridge) await bridge.close().catch(() => undefined);
  };

  handle.closed.then(() => void cleanup()).catch(() => undefined);

  renderNow();
  await refresh();

  if (bridge) {
    try {
      await bridge.subscribe('events.subscribe', { afterSeq: 0 }, () => scheduleRefresh());
    } catch {
      // polling below remains active if push subscription is unavailable
    }
  }

  const pollMs = opts.pollIntervalMs ?? 4000;
  if (pollMs > 0) {
    pollTimer = setInterval(() => void refresh(), pollMs);
    pollTimer.unref?.();
  }

  return handle;
}

export interface ParsedMissionEntryArgs {
  kind: 'mission' | 'pool' | 'cockpit' | 'changeset';
  socketPath?: string | undefined;
  taskId?: string | undefined;
}

export function parseMissionEntryArgs(argv: string[], env: NodeJS.ProcessEnv = process.env): ParsedMissionEntryArgs {
  const out: ParsedMissionEntryArgs = { kind: 'mission' };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    const next = () => argv[++i];
    if (a === '--kind') {
      const v = next();
      if (v === 'mission' || v === 'pool' || v === 'cockpit' || v === 'changeset') out.kind = v;
    } else if (a === '--socket') {
      out.socketPath = next();
    } else if (a === '--task') {
      out.taskId = next();
    }
  }
  if (!out.socketPath) {
    out.socketPath = env.WORKBENCH_CORE_SOCKET ?? env.WB_CORE_SOCKET ?? env.WB_SOCKET_PATH;
  }
  return out;
}

const isEntryScript = typeof process !== 'undefined'
  && Array.isArray(process.argv)
  && typeof process.argv[1] === 'string'
  && /(?:^|\/)mission-entry\.(?:m?js|tsx)$/.test(process.argv[1]);

if (isEntryScript) {
  const parsed = parseMissionEntryArgs(process.argv.slice(2));
  if (!parsed.socketPath) {
    process.stderr.write('mission-entry: missing --socket <path> (or WORKBENCH_CORE_SOCKET)\n');
    process.exitCode = 2;
  } else if (parsed.kind === 'pool') {
    startPoolPane({ socketPath: parsed.socketPath })
      .then(async (h) => {
        if (!h) {
          process.stdout.write('[Workbench Pool Console] non-TSP terminal, nothing rendered.\n');
          process.exitCode = 0;
        }
      })
      .catch((err) => {
        process.stderr.write(`pool pane failed: ${err instanceof Error ? err.message : String(err)}\n`);
        process.exitCode = 1;
      });
  } else {
    startMissionPane({
      socketPath: parsed.socketPath,
      ...(parsed.taskId !== undefined ? { taskId: parsed.taskId } : {}),
    })
      .then((h) => {
        if (h) {
          h.closed.then(() => process.exit(0)).catch(() => process.exit(0));
        }
      })
      .catch((err) => {
        process.stderr.write(`mission pane failed: ${err instanceof Error ? err.message : String(err)}\n`);
        process.exitCode = 1;
      });
  }
}
