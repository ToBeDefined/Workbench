import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { openArtifactStore } from '@wb/artifacts/cas';
import {
  computeWorktreeTreeHashForContext,
  verifyOrAlignWorkspace,
  WorkspaceCoherenceError,
} from '../src/coherence.js';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

afterEach(() => {
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

function sh(cmd: string, args: string[], cwd: string, env: Record<string, string> = {}): string {
  return execFileSync(cmd, args, { cwd, encoding: 'utf8', env: { ...process.env, ...env }, stdio: ['ignore', 'pipe', 'pipe'] });
}

/** Independent reference tree hash calculation (temp index outside .git, does not mutate real index). */
function referenceTreeHash(worktree: string): string {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-ref-idx-'));
  const idx = path.join(tmp, 'index');
  try {
    const env = { GIT_INDEX_FILE: idx };
    try { sh('git', ['read-tree', 'HEAD'], worktree, env); } catch { sh('git', ['read-tree', '--empty'], worktree, env); }
    sh('git', ['add', '-A', '--', '.'], worktree, env);
    return sh('git', ['write-tree'], worktree, env).trim();
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

function initGitRepo(dir: string): void {
  fs.mkdirSync(dir, { recursive: true });
  sh('git', ['init', '-q', '-b', 'main'], dir);
  sh('git', ['config', 'user.email', 't@example.com'], dir);
  sh('git', ['config', 'user.name', 'Test'], dir);
}

function commitAll(dir: string, msg = 'commit'): void {
  sh('git', ['add', '-A', '.'], dir);
  sh('git', ['commit', '-qm', msg, '--allow-empty'], dir);
}

async function makeCas() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-coh-cas-'));
  dirs.push(dir);
  const db = openDatabase(path.join(dir, 'db.sqlite'));
  runMigrations(db);
  dbs.push(db);
  return openArtifactStore({ casRoot: path.join(dir, 'cas'), db });
}

describe('coherence computeTreeHash & verifyOrAlignWorkspace', () => {
  it('computes tree hash identical to reference temp-index algorithm and never mutates .git/index', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-coh-repo-'));
    dirs.push(dir);
    const repo = path.join(dir, 'repo');
    initGitRepo(repo);
    fs.writeFileSync(path.join(repo, 'a.txt'), 'v1\n');
    fs.writeFileSync(path.join(repo, '.gitignore'), 'node_modules/\n*.log\n');
    commitAll(repo, 'init');

    const realIndexPath = path.join(repo, '.git', 'index');
    const beforeIndexBytes = fs.readFileSync(realIndexPath);

    // Staged + unstaged + untracked non-ignored file, plus ignored files that must NOT affect hash
    fs.writeFileSync(path.join(repo, 'a.txt'), 'v2\n');
    fs.writeFileSync(path.join(repo, 'untracked.txt'), 'hello untracked\n');
    fs.mkdirSync(path.join(repo, 'node_modules', 'pkg'), { recursive: true });
    fs.writeFileSync(path.join(repo, 'node_modules', 'pkg', 'junk.js'), 'ignored');
    fs.writeFileSync(path.join(repo, 'debug.log'), 'ignored log');

    const h = await computeWorktreeTreeHashForContext(repo);
    expect(h).toMatch(/^[0-9a-f]{40}$/);
    expect(h).toBe(referenceTreeHash(repo));
    expect(fs.readFileSync(realIndexPath).equals(beforeIndexBytes)).toBe(true);
  });

  it('in_place: reports mismatch with CAS-readable diff summary, does not touch disk unless align=true; align=true fixes to expected tree', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-coh-inplace-'));
    dirs.push(dir);
    const repo = path.join(dir, 'repo');
    initGitRepo(repo);
    fs.writeFileSync(path.join(repo, 'src.ts'), 'export const x = 1;\n');
    commitAll(repo, 'base');

    const cas = await makeCas();
    const expectedTree = await computeWorktreeTreeHashForContext(repo);
    // Handoff-time tree captured; then external edit happens
    fs.writeFileSync(path.join(repo, 'src.ts'), 'export const x = 999;\n');
    fs.writeFileSync(path.join(repo, 'extra-untracked.ts'), 'export const y = 2;\n');
    const afterEditHash = await computeWorktreeTreeHashForContext(repo);
    expect(afterEditHash).not.toBe(expectedTree);

    const report = await verifyOrAlignWorkspace({
      sourceWorktree: repo,
      expectedTreeHash: expectedTree,
      mode: 'in_place',
      artifactStore: cas,
    });
    expect(report.matches).toBe(false);
    expect(report.status).toBe('mismatch_reported');
    expect(report.treeHash).toBe(afterEditHash);
    expect(report.diffSummary).toContain('src.ts');
    // diffSummaryArtifactId is readable from CAS
    const slice = cas.readSlice({ sha256: report.diffSummaryArtifactId, byteLength: 8192 });
    expect(slice.text).toContain('src.ts');

    // Non-destructive report left external edits alone
    expect(fs.readFileSync(path.join(repo, 'src.ts'), 'utf8')).toBe('export const x = 999;\n');

    // align=true explicitly synchronizes target disk to expectedTreeHash
    const aligned = await verifyOrAlignWorkspace({
      sourceWorktree: repo,
      expectedTreeHash: expectedTree,
      mode: 'in_place',
      align: true,
      artifactStore: cas,
    });
    expect(aligned.matches).toBe(true);
    expect(aligned.status).toBe('aligned_after_sync');
    expect(aligned.treeHash).toBe(expectedTree);
    expect(fs.readFileSync(path.join(repo, 'src.ts'), 'utf8')).toBe('export const x = 1;\n');
    expect(fs.existsSync(path.join(repo, 'extra-untracked.ts'))).toBe(false);

    // Already aligned now reports aligned
    const again = await verifyOrAlignWorkspace({ sourceWorktree: repo, expectedTreeHash: expectedTree, mode: 'in_place', throwOnMismatch: true });
    expect(again.matches).toBe(true);
  });

  it('clone_worktree: syncs exact tree across worktrees, preserves ignored build caches, recomputes and asserts equality', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-coh-clone-'));
    dirs.push(dir);
    const repoA = path.join(dir, 'repoA');
    initGitRepo(repoA);
    fs.writeFileSync(path.join(repoA, '.gitignore'), 'node_modules/\n.build/\n');
    fs.writeFileSync(path.join(repoA, 'feature.swift'), 'struct Feature {}\n');
    commitAll(repoA, 'init');

    // Uncommitted work on source (must be captured by treeHash even without commit!)
    fs.writeFileSync(path.join(repoA, 'feature.swift'), 'struct Feature { let v = 42 }\n');
    fs.writeFileSync(path.join(repoA, 'notes.txt'), 'uncommitted handoff notes\n');
    const expectedTree = await computeWorktreeTreeHashForContext(repoA);

    // Target worktree via real git worktree with stale content and an ignored build cache
    const repoB = path.join(dir, 'repoB');
    sh('git', ['worktree', 'add', '-b', 'target-branch', repoB, 'HEAD'], repoA);
    fs.writeFileSync(path.join(repoB, 'feature.swift'), 'struct Feature { let v = 0 } // stale\n');
    fs.writeFileSync(path.join(repoB, 'stale-only-in-target.swift'), 'struct Stale {}\n');
    fs.mkdirSync(path.join(repoB, '.build', 'ModuleCache'), { recursive: true });
    fs.writeFileSync(path.join(repoB, '.build', 'ModuleCache', 'cache.o'), 'cached-object');

    const res = await verifyOrAlignWorkspace({
      sourceWorktree: repoA,
      targetWorktree: repoB,
      expectedTreeHash: expectedTree,
      mode: 'clone_worktree',
      artifactStore: await makeCas(),
    });
    expect(res.matches).toBe(true);
    expect(res.treeHash).toBe(expectedTree);
    expect(fs.readFileSync(path.join(repoB, 'feature.swift'), 'utf8')).toBe('struct Feature { let v = 42 }\n');
    expect(fs.readFileSync(path.join(repoB, 'notes.txt'), 'utf8')).toBe('uncommitted handoff notes\n');
    expect(fs.existsSync(path.join(repoB, 'stale-only-in-target.swift'))).toBe(false);
    // Ignored build cache preserved untouched
    expect(fs.readFileSync(path.join(repoB, '.build', 'ModuleCache', 'cache.o'), 'utf8')).toBe('cached-object');
    expect(res.diffSummaryArtifactId).toMatch(/^[0-9a-f]{64}$/);
  });

  it('bundle_sync: transfers uncommitted tree across unrelated git repositories via git bundle and verifies hash', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-coh-bundle-'));
    dirs.push(dir);
    const srcRepo = path.join(dir, 'srcRepo');
    const dstRepo = path.join(dir, 'dstRepo');
    initGitRepo(srcRepo);
    initGitRepo(dstRepo);

    fs.writeFileSync(path.join(srcRepo, 'main.kt'), 'fun main() { println("v1") }\n');
    commitAll(srcRepo, 'src init');
    fs.writeFileSync(path.join(srcRepo, 'main.kt'), 'fun main() { println("v2-uncommitted") }\n');
    fs.writeFileSync(path.join(srcRepo, 'NewFile.kt'), 'class NewFile\n');
    const expectedTree = await computeWorktreeTreeHashForContext(srcRepo);

    // Target is an entirely separate git repo (different commit history, objects not shared!)
    fs.writeFileSync(path.join(dstRepo, 'other.kt'), 'fun other() {}\n');
    commitAll(dstRepo, 'dst init');
    fs.writeFileSync(path.join(dstRepo, 'other.kt'), 'fun other() { /* local uncommitted */ }\n');
    const beforeDstHash = await computeWorktreeTreeHashForContext(dstRepo);
    expect(beforeDstHash).not.toBe(expectedTree);

    const cas = await makeCas();
    const res = await verifyOrAlignWorkspace({
      sourceWorktree: srcRepo,
      targetWorktree: dstRepo,
      expectedTreeHash: expectedTree,
      mode: 'bundle_sync',
      artifactStore: cas,
    });
    expect(res.matches).toBe(true);
    expect(res.treeHash).toBe(expectedTree);
    expect(fs.readFileSync(path.join(dstRepo, 'main.kt'), 'utf8')).toContain('v2-uncommitted');
    expect(fs.existsSync(path.join(dstRepo, 'NewFile.kt'))).toBe(true);
    // Extra non-ignored file in dst that is not part of source tree gets removed so treeHash matches exactly
    expect(fs.existsSync(path.join(dstRepo, 'other.kt'))).toBe(false);
    // Source repo refs must not retain temporary bundle refs
    const refs = sh('git', ['for-each-ref', 'refs/workbench/tmp-bundle-'], srcRepo).trim();
    expect(refs).toBe('');
  });

  it('supports injected WorkspaceManager port (createWorktree/syncWorktree) and fails loudly on WORKSPACE_STATE_MISMATCH', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-coh-port-'));
    dirs.push(dir);
    const repoA = path.join(dir, 'repoA');
    initGitRepo(repoA);
    fs.writeFileSync(path.join(repoA, 'a.txt'), 'a\n');
    commitAll(repoA, 'init');
    const expectedTree = await computeWorktreeTreeHashForContext(repoA);

    let createCalled = 0;
    let syncCalled = 0;
    const createdPath = path.join(dir, 'port-target');
    await expect(verifyOrAlignWorkspace({
      sourceWorktree: repoA,
      expectedTreeHash: expectedTree,
      mode: 'clone_worktree',
      workspacePort: {
        async createWorktree() {
          createCalled += 1;
          initGitRepo(createdPath);
          // Deliberately do NOT write correct content -> post-sync assertion catches mismatch
          return { path: createdPath };
        },
        async syncWorktree() {
          syncCalled += 1;
          // no-op -> treeHash assertion should fail
        },
      },
    })).rejects.toBeInstanceOf(WorkspaceCoherenceError);
    expect(createCalled).toBe(1);
    expect(syncCalled).toBe(1);

    // Port without syncWorktree uses built-in materializer and succeeds
    const res = await verifyOrAlignWorkspace({
      sourceWorktree: repoA,
      expectedTreeHash: expectedTree,
      mode: 'clone_worktree',
      targetWorktree: path.join(dir, 'port-target-2'),
      workspacePort: {
        async createWorktree() { return { path: createdPath }; },
      },
    });
    expect(res.matches).toBe(true);
    expect(res.treeHash).toBe(expectedTree);
  });
});
