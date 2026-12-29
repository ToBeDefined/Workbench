import type { Node } from '@stencil-hq/tern';
import { buildPoolViewModel } from './pool-view-model.js';
import type { PoolPaneViewModel, PoolViewModelInput } from './pool-view-model.js';
import { startTspPane } from './runtime.js';
import type { TspPaneHandle } from './runtime.js';
import { CoreBridgeClient } from './core-bridge-client.js';
import type { PaneEvent } from './view-model.js';

export type { PoolPaneViewModel, PoolViewModelInput } from './pool-view-model.js';

const POOL_TITLE_SPAN = { t: '目录池与互斥控制台', s: 'title' } as const;

export interface PoolPaneHandlers {
  onSelectPoolTab?: ((poolFilter: string) => void) | undefined;
  onSelectSlot?: ((slotId: string) => void) | undefined;
  onRefresh?: (() => void) | undefined;
  onAdmit?: ((slotId: string) => void) | undefined;
  onDrain?: ((slotId: string) => void) | undefined;
  onDisable?: ((slotId: string) => void) | undefined;
  onReconcile?: ((slotId: string) => void) | undefined;
}

function isViewModel(v: PoolPaneViewModel | PoolViewModelInput): v is PoolPaneViewModel {
  return 'stats' in v && Array.isArray((v as PoolPaneViewModel).stats) && 'viewState' in v;
}

export function renderPoolPane(
  input: PoolViewModelInput | PoolPaneViewModel,
  handlers: PoolPaneHandlers = {},
): Node {
  const vm = isViewModel(input) ? input : buildPoolViewModel(input);

  const head = (
    <row key="pool-head-row" justify="between" align="center" gap="sm">
      <text key="pool-head-title" spans={[POOL_TITLE_SPAN, { t: '  专用槽位准入与互斥状态', s: 'muted' }]} />
      <row key="pool-head-right" gap="sm" align="center">
        <badge
          key="pool-head-badge"
          text={vm.state === 'loading' ? 'loading' : vm.state === 'error' ? 'error' : vm.state}
          tone={vm.state === 'error' ? 'error' : vm.state === 'loading' ? 'pending' : 'accent'}
        />
        <button
          key="pool-head-refresh-btn"
          variant="quiet"
          size="sm"
          icon="restart"
          onClick={() => handlers.onRefresh?.()}
        >
          刷新
        </button>
      </row>
    </row>
  );

  const tabBar = (
    <tabs
      key="pool-filter-tabs"
      variant="underline"
      items={vm.tabs}
      active={vm.activePoolFilter}
      onChange={(ev) => {
        const raw = String(ev.value ?? ev.item ?? ev.name ?? 'all');
        handlers.onSelectPoolTab?.(raw.startsWith('pool:') ? raw.slice(5) : raw);
      }}
    />
  );

  let body: Node;
  if (vm.state === 'loading') {
    body = (
      <col key="pool-loading-col" gap="md">
        <skeleton key="pool-loading-skeleton" shape="rows" rows={5} />
      </col>
    ) as unknown as Node;
  } else if (vm.state === 'error') {
    body = (
      <card key="pool-error-card" head="目录池加载失败" tone="warning">
        <md key="pool-error-md" text={vm.error ?? '未知错误'} />
        <button
          key="pool-error-retry-btn"
          variant="primary"
          size="sm"
          onClick={() => handlers.onRefresh?.()}
        >
          重试
        </button>
      </card>
    ) as unknown as Node;
  } else if (vm.state === 'empty') {
    body = (
      <empty
        key="pool-empty-state"
        title="当前过滤条件下暂无目录池槽位"
        text="可通过 wb pool import 导入目录（默认 admission_pending 受保护，不会自动派发任务），再执行 pool.admit 准入。"
        variant="center"
      />
    ) as unknown as Node;
  } else {
    const selId = vm.selectedSlotId;
    body = (
      <col key="pool-success-col" gap="md">
        <table
          key="pool-slots-table"
          cols={vm.cols}
          rows={vm.rows}
          selectable
          selected={selId ?? ''}
          onSelect={(ev) => {
            if (ev.item !== undefined && ev.item !== null) handlers.onSelectSlot?.(String(ev.item));
          }}
        />
        <card
          key="pool-detail-card"
          head={selId ? `槽位详情：${selId}` : '槽位详情'}
          meta={selId ? `归属与互斥状态 · slotId=${selId}` : '请选择槽位'}
          icon="folder"
        >
          <kv key="pool-detail-kv" items={vm.detailKv} />
          {selId ? (
            <row key="pool-detail-actions" gap="sm" align="center">
              <button
                key="pool-action-admit-btn"
                variant="primary"
                size="sm"
                onClick={() => handlers.onAdmit?.(selId)}
              >
                准入 admit
              </button>
              <button
                key="pool-action-drain-btn"
                variant="default"
                size="sm"
                onClick={() => handlers.onDrain?.(selId)}
              >
                排空 drain
              </button>
              <button
                key="pool-action-disable-btn"
                variant="quiet"
                size="sm"
                onClick={() => handlers.onDisable?.(selId)}
              >
                禁用 disable
              </button>
              <button
                key="pool-action-reconcile-btn"
                variant="quiet"
                size="sm"
                onClick={() => handlers.onReconcile?.(selId)}
              >
                对账 reconcile
              </button>
            </row>
          ) : (
            <md key="pool-no-selection-md" text="未选中槽位。" />
          )}
        </card>
        <card
          key="pool-cas-backups-card"
          head="CAS 备份与恢复指引"
          meta={`共 ${vm.backups.length} 份备份记录（blobAvailable=false 时明确标注仅存审计 sha）`}
          icon="archive"
        >
          {vm.backups.length === 0 ? (
            <md key="pool-cas-empty-md" text="当前槽位暂无备份记录。" />
          ) : (
            <col key="pool-cas-list-col" gap="sm">
              {vm.backups.map((b, i) => (
                <row key={`pool-cas-row-${i}-${b.id}`} justify="between" align="center" gap="sm">
                  <badge
                    key={`pool-cas-badge-${i}-${b.id}`}
                    text={b.blobAvailable ? 'blob 可用' : 'blob 已回收'}
                    tone={b.badgeTone}
                  />
                  <md key={`pool-cas-md-${i}-${b.id}`} text={b.text} />
                </row>
              ))}
            </col>
          )}
          <md key="pool-cas-restore-note" text="高风险操作（reconcile 恢复 / quarantine）均通过 pool.* command RPC 执行并由 Core 侧 Gate 或参数校验保护；本 UI 进程不直连 DB、文件或 shell。" />
        </card>
      </col>
    ) as unknown as Node;
  }

  return (
    <col key="wb-pool-pane-root" gap="md">
      {head}
      <stats key="pool-summary-stats" items={vm.stats} />
      {tabBar}
      {body}
    </col>
  ) as unknown as Node;
}

export interface PoolPaneRpcLike {
  request<T = any>(method: string, params?: unknown, opts?: { timeoutMs?: number }): Promise<T>;
  connect?(): Promise<void>;
  close?(): Promise<void>;
}

export interface StartPoolPaneOptions {
  rpc?: PoolPaneRpcLike | undefined;
  socketPath?: string | undefined;
  principalToken?: string | undefined;
  connectImpl?: Parameters<typeof startTspPane>[0]['connectImpl'] | undefined;
}

interface PoolPaneState {
  raw: PoolViewModelInput;
  selectedSlotId?: string | undefined;
}

function extractSlotsList(res: unknown): Array<Record<string, unknown>> {
  if (Array.isArray(res)) return res as Array<Record<string, unknown>>;
  if (res && typeof res === 'object') {
    const r = res as { slots?: unknown; items?: unknown };
    if (Array.isArray(r.slots)) return r.slots as Array<Record<string, unknown>>;
    if (Array.isArray(r.items)) return r.items as Array<Record<string, unknown>>;
  }
  return [];
}

function extractInspectBackups(res: unknown): Array<Record<string, unknown>> {
  if (res && typeof res === 'object' && Array.isArray((res as { backups?: unknown }).backups)) {
    return (res as { backups: Array<Record<string, unknown>> }).backups;
  }
  return [];
}

export async function startPoolPane(opts: StartPoolPaneOptions = {}): Promise<TspPaneHandle | null> {
  let bridge: CoreBridgeClient | null = null;
  let rpc: PoolPaneRpcLike = opts.rpc as PoolPaneRpcLike;

  if (!rpc) {
    const socketPath = opts.socketPath ?? process.env.WB_SOCKET_PATH ?? process.env.WB_CORE_SOCKET;
    if (!socketPath) throw new Error('startPoolPane requires rpc or socketPath (WB_SOCKET_PATH)');
    bridge = new CoreBridgeClient({
      socketPath,
      ...(opts.principalToken !== undefined ? { principalToken: opts.principalToken } : {}),
    });
    await bridge.connect();
    rpc = bridge;
  }

  const state: PoolPaneState = {
    raw: { slots: [], loading: true },
  };

  const rpcCall = async (method: string, params: Record<string, unknown>) => {
    return rpc.request(method, params, { timeoutMs: 20_000 });
  };

  let handleRef: TspPaneHandle | null = null;

  const buildHandlers = (): PoolPaneHandlers => ({
    onSelectPoolTab: (poolFilter) => {
      state.raw = { ...state.raw, poolFilter: poolFilter === 'all' ? 'all' : poolFilter, activePoolFilter: poolFilter === 'all' ? 'all' : poolFilter };
      handleRef?.render(renderPoolPane(toVmInput(state), buildHandlers()));
    },
    onSelectSlot: (slotId) => {
      state.selectedSlotId = slotId;
      state.raw = { ...state.raw, selectedSlotId: slotId };
      void refresh();
    },
    onRefresh: () => {
      void refresh();
    },
    onAdmit: (slotId) => {
      void runCommand('pool.admit', { slotId });
    },
    onDrain: (slotId) => {
      void runCommand('pool.drain', { slotId });
    },
    onDisable: (slotId) => {
      void runCommand('pool.disable', { slotId });
    },
    onReconcile: (slotId) => {
      void runCommand('pool.reconcile', { slotId });
    },
  });

  async function runCommand(method: string, params: Record<string, unknown>): Promise<void> {
    try {
      await rpcCall(method, params);
      await refresh();
    } catch (err) {
      state.raw = { ...state.raw, loading: false, error: err instanceof Error ? err.message : String(err) };
      handleRef?.render(renderPoolPane(toVmInput(state), buildHandlers()));
    }
  }

  async function refresh(): Promise<void> {
    state.raw = { ...state.raw, loading: true };
    handleRef?.render(renderPoolPane(toVmInput(state), buildHandlers()));
    try {
      const listRes = await rpcCall('pool.list', { all: true });
      const slots = extractSlotsList(listRes);
      state.raw = { ...state.raw, slots: slots as PoolViewModelInput['slots'], loading: false, error: undefined };
      const selId = state.selectedSlotId ?? (slots[0] ? String(slots[0].id ?? slots[0].slotId ?? '') : undefined);
      state.selectedSlotId = selId || undefined;
      if (state.selectedSlotId) state.raw = { ...state.raw, selectedSlotId: state.selectedSlotId };
      let backups: Array<Record<string, unknown>> = [];
      if (state.selectedSlotId) {
        try {
          const inspectRes = await rpcCall('pool.inspect', { slotId: state.selectedSlotId });
          backups = extractInspectBackups(inspectRes);
        } catch {
          backups = [];
        }
      }
      state.raw = { ...state.raw, backups: backups as PoolViewModelInput['backups'] };
    } catch (err) {
      state.raw = { ...state.raw, loading: false, error: err instanceof Error ? err.message : String(err) };
    }
    handleRef?.render(renderPoolPane(toVmInput(state), buildHandlers()));
  }

  const handle = await startTspPane({
    app: 'wb-pool-console',
    mode: 'flow',
    title: '目录池与互斥控制台',
    font: 'sans',
    closable: true,
    onEvent: (_ev: PaneEvent) => undefined,
    onExit: () => {
      if (bridge) void bridge.close().catch(() => undefined);
    },
    ...(opts.connectImpl !== undefined ? { connectImpl: opts.connectImpl } : {}),
  });

  handleRef = handle;
  if (!handle) {
    if (bridge) await bridge.close().catch(() => undefined);
    return null;
  }

  handle.pushInputHandler((_ev: PaneEvent) => {
    // Click/select handlers wired via TSX closures above; pushed handler kept for future keyboard shortcuts.
  });

  handle.render(renderPoolPane(toVmInput(state), buildHandlers()));
  await refresh();
  return handle;
}

function toVmInput(s: PoolPaneState): PoolViewModelInput {
  return s.raw;
}

const isEntryScript = typeof process !== 'undefined'
  && Array.isArray(process.argv)
  && typeof process.argv[1] === 'string'
  && /(?:^|\/)pool-pane\.(?:m?js|tsx)$/.test(process.argv[1]);

if (isEntryScript) {
  void startPoolPane()
    .then((h) => {
      if (!h) process.exitCode = 1;
    })
    .catch(() => {
      process.exitCode = 1;
    });
}
