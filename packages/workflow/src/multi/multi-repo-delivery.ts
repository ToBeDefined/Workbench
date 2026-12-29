import fs from 'node:fs';
import { execFileSync } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import { WorkflowGraphIRFragmentSchema, type WorkflowGraphIR, type WorkflowGraphIRFragment, type WorkflowNode } from '@wb/contracts/workflow-ir';
import {
  persistChangeSetToDb,
  syncChangeSetHeaderToDb,
  syncChangeSetRepoItemToDb,
  type ChangeSet,
  type ChangeSetRepoItem,
} from './changeset.js';

// Self-contained pure link-matrix helpers live here too so @wb/workflow does not import @wb/forge-gitlab
// (plan/package-layers.json forbids cross-package link between these two packages).

export interface RenderedLinkRowItem {
  repoId: string;
  mrIid?: number | undefined;
  mrUrl?: string | undefined;
  headSha?: string | undefined;
  ciStatus?: string | undefined;
  state?: string | undefined;
  mergeOrder?: number | undefined;
  dependsOnRepos?: string[] | undefined;
}

function openMarker(id: string): string {
  return `<!-- wb-changeset:${id.replace(/[<>]/g, '')} -->`;
}

function closeMarker(id: string): string {
  return `<!-- /wb-changeset:${id.replace(/[<>]/g, '')} -->`;
}

function escapeCell(s: unknown): string {
  return String(s ?? '').replace(/\r?\n/g, ' ').replace(/\|/g, '\\|').replace(/</g, '&lt;').replace(/>/g, '&gt;').trim();
}

function cleanUrl(u: unknown): string {
  return String(u ?? '').replace(/[\s<>()"']/g, '');
}

function topoOrderIds(items: Array<{ repoId: string; dependsOnRepos?: string[] | undefined }>): string[] {
  const ids = [...new Set(items.map((i) => i.repoId))].sort((a, b) => a.localeCompare(b));
  const inSet = new Set(ids);
  const deps = new Map<string, Set<string>>();
  for (const it of items) deps.set(it.repoId, new Set((it.dependsOnRepos ?? []).filter((d) => inSet.has(d))));
  const rem = new Set(ids);
  const out: string[] = [];
  while (rem.size > 0) {
    const ready = [...rem].filter((id) => {
      for (const d of deps.get(id) ?? []) if (rem.has(d)) return false;
      return true;
    }).sort((a, b) => a.localeCompare(b));
    const batch = ready.length > 0 ? ready : [...rem].sort((a, b) => a.localeCompare(b));
    for (const id of batch) {
      if (rem.has(id)) {
        rem.delete(id);
        out.push(id);
      }
    }
  }
  return out;
}

export function renderChangesetLinksMarkdown(
  changeset: Pick<ChangeSet, 'id' | 'items' | 'branchSlug'> & { items: Array<ChangeSetRepoItem | RenderedLinkRowItem> },
  currentRepoId?: string,
): string {
  const order = topoOrderIds(changeset.items);
  const orderMap = new Map(order.map((id, i) => [id, i + 1]));
  const rows = changeset.items
    .map((it) => ({ it, order: orderMap.get(it.repoId) ?? it.mergeOrder ?? 0 }))
    .sort((a, b) => (a.order - b.order) || a.it.repoId.localeCompare(b.it.repoId));

  const lines = [
    openMarker(changeset.id),
    '## 跨仓关联变更集 / Linked ChangeSet',
    '',
    `- ChangeSet: \`${escapeCell(changeset.id)}\` · 统一分支 \`wb/${escapeCell(changeset.branchSlug)}\`（按 mergeOrder 建议人工合并；工作台绝不自动 merge）`,
    '',
    '| mergeOrder | repo | MR | head (short) | CI 状态 | MR 状态 |',
    '| --- | --- | --- | --- | --- | --- |',
  ];
  for (const r of rows) {
    const iid = r.it.mrIid;
    const url = cleanUrl(r.it.mrUrl);
    const mrCell = iid !== undefined
      ? (url ? `[!${escapeCell(iid)}](${url})` : `!${escapeCell(iid)}`)
      : `!pending (${escapeCell(r.it.repoId)})`;
    const sha = String(r.it.headSha ?? '').slice(0, 8) || '-';
    const cur = currentRepoId !== undefined && r.it.repoId === currentRepoId ? ' (当前)' : '';
    lines.push(
      `| ${r.order} | ${escapeCell(r.it.repoId)}${cur} | ${mrCell} | \`${escapeCell(sha)}\` | ${escapeCell(r.it.ciStatus ?? 'pending')} | ${escapeCell(r.it.state ?? 'opened')} |`,
    );
  }
  lines.push('', closeMarker(changeset.id));
  return lines.join('\n');
}

export function upsertSectionInDescription(existingDesc: string | null | undefined, sectionMarkdown: string): string {
  const desc = typeof existingDesc === 'string' ? existingDesc : '';
  const block = sectionMarkdown.trim();
  const m = /<!--\s*wb-changeset:([^\s>]+)\s*-->/.exec(block);
  if (!m) return desc;
  const id = m[1].replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const openRe = new RegExp(`<!--\\s*wb-changeset:${id}\\s*-->`);
  const closeStr = closeMarker(m[1]);

  const lines = desc.replace(/\r\n/g, '\n').split('\n');
  const openIdx = lines.findIndex((l) => openRe.test(l));
  if (openIdx >= 0) {
    let endIdx = openIdx;
    const closeIdx = lines.findIndex((l, i) => i >= openIdx && l.includes(closeStr));
    if (closeIdx >= 0) {
      endIdx = closeIdx;
    } else {
      let seenBlank = false;
      let j = openIdx + 1;
      for (; j < lines.length; j += 1) {
        const t = lines[j].trim();
        if (t === '') {
          seenBlank = true;
          continue;
        }
        if (seenBlank && !t.startsWith('|')) break;
      }
      endIdx = j - 1;
    }
    const before = lines.slice(0, openIdx).join('\n').replace(/\s+$/, '');
    const after = lines.slice(endIdx + 1).join('\n').replace(/^\s+/, '');
    const joined = [before, block, after].filter((s) => s.length > 0).join('\n\n');
    return joined ? `${joined}\n` : '';
  }
  const base = desc.replace(/\s+$/, '');
  return `${base ? `${base}\n\n` : ''}${block}\n`;
}

export type ChangeSetCiVerdict = 'all_green' | 'code_failed' | 'infra_failed' | 'waiting' | 'superseded';

export interface EvaluateChangeSetCiInput {
  items: Array<Record<string, unknown>>;
  mrFreshShaByRepo?: Record<string, string | undefined> | undefined;
}

const CI_STATUS_TOKENS = new Set([
  'success', 'passed', 'green', 'ci_green', 'failed', 'ci_code_fail', 'ci_infra_fail', 'infra_failed',
  'running', 'pending', 'queued', 'created', 'canceled', 'skipped', 'manual', 'infra_waiting', 'waiting',
]);

const INFRA_REASONS = new Set([
  'runner_system_failure', 'stuck_or_timeout_failure', 'scheduler_failure', 'runner_unavailable', 'server_timeout',
]);

function evalRepoId(item: Record<string, unknown>, index: number): string {
  return String(item.repoId ?? item.repo_id ?? item.id ?? `repo-${index}`);
}

function evalHeadSha(item: Record<string, unknown>): string {
  return String(item.headSha ?? item.head_sha ?? '');
}

function classifyItemCi(item: Record<string, unknown>): 'green' | 'code_failed' | 'infra_failed' | 'waiting' {
  const rawCandidate =
    item.ciStatus ?? item.ci_status ?? item.pipelineStatus ?? item.pipeline_status ??
    (item.pipeline && typeof item.pipeline === 'object' ? (item.pipeline as Record<string, unknown>).status : undefined) ??
    (typeof item.status === 'string' && CI_STATUS_TOKENS.has(item.status) ? item.status : undefined);
  const raw = String(rawCandidate ?? 'pending').toLowerCase();

  if (item.ciVerdict === 'infra_failed' || raw === 'ci_infra_fail' || raw === 'infra_failed') return 'infra_failed';
  if (item.failureCategory === 'infra' || (typeof item.failureReason === 'string' && INFRA_REASONS.has(item.failureReason))) {
    if (raw === 'failed' || raw === 'canceled' || raw === 'timeout') return 'infra_failed';
  }
  if (raw === 'success' || raw === 'passed' || raw === 'green' || raw === 'ci_green' || raw === 'skipped') return 'green';
  if (raw === 'failed' || raw === 'canceled' || raw === 'ci_code_fail' || raw === 'code_failed') {
    const jobs = Array.isArray(item.jobs) ? (item.jobs as Array<Record<string, unknown>>) : undefined;
    if (jobs && jobs.length > 0) {
      const blockingFailed = jobs.filter((j) => (j.status === 'failed' || j.status === 'canceled') && j.allow_failure !== true && j.allowFailure !== true);
      if (blockingFailed.length > 0 && blockingFailed.every((j) => INFRA_REASONS.has(String(j.failureReason ?? j.failure_reason ?? '')))) {
        return 'infra_failed';
      }
    }
    return 'code_failed';
  }
  return 'waiting';
}

export function evaluateChangeSetCi(input: EvaluateChangeSetCiInput): {
  verdict: ChangeSetCiVerdict;
  failedRepoIds: string[];
  supersededRepoIds: string[];
} {
  const items = Array.isArray(input.items) ? input.items : [];
  const freshMap = input.mrFreshShaByRepo ?? {};
  const supersededRepoIds: string[] = [];
  const codeFailedIds: string[] = [];
  const infraFailedIds: string[] = [];
  let waitingCount = 0;

  items.forEach((item, idx) => {
    const repoId = evalRepoId(item, idx);
    const headSha = evalHeadSha(item);
    const freshSha = freshMap[repoId];
    const pipelineObj = item.pipeline && typeof item.pipeline === 'object' ? item.pipeline as Record<string, unknown> : undefined;
    const pipelineSha = item.pipelineSha ?? item.pipeline_sha ?? pipelineObj?.sha;

    const mrShaMoved = typeof freshSha === 'string' && freshSha !== '' && headSha !== '' && freshSha !== headSha;
    const pipelineForOldSha = typeof pipelineSha === 'string' && pipelineSha !== '' && headSha !== '' && pipelineSha !== headSha;

    if (mrShaMoved || pipelineForOldSha || item.superseded === true) {
      supersededRepoIds.push(repoId);
      return;
    }

    const cls = classifyItemCi(item);
    if (cls === 'code_failed') codeFailedIds.push(repoId);
    else if (cls === 'infra_failed') infraFailedIds.push(repoId);
    else if (cls === 'waiting') waitingCount += 1;
  });

  if (supersededRepoIds.length > 0) {
    return { verdict: 'superseded', failedRepoIds: [], supersededRepoIds };
  }
  if (codeFailedIds.length > 0) {
    return { verdict: 'code_failed', failedRepoIds: codeFailedIds, supersededRepoIds: [] };
  }
  if (infraFailedIds.length > 0) {
    return { verdict: 'infra_failed', failedRepoIds: infraFailedIds, supersededRepoIds: [] };
  }
  if (waitingCount > 0) {
    return { verdict: 'waiting', failedRepoIds: [], supersededRepoIds: [] };
  }
  return { verdict: 'all_green', failedRepoIds: [], supersededRepoIds: [] };
}

export interface CiQueryResultPipeline {
  id?: number | string | undefined;
  sha?: string | undefined;
  status: string;
  jobs?: Array<{ id?: number; name?: string; status: string; allow_failure?: boolean; allowFailure?: boolean; failure_reason?: string | undefined; failureReason?: string | undefined }> | undefined;
  failureReason?: string | undefined;
}

export interface MultiRepoAdapters {
  db?: DatabaseSync | undefined;
  forgeProvider?: Record<string, unknown> | undefined;
  forge?: Record<string, unknown> | undefined;
  repoDelivery?: Record<string, unknown> | undefined;
  deliveryPort?: Record<string, unknown> | undefined;
  git?: Record<string, unknown> | undefined;
  localGit?: Record<string, unknown> | undefined;
  ci?: Record<string, unknown> | undefined;
  ciQuery?: Record<string, unknown> | undefined;
  createOrUpdateDraftMr?: (input: Record<string, unknown>) => Promise<Record<string, unknown>> | Record<string, unknown>;
  updateMrDescription?: (input: { project: string | number; iid: number; description: string }) => Promise<unknown> | unknown;
  upsertVerificationReport?: (input: Record<string, unknown>) => Promise<Record<string, unknown>> | Record<string, unknown>;
  commitBranch?: (input: { repoId: string; repoRoot?: string | undefined; branch: string; message: string }) => Promise<{ commitSha: string }> | { commitSha: string };
  pushBranch?: (input: { repoId: string; repoRoot?: string | undefined; branch: string; commitSha?: string }) => Promise<{ remoteSha?: string; headSha?: string; ok?: boolean }> | { remoteSha?: string; headSha?: string; ok?: boolean };
  repairRepo?: (input: { repoId: string; item: ChangeSetRepoItem; round: number; changeset: ChangeSet }) => Promise<{ headSha?: string; newHeadSha?: string; commitSha?: string }> | { headSha?: string; newHeadSha?: string; commitSha?: string };
  retryInfraJobs?: (input: { repoId: string; item: ChangeSetRepoItem }) => Promise<{ retried?: number }> | { retried?: number };
  queryPipelineForSha?: (repoId: string, sha: string, item: ChangeSetRepoItem) => Promise<CiQueryResultPipeline | null> | CiQueryResultPipeline | null;
  fetchMrFreshSha?: (repoId: string, item: ChangeSetRepoItem) => Promise<string | undefined> | string | undefined;
  allowRealNetworkPush?: boolean | undefined;
  disableLocalGit?: boolean | undefined;
}

function normalizeDeliverArgs(
  arg1: { changeset: ChangeSet; adapters?: MultiRepoAdapters } | ChangeSet,
  arg2?: MultiRepoAdapters,
): { changeset: ChangeSet; adapters: MultiRepoAdapters } {
  if (arg1 && typeof arg1 === 'object' && 'changeset' in arg1 && (arg1 as { changeset?: ChangeSet }).changeset) {
    const o = arg1 as { changeset: ChangeSet; adapters?: MultiRepoAdapters };
    return { changeset: o.changeset, adapters: o.adapters ?? {} };
  }
  return { changeset: arg1 as ChangeSet, adapters: arg2 ?? {} };
}

function runLocalGitSync(cwd: string, args: string[], allowFail = false): string {
  try {
    return execFileSync('git', args, {
      cwd,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      timeout: 60_000,
      env: { ...process.env, GIT_TERMINAL_PROMPT: '0', GIT_PAGER: 'cat' },
    }).trim();
  } catch (err) {
    if (allowFail) return '';
    throw err;
  }
}

async function updateRemoteDescription(
  adapters: MultiRepoAdapters,
  forge: Record<string, unknown> | undefined,
  item: ChangeSetRepoItem,
  description: string,
): Promise<void> {
  if (item.mrIid === undefined) return;
  const project = item.project !== '' ? item.project : item.projectPath;
  if (adapters.updateMrDescription) {
    await adapters.updateMrDescription({ project, iid: item.mrIid, description });
    return;
  }
  if (forge && typeof forge.updateMrDescription === 'function') {
    await (forge.updateMrDescription as (input: Record<string, unknown>) => Promise<unknown>).call(forge, {
      project,
      iid: item.mrIid,
      description,
    });
    return;
  }
  const transport = (adapters.repoDelivery as { transport?: { glabJson?: (o: Record<string, unknown>) => Promise<unknown> } } | undefined)?.transport;
  if (transport && typeof transport.glabJson === 'function') {
    const projSeg = typeof project === 'number' ? String(project) : encodeURIComponent(String(project));
    await transport.glabJson({
      method: 'PUT',
      endpoint: `projects/${projSeg}/merge_requests/${item.mrIid}`,
      bodyJson: { description },
    });
  }
}

export async function deliverChangeSet(
  input: { changeset: ChangeSet; adapters?: MultiRepoAdapters },
  adaptersArg?: MultiRepoAdapters,
): Promise<ChangeSet> {
  const { changeset, adapters } = normalizeDeliverArgs(input, adaptersArg);
  const forge = adapters.forgeProvider ?? adapters.forge;
  const repoDelivery = adapters.repoDelivery ?? adapters.deliveryPort;
  const gitPort = adapters.git ?? adapters.localGit;
  const branch = changeset.branch || `wb/${changeset.branchSlug}`;
  const changedItems = changeset.items.filter((it) => it.hasChanges !== false);

  // Sync items / mrs references (same array in canonical model)
  changeset.mrs = changeset.items;

  for (const item of changedItems) {
    item.sourceBranch = branch;
    item.hasChanges = true;

    let commitSha: string | undefined = item.commitSha;
    let headSha: string | undefined = item.headSha;

    if (adapters.commitBranch) {
      const c = await adapters.commitBranch({
        repoId: item.repoId,
        ...(item.repoRoot !== undefined ? { repoRoot: item.repoRoot } : {}),
        branch,
        message: changeset.title,
      });
      commitSha = c.commitSha;
    } else if (repoDelivery && (typeof repoDelivery.commitAll === 'function' || typeof repoDelivery.commitBranch === 'function')) {
      const fn = (repoDelivery.commitAll ?? repoDelivery.commitBranch) as (o: Record<string, unknown>) => Promise<{ commitSha?: string; sha?: string }>;
      const c = await fn.call(repoDelivery, { repoId: item.repoId, repoRoot: item.repoRoot, branch, message: changeset.title });
      commitSha = c?.commitSha ?? c?.sha ?? commitSha;
    } else if (item.repoRoot && fs.existsSync(item.repoRoot) && adapters.disableLocalGit !== true) {
      runLocalGitSync(item.repoRoot, ['checkout', '-B', branch], true);
      runLocalGitSync(item.repoRoot, ['add', '-A', '--', '.']);
      runLocalGitSync(item.repoRoot, ['-c', 'commit.gpgsign=false', 'commit', '--allow-empty-message', '-m', changeset.title], true);
      commitSha = runLocalGitSync(item.repoRoot, ['rev-parse', 'HEAD']);
    }

    if (adapters.pushBranch) {
      const p = await adapters.pushBranch({
        repoId: item.repoId,
        ...(item.repoRoot !== undefined ? { repoRoot: item.repoRoot } : {}),
        branch,
        ...(commitSha !== undefined ? { commitSha } : {}),
      });
      headSha = p.headSha ?? p.remoteSha ?? headSha;
    } else if (repoDelivery && typeof repoDelivery.pushBranch === 'function') {
      const p = await (repoDelivery.pushBranch as (o: Record<string, unknown>) => Promise<{ remoteSha?: string; headSha?: string }>).call(repoDelivery, {
        repoId: item.repoId,
        repoRoot: item.repoRoot,
        branch,
        commitSha,
      });
      headSha = p?.headSha ?? p?.remoteSha ?? headSha;
    } else if (gitPort && typeof gitPort.push === 'function') {
      const p = await (gitPort.push as (o: Record<string, unknown>) => Promise<{ remoteSha?: string; headSha?: string }>).call(gitPort, {
        repoId: item.repoId,
        repoRoot: item.repoRoot,
        branch,
      });
      headSha = p?.headSha ?? p?.remoteSha ?? headSha;
    } else if (commitSha !== undefined) {
      headSha = commitSha;
    }

    if (commitSha !== undefined) item.commitSha = commitSha;
    if (headSha !== undefined) item.headSha = headSha;
  }

  // Pass 1: createOrUpdateDraftMr EXACTLY ONCE per changed repo (never for hasChanges=false repos).
  for (const item of changedItems) {
    const baseDesc = typeof item.description === 'string' && !item.description.includes('<!-- wb-changeset:')
      ? item.description
      : '';
    const provisionalLinks = renderChangesetLinksMarkdown({ id: changeset.id, items: changeset.items, branchSlug: changeset.branchSlug }, item.repoId);
    const descWithLinks = upsertSectionInDescription(baseDesc, provisionalLinks);
    const project = item.project !== '' ? item.project : item.projectPath;

    let rawMr: Record<string, unknown>;
    if (adapters.createOrUpdateDraftMr) {
      rawMr = await adapters.createOrUpdateDraftMr({
        project,
        iid: item.mrIid,
        repoId: item.repoId,
        sourceBranch: item.sourceBranch,
        targetBranch: item.targetBranch,
        title: changeset.title,
        description: descWithLinks,
        keepDraft: true,
        draft: true,
      });
    } else if (forge && typeof forge.createOrUpdateDraftMr === 'function') {
      rawMr = (await (forge.createOrUpdateDraftMr as (o: Record<string, unknown>) => Promise<Record<string, unknown>>).call(forge, {
        project,
        sourceBranch: item.sourceBranch,
        targetBranch: item.targetBranch,
        title: changeset.title,
        description: descWithLinks,
        keepDraft: true,
      })) as Record<string, unknown>;
    } else if (repoDelivery && typeof repoDelivery.createOrUpdateDraftMr === 'function') {
      rawMr = await (repoDelivery.createOrUpdateDraftMr as (o: Record<string, unknown>) => Promise<Record<string, unknown>>).call(repoDelivery, {
        project,
        sourceBranch: item.sourceBranch,
        targetBranch: item.targetBranch,
        title: changeset.title,
        description: descWithLinks,
        draft: true,
      });
    } else {
      throw new Error('deliverChangeSet requires createOrUpdateDraftMr adapter (adapters.createOrUpdateDraftMr or adapters.forgeProvider)');
    }

    const iidRaw = rawMr.iid ?? rawMr.mrIid ?? rawMr.mr_iid;
    if (iidRaw !== undefined && iidRaw !== null && Number.isFinite(Number(iidRaw))) {
      item.mrIid = Number(iidRaw);
    }
    const urlRaw = rawMr.url ?? rawMr.webUrl ?? rawMr.web_url ?? rawMr.mrUrl;
    if (urlRaw !== undefined && urlRaw !== null) item.mrUrl = String(urlRaw);
    item.state = 'opened';
    if (item.ciStatus === '' || !item.ciStatus) item.ciStatus = 'pending';

    if (item.baseDescriptionBackup === undefined) {
      item.baseDescriptionBackup = baseDesc;
    }
  }

  // Final link matrix with all known MR urls/iids/heads; persist via updateMrDescription (never extra createOrUpdateDraftMr).
  changeset.linksMarkdown = renderChangesetLinksMarkdown({ id: changeset.id, items: changeset.items, branchSlug: changeset.branchSlug });
  for (const item of changedItems) {
    const backup = item.baseDescriptionBackup ?? '';
    const finalDesc = upsertSectionInDescription(backup, renderChangesetLinksMarkdown({ id: changeset.id, items: changeset.items, branchSlug: changeset.branchSlug }, item.repoId));
    item.description = finalDesc;
    try {
      await updateRemoteDescription(adapters, forge, item, finalDesc);
    } catch {
      // Remote description best-effort only; finalDesc is always present on returned ChangeSet items.
    }

    // Single-repo verification evidence report (only when adapter supports it; never fails MR creation).
    try {
      if (adapters.upsertVerificationReport) {
        await adapters.upsertVerificationReport({
          project: item.project !== '' ? item.project : item.projectPath,
          iid: item.mrIid,
          mrIid: item.mrIid,
          logicalKey: `changeset-${changeset.id}`,
          body: `ChangeSet ${changeset.id} evidence\n\n${item.evidenceSummary ?? 'Verified by Workbench ChangeSet delivery.'}`,
        });
      } else if (forge && typeof forge.upsertReportComment === 'function' && item.mrIid !== undefined) {
        await (forge.upsertReportComment as (o: Record<string, unknown>) => Promise<unknown>).call(forge, {
          project: item.project !== '' ? item.project : item.projectPath,
          iid: item.mrIid,
          logicalKey: `changeset-${changeset.id}`,
          body: `ChangeSet ${changeset.id} evidence\n\n${item.evidenceSummary ?? 'Verified by Workbench ChangeSet delivery.'}`,
        });
      }
    } catch {
      // evidence comment optional
    }
  }

  changeset.status = 'delivered';
  changeset.updatedAt = Date.now();
  if (adapters.db) persistChangeSetToDb(adapters.db, changeset);
  return changeset;
}

export interface ChangeSetRepairLoopOptions {
  changeset: ChangeSet;
  adapters?: MultiRepoAdapters;
  maxRepairRounds?: number | undefined;
  maxIterations?: number | undefined;
}

export interface ChangeSetRepairLoopResult {
  changeset: ChangeSet;
  status: 'succeeded' | 'waiting_human';
  outcome: 'all_green' | 'waiting_human';
  verdict: ChangeSetCiVerdict;
  rounds: number;
  infraRetries: number;
  ciQueryCounts: Record<string, number>;
  report: string;
  terminalReport: string;
  gateDecision: {
    type: 'waiting_human';
    kind: 'waiting_human';
    gateId: string;
    reason: string;
    choices: string[];
    recommended: string;
  } | null;
  merged: false;
}

export function buildChangeSetReadyReport(changeset: ChangeSet): string {
  const lines = [
    `## ChangeSet ${changeset.id} 跨仓交付报告`,
    '',
    `- 变更集状态：所有改动仓 Draft MR 已创建/更新且最新 head CI 全绿（未改动仓未建空 MR）`,
    `- 合并策略：请按下方建议 mergeOrder 人工审核合并；工作台与 Agent 全程未执行 merge`,
    '',
    '| mergeOrder | repo | MR URL | head | CI | state |',
    '| --- | --- | --- | --- | --- | --- |',
  ];
  for (const it of [...changeset.items].sort((a, b) => a.mergeOrder - b.mergeOrder)) {
    lines.push(`| ${it.mergeOrder} | ${escapeCell(it.repoId)} | ${it.mrUrl ?? '(pending url)'} | \`${(it.headSha ?? '').slice(0, 8)}\` | green | opened |`);
  }
  return lines.join('\n');
}

function classifyPipelineResult(p: CiQueryResultPipeline | null | undefined, expectedSha: string): { ciStatus: string; pipelineSha?: string; pipelineId?: string; infra: boolean } {
  if (!p) return { ciStatus: 'pending', infra: false };
  const pSha = p.sha ?? expectedSha;
  const raw = String(p.status ?? '').toLowerCase();
  const jobs = p.jobs ?? [];
  const blockingFailed = jobs.filter((j) => (j.status === 'failed' || j.status === 'canceled') && j.allow_failure !== true && j.allowFailure !== true);
  let infra = false;
  if (blockingFailed.length > 0) {
    infra = blockingFailed.every((j) => INFRA_REASONS.has(String(j.failureReason ?? j.failure_reason ?? p.failureReason ?? '')));
  } else if (typeof p.failureReason === 'string' && INFRA_REASONS.has(p.failureReason)) {
    infra = true;
  }
  if (raw === 'success' || raw === 'passed') return { ciStatus: 'success', pipelineSha: pSha, ...(p.id !== undefined ? { pipelineId: String(p.id) } : {}), infra: false };
  if (raw === 'failed' || raw === 'canceled') {
    return {
      ciStatus: infra ? 'infra_failed' : 'failed',
      pipelineSha: pSha,
      ...(p.id !== undefined ? { pipelineId: String(p.id) } : {}),
      infra,
    };
  }
  return { ciStatus: 'running', ...(pSha ? { pipelineSha: pSha } : {}), ...(p.id !== undefined ? { pipelineId: String(p.id) } : {}), infra: false };
}

export async function runChangeSetCiRepairLoop(input: ChangeSetRepairLoopOptions): Promise<ChangeSetRepairLoopResult>;
export async function runChangeSetCiRepairLoop(
  changesetOrOpts: ChangeSet | ChangeSetRepairLoopOptions,
  adaptersArg?: MultiRepoAdapters,
  optsArg?: { maxRepairRounds?: number | undefined; maxIterations?: number | undefined },
): Promise<ChangeSetRepairLoopResult> {
  let changeset: ChangeSet;
  let adapters: MultiRepoAdapters;
  let maxRepairRounds: number;
  let maxIterations: number;

  if ('changeset' in changesetOrOpts && (changesetOrOpts as ChangeSetRepairLoopOptions).changeset) {
    const o = changesetOrOpts as ChangeSetRepairLoopOptions;
    changeset = o.changeset;
    adapters = o.adapters ?? {};
    maxRepairRounds = Math.max(0, Math.min(3, o.maxRepairRounds ?? 3));
    maxIterations = o.maxIterations ?? 40;
  } else {
    changeset = changesetOrOpts as ChangeSet;
    adapters = adaptersArg ?? {};
    maxRepairRounds = Math.max(0, Math.min(3, optsArg?.maxRepairRounds ?? 3));
    maxIterations = optsArg?.maxIterations ?? 40;
  }

  const ciPort = adapters.ci ?? adapters.ciQuery;
  const forge = adapters.forgeProvider ?? adapters.forge;
  const repoDelivery = adapters.repoDelivery ?? adapters.deliveryPort;
  const ciQueryCounts: Record<string, number> = {};
  const greenVerifiedShaByRepo: Record<string, string> = {};
  for (const it of changeset.items) ciQueryCounts[it.repoId] = 0;

  let round = 0;
  let infraRetries = 0;

  const queryPipelineForItem = async (item: ChangeSetRepoItem): Promise<void> => {
    ciQueryCounts[item.repoId] = (ciQueryCounts[item.repoId] ?? 0) + 1;
    const sha = item.headSha;
    if (!sha) {
      item.ciStatus = 'pending';
      return;
    }
    let p: CiQueryResultPipeline | null = null;
    if (adapters.queryPipelineForSha) {
      p = await adapters.queryPipelineForSha(item.repoId, sha, item);
    } else if (ciPort) {
      if (typeof ciPort.getLatestPipelineForSha === 'function') {
        p = await (ciPort.getLatestPipelineForSha as (o: Record<string, unknown>) => Promise<CiQueryResultPipeline | null>).call(ciPort, {
          project: item.project !== '' ? item.project : item.projectPath,
          sha,
        });
      } else if (typeof ciPort.listPipelinesBySha === 'function') {
        const list = await (ciPort.listPipelinesBySha as (project: string | number, sha: string) => Promise<CiQueryResultPipeline[]>).call(
          ciPort,
          item.project !== '' ? item.project : item.projectPath,
          sha,
        );
        p = Array.isArray(list) && list.length > 0 ? list[0] : null;
      }
    }

    const cls = classifyPipelineResult(p, sha);
    item.ciStatus = cls.ciStatus;
    item.pipelineId = cls.pipelineId;
    item.pipelineSha = cls.pipelineSha ?? item.headSha;
    item.infraFailure = cls.infra;
    if (cls.ciStatus === 'success' && item.headSha) {
      greenVerifiedShaByRepo[item.repoId] = item.headSha;
    } else {
      delete greenVerifiedShaByRepo[item.repoId];
    }
  };

  const refreshDescriptions = async (persistRemote: boolean): Promise<void> => {
    for (const item of changeset.items) {
      const backup = item.baseDescriptionBackup ?? '';
      const nextDesc = upsertSectionInDescription(backup, renderChangesetLinksMarkdown({ id: changeset.id, items: changeset.items, branchSlug: changeset.branchSlug }, item.repoId));
      item.description = nextDesc;
      if (persistRemote) {
        try {
          await updateRemoteDescription(adapters, forge, item, nextDesc);
        } catch {
          // best-effort remote description sync
        }
      }
      if (adapters.db) syncChangeSetRepoItemToDb(adapters.db, changeset, item);
    }
    if (adapters.db) syncChangeSetHeaderToDb(adapters.db, changeset);
  };

  for (let iter = 0; iter < maxIterations; iter += 1) {
    // Refresh CI only for repos whose current headSha is NOT already verified green.
    const toQuery = changeset.items.filter((it) => greenVerifiedShaByRepo[it.repoId] !== it.headSha);
    await Promise.all(toQuery.map((it) => queryPipelineForItem(it)));

    // MR fresh sha lookup only for non-verified repos (never disturbs already-green unchanged repos).
    const mrFreshShaByRepo: Record<string, string> = {};
    for (const item of changeset.items) {
      if (greenVerifiedShaByRepo[item.repoId] === item.headSha) continue;
      if (adapters.fetchMrFreshSha) {
        const s = await adapters.fetchMrFreshSha(item.repoId, item);
        if (typeof s === 'string' && s !== '') mrFreshShaByRepo[item.repoId] = s;
      } else if (forge && typeof forge.getChangeRequest === 'function') {
        try {
          const mr = await (forge.getChangeRequest as (o: Record<string, unknown>) => Promise<{ sha?: string }>).call(forge, {
            project: item.project !== '' ? item.project : item.projectPath,
            iid: item.mrIid,
          });
          if (typeof mr?.sha === 'string' && mr.sha !== '') mrFreshShaByRepo[item.repoId] = mr.sha;
        } catch {
          // best effort MR sha refresh
        }
      }
    }

    const evalItems = changeset.items.map((it) => ({
      ...it,
      ciStatus: greenVerifiedShaByRepo[it.repoId] === it.headSha ? 'success' : it.ciStatus,
      ...(greenVerifiedShaByRepo[it.repoId] !== it.headSha && it.pipelineSha ? { pipelineSha: it.pipelineSha } : {}),
    })) as unknown as Record<string, unknown>[];

    const ciResult = evaluateChangeSetCi({ items: evalItems, mrFreshShaByRepo });

    if (ciResult.verdict === 'all_green') {
      for (const it of changeset.items) {
        it.ciStatus = 'success';
        it.state = 'opened';
      }
      changeset.status = 'ready';
      changeset.updatedAt = Date.now();
      const report = buildChangeSetReadyReport(changeset);
      await refreshDescriptions(true);
      if (adapters.db) persistChangeSetToDb(adapters.db, changeset);
      return {
        changeset,
        status: 'succeeded',
        outcome: 'all_green',
        verdict: 'all_green',
        rounds: round,
        infraRetries,
        ciQueryCounts,
        report,
        terminalReport: report,
        gateDecision: null,
        merged: false,
      };
    }

    if (ciResult.verdict === 'superseded') {
      let changedHead = false;
      for (const repoId of ciResult.supersededRepoIds) {
        const it = changeset.items.find((x) => x.repoId === repoId);
        if (!it) continue;
        const fresh = mrFreshShaByRepo[repoId];
        if (fresh && fresh !== it.headSha) {
          it.headSha = fresh;
          it.ciStatus = 'pending';
          delete it.pipelineSha;
          changedHead = true;
        }
      }
      // If superseded only because pipeline was for old sha and item.headSha already current, re-poll once after backoff.
      if (!changedHead && adapters.queryPipelineForSha === undefined && ciPort) {
        // next tick naturally re-queries toQuery repos since pipelineSha mismatch doesn't set greenVerified
      }
      await refreshDescriptions(false);
      continue;
    }

    if (ciResult.verdict === 'code_failed') {
      if (round >= maxRepairRounds) {
        changeset.status = 'waiting_human';
        changeset.updatedAt = Date.now();
        const report = `ChangeSet ${changeset.id} CI code failure persisted after ${round} repair rounds (max ${maxRepairRounds}); escalated to waiting_human gate. Failed repos: ${ciResult.failedRepoIds.join(', ')}. MRs remain opened Draft (no merge).`;
        await refreshDescriptions(true);
        return {
          changeset,
          status: 'waiting_human',
          outcome: 'waiting_human',
          verdict: 'code_failed',
          rounds: round,
          infraRetries,
          ciQueryCounts,
          report,
          terminalReport: report,
          gateDecision: {
            type: 'waiting_human',
            kind: 'waiting_human',
            gateId: `${changeset.id}:ci-repair-limit`,
            reason: `code repair rounds exhausted (${round}/${maxRepairRounds}) on repos ${ciResult.failedRepoIds.join(', ')}`,
            choices: ['keep_draft_and_stop', 'abort_delivery'],
            recommended: 'keep_draft_and_stop',
          },
          merged: false,
        };
      }

      round += 1;
      changeset.loops = round;
      changeset.updatedAt = Date.now();
      // Targeted repair ONLY for failedRepoIds. Already-green repos are never repaired, pushed or re-queried for CI.
      for (const repoId of ciResult.failedRepoIds) {
        const item = changeset.items.find((x) => x.repoId === repoId);
        if (!item) continue;
        let newSha: string | undefined;
        if (adapters.repairRepo) {
          const r = await adapters.repairRepo({ repoId, item, round, changeset });
          newSha = r.headSha ?? r.newHeadSha ?? r.commitSha;
        } else if (repoDelivery && typeof repoDelivery.repairRepo === 'function') {
          const r = await (repoDelivery.repairRepo as (o: Record<string, unknown>) => Promise<{ headSha?: string }>).call(repoDelivery, { repoId, item, round });
          newSha = r?.headSha;
        }
        if (newSha) {
          item.headSha = newSha;
          item.commitSha = newSha;
        }
        item.ciStatus = 'pending';
        delete item.pipelineSha;
        delete greenVerifiedShaByRepo[item.repoId];
      }
      await refreshDescriptions(true);
      continue;
    }

    if (ciResult.verdict === 'infra_failed') {
      if (infraRetries >= maxRepairRounds + 2) {
        changeset.status = 'waiting_human';
        await refreshDescriptions(true);
        return {
          changeset,
          status: 'waiting_human',
          outcome: 'waiting_human',
          verdict: 'infra_failed',
          rounds: round,
          infraRetries,
          ciQueryCounts,
          report: `Infra CI retries exhausted on ${ciResult.failedRepoIds.join(', ')}; escalated to waiting_human.`,
          terminalReport: '',
          gateDecision: {
            type: 'waiting_human',
            kind: 'waiting_human',
            gateId: `${changeset.id}:ci-infra-limit`,
            reason: `infra retry limit reached on ${ciResult.failedRepoIds.join(', ')}`,
            choices: ['keep_draft_and_stop', 'abort_delivery'],
            recommended: 'keep_draft_and_stop',
          },
          merged: false,
        };
      }
      infraRetries += 1;
      for (const repoId of ciResult.failedRepoIds) {
        const item = changeset.items.find((x) => x.repoId === repoId);
        if (!item) continue;
        if (adapters.retryInfraJobs) {
          await adapters.retryInfraJobs({ repoId, item });
        }
        item.ciStatus = 'pending';
        delete item.pipelineSha;
        delete greenVerifiedShaByRepo[item.repoId];
      }
      await refreshDescriptions(false);
      continue;
    }

    // waiting: continue polling until maxIterations guard
  }

  changeset.status = 'waiting_human';
  await refreshDescriptions(true);
  return {
    changeset,
    status: 'waiting_human',
    outcome: 'waiting_human',
    verdict: 'waiting',
    rounds: round,
    infraRetries,
    ciQueryCounts,
    report: `ChangeSet CI polling did not converge within maxIterations=${maxIterations}; holding Draft MRs open without merge.`,
    terminalReport: '',
    gateDecision: {
      type: 'waiting_human',
      kind: 'waiting_human',
      gateId: `${changeset.id}:ci-wait-timeout`,
      reason: 'CI watch did not converge within bounded iterations',
      choices: ['keep_draft_and_stop', 'abort_delivery'],
      recommended: 'keep_draft_and_stop',
    },
    merged: false,
  };
}

export interface BuildMultiRepoDeliveryPlanOptions {
  baseIr?: Partial<WorkflowGraphIR> & { anchorNodeId?: string | undefined; anchorOutcome?: string | undefined } | undefined;
  changesetPolicy?: {
    maxRepairRounds?: number | undefined;
    timeoutMs?: number | undefined;
    ciTimeoutMs?: number | undefined;
    nodePrefix?: string | undefined;
    anchorNodeId?: string | undefined;
    anchorOutcome?: string | undefined;
  } | undefined;
}

export function buildMultiRepoDeliveryPlan(options: BuildMultiRepoDeliveryPlanOptions = {}): WorkflowGraphIRFragment {
  const policy = options.changesetPolicy ?? {};
  const maxRepairRounds = Math.max(0, Math.min(3, policy.maxRepairRounds ?? 3));
  const maxLoops = maxRepairRounds + 1; // initial run + <=3 code repair rounds
  const timeoutMs = policy.timeoutMs ?? 600_000;

  const coreNodes: WorkflowNode[] = [
    {
      id: 'commit_and_push_each_changed_repo',
      kind: 'job',
      jobKind: 'changeset_commit_push_each',
      commandRef: 'changeset:commit-push-each-changed-repo',
      outcomes: ['pass', 'fail'],
      timeoutMs,
    },
    {
      id: 'upsert_mrs_and_link_matrix',
      kind: 'job',
      jobKind: 'changeset_upsert_mrs_and_link',
      commandRef: 'changeset:upsert-mrs-and-link-matrix',
      outcomes: ['pass', 'fail'],
      timeoutMs,
    },
    {
      id: 'aggregate_wait_ci',
      kind: 'job',
      jobKind: 'changeset_aggregate_ci_watch',
      commandRef: 'changeset:aggregate-ci-watch',
      outcomes: ['all_green', 'code_failed', 'infra_failed', 'pass', 'fail'],
      maxLoops,
      loopGroup: 'changeset_ci_repair_loop',
      timeoutMs: policy.ciTimeoutMs ?? timeoutMs,
    },
    {
      id: 'ready_to_merge_changeset_report',
      kind: 'job',
      jobKind: 'changeset_ready_report',
      commandRef: 'changeset:ready-to-merge-changeset-report',
      timeoutMs,
    },
  ];

  const coreEdges = [
    { from: 'commit_and_push_each_changed_repo', to: 'upsert_mrs_and_link_matrix', on: 'pass' },
    { from: 'upsert_mrs_and_link_matrix', to: 'aggregate_wait_ci', on: 'pass' },
    { from: 'aggregate_wait_ci', to: 'ready_to_merge_changeset_report', on: 'all_green' },
    { from: 'aggregate_wait_ci', to: 'ready_to_merge_changeset_report', on: 'pass' },
    { from: 'aggregate_wait_ci', to: 'commit_and_push_each_changed_repo', on: 'code_failed' },
  ];

  const base = options.baseIr;
  const baseNodes = base && Array.isArray(base.nodes) ? [...base.nodes] : [];
  const baseEdges = base && Array.isArray(base.edges) ? [...base.edges] : [];
  const nodes = [...baseNodes, ...coreNodes];
  const edges = [...baseEdges, ...coreEdges];

  if (base && baseNodes.length > 0) {
    const anchorId = policy.anchorNodeId ?? base.anchorNodeId ?? base.entryNodeId ?? baseNodes[0].id;
    if (baseNodes.some((n) => n.id === anchorId)) {
      edges.push({ from: anchorId, to: 'commit_and_push_each_changed_repo', on: policy.anchorOutcome ?? base.anchorOutcome ?? 'pass' });
    }
  }

  const fragment = {
    nodes,
    edges,
    entryNodeId: base && baseNodes.length > 0 && base.entryNodeId ? base.entryNodeId : 'commit_and_push_each_changed_repo',
    outcomes: ['pass', 'all_green', 'fail', 'code_failed', 'infra_failed'],
  };
  return WorkflowGraphIRFragmentSchema.parse(fragment);
}
