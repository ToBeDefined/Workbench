import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import type { DatabaseSync } from 'node:sqlite';

export interface BoundRepoLike {
  repoId?: string | undefined;
  id?: string | undefined;
  relPath?: string | undefined;
  isolatedDir?: string | undefined;
  originalRoot?: string | undefined;
  worktreePath?: string | undefined;
  repoRoot?: string | undefined;
  path?: string | undefined;
  mode?: string | undefined;
  baseSha?: string | undefined;
  currentTreeHash?: string | null | undefined;
  baselineTreeHash?: string | null | undefined;
  branchName?: string | null | undefined;
  hasChanges?: boolean | undefined;
  dependsOnRepos?: string[] | undefined;
  targetBranch?: string | undefined;
  [key: string]: unknown;
}

export interface WorkspaceSetLike {
  id?: string | undefined;
  workspaceSetId?: string | undefined;
  taskId?: string | undefined;
  projectKey?: string | undefined;
  topology?: string | undefined;
  repos?: BoundRepoLike[] | undefined;
  boundRepos?: BoundRepoLike[] | undefined;
}

export interface ChangeSetRepoItem {
  repoId: string;
  projectPath: string;
  project: string | number;
  repoRoot?: string | undefined;
  sourceBranch: string;
  targetBranch: string;
  baseSha: string;
  headSha?: string | undefined;
  commitSha?: string | undefined;
  mrIid?: number | undefined;
  mrUrl?: string | undefined;
  state: string;
  ciStatus: string;
  pipelineId?: string | undefined;
  pipelineSha?: string | undefined;
  infraFailure?: boolean | undefined;
  hasChanges: boolean;
  mergeOrder: number;
  dependsOnRepos: string[];
  evidenceSummary?: string | undefined;
  description?: string | undefined;
  baseDescriptionBackup?: string | undefined;
}

export interface ChangeSet {
  id: string;
  changesetId: string;
  taskId: string;
  projectKey: string;
  branchSlug: string;
  branch: string;
  title: string;
  status: string;
  loops: number;
  createdAt: number;
  updatedAt: number;
  terminalAt?: number | null | undefined;
  items: ChangeSetRepoItem[];
  mrs: ChangeSetRepoItem[];
  allRepos: ChangeSetRepoItem[];
  linksMarkdown?: string | undefined;
}

export interface BuildChangeSetInput {
  taskId: string;
  workspaceSet: WorkspaceSetLike | BoundRepoLike[];
  gitlabProjectsByRepo: Record<string, string | number> | ((repoId: string) => string | number | undefined);
  db?: DatabaseSync | undefined;
  changesetId?: string | undefined;
  projectKey?: string | undefined;
  branchSlug?: string | undefined;
  title?: string | undefined;
  status?: string | undefined;
  targetBranch?: string | undefined;
  targetBranchesByRepo?: Record<string, string> | undefined;
  repoRootsByRepo?: Record<string, string> | undefined;
  dependsOnReposByRepo?: Record<string, string[]> | undefined;
  evidenceByRepo?: Record<string, string> | undefined;
  nowMs?: number | undefined;
}

export function slugifyBranchSlug(raw: string): string {
  const s = String(raw || 'changeset')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40)
    .replace(/-+$/g, '');
  return s.length > 0 ? s : 'changeset';
}

export function resolveBoundRepoId(r: BoundRepoLike, index: number): string {
  return String(r.repoId ?? r.id ?? `repo-${index + 1}`);
}

function resolveBoundRepoRoot(r: BoundRepoLike, repoId: string, overrides?: Record<string, string>): string | undefined {
  return overrides?.[repoId] ?? r.isolatedDir ?? r.worktreePath ?? r.repoRoot ?? r.path ?? r.originalRoot;
}

function gitOutputSync(cwd: string, args: string[]): string | null {
  try {
    return execFileSync('git', args, {
      cwd,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      timeout: 15_000,
      env: { ...process.env, GIT_TERMINAL_PROMPT: '0' },
    }).trim();
  } catch {
    return null;
  }
}

export function detectRepoHasChanges(r: BoundRepoLike, repoRoot: string | undefined): boolean {
  if (typeof r.hasChanges === 'boolean') return r.hasChanges;
  if (typeof r.currentTreeHash === 'string' && r.currentTreeHash.length > 0 && typeof r.baselineTreeHash === 'string' && r.baselineTreeHash.length > 0) {
    return r.currentTreeHash !== r.baselineTreeHash;
  }
  if (!repoRoot || !fs.existsSync(repoRoot)) return false;
  const inside = gitOutputSync(repoRoot, ['rev-parse', '--is-inside-work-tree']);
  if (inside !== 'true') return false;

  const headSha = gitOutputSync(repoRoot, ['rev-parse', 'HEAD']);
  if (r.baseSha && headSha && headSha !== r.baseSha) return true;
  if (!headSha) return true; // repo has unborn HEAD with working tree files

  const porcelain = gitOutputSync(repoRoot, ['status', '--porcelain']);
  return (porcelain ?? '').trim().length > 0;
}

export function topoSortRepoIds(items: Array<{ repoId: string; dependsOnRepos?: string[] | undefined }>): string[] {
  const allIds = [...new Set(items.map((i) => i.repoId))].sort((a, b) => a.localeCompare(b));
  const inSet = new Set(allIds);
  const depMap = new Map<string, Set<string>>();
  for (const it of items) {
    depMap.set(it.repoId, new Set((it.dependsOnRepos ?? []).map(String).filter((d) => inSet.has(d))));
  }
  const remaining = new Set(allIds);
  const out: string[] = [];
  while (remaining.size > 0) {
    const ready = [...remaining].filter((id) => {
      for (const d of depMap.get(id) ?? []) if (remaining.has(d)) return false;
      return true;
    }).sort((a, b) => a.localeCompare(b));
    const batch = ready.length > 0 ? ready : [...remaining].sort((a, b) => a.localeCompare(b));
    for (const id of batch) {
      if (remaining.has(id)) {
        remaining.delete(id);
        out.push(id);
      }
    }
  }
  return out;
}

export function persistChangeSetToDb(db: DatabaseSync, cs: ChangeSet): void {
  const runTx = (): void => {
    db.prepare(
      `INSERT INTO changesets (id, task_id, project_key, branch_slug, title, status, loops, created_at, updated_at, terminal_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT(id) DO UPDATE SET
         task_id = excluded.task_id,
         project_key = excluded.project_key,
         branch_slug = excluded.branch_slug,
         title = excluded.title,
         status = excluded.status,
         loops = excluded.loops,
         updated_at = excluded.updated_at,
         terminal_at = excluded.terminal_at`,
    ).run(
      cs.id,
      cs.taskId,
      cs.projectKey,
      cs.branchSlug,
      cs.title,
      cs.status,
      cs.loops,
      cs.createdAt,
      cs.updatedAt,
      cs.terminalAt ?? null,
    );

    for (const item of cs.items) {
      if (!item.hasChanges) continue;
      db.prepare(
        `INSERT INTO changeset_mrs (
           id, changeset_id, repo_id, project_path, source_branch, target_branch,
           base_sha, head_sha, mr_iid, mr_url, state, ci_status, pipeline_id, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(changeset_id, repo_id) DO UPDATE SET
           project_path = excluded.project_path,
           source_branch = excluded.source_branch,
           target_branch = excluded.target_branch,
           base_sha = excluded.base_sha,
           head_sha = excluded.head_sha,
           mr_iid = excluded.mr_iid,
           mr_url = excluded.mr_url,
           state = excluded.state,
           ci_status = excluded.ci_status,
           pipeline_id = excluded.pipeline_id,
           updated_at = excluded.updated_at`,
      ).run(
        `${cs.id}:${item.repoId}`,
        cs.id,
        item.repoId,
        item.projectPath,
        item.sourceBranch,
        item.targetBranch,
        item.baseSha || 'unknown-base',
        item.headSha ?? null,
        item.mrIid ?? null,
        item.mrUrl ?? null,
        item.state || 'opened',
        item.ciStatus || 'pending',
        item.pipelineId ?? null,
        cs.updatedAt,
      );
    }
  };

  db.exec('BEGIN IMMEDIATE');
  try {
    runTx();
    db.exec('COMMIT');
  } catch (err) {
    try {
      db.exec('ROLLBACK');
    } catch {
      // ignore rollback failure
    }
    throw err;
  }
}

export function syncChangeSetRepoItemToDb(db: DatabaseSync, cs: ChangeSet, item: ChangeSetRepoItem): void {
  if (!item.hasChanges) return;
  db.prepare(
    `UPDATE changeset_mrs
     SET head_sha = ?, mr_iid = ?, mr_url = ?, state = ?, ci_status = ?, pipeline_id = ?, updated_at = ?
     WHERE changeset_id = ? AND repo_id = ?`,
  ).run(
    item.headSha ?? null,
    item.mrIid ?? null,
    item.mrUrl ?? null,
    item.state || 'opened',
    item.ciStatus || 'pending',
    item.pipelineId ?? null,
    Date.now(),
    cs.id,
    item.repoId,
  );
}

export function syncChangeSetHeaderToDb(db: DatabaseSync, cs: ChangeSet): void {
  db.prepare('UPDATE changesets SET status = ?, loops = ?, updated_at = ?, terminal_at = ? WHERE id = ?').run(
    cs.status,
    cs.loops,
    cs.updatedAt,
    cs.terminalAt ?? null,
    cs.id,
  );
}

export async function buildChangeSetFromWorkspace(input: BuildChangeSetInput): Promise<ChangeSet>;
export async function buildChangeSetFromWorkspace(
  input: BuildChangeSetInput,
  db?: DatabaseSync,
): Promise<ChangeSet> {
  const ws = input.workspaceSet;
  const repos: BoundRepoLike[] = Array.isArray(ws)
    ? ws
    : (Array.isArray(ws?.repos) ? ws.repos : (Array.isArray(ws?.boundRepos) ? ws.boundRepos : []));
  const nowMs = input.nowMs ?? Date.now();
  const branchSlug = slugifyBranchSlug(input.branchSlug ?? input.title ?? input.taskId);
  const changesetId = input.changesetId ?? `ch-${createHash('sha256').update(`${input.taskId}:${branchSlug}`).digest('hex').slice(0, 16)}`;
  const projectKey = input.projectKey ?? (!Array.isArray(ws) && ws?.projectKey ? ws.projectKey : 'default');

  const resolveProject = (repoId: string): string | number | undefined =>
    typeof input.gitlabProjectsByRepo === 'function'
      ? input.gitlabProjectsByRepo(repoId)
      : input.gitlabProjectsByRepo?.[repoId];

  const changedItems: ChangeSetRepoItem[] = [];
  const allRepos: ChangeSetRepoItem[] = [];

  repos.forEach((r, idx) => {
    const repoId = resolveBoundRepoId(r, idx);
    const repoRoot = resolveBoundRepoRoot(r, repoId, input.repoRootsByRepo);
    const hasChanges = detectRepoHasChanges(r, repoRoot);
    const projectVal = resolveProject(repoId);
    if (hasChanges && (projectVal === undefined || projectVal === '')) {
      throw new Error(`gitlabProjectsByRepo is missing a project mapping for changed repo '${repoId}'`);
    }
    const branch = `wb/${branchSlug}`;
    const item: ChangeSetRepoItem = {
      repoId,
      projectPath: projectVal !== undefined ? String(projectVal) : '',
      project: projectVal ?? '',
      ...(repoRoot !== undefined ? { repoRoot } : {}),
      sourceBranch: branch,
      targetBranch: input.targetBranchesByRepo?.[repoId] ?? r.targetBranch ?? input.targetBranch ?? 'main',
      baseSha: String(r.baseSha ?? ''),
      headSha: typeof r.headSha === 'string' ? r.headSha : undefined,
      state: 'opened',
      ciStatus: 'pending',
      hasChanges,
      mergeOrder: 0,
      dependsOnRepos: [...(r.dependsOnRepos ?? input.dependsOnReposByRepo?.[repoId] ?? [])],
      ...(input.evidenceByRepo?.[repoId] !== undefined ? { evidenceSummary: input.evidenceByRepo[repoId] } : {}),
    };
    allRepos.push(item);
    if (hasChanges) changedItems.push(item);
  });

  const topo = topoSortRepoIds(changedItems);
  const orderMap = new Map(topo.map((id, i) => [id, i + 1]));
  for (const it of changedItems) it.mergeOrder = orderMap.get(it.repoId) ?? it.mergeOrder;
  for (const it of allRepos) {
    const m = orderMap.get(it.repoId);
    if (m !== undefined) it.mergeOrder = m;
  }
  changedItems.sort((a, b) => a.mergeOrder - b.mergeOrder);

  const cs: ChangeSet = {
    id: changesetId,
    changesetId,
    taskId: input.taskId,
    projectKey,
    branchSlug,
    branch: `wb/${branchSlug}`,
    title: input.title ?? `Workbench ChangeSet ${branchSlug}`,
    status: input.status ?? 'draft',
    loops: 0,
    createdAt: nowMs,
    updatedAt: nowMs,
    terminalAt: null,
    items: changedItems,
    mrs: changedItems,
    allRepos,
  };

  const dbToUse = input.db ?? db;
  if (dbToUse) persistChangeSetToDb(dbToUse, cs);
  return cs;
}
