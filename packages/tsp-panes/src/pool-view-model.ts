import type { StatItem, Tab, TableCol, TableRow, Tone } from '@stencil-hq/tern';

export const POOL_SLOT_STATES = [
  'admission_pending',
  'available',
  'reserved',
  'active',
  'releasing',
  'quarantined',
  'disabled',
] as const;

export type PoolSlotState7 = (typeof POOL_SLOT_STATES)[number];

export const POOL_SLOT_STATE_TONES: Record<PoolSlotState7, Tone> = {
  admission_pending: 'neutral',
  available: 'success',
  reserved: 'warning',
  active: 'accent',
  releasing: 'warning',
  quarantined: 'error',
  disabled: 'muted',
};

export function poolSlotStateTone(state: string): Tone {
  return (POOL_SLOT_STATE_TONES as Record<string, Tone>)[state] ?? 'muted';
}

export interface PoolSlotInput {
  id?: string | undefined;
  slotId?: string | undefined;
  poolId?: string | undefined;
  displayName?: string | undefined;
  name?: string | undefined;
  canonicalPath?: string | undefined;
  ownership?: string | undefined;
  state?: string | undefined;
  enabled?: boolean | undefined;
  drainAfterRelease?: boolean | undefined;
  fencingGeneration?: number | undefined;
  fencingToken?: number | undefined;
  currentLeaseId?: string | null | undefined;
  ownerTaskId?: string | null | undefined;
  branch?: string | null | undefined;
  baselineBranch?: string | null | undefined;
  cacheHot?: boolean | undefined;
  hotCache?: boolean | undefined;
  quarantineReason?: string | undefined;
  backups?: PoolBackupInput[] | undefined;
  [key: string]: unknown;
}

export interface PoolBackupInput {
  id?: string | undefined;
  backupId?: string | undefined;
  backupKind?: string | undefined;
  kind?: string | undefined;
  tier?: string | undefined;
  blobAvailable?: boolean | undefined;
  sha256s?: string[] | undefined;
  sha256?: string | undefined;
  createdAt?: number | null | undefined;
  notice?: string | undefined;
}

export interface PoolViewModelInput {
  slots: PoolSlotInput[] | { slots?: PoolSlotInput[] } | unknown[];
  selectedSlotId?: string | undefined;
  poolFilter?: string | undefined;
  activePoolFilter?: string | undefined;
  pools?: Array<{ id: string; name?: string | undefined }> | undefined;
  loading: boolean;
  error?: string | undefined;
  queueDepth?: number | undefined;
  queuedCount?: number | undefined;
  backups?: PoolBackupInput[] | undefined;
}

export interface PoolBackupViewItem {
  id: string;
  label: string;
  meta: string;
  badgeTone: Tone;
  text: string;
  blobAvailable: boolean;
  restoreHint: string;
}

export interface PoolPaneViewModel {
  state: 'loading' | 'error' | 'empty' | 'success';
  viewState: 'loading' | 'error' | 'empty' | 'success';
  loading: boolean;
  isEmpty: boolean;
  error?: string | undefined;
  title: string;
  stats: StatItem[];
  tabs: Tab[];
  activePoolFilter: string;
  poolFilter: string;
  columns: TableCol[];
  cols: TableCol[];
  rows: TableRow[];
  selectedSlotId?: string | undefined;
  selectedSlot?: PoolSlotInput | undefined;
  detailKv: Array<{ k: string; v: string }>;
  backups: PoolBackupViewItem[];
  casBackups: PoolBackupViewItem[];
  summary: {
    availableDedicated: number;
    occupied: number;
    queued: number;
    protectedUnadmitted: number;
  };
}

function normalizeSlots(raw: PoolViewModelInput['slots']): PoolSlotInput[] {
  if (Array.isArray(raw)) return raw.filter((x): x is PoolSlotInput => Boolean(x && typeof x === 'object')) as PoolSlotInput[];
  if (raw && typeof raw === 'object' && Array.isArray((raw as { slots?: PoolSlotInput[] }).slots)) {
    return ((raw as { slots: PoolSlotInput[] }).slots).filter(Boolean);
  }
  return [];
}

function slotIdOf(s: PoolSlotInput): string {
  return String(s.id ?? s.slotId ?? '');
}

export function buildPoolViewModel(input: PoolViewModelInput): PoolPaneViewModel {
  const allSlots = normalizeSlots(input.slots);
  const activePoolFilter = input.activePoolFilter ?? input.poolFilter ?? 'all';

  const poolIds = Array.from(new Set([
    ...allSlots.map((s) => String(s.poolId ?? 'default')),
    ...(input.pools ?? []).map((p) => p.id),
  ])).sort();
  const tabs: Tab[] = [
    { id: 'all', label: [`全部槽位 `, { t: `(${allSlots.length})`, s: 'muted' }] },
    ...poolIds.map((pid) => ({
      id: `pool:${pid}`,
      label: [String(pid), { t: ` (${allSlots.filter((s) => String(s.poolId ?? 'default') === pid).length})`, s: 'muted' }],
    })),
  ];
  const effectiveTab = activePoolFilter === 'all' || poolIds.includes(activePoolFilter) ? activePoolFilter : 'all';
  const normalizedActiveTab = effectiveTab === 'all' ? 'all' : (poolIds.includes(effectiveTab) ? effectiveTab : `pool:${effectiveTab.replace(/^pool:/, '')}`);
  const activeFilterKey = normalizedActiveTab.startsWith('pool:') ? normalizedActiveTab.slice(5) : normalizedActiveTab;

  const filteredSlots = effectiveTab === 'all'
    ? allSlots
    : allSlots.filter((s) => String(s.poolId ?? 'default') === activeFilterKey);

  const availableDedicated = allSlots.filter((s) => s.state === 'available' && s.enabled !== false && s.ownership === 'dedicated').length;
  const occupied = allSlots.filter((s) => s.state === 'active' || s.state === 'reserved').length;
  const queued = Math.max(0, Math.floor(input.queueDepth ?? input.queuedCount ?? allSlots.filter((s) => s.drainAfterRelease === true && s.state === 'active').length));
  const protectedUnadmitted = allSlots.filter((s) => s.state === 'admission_pending' || (s.ownership === 'borrowed' && s.enabled === false)).length;

  const stats: StatItem[] = [
    { label: '可申领专用槽位', value: String(availableDedicated), tone: availableDedicated > 0 ? 'success' : 'muted' },
    { label: '占用中', value: String(occupied), tone: occupied > 0 ? 'accent' : 'muted' },
    { label: '排队任务数', value: String(queued), tone: queued > 0 ? 'warning' : 'muted' },
    { label: '受保护未准入目录', value: String(protectedUnadmitted), tone: protectedUnadmitted > 0 ? 'warning' : 'neutral' },
  ];

  const columns: TableCol[] = [
    { id: 'name', head: '槽位', grow: 1, priority: 10 },
    { id: 'ownership', head: '归属', priority: 7 },
    { id: 'state', head: '状态', priority: 9 },
    { id: 'fence', head: 'fencing / 缓存', mono: true, priority: 6 },
    { id: 'branch', head: '分支', mono: true, priority: 6 },
    { id: 'owner', head: '占用任务', mono: true, priority: 5 },
  ];

  const rows: TableRow[] = filteredSlots.map((s) => {
    const id = slotIdOf(s);
    const state = String(s.state ?? 'admission_pending');
    const ownership = String(s.ownership ?? 'dedicated');
    const fencing = s.fencingGeneration ?? s.fencingToken ?? 0;
    const cacheHot = Boolean(s.cacheHot ?? s.hotCache ?? false);
    const branch = String(s.branch ?? s.baselineBranch ?? '—');
    const owner = String(s.ownerTaskId ?? (s.currentLeaseId ? `lease:${String(s.currentLeaseId).slice(0, 10)}` : '—'));
    const pathBase = s.canonicalPath ? s.canonicalPath.split('/').filter(Boolean).pop() : '';
    const name = s.displayName ?? s.name ?? pathBase ?? id;
    return {
      id,
      cells: {
        name: name,
        ownership: { badge: { text: ownership, tone: ownership === 'dedicated' ? 'accent' : 'warning' } },
        state: { badge: { text: state, tone: poolSlotStateTone(state) } },
        fence: `g=${fencing} · ${cacheHot ? '热缓存' : '冷'}`,
        branch,
        owner,
      },
    };
  });

  let selectedSlot: PoolSlotInput | undefined;
  if (input.selectedSlotId) selectedSlot = allSlots.find((s) => slotIdOf(s) === input.selectedSlotId);
  if (!selectedSlot) selectedSlot = filteredSlots[0] ?? allSlots[0];
  const selectedSlotId = selectedSlot ? slotIdOf(selectedSlot) : undefined;

  const detailKv: Array<{ k: string; v: string }> = selectedSlot
    ? [
        { k: '槽位 ID', v: slotIdOf(selectedSlot) },
        { k: '物理路径', v: String(selectedSlot.canonicalPath ?? '—') },
        { k: '归属 / 状态', v: `${String(selectedSlot.ownership ?? 'dedicated')} / ${String(selectedSlot.state ?? '')}` },
        { k: 'enabled', v: selectedSlot.enabled === false ? 'false（禁止派发）' : 'true' },
        { k: 'fencingGeneration', v: String(selectedSlot.fencingGeneration ?? selectedSlot.fencingToken ?? 0) },
        { k: '当前租约', v: String(selectedSlot.currentLeaseId ?? '无') },
        { k: '分支', v: String(selectedSlot.branch ?? selectedSlot.baselineBranch ?? '—') },
        { k: '隔离原因', v: String(selectedSlot.quarantineReason ?? '—') },
      ]
    : [];

  const rawBackups: PoolBackupInput[] = input.backups ?? selectedSlot?.backups ?? [];
  const backups: PoolBackupViewItem[] = rawBackups.map((b, idx) => {
    const id = String(b.id ?? b.backupId ?? `backup-${idx}`);
    const kind = String(b.backupKind ?? b.kind ?? 'backup');
    const tier = String(b.tier ?? 'rolling');
    const blobAvailable = b.blobAvailable !== false;
    const shas = b.sha256s ?? (b.sha256 ? [b.sha256] : []);
    const shaText = shas.length > 0 ? shas.map((s) => s.slice(0, 12)).join(', ') : '无 sha 记录';
    return {
      id,
      label: `${kind} (${tier})`,
      meta: shaText,
      badgeTone: blobAvailable ? 'success' : 'muted',
      blobAvailable,
      text: blobAvailable
        ? `备份 ${id} [${kind}/${tier}] blob 可用（sha256=${shaText}）`
        : `备份 ${id} [${kind}/${tier}] blobAvailable=false：blob 已回收，仅存审计 sha256（${shaText}），不可直接恢复字节`,
      restoreHint: blobAvailable
        ? `git bundle verify + fetch 恢复（sha=${shas[0] ?? shaText}）`
        : `blobAvailable=false：仅可审计 sha256=${shas.join(', ') || 'none'}，不提供一键恢复`,
    };
  });

  const state: PoolPaneViewModel['state'] = input.loading
    ? 'loading'
    : input.error
      ? 'error'
      : filteredSlots.length === 0
        ? 'empty'
        : 'success';

  const vm: PoolPaneViewModel = {
    state,
    viewState: state,
    loading: input.loading,
    isEmpty: state === 'empty',
    title: '目录池与互斥控制台',
    stats,
    tabs,
    activePoolFilter: effectiveTab,
    poolFilter: effectiveTab,
    columns,
    cols: columns,
    rows,
    detailKv,
    backups,
    casBackups: backups,
    summary: {
      availableDedicated,
      occupied,
      queued,
      protectedUnadmitted,
    },
  };
  if (input.error !== undefined) vm.error = input.error;
  if (selectedSlotId !== undefined) vm.selectedSlotId = selectedSlotId;
  if (selectedSlot !== undefined) vm.selectedSlot = selectedSlot;
  return vm;
}
