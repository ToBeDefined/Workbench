import type { ProjectWorkspaceSpec, RepoIsolationMode, WorkspaceIsolationPolicy } from '@wb/contracts/workspace';
import type { PoolSelector } from '@wb/contracts/pool';

export type WorkspaceAdapterStrategy =
  | 'worktree'
  | 'multi-worktree'
  | 'reflink'
  | 'reflink-snapshot'
  | 'directory-pool'
  | 'ftc-worktree'
  | 'in-place-locked';

export interface RepoCapabilityHint {
  worktreeAvailable?: boolean | undefined;
  canWorktree?: boolean | undefined;
  worktreeAllowed?: boolean | undefined;
  worktree?: boolean | undefined;
  reflinkAvailable?: boolean | undefined;
  gitDirIsPointerFile?: boolean | undefined;
}

export type RepoOverrideInput =
  | RepoIsolationMode
  | {
      mode?: RepoIsolationMode | undefined;
      allowWorktree?: boolean | undefined;
      forbidWorktree?: boolean | undefined;
      worktreeAllowed?: boolean | undefined;
      worktree?: boolean | undefined;
      reason?: string | undefined;
    };

export interface ResolveWorkspaceAdapterInput {
  spec: ProjectWorkspaceSpec & { pool?: PoolSelector | undefined; perRepoOverride?: Record<string, RepoOverrideInput> | undefined };
  perRepoOverride?: Record<string, RepoOverrideInput> | undefined;
  repoCapabilities?: Record<string, RepoCapabilityHint> | undefined;
  pool?: PoolSelector | undefined;
  hasDotRepoDir?: boolean | undefined;
}

export type WorkspaceAdapterPlan =
  | {
      strategy: 'worktree';
      reasonCode: string;
      fallbackStrategy: 'reflink-snapshot';
      perRepo?: Record<string, RepoIsolationMode>;
    }
  | {
      strategy: 'multi-worktree';
      reasonCode: string;
      perRepo: Record<string, RepoIsolationMode>;
      reasons: Record<string, string>;
      mixed: boolean;
    }
  | {
      strategy: 'reflink-snapshot';
      reasonCode: string;
      perRepo: Record<string, RepoIsolationMode>;
      reasons: Record<string, string>;
    }
  | {
      strategy: 'directory-pool';
      poolSelector: PoolSelector | Record<string, never>;
      reasonCode: string;
    }
  | { strategy: 'ftc-worktree'; reasonCode: string }
  | { strategy: 'in-place-locked'; reasonCode: string };

function worktreeForbiddenByHint(hint: RepoCapabilityHint | undefined): boolean {
  if (!hint) return false;
  return hint.worktreeAvailable === false
    || hint.canWorktree === false
    || hint.worktreeAllowed === false
    || hint.worktree === false
    || hint.gitDirIsPointerFile === true;
}

function resolvePerRepoMode(
  repoId: string,
  overrides: Record<string, RepoOverrideInput> | undefined,
  caps: Record<string, RepoCapabilityHint> | undefined,
): { mode: RepoIsolationMode; reason: string } {
  const ov = overrides?.[repoId];
  const hint = caps?.[repoId];

  if (ov !== undefined) {
    if (typeof ov === 'string') {
      if (ov === 'worktree' && worktreeForbiddenByHint(hint)) {
        return { mode: 'reflink', reason: 'override_worktree_but_capability_forbids_fallback_reflink' };
      }
      return { mode: ov, reason: `per_repo_override_${ov}` };
    }
    if (ov.allowWorktree === false || ov.forbidWorktree === true || ov.worktreeAllowed === false || ov.worktree === false) {
      return { mode: ov.mode && ov.mode !== 'worktree' ? ov.mode : 'reflink', reason: 'override_forbids_worktree_fallback_reflink' };
    }
    if (ov.mode) {
      if (ov.mode === 'worktree' && worktreeForbiddenByHint(hint)) {
        return { mode: 'reflink', reason: 'override_worktree_but_capability_forbids_fallback_reflink' };
      }
      return { mode: ov.mode, reason: `per_repo_override_${ov.mode}` };
    }
  }

  if (worktreeForbiddenByHint(hint)) {
    return { mode: 'reflink', reason: 'worktree_unavailable_fallback_reflink' };
  }
  return { mode: 'worktree', reason: 'default_worktree' };
}

export function resolveWorkspaceAdapter(input: ResolveWorkspaceAdapterInput): WorkspaceAdapterPlan {
  const { spec } = input;
  const policy: WorkspaceIsolationPolicy = spec.isolationPolicy ?? 'auto';
  const overrides = input.perRepoOverride ?? spec.perRepoOverride;
  const caps = input.repoCapabilities;

  // Explicit non-auto isolation policies win directly.
  if (policy === 'directory-pool') {
    return {
      strategy: 'directory-pool',
      poolSelector: spec.pool ?? input.pool ?? {},
      reasonCode: 'explicit_directory_pool_policy',
    };
  }
  if (policy === 'ftc-worktree') {
    return { strategy: 'ftc-worktree', reasonCode: 'explicit_ftc_worktree_policy' };
  }
  if (policy === 'in-place-locked') {
    return { strategy: 'in-place-locked', reasonCode: 'explicit_in_place_locked_policy' };
  }
  if (policy === 'reflink-snapshot') {
    const perRepo: Record<string, RepoIsolationMode> = {};
    const reasons: Record<string, string> = {};
    for (const r of spec.repos) {
      perRepo[r.id] = 'reflink';
      reasons[r.id] = 'explicit_reflink_snapshot_policy';
    }
    return { strategy: 'reflink-snapshot', perRepo, reasons, reasonCode: 'explicit_reflink_snapshot_policy' };
  }
  if (policy === 'worktree') {
    return { strategy: 'worktree', fallbackStrategy: 'reflink-snapshot', reasonCode: 'explicit_worktree_policy' };
  }

  // topology-specific routing for policy === 'auto' or 'multi-worktree'.
  if (policy === 'multi-worktree' || spec.topology === 'multi-git') {
    const perRepo: Record<string, RepoIsolationMode> = {};
    const reasons: Record<string, string> = {};
    for (const r of spec.repos) {
      const res = resolvePerRepoMode(r.id, overrides, caps);
      perRepo[r.id] = res.mode;
      reasons[r.id] = res.reason;
    }
    const modes = Object.values(perRepo);
    const mixed = modes.some((m) => m !== 'worktree') && modes.some((m) => m === 'worktree');
    if (policy === 'multi-worktree' && modes.every((m) => m === 'worktree')) {
      return { strategy: 'multi-worktree', perRepo, reasons, mixed, reasonCode: 'explicit_multi_worktree_policy' };
    }
    return {
      strategy: 'multi-worktree',
      perRepo,
      reasons,
      mixed,
      reasonCode: mixed ? 'multi_git_mixed_per_repo_isolation' : 'multi_git_default_multi_worktree',
    };
  }

  if (spec.topology === 'single-git') {
    const onlyRepo = spec.repos[0];
    if (onlyRepo) {
      const res = resolvePerRepoMode(onlyRepo.id, overrides, caps);
      if (res.mode === 'reflink') {
        return {
          strategy: 'reflink-snapshot',
          perRepo: { [onlyRepo.id]: 'reflink' },
          reasons: { [onlyRepo.id]: res.reason },
          reasonCode: res.reason,
        };
      }
      if (res.mode === 'in-place') {
        return { strategy: 'in-place-locked', reasonCode: 'per_repo_override_in_place' };
      }
    }
    return { strategy: 'worktree', fallbackStrategy: 'reflink-snapshot', reasonCode: 'single_git_default_worktree' };
  }

  if (spec.topology === 'repo-manifest') {
    const bound = input.hasDotRepoDir ?? true;
    if (bound) {
      const perRepo: Record<string, RepoIsolationMode> = {};
      const reasons: Record<string, string> = {};
      for (const r of spec.repos) {
        perRepo[r.id] = 'reflink';
        reasons[r.id] = 'repo_manifest_dot_repo_strong_binding_reflink';
      }
      return { strategy: 'reflink-snapshot', perRepo, reasons, reasonCode: 'repo_manifest_dot_repo_suggests_reflink' };
    }
    return { strategy: 'worktree', fallbackStrategy: 'reflink-snapshot', reasonCode: 'repo_manifest_worktree_fallback' };
  }

  if (spec.topology === 'plain') {
    const perRepo: Record<string, RepoIsolationMode> = {};
    const reasons: Record<string, string> = {};
    for (const r of spec.repos) {
      perRepo[r.id] = 'reflink';
      reasons[r.id] = 'plain_topology_snapshot_copy';
    }
    return { strategy: 'reflink-snapshot', perRepo, reasons, reasonCode: 'plain_topology_snapshot_copy' };
  }

  // submodules and other multi-repo shapes: per-repo multi-worktree with reflink fallback hints.
  const perRepo: Record<string, RepoIsolationMode> = {};
  const reasons: Record<string, string> = {};
  for (const r of spec.repos) {
    const res = resolvePerRepoMode(r.id, overrides, caps);
    perRepo[r.id] = res.mode === 'in-place' ? 'reflink' : res.mode;
    reasons[r.id] = res.reason;
  }
  return { strategy: 'multi-worktree', perRepo, reasons, mixed: Object.values(perRepo).some((m) => m !== 'worktree'), reasonCode: 'topology_multi_repo_default' };
}
