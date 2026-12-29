import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { WorkflowGraphIRFragmentSchema } from '@wb/contracts/workflow-ir';
import { buildChangeSetFromWorkspace } from '../src/multi/changeset.js';
import {
  buildMultiRepoDeliveryPlan,
  deliverChangeSet,
  evaluateChangeSetCi,
  renderChangesetLinksMarkdown,
  runChangeSetCiRepairLoop,
  upsertSectionInDescription,
} from '../src/multi/multi-repo-delivery.js';

const TMP_PREFIX = 'wb-chs1-test-';
const tmpDirs: string[] = [];
const openDbs: DatabaseSync[] = [];

afterEach(() => {
  while (openDbs.length) {
    try { openDbs.pop()!.close(); } catch { /* ignore */ }
  }
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (path.dirname(real) === fs.realpathSync(os.tmpdir()) && path.basename(real).startsWith(TMP_PREFIX)) {
      fs.rmSync(real, { recursive: true, force: true, maxRetries: 3, retryDelay: 20 });
    }
  }
});

function makeTmp(): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  tmpDirs.push(d);
  return d;
}

const repoRootDir = path.resolve(import.meta.dirname, '..', '..');
const sql001Path = path.join(repoRootDir, 'storage', 'migrations', '001_core.sql');

function makeDb(withTask = true, taskId = 'task-chs-1'): DatabaseSync {
  const db = new DatabaseSync(path.join(makeTmp(), 'changesets.db'));
  openDbs.push(db);
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec(fs.readFileSync(sql001Path, 'utf8'));
  if (withTask) {
    db.prepare(
      `INSERT INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at)
       VALUES (?, 't', 'obj', 'running', 'A2', '{}', '{}', 1, 1)`,
    ).run(taskId);
  }
  return db;
}

function git(cwd: string, args: string[]): string {
  return execFileSync('git', ['-c', 'user.name=CHS Test', '-c', 'user.email=chs@test.local', '-c', 'commit.gpgsign=false', ...args], {
    cwd,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

function initRepoWithBase(): { dir: string; baseSha: string } {
  const dir = makeTmp();
  git(dir, ['init', '-q', '-b', 'main']);
  fs.writeFileSync(path.join(dir, 'README.md'), 'base\n');
  git(dir, ['add', '.']);
  git(dir, ['commit', '-qm', 'base']);
  return { dir, baseSha: git(dir, ['rev-parse', 'HEAD']) };
}

function make3RepoWorkspace(withFsRepos = false) {
  const rA = withFsRepos ? initRepoWithBase() : { dir: '/tmp/virtual-A', baseSha: 'baseA000' };
  const rB = withFsRepos ? initRepoWithBase() : { dir: '/tmp/virtual-B', baseSha: 'baseB000' };
  const rC = withFsRepos ? initRepoWithBase() : { dir: '/tmp/virtual-C', baseSha: 'baseC000' };
  if (withFsRepos) {
    fs.writeFileSync(path.join(rA.dir, 'featureA.swift'), 'let a = 1\n');
    fs.writeFileSync(path.join(rB.dir, 'featureB.kt'), 'val b = 1\n');
  }
  return {
    workspaceSet: {
      projectKey: 'futu-multi',
      repos: [
        { repoId: 'repo-ios', relPath: 'ios', isolatedDir: rA.dir, baseSha: rA.baseSha, hasChanges: true, dependsOnRepos: [] },
        { repoId: 'repo-android', relPath: 'android', isolatedDir: rB.dir, baseSha: rB.baseSha, hasChanges: true, dependsOnRepos: ['repo-ios'] },
        { repoId: 'repo-shared', relPath: 'shared', isolatedDir: rC.dir, baseSha: rC.baseSha, hasChanges: false },
      ],
    },
    gitlabProjectsByRepo: { 'repo-ios': 'group/ios', 'repo-android': 'group/android', 'repo-shared': 'group/shared' },
  };
}

function makeFakeForge() {
  const mrsByProjectBranch = new Map<string, { iid: number; url: string; title: string; description: string; state: string; sha: string; sourceBranch: string }>();
  let nextIid = 101;
  const createOrUpdateDraftMr = vi.fn(async (input: { project: string | number; sourceBranch: string; targetBranch: string; title: string; description?: string }) => {
    const key = `${String(input.project)}|${input.sourceBranch}`;
    const existing = mrsByProjectBranch.get(key);
    if (existing) {
      existing.title = input.title;
      existing.description = input.description ?? existing.description;
      return { ...existing, webUrl: existing.url, draft: true };
    }
    const mr = {
      iid: nextIid++,
      url: `https://gitlab.example.com/mr/${nextIid - 1}`,
      title: input.title,
      description: input.description ?? '',
      state: 'opened',
      sha: '',
      sourceBranch: input.sourceBranch,
    };
    mrsByProjectBranch.set(key, mr);
    return { ...mr, webUrl: mr.url, draft: true };
  });

  const mergeSpy = vi.fn(async () => {
    throw new Error('merge is forbidden');
  });

  return { mrsByProjectBranch, createOrUpdateDraftMr, mergeMr: mergeSpy, merge: mergeSpy };
}

describe('M4-CHS-01 ChangeSet ledger and per-repo Draft MR delivery', () => {
  it('only creates Draft MRs for 2 changed repos out of 3, writes 2 changeset_mrs rows, and never calls merge', async () => {
    const db = makeDb(true, 'task-chs-1');
    const ws = make3RepoWorkspace();
    const cs = await buildChangeSetFromWorkspace({ taskId: 'task-chs-1', workspaceSet: ws.workspaceSet, gitlabProjectsByRepo: ws.gitlabProjectsByRepo, db });
    expect(cs.items).toHaveLength(2);
    expect(cs.mrs).toHaveLength(2);
    expect(cs.allRepos).toHaveLength(3);
    expect(cs.allRepos.find((r) => r.repoId === 'repo-shared')?.hasChanges).toBe(false);
    expect(cs.branch).toBe(`wb/${cs.branchSlug}`);

    const fakeForge = makeFakeForge();
    const out = await deliverChangeSet({ changeset: cs, adapters: { db, forgeProvider: fakeForge as unknown as Record<string, unknown> } });

    expect(fakeForge.createOrUpdateDraftMr).toHaveBeenCalledTimes(2);
    const rowCount = db.prepare('SELECT COUNT(*) AS c FROM changeset_mrs WHERE changeset_id = ?').get(cs.id) as { c: number };
    expect(rowCount.c).toBe(2);
    const csCount = db.prepare('SELECT COUNT(*) AS c FROM changesets WHERE id = ?').get(cs.id) as { c: number };
    expect(csCount.c).toBe(1);

    for (const item of out.items) {
      expect(item.mrIid).toBeDefined();
      expect(item.mrUrl).toContain('https://gitlab.example.com/mr/');
      expect(item.state).toBe('opened');
      const marker = `<!-- wb-changeset:${cs.id} -->`;
      expect(item.description?.split(marker).length).toBe(2); // exactly once
    }
    // Sibling cross-links present in descriptions
    expect(out.items[0].description).toContain(out.items[1].mrUrl!);
    expect(out.items[1].description).toContain(out.items[0].mrUrl!);
    expect(fakeForge.merge).not.toHaveBeenCalled();

    // Re-run deliverChangeSet is idempotent in DB (UNIQUE constraint + ON CONFLICT upsert) and MR count unchanged.
    await deliverChangeSet({ changeset: out, adapters: { db, forgeProvider: fakeForge as unknown as Record<string, unknown> } });
    const rowCount2 = db.prepare('SELECT COUNT(*) AS c FROM changeset_mrs WHERE changeset_id = ?').get(cs.id) as { c: number };
    expect(rowCount2.c).toBe(2);
    expect(fakeForge.mrsByProjectBranch.size).toBe(2);
  });

  it('commits and pushes only real changed git repos to unified wb/<branchSlug> branch; clean repo untouched', async () => {
    const ws = make3RepoWorkspace(true);
    // Detect changes from git state when hasChanges omitted
    const wsAuto = {
      projectKey: 'futu-multi',
      repos: ws.workspaceSet.repos.map(({ hasChanges: _hc, ...r }) => r),
    };
    const cs = await buildChangeSetFromWorkspace({ taskId: 'task-chs-git', workspaceSet: wsAuto, gitlabProjectsByRepo: ws.gitlabProjectsByRepo });
    expect(cs.items.map((i) => i.repoId).sort()).toEqual(['repo-android', 'repo-ios']);

    const pushed: Array<{ repoId: string; branch: string }> = [];
    const fakeForge = makeFakeForge();
    await deliverChangeSet({
      changeset: cs,
      adapters: {
        forgeProvider: fakeForge as unknown as Record<string, unknown>,
        pushBranch: async ({ repoId, branch }) => {
          pushed.push({ repoId, branch });
          const root = cs.items.find((i) => i.repoId === repoId)!.repoRoot!;
          const sha = git(root, ['rev-parse', 'HEAD']);
          return { remoteSha: sha, headSha: sha, ok: true };
        },
      },
    });

    expect(pushed.map((p) => p.repoId).sort()).toEqual(['repo-android', 'repo-ios']);
    for (const p of pushed) expect(p.branch).toBe(cs.branch);
    const iosItem = cs.items.find((i) => i.repoId === 'repo-ios')!;
    expect(git(iosItem.repoRoot!, ['rev-parse', '--abbrev-ref', 'HEAD'])).toBe(cs.branch);
    expect(git(iosItem.repoRoot!, ['rev-parse', 'HEAD'])).toBe(iosItem.headSha);
    const sharedRepo = ws.workspaceSet.repos.find((r) => r.repoId === 'repo-shared')!;
    expect(git(sharedRepo.isolatedDir!, ['rev-parse', '--abbrev-ref', 'HEAD'])).toBe('main');
  });
});

describe('M4-CHS-01 link matrix idempotency, escaping and topo merge order', () => {
  it('upserts link section 3 times with exactly 1 marker pair and preserves user text verbatim', () => {
    const cs = {
      id: 'cs-link-1',
      branchSlug: 'feat-multi',
      items: [
        { repoId: 'repo-z', mrIid: 9, mrUrl: 'https://gitlab.example.com/g/z/-/merge_requests/9', headSha: 'abcdef123456', ciStatus: 'success', state: 'opened', mergeOrder: 1, dependsOnRepos: [] },
        { repoId: 'repo-a', mrIid: 8, mrUrl: 'https://gitlab.example.com/g/a/-/merge_requests/8', headSha: '123456abcdef', ciStatus: 'running', state: 'opened', mergeOrder: 2, dependsOnRepos: ['repo-z'] },
      ],
    };

    let desc = '用户手写描述：保留这段文字 (|pipe| <b>tag</b>)\n\n## 原有章节\n手内容保留\n';
    for (let i = 0; i < 3; i += 1) {
      const md = renderChangesetLinksMarkdown(cs, 'repo-z');
      desc = upsertSectionInDescription(desc, md);
    }

    expect(desc.split('<!-- wb-changeset:cs-link-1 -->').length).toBe(2);
    expect(desc.split('<!-- /wb-changeset:cs-link-1 -->').length).toBe(2);
    expect(desc).toContain('用户手写描述：保留这段文字 (|pipe| <b>tag</b>)');
    expect(desc).toContain('手内容保留');
    expect(desc).toContain('mergeOrder');
    expect(desc).toContain('https://gitlab.example.com/g/z/-/merge_requests/9');
    expect(desc).toContain('https://gitlab.example.com/g/a/-/merge_requests/8');

    // repo-z must appear before repo-a due to topological dependency despite alphabetical reverse
    expect(desc.indexOf('repo-z')).toBeLessThan(desc.indexOf('repo-a'));

    // Escapes HTML / pipe in repo labels or urls without breaking markdown table
    const escaped = renderChangesetLinksMarkdown({
      id: 'cs-esc',
      branchSlug: 'b',
      items: [{ repoId: 'evil|<img>', mrIid: 1, mrUrl: 'https://x/mr/1', headSha: '1234567890', ciStatus: 'ok', state: 'opened', mergeOrder: 1 }],
    });
    expect(escaped).not.toContain('<img>');
    expect(escaped).toContain('&lt;img&gt;');
  });
});

describe('M4-CHS-01 aggregate CI evaluation and targeted repair loop', () => {
  it('evaluateChangeSetCi marks stale pipeline or changed MR sha as superseded and requires exact head green for all_green', () => {
    const items = [
      { repoId: 'A', headSha: 'a-head-1', ciStatus: 'success', pipelineSha: 'a-head-1' },
      { repoId: 'B', headSha: 'b-head-2', ciStatus: 'success', pipelineSha: 'b-head-1' },
    ];
    const superseded = evaluateChangeSetCi({ items, mrFreshShaByRepo: { A: 'a-head-1', B: 'b-head-2' } });
    expect(superseded.verdict).toBe('superseded');
    expect(superseded.supersededRepoIds).toEqual(['B']);
    expect(superseded.supersededRepoIds).not.toContain('A');

    const freshShaMismatch = evaluateChangeSetCi({
      items: [{ repoId: 'B', head_sha: 'b-old', ciStatus: 'passed' }],
      mrFreshShaByRepo: { B: 'b-new' },
    });
    expect(freshShaMismatch.verdict).toBe('superseded');
    expect(freshShaMismatch.supersededRepoIds).toEqual(['B']);

    const allGreen = evaluateChangeSetCi({
      items: [
        { repoId: 'A', headSha: 'a1', ciStatus: 'success' },
        { repoId: 'B', headSha: 'b2', ciStatus: 'passed' },
      ],
      mrFreshShaByRepo: { A: 'a1', B: 'b2' },
    });
    expect(allGreen).toEqual({ verdict: 'all_green', failedRepoIds: [], supersededRepoIds: [] });

    const codeFail = evaluateChangeSetCi({ items: [{ repoId: 'A', headSha: 'a1', ciStatus: 'running' }, { repoId: 'B', headSha: 'b2', ciStatus: 'failed' }] });
    expect(codeFail.verdict).toBe('code_failed');
    expect(codeFail.failedRepoIds).toEqual(['B']);

    const infraFail = evaluateChangeSetCi({ items: [{ repoId: 'B', headSha: 'b2', ciStatus: 'infra_failed' }] });
    expect(infraFail.verdict).toBe('infra_failed');
  });

  it('runs targeted repair only on red repo B, never re-queries green repo A CI, and reaches all_green without merge', async () => {
    const db = makeDb(true, 'task-loop-1');
    const ws = make3RepoWorkspace();
    const cs = await buildChangeSetFromWorkspace({ taskId: 'task-loop-1', workspaceSet: ws.workspaceSet, gitlabProjectsByRepo: ws.gitlabProjectsByRepo, db });
    const fakeForge = makeFakeForge();
    await deliverChangeSet({ changeset: cs, adapters: { db, forgeProvider: fakeForge as unknown as Record<string, unknown> } });

    const itemA = cs.items.find((i) => i.repoId === 'repo-ios')!;
    const itemB = cs.items.find((i) => i.repoId === 'repo-android')!;
    itemA.headSha = 'head-A-1';
    itemB.headSha = 'head-B-1';
    const mrUrls = { A: itemA.mrUrl!, B: itemB.mrUrl! };

    const ciQueries: string[] = [];
    const repairedRepos: string[] = [];
    let bRepairs = 0;
    const pipelines: Record<string, { status: string; sha: string }> = {
      'head-A-1': { status: 'success', sha: 'head-A-1' },
      'head-B-1': { status: 'failed', sha: 'head-B-1' },
    };

    const res = await runChangeSetCiRepairLoop({
      changeset: cs,
      adapters: {
        db,
        forgeProvider: fakeForge as unknown as Record<string, unknown>,
        queryPipelineForSha: async (repoId, sha) => {
          ciQueries.push(`${repoId}:${sha}`);
          return pipelines[sha] ?? { status: 'success', sha };
        },
        fetchMrFreshSha: async (repoId) => (repoId === 'repo-ios' ? 'head-A-1' : itemB.headSha),
        repairRepo: async ({ repoId, round }) => {
          repairedRepos.push(`${repoId}:${round}`);
          bRepairs += 1;
          const newSha = `head-B-${round + 1}`;
          pipelines[newSha] = { status: 'success', sha: newSha };
          return { headSha: newSha };
        },
      },
    });

    expect(res.verdict).toBe('all_green');
    expect(res.status).toBe('succeeded');
    expect(res.rounds).toBe(1);
    expect(res.merged).toBe(false);
    expect(repairedRepos).toEqual(['repo-android:1']);
    expect(bRepairs).toBe(1);
    expect(res.ciQueryCounts['repo-ios']).toBe(1); // A queried ONCE on first round and never again!
    expect(ciQueries.filter((q) => q.startsWith('repo-ios:'))).toHaveLength(1);
    expect(res.ciQueryCounts['repo-android']).toBe(2); // B initial red + B new head green
    expect(itemA.headSha).toBe('head-A-1');
    expect(itemB.headSha).toBe('head-B-2');
    expect(itemA.ciStatus).toBe('success');
    expect(itemB.ciStatus).toBe('success');
    expect(itemA.state).toBe('opened');
    expect(itemB.state).toBe('opened');
    expect(res.report).toContain(mrUrls.A);
    expect(res.report).toContain(mrUrls.B);
    expect(itemA.description).toContain('head-A-1'.slice(0, 8));
    expect(itemA.description).toContain('head-B-2'.slice(0, 8));
    expect(fakeForge.merge).not.toHaveBeenCalled();
    expect(fakeForge.mergeMr).not.toHaveBeenCalled();
  });

  it('stops after exactly 3 code repair rounds without green and emits waiting_human gate decision (0 merges)', async () => {
    const ws = make3RepoWorkspace();
    const cs = await buildChangeSetFromWorkspace({ taskId: 'task-loop-limit', workspaceSet: ws.workspaceSet, gitlabProjectsByRepo: ws.gitlabProjectsByRepo });
    const fakeForge = makeFakeForge();
    await deliverChangeSet({ changeset: cs, adapters: { forgeProvider: fakeForge as unknown as Record<string, unknown> } });
    cs.items.forEach((it, i) => { it.headSha = `h0-${i}`; });

    const mergeSpy = vi.fn();
    (fakeForge as Record<string, unknown>).autoMerge = mergeSpy;

    const res = await runChangeSetCiRepairLoop({
      changeset: cs,
      maxRepairRounds: 3,
      adapters: {
        queryPipelineForSha: async (_repoId, sha) => ({ status: 'failed', sha }),
        fetchMrFreshSha: async (repoId, item) => item.headSha,
        repairRepo: async ({ repoId, round }) => ({ headSha: `h-repair-${repoId}-${round}` }),
      },
    });

    expect(res.rounds).toBe(3);
    expect(cs.loops).toBe(3);
    expect(res.status).toBe('waiting_human');
    expect(res.gateDecision).not.toBeNull();
    expect(res.gateDecision?.type).toBe('waiting_human');
    expect(res.merged).toBe(false);
    expect(mergeSpy).not.toHaveBeenCalled();
    expect(fakeForge.merge).not.toHaveBeenCalled();
  });
});

describe('M4-CHS-01 buildMultiRepoDeliveryPlan IR compatibility', () => {
  it('produces a schema-valid WorkflowGraphIRFragment with specified sequence and maxLoops = 1 + maxRepairRounds', () => {
    const plan = buildMultiRepoDeliveryPlan({ changesetPolicy: { maxRepairRounds: 3 } });
    expect(WorkflowGraphIRFragmentSchema.safeParse(plan).success).toBe(true);

    const ids = plan.nodes.map((n) => n.id);
    expect(ids).toEqual([
      'commit_and_push_each_changed_repo',
      'upsert_mrs_and_link_matrix',
      'aggregate_wait_ci',
      'ready_to_merge_changeset_report',
    ]);
    const waitNode = plan.nodes.find((n) => n.id === 'aggregate_wait_ci')!;
    expect(waitNode.kind).toBe('job');
    if (waitNode.kind === 'job') {
      expect(waitNode.maxLoops).toBe(4);
      expect(waitNode.commandRef).toContain('changeset');
    }
    // Never an auto-merge job/command in plan
    expect(JSON.stringify(plan.commandRefs ?? plan.nodes)).not.toContain('auto-merge');
    for (const n of plan.nodes) {
      if (n.kind === 'job') expect(n.commandRef ?? '').not.toContain('merge-mr');
    }

    // Also merges with a base IR cleanly
    const base = {
      id: 'base',
      name: 'base',
      schemaVersion: 1 as const,
      entryNodeId: 'start',
      nodes: [{ id: 'start', kind: 'job' as const, jobKind: 'verify', outcomes: ['pass'] }],
      edges: [],
    };
    const merged = buildMultiRepoDeliveryPlan({ baseIr: base, changesetPolicy: { maxRepairRounds: 2 } });
    expect(merged.nodes.map((n) => n.id)).toContain('start');
    expect(merged.edges.some((e) => e.from === 'start' && e.to === 'commit_and_push_each_changed_repo')).toBe(true);
    expect(WorkflowGraphIRFragmentSchema.safeParse(merged).success).toBe(true);
  });
});
