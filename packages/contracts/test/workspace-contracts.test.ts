import { describe, expect, it } from 'vitest';
import {
  WorkspaceTopologySchema,
  WorkspaceIsolationPolicySchema,
  RepoIsolationModeSchema,
  RepoEntrySchema,
  ProjectWorkspaceSpecSchema,
  BoundRepoSchema,
  WorkspaceSnapshotSchema,
  EvidenceScopeSchema,
  ChangeSetItemSchema,
  ChangeSetSchema,
  formatCompositeInput,
} from '../src/workspace.js';

const baseRepo = { id: 'r1', relPath: 'sub/repo1', originalRoot: '/tmp/orig/repo1', defaultBranch: 'main' };

describe('Workspace schemas', () => {
  it('rejects absolute, dot-dot and backslash relPaths and duplicate ids/paths', () => {
    for (const bad of ['../escape', '/abs', 'a/../b', 'a/./b', './a', 'a\\b', '', 'a//b']) {
      expect(RepoEntrySchema.safeParse({ ...baseRepo, relPath: bad }).success, `bad relPath ${bad}`).toBe(false);
    }
    expect(RepoEntrySchema.safeParse(baseRepo).success).toBe(true);

    expect(
      ProjectWorkspaceSpecSchema.safeParse({
        projectKey: 'p',
        workspaceRoot: '/tmp/p',
        topology: 'multi-git',
        repos: [baseRepo, { ...baseRepo, id: 'r1' }],
      }).success
    ).toBe(false);
    expect(
      ProjectWorkspaceSpecSchema.safeParse({
        projectKey: 'p',
        workspaceRoot: '/tmp/p',
        topology: 'multi-git',
        repos: [baseRepo, { ...baseRepo, id: 'r2' }],
      }).success
    ).toBe(false);
  });

  it('keeps all original enum values and adds ftc-worktree / directory-pool / pool', () => {
    for (const v of ['single-git', 'multi-git', 'submodules', 'repo-manifest', 'plain']) expect(WorkspaceTopologySchema.safeParse(v).success).toBe(true);
    for (const v of ['auto', 'worktree', 'multi-worktree', 'reflink-snapshot', 'in-place-locked', 'ftc-worktree', 'directory-pool']) {
      expect(WorkspaceIsolationPolicySchema.safeParse(v).success).toBe(true);
    }
    for (const v of ['worktree', 'reflink', 'in-place', 'pool']) expect(RepoIsolationModeSchema.safeParse(v).success).toBe(true);
  });

  it('formatCompositeInput is order-independent and snapshot schemas work', () => {
    const a = formatCompositeInput({ r2: 'treeB', r1: 'treeA', r3: 'treeC' });
    const b = formatCompositeInput({ r3: 'treeC', r1: 'treeA', r2: 'treeB' });
    expect(a).toBe(b);
    expect(a).toBe('r1\0treeA\nr2\0treeB\nr3\0treeC\n');

    expect(WorkspaceSnapshotSchema.safeParse({ kind: 'single', treeHash: 'abc123', perRepo: { r1: 'abc123' } }).success).toBe(true);
    expect(WorkspaceSnapshotSchema.safeParse({ kind: 'multi', compositeHash: 'def456', perRepo: { r1: 'abc123' } }).success).toBe(true);
    expect(EvidenceScopeSchema.safeParse({ kind: 'composite' }).success).toBe(true);
    expect(EvidenceScopeSchema.safeParse({ kind: 'repos', repoIds: ['r1'] }).success).toBe(true);
  });

  it('ChangeSetItem state=opened requires mrIid; ChangeSet loops must be non-negative integer', () => {
    const item = {
      repoId: 'r1',
      projectPath: 'group/proj',
      sourceBranch: 'wb/fix',
      targetBranch: 'main',
      baseSha: '1234567',
      hasChanges: true,
      state: 'opened',
    };
    expect(ChangeSetItemSchema.safeParse(item).success).toBe(false);
    expect(ChangeSetItemSchema.safeParse({ ...item, mrIid: 42 }).success).toBe(true);

    const good = {
      id: 'cs1',
      taskId: 'task1',
      branchSlug: 'fix',
      title: 'Fix',
      status: 'pending',
      loops: 0,
      items: [{ ...item, state: 'pending' }],
    };
    expect(ChangeSetSchema.safeParse(good).success).toBe(true);
    expect(ChangeSetSchema.safeParse({ ...good, loops: -1 }).success).toBe(false);
    expect(ChangeSetSchema.safeParse({ ...good, loops: 1.5 }).success).toBe(false);

    const br = BoundRepoSchema.parse({
      repoId: 'r1',
      relPath: 'a',
      originalRoot: '/tmp/a',
      isolatedDir: '/tmp/w/a',
      mode: 'pool',
      baseSha: 'abcdef0',
      baselineTreeHash: 'abcdef0',
      hasChanges: false,
    });
    expect(br.mode).toBe('pool');
  });
});
