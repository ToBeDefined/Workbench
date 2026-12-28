import type { SpanData, StatItem, Tab, TableCell, TableCol, TableRow, Tone } from '@stencil-hq/tern';

export type MissionTab = 'overview' | 'repos' | 'gates' | 'evidence' | 'changeset';

export const MISSION_TABS: readonly MissionTab[] = ['overview', 'repos', 'gates', 'evidence', 'changeset'];

export function isMissionTab(v: unknown): v is MissionTab {
  return typeof v === 'string' && (MISSION_TABS as readonly string[]).includes(v);
}

export interface MissionRepoItem {
  repoId: string;
  relPath: string;
  mode: string;
  branchText: string;
  treeHash: string;
  hasChanges: boolean;
  changedCount?: number;
}

export interface MissionGateItem {
  id: string;
  title: string;
  risk: string;
  summary: string;
  status: string;
  choices: Array<{ id: string; label: string }>;
}

export interface MissionEvidenceItem {
  platform: string;
  device: string;
  verdict: string;
  treeHashLabel: string;
  stale: boolean;
}

export interface MissionChangeSetItem {
  repoId: string;
  mrLabel: string;
  headSha: string;
  ciStatus: string;
  state: string;
  linkedCount: number;
  hasChanges?: boolean;
}

export interface MissionViewInput {
  loading: boolean;
  error?: string;
  activeTab: MissionTab;
  summary: { running: number; pendingGates: number; passRateText: string; costText: string };
  selectedTask?: { id: string; title: string; workspaceModeText: string; compositeOrTreeHash: string };
  repos: MissionRepoItem[];
  gates: MissionGateItem[];
  evidence: MissionEvidenceItem[];
  changeSet?: { id: string; items: MissionChangeSetItem[] };
  selectedRepoId?: string;
}

export interface TableViewModel {
  columns: TableCol[];
  cols: TableCol[];
  rows: TableRow[];
}

function shortHash(h: string, len = 8): string {
  return h.length > len ? h.slice(0, len) : h;
}

export function repoModeTone(mode: string): Tone {
  if (mode === 'worktree' || mode === 'multi-worktree') return 'accent';
  if (mode === 'reflink' || mode === 'reflink-snapshot' || mode === 'pool') return 'info';
  if (mode === 'in-place' || mode === 'in-place-locked') return 'warning';
  return 'neutral';
}

export function verdictTone(verdict: string): Tone {
  const v = verdict.toLowerCase();
  if (v === 'pass' || v === 'passed' || v === 'green') return 'success';
  if (v === 'fail' || v === 'failed') return 'error';
  if (v === 'inconclusive' || v === 'infrastructure_error') return 'warning';
  return 'neutral';
}

export function ciTone(ci: string): Tone {
  const c = ci.toLowerCase();
  if (c === 'success' || c === 'passed' || c === 'green') return 'success';
  if (c === 'failed' || c === 'fail' || c === 'canceled') return 'error';
  if (c === 'running' || c === 'queued' || c === 'pending') return 'pending';
  return 'muted';
}

export function riskTone(risk: string): Tone {
  const r = risk.toLowerCase();
  if (r === 'high') return 'error';
  if (r === 'medium') return 'warning';
  return 'muted';
}

export function buildMissionTabs(input: MissionViewInput): Tab[] {
  const openGates = input.gates.filter((g) => g.status === 'open' || !g.status).length;
  const csCount = input.changeSet?.items.length ?? 0;
  return [
    { id: 'overview', label: ['总览'] },
    { id: 'repos', label: [`多仓工作区 `, { t: `(${input.repos.length})`, s: 'muted' }] },
    { id: 'gates', label: [`审批 Gates `, { t: `(${openGates})`, s: 'muted' }] },
    { id: 'evidence', label: [`证据 `, { t: `(${input.evidence.length})`, s: 'muted' }] },
    { id: 'changeset', label: [`跨仓 ChangeSet `, { t: `(${csCount})`, s: 'muted' }] },
  ];
}

export function buildSummaryStats(input: MissionViewInput): StatItem[] {
  return [
    { label: '运行中任务', value: String(input.summary.running), tone: input.summary.running > 0 ? 'accent' : 'muted' },
    { label: '待审批 Gate', value: String(input.summary.pendingGates), tone: input.summary.pendingGates > 0 ? 'warning' : 'muted' },
    { label: '验证通过率', value: input.summary.passRateText, tone: 'success' },
    { label: '累计成本', value: input.summary.costText, tone: 'neutral' },
  ];
}

export function buildReposTable(input: MissionViewInput, rowsSource?: MissionRepoItem[]): TableViewModel {
  const source = rowsSource ?? input.repos;
  const cols: TableCol[] = [
    { id: 'relPath', head: '仓库路径', grow: 1, priority: 10 },
    { id: 'mode', head: '隔离模式', priority: 7 },
    { id: 'branch', head: '分支', mono: true, priority: 8 },
    { id: 'treeHash', head: 'treeHash', mono: true, priority: 4 },
    { id: 'changes', head: '改动数', align: 'end', mono: true, priority: 5 },
  ];
  const rows: TableRow[] = source.map((r) => ({
    id: r.repoId,
    cells: {
      relPath: r.relPath,
      mode: { badge: { text: r.mode, tone: repoModeTone(r.mode) } },
      branch: r.branchText,
      treeHash: shortHash(r.treeHash),
      changes: String(r.changedCount ?? (r.hasChanges ? 1 : 0)),
    } satisfies Record<string, TableCell>,
  }));
  return { columns: cols, cols, rows };
}

export function buildGatesTable(input: MissionViewInput): TableViewModel {
  const cols: TableCol[] = [
    { id: 'title', head: '审批事项', grow: 1, priority: 10 },
    { id: 'risk', head: '风险', priority: 6 },
    { id: 'status', head: '状态', priority: 7 },
    { id: 'id', head: 'ID', mono: true, priority: 3 },
  ];
  const rows: TableRow[] = input.gates.map((g) => ({
    id: g.id,
    cells: {
      title: g.title,
      risk: { badge: { text: g.risk, tone: riskTone(g.risk) } },
      status: { badge: { text: g.status || 'open', tone: g.status === 'resolved' ? 'success' : 'warning' } },
      id: shortHash(g.id, 12),
    } satisfies Record<string, TableCell>,
  }));
  return { columns: cols, cols, rows };
}

export function buildEvidenceTable(input: MissionViewInput): TableViewModel {
  const cols: TableCol[] = [
    { id: 'device', head: '设备', grow: 1, priority: 10 },
    { id: 'platform', head: '平台', priority: 8 },
    { id: 'verdict', head: '结论', priority: 7 },
    { id: 'treeHash', head: 'treeHash', mono: true, priority: 5 },
    { id: 'fresh', head: '时效', priority: 4 },
  ];
  const rows: TableRow[] = input.evidence.map((e, i) => ({
    id: `${e.platform}:${e.device}:${i}`,
    cells: {
      device: e.device,
      platform: e.platform,
      verdict: { badge: { text: e.verdict, tone: verdictTone(e.verdict) } },
      treeHash: e.treeHashLabel,
      fresh: e.stale
        ? { badge: { text: 'stale', tone: 'warning' } }
        : { badge: { text: '当前有效', tone: 'success' } },
    } satisfies Record<string, TableCell>,
  }));
  return { columns: cols, cols, rows };
}

export function filterChangeSetItems(input: MissionViewInput): { changedItems: MissionChangeSetItem[]; unchangedRepoIds: string[] } {
  const items = input.changeSet?.items ?? [];
  const changedItems: MissionChangeSetItem[] = [];
  const unchangedSet = new Set<string>();

  for (const r of input.repos) {
    if (!r.hasChanges) unchangedSet.add(r.repoId);
  }

  for (const item of items) {
    const repo = input.repos.find((r) => r.repoId === item.repoId);
    const explicit = typeof item.hasChanges === 'boolean' ? item.hasChanges : undefined;
    const hasChanges = explicit ?? (repo ? repo.hasChanges : item.state !== 'unchanged' && item.mrLabel !== '');
    if (hasChanges) {
      changedItems.push(item);
    } else {
      unchangedSet.add(item.repoId);
    }
  }

  return { changedItems, unchangedRepoIds: [...unchangedSet] };
}

export function buildChangeSetTable(input: MissionViewInput): TableViewModel & {
  changedItems: MissionChangeSetItem[];
  unchangedNote: string;
  allCiGreen: boolean;
  finishText: string;
} {
  const { changedItems, unchangedRepoIds } = filterChangeSetItems(input);
  const cols: TableCol[] = [
    { id: 'mr', head: '跨仓 MR', grow: 1, priority: 10 },
    { id: 'headSha', head: '精确 headSha', mono: true, priority: 7 },
    { id: 'ci', head: 'CI', priority: 6 },
    { id: 'state', head: '状态', priority: 5 },
    { id: 'linked', head: '关联数', align: 'end', mono: true, priority: 3 },
  ];
  const rows: TableRow[] = changedItems.map((item) => ({
    id: item.repoId,
    cells: {
      mr: item.mrLabel || item.repoId,
      headSha: shortHash(item.headSha, 12),
      ci: { badge: { text: item.ciStatus, tone: ciTone(item.ciStatus) } },
      state: item.state,
      linked: String(item.linkedCount),
    } satisfies Record<string, TableCell>,
  }));

  const unchangedNote = unchangedRepoIds.length > 0
    ? `无代码改动，未创建 MR：${unchangedRepoIds.join('、')}`
    : '';
  const allCiGreen = changedItems.length > 0 && changedItems.every((i) => {
    const s = i.ciStatus.toLowerCase();
    return s === 'success' || s === 'passed' || s === 'green';
  });
  const finishText = allCiGreen
    ? 'Draft MR 已全部就绪且当前 headSha 对应 CI 绿，等待人工 Merge，不自动合并'
    : '交付终点：Draft MR + 当前 headSha CI 绿后进入等待人工 Merge，不自动合并（MR 间链接矩阵随 headSha 精确更新）';

  return { columns: cols, cols, rows, changedItems, unchangedNote, allCiGreen, finishText };
}

export function buildRepoDetailKv(repo: MissionRepoItem): Array<{ k: string; v: string }> {
  return [
    { k: '仓库 ID', v: repo.repoId },
    { k: '隔离模式', v: repo.mode },
    { k: '分支', v: repo.branchText },
    { k: 'treeHash', v: repo.treeHash },
    { k: '改动状态', v: repo.hasChanges ? `有改动 (${repo.changedCount ?? 1})` : '无改动' },
  ];
}

export const HEAD_TITLE_SPAN: SpanData = { t: 'Workbench Mission Control', s: 'title' };
