import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase, type WorkbenchDb } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { computeTreeHash } from '@wb/workspace/tree';
import {
  MultiWorktreeAdapter,
  loadWorkspaceSetHandle,
  type WorkspaceSetHandle,
} from '@wb/workspace/multi/worktree-adapter';
import { computeWorkspaceSnapshot, computeCompositeTreeHash } from '@wb/workspace/multi/composite-tree';
import type { ProjectWorkspaceSpec, RepoEntry } from '@wb/contracts/workspace';
import { formatCompositeInput } from '@wb/contracts/workspace';

const tmpRoots: string[] = [];
function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-wsm03-test-'));
  tmpRoots.push(d);
  return d;
}

afterEach(() => {
  while (tmpRoots.length) {
    try { fs.rmSync(tmpRoots.pop()!, { recursive: true, force: true }); } catch {}
  }
});

function git(cwd: string, args: string[]): string {
  return execFileSync('git', args, { cwd, encoding: 'utf8', env: { ...process.env, GIT_TERMINAL_PROMPT: '0' } });
}

function makeGitRepoWithFiles(dir: string, files: Record<string, string>): void {
  fs.mkdirSync(dir, { recursive: true });
  git(dir, ['init', '-q', '-b', 'main']);
  for (const [rel, content] of Object.entries(files)) {
    const full = path.join(dir, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, content);
  }
  git(dir, ['add', '.']);
  git(dir, ['-c', 'user.name=U', '-c', 'user.email=u@example.invalid', 'commit', '-q', '-m', 'init']);
}

function snapshotFiles(root: string): Record<string, string> {
  const out: Record<string, string> = {};
  const walk = (dir: string) => {
    for (const e of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (e.name === '.git') continue;
      const full = path.join(dir, e.name);
      const rel = path.relative(root, full);
      if (e.isDirectory()) walk(full);
      else if (e.isFile()) out[rel] = crypto.createHash('sha256').update(fs.readFileSync(full)).digest('hex');
    }
  };
  walk(root);
  return out;
}

interface MultiFixture {
  root: string;
  wsParent: string;
  stateDir: string;
  db: WorkbenchDb;
  repos: { ios: string; shared: string };
  repoEntries: RepoEntry[];
  headsBefore: Record<string, string>;
  indexShaBefore: Record<string, string>;
  indexMtimeBefore: Record<string, number>;
  filesBefore: Record<string, Record<string, string>>;
}

function insertTask(db: WorkbenchDb, id: string): void {
  const now = Date.now();
  db.prepare('INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)')
    .run(id, id, 'obj', 'pending', 'A2', '{}', '{}', now, now);
}

function makeMultiFixture(): MultiFixture {
  const root = makeTmp();
  const wsParent = path.join(root, 'multi-src');
  const stateDir = path.join(root, 'task-state');
  fs.mkdirSync(wsParent, { recursive: true });
  const iosDir = path.join(wsParent, 'ios-app');
  const sharedDir = path.join(wsParent, 'shared-kmp');
  makeGitRepoWithFiles(iosDir, { 'app.txt': 'ios-base\n', 'cross.sh': 'cat ../shared-kmp/version.txt\n' });
  makeGitRepoWithFiles(sharedDir, { 'version.txt': '1.0.0\n', 'lib.txt': 'lib-base\n' });

  const db = openDatabase(path.join(root, 'db', 'main.sqlite'));
  runMigrations(db, { upToVersion: 1, now: () => Date.now() });

  const headsBefore: Record<string, string> = {};
  const indexShaBefore: Record<string, string> = {};
  const indexMtimeBefore: Record<string, number> = {};
  const filesBefore: Record<string, Record<string, string>> = {};
  for (const [k, r] of [['ios', iosDir], ['shared', sharedDir]] as const) {
    headsBefore[k] = git(r, ['rev-parse', 'HEAD']).trim();
    const idx = path.join(r, '.git', 'index');
    indexShaBefore[k] = crypto.createHash('sha256').update(fs.readFileSync(idx)).digest('hex');
    indexMtimeBefore[k] = fs.statSync(idx).mtimeMs;
    filesBefore[k] = snapshotFiles(r);
  }

  return {
    root,
    wsParent,
    stateDir,
    db,
    repos: { ios: iosDir, shared: sharedDir },
    repoEntries: [
      { id: 'ios', relPath: 'ios-app', originalRoot: iosDir, defaultBranch: 'main' },
      { id: 'shared', relPath: 'shared-kmp', originalRoot: sharedDir, defaultBranch: 'main' },
    ],
    headsBefore,
    indexShaBefore,
    indexMtimeBefore,
    filesBefore,
  };
}

function closeFx(f: MultiFixture): void {
  try { closeDatabase(f.db); } catch {}
}

function assertOriginalReposUntouched(f: MultiFixture): void {
  for (const [k, r] of [['ios', f.repos.ios], ['shared', f.repos.shared]] as const) {
    expect(git(r, ['rev-parse', 'HEAD']).trim()).toBe(f.headsBefore[k]);
    expect(git(r, ['symbolic-ref', '--short', 'HEAD']).trim()).toBe('main');
    const idx = path.join(r, '.git', 'index');
    expect(crypto.createHash('sha256').update(fs.readFileSync(idx)).digest('hex')).toBe(f.indexShaBefore[k]);
    expect(fs.statSync(idx).mtimeMs).toBe(f.indexMtimeBefore[k]);
    expect(snapshotFiles(r)).toEqual(f.filesBefore[k]);
  }
}

function makeSpec(f: MultiFixture, includeBaseline: boolean): ProjectWorkspaceSpec {
  return {
    projectKey: 'multi-demo',
    workspaceRoot: f.wsParent,
    topology: 'multi-git',
    isolationPolicy: 'multi-worktree',
    includeBaselineChanges: includeBaseline,
    repos: f.repoEntries,
  };
}

describe('MultiWorktreeAdapter multi-repo isolation and cross-repo relative paths', () => {
  it('two parallel tasks on same multi-repo project see their own versions via ../ relative paths and never touch user repos', async () => {
    const f = makeMultiFixture();
    try {
      insertTask(f.db, 'task-a');
      insertTask(f.db, 'task-b');
      const adapter = new MultiWorktreeAdapter();
      const wsA = await adapter.create({ spec: makeSpec(f, false), taskId: 'task-a', runnerId: 'r1', stateDir: f.stateDir, db: f.db });
      const wsB = await adapter.create({ spec: makeSpec(f, false), taskId: 'task-b', runnerId: 'r1', stateDir: f.stateDir, db: f.db });

      expect(wsA.repos).toHaveLength(2);
      for (const ws of [wsA, wsB]) {
        for (const r of ws.repos) {
          expect(r.isolatedDir).toBe(path.join(ws.rootDir, r.relPath)); // <wsRoot>/<relPath> exact layout
          expect(r.branchName).toBeNull(); // detached HEAD initial, no user branch occupied
        }
      }

      // Cross-repo relative path layout preserved inside each isolated tree
      const isoA = (id: string) => wsA.repos.find((r) => r.repoId === id)!.isolatedDir;
      const isoB = (id: string) => wsB.repos.find((r) => r.repoId === id)!.isolatedDir;
      expect(path.resolve(isoA('ios'), '../shared-kmp/version.txt')).toBe(path.join(wsA.rootDir, 'shared-kmp', 'version.txt'));

      fs.writeFileSync(path.join(isoA('shared'), 'version.txt'), 'A-version\n');
      fs.writeFileSync(path.join(isoB('shared'), 'version.txt'), 'B-version\n');

      const readCrossA = execFileSync('node', ['-e', "process.stdout.write(require('node:fs').readFileSync(require('node:path').resolve('../shared-kmp/version.txt'),'utf8'))"], { cwd: isoA('ios'), encoding: 'utf8' });
      const readCrossB = execFileSync('node', ['-e', "process.stdout.write(require('node:fs').readFileSync(require('path').resolve('../shared-kmp/version.txt'),'utf8'))"], { cwd: isoB('ios'), encoding: 'utf8' });
      expect(readCrossA).toBe('A-version\n');
      expect(readCrossB).toBe('B-version\n');
      expect(fs.readFileSync(path.join(f.repos.shared, 'version.txt'), 'utf8')).toBe('1.0.0\n');

      assertOriginalReposUntouched(f);

      // Detached HEAD branch check: git worktree list shows detached entries
      const wtList = git(f.repos.ios, ['worktree', 'list', '--porcelain']);
      expect(wtList).toContain(wsA.repos.find((r) => r.repoId === 'ios')!.isolatedDir);
      expect(wtList.split('branch refs/heads/main').length - 1).toBe(1); // main branch checked out ONLY on user's main worktree
      expect(wtList.split('\ndetached').length - 1).toBe(2);
    } finally {
      closeFx(f);
    }
  });

  it('includeBaselineChanges=true overlays tracked unstaged + staged + untracked and freezes snapshot against later user edits, skipping >limit files', async () => {
    const f = makeMultiFixture();
    try {
      insertTask(f.db, 'task-baseline');
      // Dirty state in shared repo: staged modification on version.txt, then further unstaged edit, staged new file, untracked file with spaces/Chinese, oversized untracked
      fs.writeFileSync(path.join(f.repos.shared, 'version.txt'), 'staged-v2\n');
      git(f.repos.shared, ['add', 'version.txt']);
      fs.writeFileSync(path.join(f.repos.shared, 'version.txt'), 'worktree-v3\n'); // unstaged edit on top of staged

      fs.writeFileSync(path.join(f.repos.shared, 'staged-new.txt'), 'staged-added-content\n');
      git(f.repos.shared, ['add', 'staged-new.txt']);

      const untrackedName = 'space 中文 note.txt';
      fs.writeFileSync(path.join(f.repos.shared, untrackedName), 'untracked-content-✓\n');
      fs.writeFileSync(path.join(f.repos.shared, 'big-blob.bin'), Buffer.alloc(2 * 1024 * 1024, 65));

      const spec = makeSpec(f, true);
      const ws = await MultiWorktreeAdapter.create({
        spec,
        taskId: 'task-baseline',
        runnerId: 'r1',
        stateDir: f.stateDir,
        db: f.db,
        baselineOverlay: { maxUntrackedFileBytes: 1024 * 1024 },
      });

      const isoShared = ws.repos.find((r) => r.repoId === 'shared')!.isolatedDir;
      expect(fs.readFileSync(path.join(isoShared, 'version.txt'), 'utf8')).toBe('worktree-v3\n');
      expect(fs.readFileSync(path.join(isoShared, 'staged-new.txt'), 'utf8')).toBe('staged-added-content\n');
      expect(fs.readFileSync(path.join(isoShared, untrackedName), 'utf8')).toBe('untracked-content-✓\n');
      expect(fs.existsSync(path.join(isoShared, 'big-blob.bin'))).toBe(false);

      // skippedFiles list in baseline summary tells agent big-blob was skipped
      const sharedBaseInfo = ws.baseline.perRepo['shared'];
      expect(sharedBaseInfo).toBeDefined();
      expect(sharedBaseInfo!.skippedFiles.some((s) => s.path === 'big-blob.bin' && s.reason === 'file_exceeds_size_limit')).toBe(true);

      const isoTreeAfterBaseline = await computeTreeHash(isoShared);

      // Now user modifies original worktree further and deletes files: frozen isolated baseline must not change!
      fs.writeFileSync(path.join(f.repos.shared, 'version.txt'), 'LATER USER EDIT\n');
      fs.writeFileSync(path.join(f.repos.shared, untrackedName), 'LATER UNTRACKED\n');
      fs.rmSync(path.join(f.repos.shared, 'staged-new.txt'));

      expect(fs.readFileSync(path.join(isoShared, 'version.txt'), 'utf8')).toBe('worktree-v3\n');
      expect(fs.readFileSync(path.join(isoShared, 'staged-new.txt'), 'utf8')).toBe('staged-added-content\n');
      expect(fs.readFileSync(path.join(isoShared, untrackedName), 'utf8')).toBe('untracked-content-✓\n');
      expect(await computeTreeHash(isoShared)).toBe(isoTreeAfterBaseline);

      // Original git HEAD/branch/index never reset (user's own later working edits still present)
      expect(git(f.repos.shared, ['rev-parse', 'HEAD']).trim()).toBe(f.headsBefore.shared);
      expect(fs.readFileSync(path.join(f.repos.shared, 'version.txt'), 'utf8')).toBe('LATER USER EDIT\n');
      expect(fs.existsSync(path.join(f.repos.shared, untrackedName))).toBe(true);
    } finally {
      closeFx(f);
    }
  });

  it('computeWorkspaceSnapshot updates only changed perRepo hash and order-independent compositeHash without touching real .git/index', async () => {
    const f = makeMultiFixture();
    try {
      insertTask(f.db, 'task-snap');
      const ws = await MultiWorktreeAdapter.create({ spec: makeSpec(f, false), taskId: 'task-snap', runnerId: 'r1', stateDir: f.stateDir, db: f.db });
      const s0 = await computeWorkspaceSnapshot(ws, { db: f.db });
      expect(s0.kind).toBe('multi');
      if (s0.kind !== 'multi') throw new Error('expected multi snapshot');
      expect(s0.perRepo['shared']).toBeTruthy();
      expect(s0.perRepo['ios']).toBeTruthy();

      // 1. Change ONLY shared repo -> perRepo.shared & compositeHash change, perRepo.ios unchanged
      const isoShared = ws.repos.find((r) => r.repoId === 'shared')!.isolatedDir;
      const isoIos = ws.repos.find((r) => r.repoId === 'ios')!.isolatedDir;
      fs.writeFileSync(path.join(isoShared, 'version.txt'), '2.0.0\n');
      const s1 = await computeWorkspaceSnapshot(ws, { db: f.db });
      if (s1.kind !== 'multi') throw new Error('expected multi');
      expect(s1.perRepo['shared']).not.toBe(s0.perRepo['shared']);
      expect(s1.compositeHash).not.toBe(s0.compositeHash);
      expect(s1.perRepo['ios']).toBe(s0.perRepo['ios']);

      // 2. Change ONLY ios repo -> perRepo.ios changes, perRepo.shared stays s1.perRepo.shared
      fs.writeFileSync(path.join(isoIos, 'app.txt'), 'ios-2\n');
      const s2 = await computeWorkspaceSnapshot(ws, { db: f.db });
      if (s2.kind !== 'multi') throw new Error('expected multi');
      expect(s2.perRepo['ios']).not.toBe(s1.perRepo['ios']);
      expect(s2.perRepo['shared']).toBe(s1.perRepo['shared']);

      // Order-independence of formatCompositeInput & compositeHash
      expect(computeCompositeTreeHash({ ios: 'aaa', shared: 'bbb' })).toBe(computeCompositeTreeHash({ shared: 'bbb', ios: 'aaa' }));
      expect(formatCompositeInput({ ios: 'aaa', shared: 'bbb' })).toBe(formatCompositeInput({ shared: 'bbb', ios: 'aaa' }));

      // DB current_tree_hash / has_changes updated
      const reloaded = loadWorkspaceSetHandle(f.db, ws.id);
      expect(reloaded.repos.find((r) => r.repoId === 'shared')!.hasChanges).toBe(true);
      expect(reloaded.repos.find((r) => r.repoId === 'shared')!.currentTreeHash).toBe(s2.perRepo['shared']);

      // Single repo snapshot kind is 'single'
      const singleWs: WorkspaceSetHandle = { ...ws, topology: 'single-git', repos: [ws.repos.find((r) => r.repoId === 'ios')!] };
      const singleSnap = await computeWorkspaceSnapshot(singleWs);
      expect(singleSnap.kind).toBe('single');

      assertOriginalReposUntouched(f); // also asserts original .git/index sha256 & mtime unchanged!
    } finally {
      closeFx(f);
    }
  });

  it('release removes only DB-recorded isolated dirs under stateDir, marks released_at and allows re-create for same task', async () => {
    const f = makeMultiFixture();
    try {
      insertTask(f.db, 'task-rel');
      insertTask(f.db, 'task-rogue');
      const ws = await MultiWorktreeAdapter.create({ spec: makeSpec(f, false), taskId: 'task-rel', runnerId: 'r1', stateDir: f.stateDir, db: f.db });

      // Rogue DB rows trying to point release at the user's real original checkout -> must be refused POLICY_DENIED before touching anything
      const now = Date.now();
      f.db.prepare(`INSERT INTO workspace_sets (id, task_id, runner_id, root_dir, topology, isolation_policy, project_key, state, baseline_json, created_at, updated_at, released_at)
        VALUES (?,?,?,?,?,?,?,?,?,?,?,NULL)`)
        .run('ws_rogue', 'task-rogue', 'r1', f.wsParent, 'multi-git', 'worktree', 'rogue', 'active', '{}', now, now);
      f.db.prepare(`INSERT INTO workspace_set_repos
        (id, workspace_set_id, repo_id, rel_path, original_root, isolated_dir, mode, base_sha, branch_name, baseline_tree_hash, current_tree_hash, has_changes, created_at, updated_at)
        VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)`)
        .run('wsr_rogue', 'ws_rogue', 'ios', 'ios-app', f.repos.ios, f.repos.ios, 'worktree', f.headsBefore.ios!, null, 'x'.repeat(40), null, 0, now, now);

      await expect(MultiWorktreeAdapter.release({
        db: f.db, workspaceSetId: 'ws_rogue', stateDir: f.stateDir, removeWorktrees: true,
      })).rejects.toMatchObject({ code: 'POLICY_DENIED', domainCode: 'POLICY_DENIED' });
      expect(fs.existsSync(path.join(f.repos.ios, 'app.txt'))).toBe(true);

      // Normal release of valid workspace set
      const res = await MultiWorktreeAdapter.release({ db: f.db, workspaceSetId: ws.id, stateDir: f.stateDir, removeWorktrees: true });
      expect(res.released).toBe(true);
      for (const r of ws.repos) {
        expect(fs.existsSync(r.isolatedDir)).toBe(false);
        expect(git(r.originalRoot, ['worktree', 'list', '--porcelain'])).not.toContain(r.isolatedDir);
      }
      const row = f.db.prepare('SELECT released_at, state FROM workspace_sets WHERE id = ?').get(ws.id) as { released_at: number | null; state: string };
      expect(row.released_at).not.toBeNull();
      expect(row.state).toBe('released');
      assertOriginalReposUntouched(f);

      // Can create a NEW workspace set for the same taskId & runnerId immediately after release (partial unique index freed)
      const ws2 = await MultiWorktreeAdapter.create({ spec: makeSpec(f, false), taskId: 'task-rel', runnerId: 'r1', stateDir: f.stateDir, db: f.db });
      expect(ws2.id).not.toBe(ws.id);
      await MultiWorktreeAdapter.release({ db: f.db, workspaceSetId: ws2.id, stateDir: f.stateDir, removeWorktrees: true });
    } finally {
      closeFx(f);
    }
  });

  it('cleans up already-created worktrees when a later repo fails mid-creation (no half-created residue)', async () => {
    const f = makeMultiFixture();
    try {
      insertTask(f.db, 'task-fail');
      const badRepoDir = path.join(f.wsParent, 'zz-bad-not-git');
      fs.mkdirSync(badRepoDir, { recursive: true });
      const spec: ProjectWorkspaceSpec = {
        ...makeSpec(f, false),
        repos: [
          { id: 'good-a', relPath: 'a-ios-copy', originalRoot: f.repos.ios, defaultBranch: 'main' },
          { id: 'bad-z', relPath: 'zz-bad-not-git', originalRoot: badRepoDir, defaultBranch: 'main' },
        ],
      };
      await expect(MultiWorktreeAdapter.create({ spec, taskId: 'task-fail', runnerId: 'r1', stateDir: f.stateDir, db: f.db }))
        .rejects.toThrowError(/not a git repository|does not exist/i);

      // No worktrees of task-fail left in original ios repo worktree list
      expect(git(f.repos.ios, ['worktree', 'list', '--porcelain'])).not.toContain('a-ios-copy');
      expect(git(f.repos.ios, ['worktree', 'list', '--porcelain'])).not.toContain(f.stateDir);
      // workspace_sets DB has no active row for task-fail
      const cnt = f.db.prepare('SELECT COUNT(*) AS n FROM workspace_sets WHERE task_id = ?').get('task-fail') as { n: number };
      expect(cnt.n).toBe(0);
      // No leftover ws dirs inside stateDir/ws
      if (fs.existsSync(path.join(f.stateDir, 'ws'))) {
        expect(fs.readdirSync(path.join(f.stateDir, 'ws'))).toHaveLength(0);
      }
      assertOriginalReposUntouched(f);
    } finally {
      closeFx(f);
    }
  });
});
