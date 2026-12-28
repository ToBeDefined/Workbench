import { describe, expect, it, vi } from 'vitest';
import { View } from '@stencil-hq/tern';
import type { Node } from '@stencil-hq/tern';
import { renderMissionPane } from '../src/mission-pane.js';
import type { MissionTab, MissionViewInput } from '../src/mission-pane.js';

function makeInput(overrides: Partial<MissionViewInput> = {}): MissionViewInput {
  return {
    loading: false,
    activeTab: 'overview',
    summary: { running: 2, pendingGates: 1, passRateText: '96%', costText: '$1.25' },
    selectedTask: {
      id: 'task-1',
      title: '实现登录页',
      workspaceModeText: 'multi-git / worktree+reflink',
      compositeOrTreeHash: 'abc123def456',
    },
    repos: [
      { repoId: 'r-core', relPath: 'FutuClientCore', mode: 'worktree', branchText: 'wb/login-core', treeHash: 'aaaabbbbccccdddd', hasChanges: true, changedCount: 4 },
      { repoId: 'r-ui', relPath: 'FutuClientUI', mode: 'worktree', branchText: 'wb/login-ui', treeHash: 'eeeeffff11112222', hasChanges: true, changedCount: 2 },
      { repoId: 'r-ios', relPath: 'FutuClientiOS', mode: 'reflink', branchText: 'wb/login-ios', treeHash: '3333444455556666', hasChanges: false },
    ],
    gates: [
      {
        id: 'gate-1',
        title: '允许推送 wb/login-core',
        risk: 'medium',
        summary: '推送到 wb/ 前缀任务分支',
        status: 'open',
        choices: [{ id: 'allow_once', label: '仅此次允许' }, { id: 'reject_once', label: '拒绝' }],
      },
    ],
    evidence: [
      { platform: 'ios', device: 'WB-iOS-0', verdict: 'pass', treeHashLabel: 'aaaabbbb', stale: false },
      { platform: 'android', device: 'wb_android_0', verdict: 'fail', treeHashLabel: '00001111', stale: true },
    ],
    changeSet: {
      id: 'cs-1',
      items: [
        { repoId: 'r-core', mrLabel: 'core!101', headSha: '1234567890abcdef', ciStatus: 'success', state: 'opened', linkedCount: 1 },
        { repoId: 'r-ui', mrLabel: 'ui!202', headSha: 'abcdef1234567890', ciStatus: 'success', state: 'opened', linkedCount: 1 },
      ],
    },
    ...overrides,
  };
}

function isNode(v: unknown): v is Node {
  return !!v && typeof v === 'object' && typeof (v as { kind?: unknown }).kind === 'string' && Array.isArray((v as { children?: unknown }).children);
}

function walk(node: unknown): Node[] {
  if (!isNode(node)) return [];
  const out: Node[] = [node];
  for (const c of node.children) out.push(...walk(c));
  return out;
}

function kindsIn(root: unknown): string[] {
  return walk(root).map((n) => n.kind);
}

function findKind(root: unknown, kind: string): Node | undefined {
  return walk(root).find((n) => n.kind === kind);
}

function collectText(root: unknown): string {
  const parts: string[] = [];
  for (const n of walk(root)) {
    const p = n.props as Record<string, unknown>;
    if (typeof p.text === 'string') parts.push(p.text);
    if (typeof p.head === 'string') parts.push(p.head);
    if (typeof p.meta === 'string') parts.push(p.meta);
    if (typeof p.note === 'string') parts.push(p.note);
    if (Array.isArray(p.spans)) {
      for (const s of p.spans) {
        if (typeof s === 'string') parts.push(s);
        else if (s && typeof s === 'object' && typeof (s as { t?: unknown }).t === 'string') parts.push((s as { t: string }).t);
      }
    }
    if (Array.isArray(p.items)) {
      for (const it of p.items) {
        if (it && typeof it === 'object') {
          for (const v of Object.values(it as Record<string, unknown>)) {
            if (typeof v === 'string') parts.push(v);
          }
        }
      }
    }
  }
  return parts.join('\n');
}

function assertNoDuplicateSiblingKeys(root: unknown): void {
  for (const n of walk(root)) {
    const seen = new Set<unknown>();
    for (const child of n.children) {
      const k = (child as Node).props?.key;
      if (k !== undefined && k !== null) {
        expect(seen.has(k), `duplicate sibling key ${String(k)} under ${n.kind}`).toBe(false);
        seen.add(k);
      }
    }
  }
}

const noopHandlers = {
  onSelectTab: () => undefined,
  onSelectTask: () => undefined,
  onSelectRepo: () => undefined,
  onResolveGate: () => undefined,
  onAction: () => undefined,
};

describe('M2-TSP-02 native TSX Mission Control pane', () => {
  it('renders all 5 tabs with unique sibling keys and no ViewError, hitting native kinds', () => {
    const tabs: MissionTab[] = ['overview', 'repos', 'gates', 'evidence', 'changeset'];
    for (const tab of tabs) {
      const root = renderMissionPane(makeInput({ activeTab: tab }), noopHandlers);
      expect(root).toBeTruthy();
      expect(() => View.from(root)).not.toThrow();
      assertNoDuplicateSiblingKeys(root);

      const kinds = kindsIn(root);
      expect(kinds).toContain('col');
      expect(kinds).toContain('stats');
      expect(kinds).toContain('tabs');
      expect(kinds).not.toContain('skeleton');
      expect(kinds).not.toContain('empty');
    }

    const ov = renderMissionPane(makeInput({ activeTab: 'overview' }), noopHandlers);
    for (const k of ['card', 'kv', 'tool', 'meter', 'table', 'badge', 'text']) {
      expect(kindsIn(ov)).toContain(k);
    }

    const tabsNode = findKind(ov, 'tabs')!;
    expect((tabsNode.props as Record<string, unknown>).variant).toBe('underline');

    // Exercise onSelectTab and onResolveGate callbacks through real node handlers
    const onSelectTab = vi.fn();
    const onResolveGate = vi.fn();
    const h = { ...noopHandlers, onSelectTab, onResolveGate };
    const rootH = renderMissionPane(makeInput({ activeTab: 'gates' }), h);
    const tabsH = findKind(rootH, 'tabs')!;
    tabsH.handlers?.onChange?.({ ev: 'change', sf: 's1', id: tabsH.props.key ? String(tabsH.props.key) : 't', value: 'repos', raw: {} } as never);
    expect(onSelectTab).toHaveBeenCalledWith('repos');

    const choiceGroup = walk(rootH).find((n) => n.kind === 'buttons' && n.props.key === 'gate-choices')!;
    expect(choiceGroup.children.length).toBeGreaterThanOrEqual(2);
    (choiceGroup.children[0] as Node).handlers?.onClick?.({ ev: 'action', sf: 's1', id: 'b1', act: 'click', raw: {} } as never);
    expect(onResolveGate).toHaveBeenCalledWith('gate-1', 'allow_once');
  });

  it('multi-repo table renders 3 repos (2 worktree + 1 reflink) with exactly one grow column and Evidence scope note', () => {
    const root = renderMissionPane(makeInput({ activeTab: 'repos', selectedRepoId: 'r-ios' }), noopHandlers);
    const tbl = findKind(root, 'table')!;
    const cols = ((tbl.props as Record<string, unknown>).cols ?? (tbl.props as Record<string, unknown>).columns) as Array<Record<string, unknown>>;
    expect(cols.filter((c) => Boolean(c.grow))).toHaveLength(1);

    const rows = (tbl.props as Record<string, unknown>).rows as Array<{ id: string; cells: Record<string, { badge?: { text: string } }> }>;
    expect(rows).toHaveLength(3);
    const modeBadges = rows.map((r) => r.cells.mode?.badge?.text).sort();
    expect(modeBadges).toEqual(['reflink', 'worktree', 'worktree'].sort());

    const text = collectText(root);
    expect(text).toContain('Evidence');
    expect(text).toContain('treeHash');
    expect(text).toContain('FutuClientiOS');
  });

  it('ChangeSet shows MR rows only for hasChanges=true repos and mentions unchanged repos in muted note plus no-auto-merge endpoint card', () => {
    // Case A: items has 2 changed items, repos has 3 (1 unchanged)
    const rA = renderMissionPane(makeInput({ activeTab: 'changeset' }), noopHandlers);
    expect(() => View.from(rA)).not.toThrow();
    const tA = walk(rA).find((n) => n.kind === 'table' && n.props.key === 'changeset-table')!;
    const rowsA = (tA.props as Record<string, unknown>).rows as Array<{ id: string; cells: { mr: string } }>;
    expect(rowsA).toHaveLength(2);
    expect(rowsA.map((r) => r.id).sort()).toEqual(['r-core', 'r-ui']);
    expect(rowsA.some((r) => r.id === 'r-ios')).toBe(false);
    const textA = collectText(rA);
    expect(textA).toContain('无代码改动，未创建 MR');
    expect(textA).toContain('r-ios');
    expect(textA).toContain('Draft MR');
    expect(textA).toContain('不自动合并');

    // Case B: items includes unchanged 3rd item -> still filtered out of MR rows
    const inputB = makeInput({
      activeTab: 'changeset',
      changeSet: {
        id: 'cs-1',
        items: [
          ...makeInput().changeSet!.items,
          { repoId: 'r-ios', mrLabel: '', headSha: '0000', ciStatus: '-', state: 'unchanged', linkedCount: 0, hasChanges: false },
        ],
      },
    });
    const rB = renderMissionPane(inputB, noopHandlers);
    const tB = walk(rB).find((n) => n.kind === 'table' && n.props.key === 'changeset-table')!;
    const rowsB = (tB.props as Record<string, unknown>).rows as Array<{ id: string }>;
    expect(rowsB).toHaveLength(2);
    expect(collectText(rB)).toContain('r-ios');
  });

  it('four states loading / error / empty / success render distinct components without blank screen', () => {
    const loading = renderMissionPane(makeInput({ loading: true }), noopHandlers);
    expect(findKind(loading, 'skeleton')).toBeDefined();
    expect(() => View.from(loading)).not.toThrow();

    const error = renderMissionPane(makeInput({ error: 'Core UDS 连接断开' }), noopHandlers);
    const errCard = walk(error).find((n) => n.kind === 'card' && n.props.tone === 'error');
    expect(errCard).toBeDefined();
    expect(collectText(error)).toContain('Core UDS 连接断开');

    for (const tab of ['overview', 'repos', 'gates', 'evidence', 'changeset'] as MissionTab[]) {
      const emptyRoot = renderMissionPane(
        makeInput({
          activeTab: tab,
          repos: tab === 'overview' || tab === 'repos' ? [] : makeInput().repos,
          gates: tab === 'overview' || tab === 'gates' ? [] : makeInput().gates,
          evidence: [],
          changeSet: undefined,
          selectedTask: tab === 'overview' ? undefined : makeInput().selectedTask,
        }),
        noopHandlers
      );
      expect(findKind(emptyRoot, 'empty'), `tab ${tab} should render <empty>`).toBeDefined();
      expect(() => View.from(emptyRoot)).not.toThrow();
      assertNoDuplicateSiblingKeys(emptyRoot);
    }

    const success = renderMissionPane(makeInput({ activeTab: 'repos' }), noopHandlers);
    expect(findKind(success, 'table')).toBeDefined();
    expect(findKind(success, 'empty')).toBeUndefined();
    expect(findKind(success, 'skeleton')).toBeUndefined();
  });
});
