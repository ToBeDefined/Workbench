export interface ChangeSetLinkItemLike {
  repoId?: string | undefined;
  repo_id?: string | undefined;
  repo?: string | undefined;
  projectPath?: string | undefined;
  project?: string | number | undefined;
  title?: string | undefined;
  mrIid?: number | string | undefined;
  mr_iid?: number | string | undefined;
  iid?: number | string | undefined;
  mrUrl?: string | undefined;
  mr_url?: string | undefined;
  url?: string | undefined;
  webUrl?: string | undefined;
  headSha?: string | undefined;
  head_sha?: string | undefined;
  sha?: string | undefined;
  ciStatus?: string | undefined;
  ci_status?: string | undefined;
  pipelineStatus?: string | undefined;
  state?: string | undefined;
  status?: string | undefined;
  mergeOrder?: number | undefined;
  dependsOnRepos?: string[] | undefined;
  dependsOn?: string[] | undefined;
}

export interface RenderChangesetLinksOptions {
  dependsOnReposByRepo?: Record<string, string[]> | undefined;
}

export interface ChangeSetLinkSource {
  id?: string | undefined;
  changesetId?: string | undefined;
  changeset_id?: string | undefined;
  title?: string | undefined;
  branchSlug?: string | undefined;
  branch_slug?: string | undefined;
  items?: ChangeSetLinkItemLike[] | undefined;
  mrs?: ChangeSetLinkItemLike[] | undefined;
  dependsOnReposByRepo?: Record<string, string[]> | undefined;
}

const CLOSING_PREFIX = '<!-- /wb-changeset:';

export function changesetOpenMarker(changesetId: string): string {
  const clean = String(changesetId).replace(/[<>]/g, '');
  return `<!-- wb-changeset:${clean} -->`;
}

export function changesetCloseMarker(changesetId: string): string {
  const clean = String(changesetId).replace(/[<>]/g, '');
  return `${CLOSING_PREFIX}${clean} -->`;
}

function escapeCell(raw: unknown): string {
  return String(raw ?? '')
    .replace(/\r?\n/g, ' ')
    .replace(/\|/g, '\\|')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .trim();
}

function cleanUrl(raw: unknown): string {
  return String(raw ?? '').replace(/[\s<>()"']/g, '');
}

function itemRepoId(item: ChangeSetLinkItemLike, index: number): string {
  return String(item.repoId ?? item.repo_id ?? item.repo ?? `repo-${index + 1}`);
}

export function computeChangesetMergeOrder(
  items: ChangeSetLinkItemLike[],
  dependsOnReposByRepo?: Record<string, string[]>,
): string[] {
  const idList: string[] = [];
  const depsMap = new Map<string, Set<string>>();
  items.forEach((item, i) => {
    const id = itemRepoId(item, i);
    if (!idList.includes(id)) idList.push(id);
    const deps = item.dependsOnRepos ?? item.dependsOn ?? dependsOnReposByRepo?.[id] ?? [];
    depsMap.set(id, new Set(deps.map(String)));
  });

  const inSet = new Set(idList);
  const remaining = new Set(idList);
  const ordered: string[] = [];
  while (remaining.size > 0) {
    const ready = [...remaining].filter((id) => {
      const deps = depsMap.get(id) ?? new Set<string>();
      for (const d of deps) {
        if (inSet.has(d) && remaining.has(d)) return false;
      }
      return true;
    }).sort((a, b) => a.localeCompare(b));

    const batch = ready.length > 0 ? ready : [...remaining].sort((a, b) => a.localeCompare(b));
    for (const id of batch) {
      if (remaining.has(id)) {
        remaining.delete(id);
        ordered.push(id);
      }
    }
  }
  return ordered;
}

export function renderChangesetLinksMarkdown(
  changeset: ChangeSetLinkSource,
  currentRepoId?: string | undefined,
  options: RenderChangesetLinksOptions = {},
): string {
  const cs = changeset ?? {};
  const changesetId = String(cs.id ?? cs.changesetId ?? cs.changeset_id ?? 'changeset');
  const rawItems = Array.isArray(cs.items) ? cs.items : (Array.isArray(cs.mrs) ? cs.mrs : []);
  const depsMap = options.dependsOnReposByRepo ?? cs.dependsOnReposByRepo;
  const topoIds = computeChangesetMergeOrder(rawItems, depsMap);
  const orderByRepo = new Map<string, number>(topoIds.map((id, idx) => [id, idx + 1]));

  const rows = rawItems
    .map((item, idx) => {
      const repoId = itemRepoId(item, idx);
      return { item, repoId, order: orderByRepo.get(repoId) ?? (item.mergeOrder ?? idx + 1) };
    })
    .sort((a, b) => (a.order - b.order) || a.repoId.localeCompare(b.repoId));

  const lines: string[] = [
    changesetOpenMarker(changesetId),
    '## 跨仓关联变更集 / Linked ChangeSet',
    '',
    `- ChangeSet: \`${escapeCell(changesetId)}\` · 统一分支 \`wb/${escapeCell(cs.branchSlug ?? cs.branch_slug ?? '')}\`（仅按依赖顺序人工合并，工作台绝不自动 merge）`,
    '',
    '| mergeOrder | repo | MR | head (short) | CI 状态 | MR 状态 |',
    '| --- | --- | --- | --- | --- | --- |',
  ];

  for (const r of rows) {
    const item = r.item;
    const iid = item.mrIid ?? item.mr_iid ?? item.iid;
    const url = cleanUrl(item.mrUrl ?? item.mr_url ?? item.url ?? item.webUrl ?? '');
    const mrLabel = iid !== undefined && iid !== null && String(iid) !== ''
      ? (url ? `[!${escapeCell(iid)}](${url})` : `!${escapeCell(iid)}`)
      : '(pending)';
    const sha = String(item.headSha ?? item.head_sha ?? item.sha ?? '').slice(0, 8) || '-';
    const ci = String(item.ciStatus ?? item.ci_status ?? item.pipelineStatus ?? 'pending');
    const state = String(item.state ?? 'opened');
    const currentMark = currentRepoId !== undefined && r.repoId === currentRepoId ? ' (当前)' : '';
    lines.push(
      `| ${r.order} | ${escapeCell(r.repoId)}${currentMark} | ${mrLabel} | \`${escapeCell(sha)}\` | ${escapeCell(ci)} | ${escapeCell(state)} |`,
    );
  }

  if (rows.length === 0) {
    lines.push('| - | (no changed repos) | - | - | - | - |');
  }

  lines.push('', changesetCloseMarker(changesetId));
  return lines.join('\n');
}

export function upsertSectionInDescription(
  existingDesc: string | null | undefined,
  sectionMarkdown: string,
): string {
  const desc = typeof existingDesc === 'string' ? existingDesc : '';
  const block = sectionMarkdown.trim();
  const openMatch = /<!--\s*wb-changeset:([^\s>]+)\s*-->/.exec(block);
  if (!openMatch) return desc;

  const changesetId = openMatch[1];
  const openMarkerRe = new RegExp(`<!--\\s*wb-changeset:${escapeRegExp(changesetId)}\\s*-->`);
  const closeMarker = changesetCloseMarker(changesetId);

  const lines = desc.replace(/\r\n/g, '\n').split('\n');
  const openLineIdx = lines.findIndex((l) => openMarkerRe.test(l));

  if (openLineIdx >= 0) {
    let endLineIdx = openLineIdx;
    const closeLineIdx = lines.findIndex((l, i) => i >= openLineIdx && l.includes(closeMarker));
    if (closeLineIdx >= 0) {
      endLineIdx = closeLineIdx;
    } else {
      let seenBlank = false;
      let j = openLineIdx + 1;
      for (; j < lines.length; j += 1) {
        const t = lines[j].trim();
        if (t === '') {
          seenBlank = true;
          continue;
        }
        if (seenBlank && !t.startsWith('|')) break;
      }
      endLineIdx = j - 1;
    }

    const before = lines.slice(0, openLineIdx).join('\n').replace(/\s+$/, '');
    const after = lines.slice(endLineIdx + 1).join('\n').replace(/^\s+/, '');
    const parts = [before, block, after].filter((s) => s.length > 0);
    const out = parts.join('\n\n');
    return out.length > 0 ? `${out}\n` : '';
  }

  const base = desc.replace(/\s+$/, '');
  return `${base ? `${base}\n\n` : ''}${block}\n`;
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

export function countChangesetSections(desc: string, changesetId?: string): number {
  const re = changesetId
    ? new RegExp(`<!--\\s*wb-changeset:${escapeRegExp(changesetId)}\\s*-->`, 'g')
    : /<!--\s*wb-changeset:[^\s>]+\s*-->/g;
  return (desc.match(re) ?? []).length;
}
