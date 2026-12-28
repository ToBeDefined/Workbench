import { z } from 'zod';
import { makeDomainError, type DomainError } from './errors.js';
import { ERROR_CODES } from './errors.js';

export const PoolOwnershipSchema = z.enum(['dedicated', 'borrowed']);
export type PoolOwnership = z.infer<typeof PoolOwnershipSchema>;

export const PoolSlotStateSchema = z.enum([
  'admission_pending',
  'available',
  'reserved',
  'active',
  'releasing',
  'quarantined',
  'disabled',
]);
export type PoolSlotState = z.infer<typeof PoolSlotStateSchema>;

export const PoolCleanupPolicySchema = z.enum(['bundle-and-restore', 'keep-branch', 'retain']);
export type PoolCleanupPolicy = z.infer<typeof PoolCleanupPolicySchema>;

function isAbsoluteNoNul(p: string): boolean {
  if (!p || p.includes('\0')) return false;
  return p.startsWith('/') || /^[A-Za-z]:[\\/]/.test(p);
}

export const AbsolutePathSchema = z.string().refine(isAbsoluteNoNul, { message: 'expected absolute path without NUL' });

export const PoolSelectorSchema = z
  .object({
    poolIds: z.array(z.string().min(1)).optional(),
    tags: z.array(z.string().min(1)).optional(),
    modules: z.array(z.string().min(1)).optional(),
    ownership: z.enum(['dedicated', 'borrowed', 'any']).default('dedicated'),
    maxWaitMs: z.number().int().nonnegative().default(0),
  })
  .strict();

export type PoolSelector = z.infer<typeof PoolSelectorSchema>;

export const PoolSlotBaselineSchema = z
  .object({
    repos: z.array(
      z
        .object({
          repoId: z.string().min(1),
          relPath: z.string().min(1),
          headSha: z.string().min(4),
          branchName: z.string().min(1).nullable().optional(),
          treeHash: z.string().min(4),
        })
        .strict()
    ),
    moduleScopeNote: z.string().optional(),
    capturedAt: z.number().int().nonnegative(),
  })
  .strict();

export type PoolSlotBaseline = z.infer<typeof PoolSlotBaselineSchema>;

export const PoolSlotSchema = z
  .object({
    id: z.string().min(1),
    poolId: z.string().min(1),
    runnerId: z.string().min(1),
    canonicalPath: AbsolutePathSchema,
    displayName: z.string().min(1),
    ownership: PoolOwnershipSchema,
    state: PoolSlotStateSchema,
    enabled: z.boolean(),
    drainAfterRelease: z.boolean(),
    fencingGeneration: z.number().int().nonnegative(),
    currentLeaseId: z.string().min(1).optional(),
    tags: z.array(z.string()),
    modules: z.array(z.string()),
    baseline: PoolSlotBaselineSchema,
  })
  .strict()
  .superRefine((slot, ctx) => {
    if (slot.state === 'available' && !slot.enabled) {
      ctx.addIssue({ code: 'custom', path: ['enabled'], message: "state 'available' requires enabled=true" });
    }
    if (['admission_pending', 'quarantined', 'disabled'].includes(slot.state) && slot.enabled && !slot.drainAfterRelease) {
      ctx.addIssue({
        code: 'custom',
        path: ['enabled'],
        message: `state '${slot.state}' requires enabled=false (or drainAfterRelease protection)`,
      });
    }
  });

export type PoolSlot = z.infer<typeof PoolSlotSchema>;

const ShellBasename = new Set(['sh', 'bash', 'zsh', 'dash', 'ksh', 'fish', 'cmd', 'cmd.exe', 'powershell', 'powershell.exe', 'pwsh']);
const ShellFlag = new Set(['-c', '/c', '-Command', '-EncodedCommand']);

export function isShellCommandWrap(argv: readonly string[]): boolean {
  if (argv.length === 0) return false;
  const first = argv[0].split(/[\\/]/).pop()?.toLowerCase() || '';
  if (!ShellBasename.has(first)) return false;
  return argv.slice(1).some((a) => ShellFlag.has(a) || a.toLowerCase() === '-command');
}

export function isSafeCwdRelPath(rel: string): boolean {
  if (isAbsoluteNoNul(rel)) return false;
  if (rel === '.' || rel === '') return true;
  return rel.split('/').every((seg) => seg.length > 0 && seg !== '..' && seg !== '.');
}

export const BootstrapSpecSchema = z.discriminatedUnion('kind', [
  z
    .object({
      kind: z.literal('ftc'),
      entryBranch: z.string().min(1).optional(),
      scope: z.enum(['registered', 'selector']).default('registered'),
      moduleArgs: z.array(z.string()).optional(),
      localOnly: z.boolean().optional(),
    })
    .strict(),
  z
    .object({
      kind: z.literal('script'),
      argv: z.array(z.string()).min(1),
      cwdRelPath: z.string().default('.'),
      sha256: z.string().regex(/^[0-9a-f]{64}$/).optional(),
      timeoutMs: z.number().int().positive().max(7_200_000).default(900_000),
      envAllowlist: z.array(z.string().min(1)).optional(),
      remoteWrites: z.enum(['local-only', 'task-authorized']).default('local-only'),
    })
    .strict()
    .superRefine((val, ctx) => {
      if (!val.argv[0] || val.argv[0].trim() === '') {
        ctx.addIssue({ code: 'custom', path: ['argv', 0], message: 'argv[0] must be non-empty' });
      }
      if (isShellCommandWrap(val.argv)) {
        ctx.addIssue({ code: 'custom', path: ['argv'], message: 'shell -c command wrapping forbidden; pass script file argv instead' });
      }
      if (!isSafeCwdRelPath(val.cwdRelPath)) {
        ctx.addIssue({ code: 'custom', path: ['cwdRelPath'], message: 'cwdRelPath must be relative without .. segments' });
      }
    }),
]);

export type BootstrapSpec = z.infer<typeof BootstrapSpecSchema>;

export const MutexResourceKindSchema = z.enum([
  'dir-slot',
  'project-root',
  'in-place',
  'path-overlap',
  'git-common-meta',
  'ftc-user-config',
  'ftc-cli-latest',
  'build-permit',
  'custom',
]);
export type MutexResourceKind = z.infer<typeof MutexResourceKindSchema>;

export const ResourceLeaseRequestSchema = z
  .object({
    resourceKey: z.string().min(1),
    kind: MutexResourceKindSchema,
    canonicalPath: AbsolutePathSchema.optional(),
  })
  .strict()
  .superRefine((req, ctx) => {
    if (['dir-slot', 'project-root', 'in-place'].includes(req.kind) && !req.canonicalPath) {
      ctx.addIssue({ code: 'custom', path: ['canonicalPath'], message: `kind '${req.kind}' requires canonicalPath` });
    }
  });

export type ResourceLeaseRequest = z.infer<typeof ResourceLeaseRequestSchema>;

export const ResourceLeaseStateSchema = z.enum(['held', 'releasing', 'released']);
export type ResourceLeaseState = z.infer<typeof ResourceLeaseStateSchema>;

export const ResourceLeaseSchema = z
  .object({
    id: z.string().min(1),
    resourceKey: z.string().min(1),
    kind: MutexResourceKindSchema,
    runnerId: z.string().min(1),
    ownerTaskId: z.string().min(1),
    workspaceSetId: z.string().min(1).optional(),
    poolSlotId: z.string().min(1).optional(),
    canonicalPath: z.string().optional(),
    fencingToken: z.number().int().positive(),
    state: ResourceLeaseStateSchema,
    acquiredAt: z.number().int().nonnegative(),
    heartbeatAt: z.number().int().nonnegative(),
    releasedAt: z.number().int().nonnegative().optional(),
  })
  .strict();

export type ResourceLease = z.infer<typeof ResourceLeaseSchema>;

export const POOL_REASON_CODES = {
  POOL_EXHAUSTED: 'pool_exhausted',
  SLOT_QUARANTINED: 'slot_quarantined',
  SLOT_NOT_ADMITTED: 'slot_not_admitted',
  PATH_OVERLAP: 'path_overlap',
  ADMISSION_REQUIRED: 'admission_required',
  SCRIPT_SHA256_MISMATCH: 'script_sha256_mismatch',
  REMOTE_PUBLISH_UNAUTHORIZED: 'remote_publish_unauthorized',
  FORBIDDEN_FTC_FLAG: 'forbidden_ftc_flag',
  FTC_PERSONAL_CONFIG_WRITE_DENIED: 'ftc_personal_config_write_denied',
  FENCING_TOKEN_MISMATCH: 'fencing_token_mismatch',
  PENDING_AUTO_STASH: 'pending_auto_stash',
  UNARCHIVED_UNTRACKED: 'unarchived_untracked',
  GITDIR_OUTSIDE_SLOT: 'gitdir_outside_slot',
  FOREIGN_WORKSPACE_ROOT_ANCESTOR: 'foreign_workspace_root_ancestor',
  BOOTSTRAP_SCRIPT_FAILED: 'bootstrap_script_failed',
  CLEANUP_HEALTH_CHECK_FAILED: 'cleanup_health_check_failed',
} as const;

export type PoolReasonCode = (typeof POOL_REASON_CODES)[keyof typeof POOL_REASON_CODES];

export const POOL_REASON_CODE_DOMAIN_CODE: Readonly<Record<PoolReasonCode, (typeof ERROR_CODES)[keyof typeof ERROR_CODES]>> = Object.freeze({
  [POOL_REASON_CODES.POOL_EXHAUSTED]: ERROR_CODES.WORKTREE_BUSY,
  [POOL_REASON_CODES.SLOT_QUARANTINED]: ERROR_CODES.WORKTREE_BUSY,
  [POOL_REASON_CODES.SLOT_NOT_ADMITTED]: ERROR_CODES.INVALID_INPUT,
  [POOL_REASON_CODES.PATH_OVERLAP]: ERROR_CODES.WORKTREE_BUSY,
  [POOL_REASON_CODES.ADMISSION_REQUIRED]: ERROR_CODES.POLICY_DENIED,
  [POOL_REASON_CODES.SCRIPT_SHA256_MISMATCH]: ERROR_CODES.POLICY_DENIED,
  [POOL_REASON_CODES.REMOTE_PUBLISH_UNAUTHORIZED]: ERROR_CODES.POLICY_DENIED,
  [POOL_REASON_CODES.FORBIDDEN_FTC_FLAG]: ERROR_CODES.POLICY_DENIED,
  [POOL_REASON_CODES.FTC_PERSONAL_CONFIG_WRITE_DENIED]: ERROR_CODES.POLICY_DENIED,
  [POOL_REASON_CODES.FENCING_TOKEN_MISMATCH]: ERROR_CODES.STALE_GENERATION,
  [POOL_REASON_CODES.PENDING_AUTO_STASH]: ERROR_CODES.INFRA_ERROR,
  [POOL_REASON_CODES.UNARCHIVED_UNTRACKED]: ERROR_CODES.INFRA_ERROR,
  [POOL_REASON_CODES.GITDIR_OUTSIDE_SLOT]: ERROR_CODES.INFRA_ERROR,
  [POOL_REASON_CODES.FOREIGN_WORKSPACE_ROOT_ANCESTOR]: ERROR_CODES.INFRA_ERROR,
  [POOL_REASON_CODES.BOOTSTRAP_SCRIPT_FAILED]: ERROR_CODES.INFRA_ERROR,
  [POOL_REASON_CODES.CLEANUP_HEALTH_CHECK_FAILED]: ERROR_CODES.INFRA_ERROR,
});

export function poolDomainError(reasonCode: PoolReasonCode, message: string, details?: Record<string, unknown>): DomainError {
  return makeDomainError(POOL_REASON_CODE_DOMAIN_CODE[reasonCode], message, { reasonCode, ...(details !== undefined ? { details } : {}) });
}
