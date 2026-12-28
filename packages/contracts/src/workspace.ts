import { z } from 'zod';

export const WorkspaceTopologySchema = z.enum(['single-git', 'multi-git', 'submodules', 'repo-manifest', 'plain']);
export type WorkspaceTopology = z.infer<typeof WorkspaceTopologySchema>;

export const WorkspaceIsolationPolicySchema = z.enum([
  'auto',
  'worktree',
  'multi-worktree',
  'ftc-worktree',
  'directory-pool',
  'reflink-snapshot',
  'in-place-locked',
]);
export type WorkspaceIsolationPolicy = z.infer<typeof WorkspaceIsolationPolicySchema>;

export function isCanonicalRelPath(value: string): boolean {
  if (!value || value.length > 1024 || value.includes('\0') || value.includes('\\')) return false;
  if (value.startsWith('/') || /^[A-Za-z]:/.test(value)) return false;
  const parts = value.split('/');
  return parts.every((p) => p.length > 0 && p !== '.' && p !== '..');
}

export const CanonicalRelPathSchema = z.string().refine(isCanonicalRelPath, {
  message: 'relPath must be a canonical relative path (no leading /, drive letter, backslash, empty, . or .. segments)',
});

export const RepoEntrySchema = z
  .object({
    id: z.string().min(1),
    relPath: CanonicalRelPathSchema,
    originalRoot: z.string().min(1),
    defaultBranch: z.string().min(1).default('main'),
    gitlabProjectPath: z.string().min(1).optional(),
  })
  .strict();

export type RepoEntry = z.infer<typeof RepoEntrySchema>;

export const ProjectWorkspaceSpecSchema = z
  .object({
    projectKey: z.string().min(1),
    workspaceRoot: z.string().min(1),
    topology: WorkspaceTopologySchema,
    isolationPolicy: WorkspaceIsolationPolicySchema.default('auto'),
    repos: z.array(RepoEntrySchema).min(1),
    includeBaselineChanges: z.boolean().default(true),
  })
  .strict()
  .superRefine((spec, ctx) => {
    const ids = new Set<string>();
    const rels = new Set<string>();
    for (const r of spec.repos) {
      if (ids.has(r.id)) ctx.addIssue({ code: 'custom', path: ['repos'], message: `duplicate repo id '${r.id}'` });
      ids.add(r.id);
      if (rels.has(r.relPath)) ctx.addIssue({ code: 'custom', path: ['repos'], message: `duplicate repo relPath '${r.relPath}'` });
      rels.add(r.relPath);
    }
  });

export type ProjectWorkspaceSpec = z.infer<typeof ProjectWorkspaceSpecSchema>;

export const RepoIsolationModeSchema = z.enum(['worktree', 'reflink', 'in-place', 'pool']);
export type RepoIsolationMode = z.infer<typeof RepoIsolationModeSchema>;

export const BoundRepoSchema = z
  .object({
    repoId: z.string().min(1),
    relPath: CanonicalRelPathSchema,
    originalRoot: z.string().min(1),
    isolatedDir: z.string().min(1),
    mode: RepoIsolationModeSchema,
    baseSha: z.string().min(4),
    branchName: z.string().min(1).optional(),
    baselineTreeHash: z.string().min(4),
    currentTreeHash: z.string().min(4).optional(),
    hasChanges: z.boolean(),
  })
  .strict();

export type BoundRepo = z.infer<typeof BoundRepoSchema>;

export const WorkspaceSnapshotSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('single'), treeHash: z.string().min(4), perRepo: z.record(z.string(), z.string()) }).strict(),
  z.object({ kind: z.literal('multi'), compositeHash: z.string().min(4), perRepo: z.record(z.string(), z.string()) }).strict(),
]);

export type WorkspaceSnapshot = z.infer<typeof WorkspaceSnapshotSchema>;

export const EvidenceScopeSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('composite') }).strict(),
  z.object({ kind: z.literal('repos'), repoIds: z.array(z.string().min(1)).min(1) }).strict(),
]);

export type EvidenceScope = z.infer<typeof EvidenceScopeSchema>;

export function formatCompositeInput(perRepo: Record<string, string> | Iterable<readonly [string, string]>): string {
  const entries: Array<[string, string]> = Array.isArray(perRepo)
    ? perRepo.map(([k, v]) => [String(k), String(v)])
    : Symbol.iterator in Object(perRepo)
      ? Array.from(perRepo as Iterable<readonly [string, string]>, ([k, v]) => [String(k), String(v)])
      : Object.entries(perRepo);
  entries.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
  return entries.map(([repoId, treeOid]) => `${repoId}\0${treeOid}\n`).join('');
}

export const ChangeSetItemStateSchema = z.enum(['pending', 'draft', 'opened', 'ready_to_merge', 'merged', 'closed']);
export type ChangeSetItemState = z.infer<typeof ChangeSetItemStateSchema>;

export const ChangeSetItemSchema = z
  .object({
    repoId: z.string().min(1),
    projectPath: z.string().min(1),
    sourceBranch: z.string().min(1),
    targetBranch: z.string().min(1),
    baseSha: z.string().min(4),
    headSha: z.string().min(4).optional(),
    hasChanges: z.boolean(),
    mrIid: z.union([z.number().int().positive(), z.string().min(1)]).optional(),
    mrUrl: z.string().min(1).optional(),
    state: ChangeSetItemStateSchema,
    ciStatus: z.string().min(1).optional(),
    pipelineId: z.union([z.number().int(), z.string().min(1)]).optional(),
  })
  .strict()
  .superRefine((item, ctx) => {
    if ((item.state === 'opened' || item.state === 'ready_to_merge' || item.state === 'merged') && item.mrIid === undefined) {
      ctx.addIssue({ code: 'custom', path: ['mrIid'], message: `state '${item.state}' requires mrIid` });
    }
  });

export type ChangeSetItem = z.infer<typeof ChangeSetItemSchema>;

export const ChangeSetStatusSchema = z.enum(['pending', 'running', 'waiting_ci', 'needs_repair', 'ready_to_merge', 'blocked_human', 'failed', 'cancelled']);
export type ChangeSetStatus = z.infer<typeof ChangeSetStatusSchema>;

export const ChangeSetSchema = z
  .object({
    id: z.string().min(1),
    taskId: z.string().min(1),
    branchSlug: z.string().min(1),
    title: z.string().min(1),
    status: ChangeSetStatusSchema,
    loops: z.number().int().nonnegative(),
    items: z.array(ChangeSetItemSchema).min(1),
  })
  .strict();

export type ChangeSet = z.infer<typeof ChangeSetSchema>;
