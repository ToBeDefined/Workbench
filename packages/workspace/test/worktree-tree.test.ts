import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase, type WorkbenchDb } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import {
  createWorktree,
  removeWorktree,
  computeWorktreeId,
} from '@wb/workspace/worktrees';
import { computeWorktreeTree, computeTreeHash } from '@wb/workspace/tree';
import {
  createCheckpoint,
  getCheckpointHeadSha,
  listCheckpoints,
  deleteCheckpointChainRef,
} from '@wb/workspace/checkpoints';
import {
  acquireWorktreeLease,
  assertWorktreeLeaseValid,
  releaseWorktreeLease,
} from '@wb/workspace/leases';
import { GitLimiter, getDefaultGitLimiter } from '@wb/workspace/limiter';

const tmpRoots: string[] = [];

function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-wsm-test-'));
  tmpRoots.push(d);
  return d;
}

afterEach(() => {
  while (tmpRoots.length) {
    const d = tmpRoots.pop()!;
    try { fs.rmSync(d, { recursive: true, force: true }); } catch {}
  }
});

function git(cwd: string, args: string[]): string {
  return execFileSync('git', args, { cwd, encoding: 'utf8', env: { ...process.env, GIT_TERMINAL_PROMPT: '0' } });
}

function sha256Buf(b: Buffer | string): string {
  return crypto.createHash('sha256').update(b).digest('hex');
}

function snapshotWorkingTreeFiles(root: string): Record<string, string> {
  const out: Record<string, string> = {};
  const walk = (dir: string) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (entry.name === '.git') continue;
      const full = path.join(dir, entry.name);
      const rel = path.relative(root, full);
      if (entry.isDirectory()) walk(full);
      else if (entry.isFile()) out[rel] = sha256Buf(fs.readFileSync(full));
    }
  };
  walk(root);
  return out;
}

interface RepoFixture {
  root: string;
  repoRoot: string;
  stateDir: string;
  dbPath: string;
  db: WorkbenchDb;
  baseSha: string;
  initialTree: string;
  gitIndexShaBefore: string;
  gitIndexMtimeBefore: number;
  mainTreeFilesBefore: Record<string, string>;
  mainRefBefore: string;
}

function makeRepoFixture(): RepoFixture {
  const root = makeTmp();
  const repoRoot = path.join(root, 'repo');
  const stateDir = path.join(root, 'state');
  fs.mkdirSync(repoRoot, { recursive: true });
  git(repoRoot, ['init', '-q', '-b', 'main']);
  fs.mkdirSync(path.join(repoRoot, 'src'), { recursive: true });
  fs.writeFileSync(path.join(repoRoot, 'src', 'a.ts'), 'export const a = 1;\n');
  fs.writeFileSync(path.join(repoRoot, 'README.md'), 'hello fixture\n');
  fs.writeFileSync(path.join(repoRoot, '.gitignore'), 'node_modules/\n');
  git(repoRoot, ['add', '.']);
  git(repoRoot, ['-c', 'user.name=User', '-c', 'user.email=user@example.invalid', 'commit', '-q', '-m', 'init']);
  const baseSha = git(repoRoot, ['rev-parse', 'HEAD']).trim();
  const initialTree = git(repoRoot, ['rev-parse', 'HEAD^{tree}']).trim();
  const gitIndexPath = path.join(repoRoot, '.git', 'index');
  const dbPath = path.join(root, 'db', 'workbench.db');
  const db = openDatabase(dbPath);
  runMigrations(db, { upToVersion: 1, now: () => Date.now() });

  return {
    root,
    repoRoot,
    stateDir,
    dbPath,
    db,
    baseSha,
    initialTree,
    gitIndexShaBefore: sha256Buf(fs.readFileSync(gitIndexPath)),
    gitIndexMtimeBefore: fs.statSync(gitIndexPath).mtimeMs,
    mainTreeFilesBefore: snapshotWorkingTreeFiles(repoRoot),
    mainRefBefore: git(repoRoot, ['rev-parse', 'refs/heads/main']).trim(),
  };
}

function assertMainUntouched(f: RepoFixture): void {
  const indexBuf = fs.readFileSync(path.join(f.repoRoot, '.git', 'index'));
  expect(sha256Buf(indexBuf)).toBe(f.gitIndexShaBefore);
  expect(fs.statSync(path.join(f.repoRoot, '.git', 'index')).mtimeMs).toBe(f.gitIndexMtimeBefore);
  expect(git(f.repoRoot, ['rev-parse', 'refs/heads/main']).trim()).toBe(f.mainRefBefore);
  expect(git(f.repoRoot, ['rev-parse', 'HEAD']).trim()).toBe(f.mainRefBefore);
  expect(git(f.repoRoot, ['symbolic-ref', '--short', 'HEAD']).trim()).toBe('main');
  expect(snapshotWorkingTreeFiles(f.repoRoot)).toEqual(f.mainTreeFilesBefore);
}

describe('@wb/workspace worktree isolation and temporary-index treeHash', () => {
  it('worktree edits/untracked changes change treeHash while user main HEAD, index bytes/mtime, branch and files stay byte-identical', async () => {
    const f = makeRepoFixture();
    try {
      const w = await createWorktree({
        repoRoot: f.repoRoot,
        taskId: 'task-alpha',
        branchSlug: 'feat-x',
        baseRef: 'main',
        runnerId: 'runner-1',
        stateDir: f.stateDir,
        db: f.db,
      });
      expect(w.branch.startsWith('wb/feat-x-')).toBe(true);
      expect(w.branch).not.toBe('main');
      expect(w.baseSha).toBe(f.baseSha);
      expect(w.rootPath.startsWith(f.stateDir + path.sep)).toBe(true);

      const t0 = await computeWorktreeTree(w.rootPath);
      expect(t0.treeHash).toBe(f.initialTree);
      expect(t0.fileCount).toBe(3); // src/a.ts, README.md, .gitignore

      // 1. uncommitted tracked edit
      fs.writeFileSync(path.join(w.rootPath, 'src', 'a.ts'), 'export const a = 2;\n');
      const t1 = await computeWorktreeTree(w.rootPath);
      expect(t1.treeHash).not.toBe(t0.treeHash);

      // 2. untracked non-ignored file
      fs.writeFileSync(path.join(w.rootPath, 'src', 'untracked.ts'), 'export const u = 42;\n');
      const t2 = await computeWorktreeTree(w.rootPath);
      expect(t2.treeHash).not.toBe(t1.treeHash);
      expect(t2.fileCount).toBe(4);

      // 3. staged change also reflected via temp index (without touching real index)
      git(w.rootPath, ['add', 'src/untracked.ts']);
      const t3 = await computeWorktreeTree(w.rootPath);
      expect(t3.treeHash).toBe(t2.treeHash); // content already included by add -A

      // 4. ignored files excluded
      fs.mkdirSync(path.join(w.rootPath, 'node_modules', 'pkg'), { recursive: true });
      fs.writeFileSync(path.join(w.rootPath, 'node_modules', 'pkg', 'index.js'), 'ignored');
      const t4 = await computeWorktreeTree(w.rootPath);
      expect(t4.treeHash).toBe(t3.treeHash);

      expect(await computeTreeHash(w.rootPath)).toBe(t4.treeHash);
      assertMainUntouched(f);
    } finally {
      closeDatabase(f.db);
    }
  });

  it('rejects illegal branch slugs and is idempotent on repeated createWorktree for same task', async () => {
    const f = makeRepoFixture();
    try {
      for (const bad of ['../evil', 'a b', 'a/b', 'a;rm', '', '-rf', '中文', 'a..b']) {
        await expect(createWorktree({
          repoRoot: f.repoRoot, taskId: 'task-bad', branchSlug: bad, baseRef: 'main',
          runnerId: 'r1', stateDir: f.stateDir, db: f.db,
        })).rejects.toMatchObject({ domainCode: 'INVALID_INPUT' });
      }
      const countRows = f.db.prepare('SELECT COUNT(*) AS n FROM worktrees').get() as { n: number };
      expect(countRows.n).toBe(0);

      const w1 = await createWorktree({ repoRoot: f.repoRoot, taskId: 'task-idem', branchSlug: 'ok-slug_1', baseRef: 'main', runnerId: 'r1', stateDir: f.stateDir, db: f.db });
      const w2 = await createWorktree({ repoRoot: f.repoRoot, taskId: 'task-idem', branchSlug: 'ok-slug_1', baseRef: 'main', runnerId: 'r1', stateDir: f.stateDir, db: f.db });
      expect(w1.worktreeId).toBe(computeWorktreeId(f.repoRoot, 'task-idem'));
      expect(w2.worktreeId).toBe(w1.worktreeId);
      expect(w2.existed).toBe(true);
      assertMainUntouched(f);
    } finally {
      closeDatabase(f.db);
    }
  });
});

describe('checkpoints chain-head CAS, parent chain and single hidden ref', () => {
  it('advances refs/workbench/checkpoints/<taskId> by CAS with commit parent chain and concurrent writers lose nothing', async () => {
    const f = makeRepoFixture();
    const tagBefore = (() => { git(f.repoRoot, ['tag', 'user-tag-v1']); return git(f.repoRoot, ['rev-parse', 'user-tag-v1']).trim(); })();
    try {
      const w = await createWorktree({ repoRoot: f.repoRoot, taskId: 'task-ckpt', branchSlug: 'ckpt', baseRef: 'main', runnerId: 'r1', stateDir: f.stateDir, db: f.db });
      const ref = `refs/workbench/checkpoints/task-ckpt`;
      const userBranchRef = `refs/heads/user-keep-me`;
      git(f.repoRoot, ['branch', 'user-keep-me']);
      const userBranchSha = git(f.repoRoot, ['rev-parse', userBranchRef]).trim();

      fs.writeFileSync(path.join(w.rootPath, 'src', 'c1.txt'), 'checkpoint 1\n');
      const c1 = await createCheckpoint({ db: f.db, worktreeId: w.worktreeId });
      expect(c1.refName).toBe(ref);
      expect(git(f.repoRoot, ['rev-parse', `${ref}^{tree}`]).trim()).toBe(c1.treeHash);
      const wtTree1 = await computeTreeHash(w.rootPath);
      expect(c1.treeHash).toBe(wtTree1);
      expect(await getCheckpointHeadSha(w.rootPath, 'task-ckpt')).toBe(c1.commitOid);

      fs.writeFileSync(path.join(w.rootPath, 'src', 'c2.txt'), 'checkpoint 2\n');
      const c2 = await createCheckpoint({ db: f.db, worktreeId: w.worktreeId });
      expect(git(f.repoRoot, ['rev-parse', `${ref}^{tree}`]).trim()).toBe(c2.treeHash);
      expect(git(f.repoRoot, ['rev-parse', `${ref}~1`]).trim()).toBe(c1.commitOid);

      // Concurrent 8 checkpoints on the same chain head under CAS contention: zero lost commits
      const beforeCount = Number(git(f.repoRoot, ['rev-list', '--count', ref]).trim());
      const batch = await Promise.all(
        Array.from({ length: 8 }, (_, i) => {
          fs.writeFileSync(path.join(w.rootPath, `src`, `cc-${i}.txt`), `concurrent ${i}\n`);
          return createCheckpoint({ db: f.db, worktreeId: w.worktreeId, message: `concurrent-${i}` });
        }),
      );
      expect(new Set(batch.map((b) => b.commitOid)).size).toBe(8);
      const afterCount = Number(git(f.repoRoot, ['rev-list', '--count', ref]).trim());
      expect(afterCount).toBe(beforeCount + 8);
      for (const b of batch) {
        // Every created commit must be an ancestor of the final chain-head ref (no CAS lost commit)
        git(f.repoRoot, ['merge-base', '--is-ancestor', b.commitOid, ref]);
        expect(b.refName).toBe(ref);
      }

      // Only ONE ref exists in refs/workbench/checkpoints/ namespace for this task despite 10 checkpoints
      const checkpointRefs = git(f.repoRoot, ['for-each-ref', '--format=%(refname)', 'refs/workbench/checkpoints/']).trim().split('\n').filter(Boolean);
      expect(checkpointRefs).toEqual([ref]);
      const dbRows = listCheckpoints(f.db, w.worktreeId);
      expect(dbRows.length).toBe(10);
      expect(dbRows.every((r) => r.refName === ref && r.commitOid)).toBe(true);

      // Deleting chain ref only deletes refs/workbench/checkpoints/<taskId>, never user branch/tag refs
      await deleteCheckpointChainRef(f.repoRoot, 'task-ckpt');
      expect(git(f.repoRoot, ['for-each-ref', '--format=%(refname)', ref]).trim()).toBe('');
      expect(git(f.repoRoot, ['rev-parse', userBranchRef]).trim()).toBe(userBranchSha);
      expect(git(f.repoRoot, ['rev-parse', 'user-tag-v1']).trim()).toBe(tagBefore);
      assertMainUntouched(f);
    } finally {
      closeDatabase(f.db);
    }
  });
});

describe('GitLimiter concurrency/rate and 3-priority queue non-starvation', () => {
  it('has defaults maxConcurrent=8 and maxStartsPerSecond=64', () => {
    const l = new GitLimiter();
    expect(l.maxConcurrent).toBe(8);
    expect(l.maxStartsPerSecond).toBe(64);
    expect(getDefaultGitLimiter().maxConcurrent).toBe(8);
  });

  it('background queue never preempts queued normal or high tasks and obeys concurrency cap', async () => {
    const limiter = new GitLimiter({ maxConcurrent: 2, maxStartsPerSecond: 1000 });
    const gates: Array<() => void> = [];
    const startOrder: string[] = [];
    let active = 0;
    let maxActive = 0;

    const mkTask = (name: string) => async () => {
      startOrder.push(name);
      active += 1;
      maxActive = Math.max(maxActive, active);
      await new Promise<void>((resolve) => gates.push(resolve));
      active -= 1;
      return name;
    };

    // Occupy both slots with 2 background tasks B0, B1
    const pB0 = limiter.run(mkTask('bg-0'), 'background');
    const pB1 = limiter.run(mkTask('bg-1'), 'background');
    await waitUntil(() => startOrder.length === 2);

    // Enqueue 20 background scans while slots are full, plus 4 normal and 2 high
    const bgTasks = Array.from({ length: 20 }, (_, i) => limiter.run(mkTask(`bg-queued-${i}`), 'background'));
    const normalTasks = Array.from({ length: 4 }, (_, i) => limiter.run(mkTask(`normal-${i}`), 'normal'));
    const highTasks = Array.from({ length: 2 }, (_, i) => limiter.run(mkTask(`high-${i}`), 'high'));

    // Drain tasks by continuously resolving gates as tasks arrive
    const resolver = setInterval(() => {
      while (gates.length > 0) {
        const g = gates.shift()!;
        g();
      }
    }, 2);

    await Promise.all([pB0, pB1, ...bgTasks, ...normalTasks, ...highTasks]);
    clearInterval(resolver);
    await limiter.drain();

    expect(maxActive).toBeLessThanOrEqual(2);
    // Expected start order after initial bg-0, bg-1: high-0, high-1 -> normal-0..3 -> bg-queued-0..19
    const rest = startOrder.slice(2);
    expect(rest.slice(0, 2).sort()).toEqual(['high-0', 'high-1']);
    expect(rest.slice(2, 6).sort()).toEqual(['normal-0', 'normal-1', 'normal-2', 'normal-3']);
    expect(rest.slice(6).every((x) => x.startsWith('bg-queued-'))).toBe(true);
    expect(rest.length).toBe(26);
  });
});

function waitUntil(pred: () => boolean): Promise<void> {
  return new Promise((resolve, reject) => {
    const t0 = Date.now();
    const tick = () => {
      if (pred()) { resolve(); return; }
      if (Date.now() - t0 > 2000) { reject(new Error('waitUntil timeout')); return; }
      setTimeout(tick, 2);
    };
    tick();
  });
}

describe('worktree writer lease generation fencing and safe removal', () => {
  it('increments fencing_generation per acquire, rejects stale generations across separate DB connections', async () => {
    const f = makeRepoFixture();
    const db2 = openDatabase(f.dbPath);
    try {
      const w = await createWorktree({ repoRoot: f.repoRoot, taskId: 'task-lease', branchSlug: 'lease', baseRef: 'main', runnerId: 'r1', stateDir: f.stateDir, db: f.db });
      const l1 = acquireWorktreeLease({ db: f.db, worktreeId: w.worktreeId, taskId: 'task-lease' });
      assertWorktreeLeaseValid(f.db, w.worktreeId, l1.generation);

      const l2 = acquireWorktreeLease({ db: db2, worktreeId: w.worktreeId, taskId: 'task-lease' });
      expect(l2.generation).toBeGreaterThan(l1.generation);

      // Old holder on first connection now stale (fenced out by second connection)
      expect(() => assertWorktreeLeaseValid(f.db, w.worktreeId, l1.generation)).toThrowError(expect.objectContaining({ code: 'STALE_GENERATION' }) as Error);
      expect(() => releaseWorktreeLease(f.db, w.worktreeId, l1.generation)).toThrowError(expect.objectContaining({ code: 'STALE_GENERATION' }) as Error);
      assertWorktreeLeaseValid(db2, w.worktreeId, l2.generation);

      releaseWorktreeLease(db2, w.worktreeId, l2.generation);
      expect(() => assertWorktreeLeaseValid(db2, w.worktreeId, l2.generation)).not.toThrowError(expect.objectContaining({ code: 'STALE_GENERATION' }) as Error);
    } finally {
      closeDatabase(db2);
      closeDatabase(f.db);
    }
  });

  it('removeWorktree refuses paths outside stateDir and cleans only its own worktree', async () => {
    const f = makeRepoFixture();
    try {
      const w = await createWorktree({ repoRoot: f.repoRoot, taskId: 'task-rm', branchSlug: 'rm-slug', baseRef: 'main', runnerId: 'r1', stateDir: f.stateDir, db: f.db });

      // Insert a bogus DB row pointing at the user's main checkout -> removeWorktree MUST refuse POLICY_DENIED
      f.db.prepare('INSERT INTO worktrees (id, project_id, runner_id, root_path, branch, base_sha, status, owner_task_id, fencing_generation, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)')
        .run('wt_ffffffffffffffffffffffff', 'p', 'r1', f.repoRoot, 'main', f.baseSha, 'active', 'evil-task', 1, Date.now(), Date.now());
      await expect(removeWorktree({ db: f.db, worktreeId: 'wt_ffffffffffffffffffffffff', stateDir: f.stateDir })).rejects.toMatchObject({ domainCode: 'POLICY_DENIED' });
      expect(fs.existsSync(path.join(f.repoRoot, 'src', 'a.ts'))).toBe(true);

      await removeWorktree({ db: f.db, worktreeId: w.worktreeId, stateDir: f.stateDir, repoRoot: f.repoRoot, deleteBranch: true });
      expect(fs.existsSync(w.rootPath)).toBe(false);
      expect(git(f.repoRoot, ['worktree', 'list', '--porcelain'])).not.toContain(w.rootPath);
      const row = f.db.prepare('SELECT status FROM worktrees WHERE id = ?').get(w.worktreeId) as { status: string };
      expect(row.status).toBe('removed');
      assertMainUntouched(f);
    } finally {
      closeDatabase(f.db);
    }
  });
});
