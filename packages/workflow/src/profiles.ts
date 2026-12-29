export type LogicalModelRole = 'plan' | 'slow' | 'task' | 'smol';
export type WorkflowRoleName = 'writer' | 'scout' | 'reviewer' | 'diagnostician' | 'advisor' | 'integrator';

export interface ToolFilter {
  allow: string[];
  deny: string[];
}

export interface ProfileBudget {
  maxCostUsd: number;
  maxTokens: number;
  maxTurns: number;
}

export interface RoleProfile {
  role: WorkflowRoleName;
  modelRole: LogicalModelRole;
  description: string;
  toolFilter: ToolFilter;
  defaultBudget: ProfileBudget;
  outputSchema: Record<string, unknown>;
}

const REVIEW_OUTPUT_SCHEMA: Record<string, unknown> = {
  type: 'object',
  required: ['verdict', 'findings'],
  properties: {
    verdict: { type: 'string', enum: ['approve', 'request_changes', 'fail'] },
    findings: {
      type: 'array',
      items: {
        type: 'object',
        required: ['file', 'severity', 'summary'],
        properties: {
          file: { type: 'string' },
          line: { type: 'integer' },
          severity: { type: 'string', enum: ['P0', 'P1', 'P2', 'P3'] },
          category: { type: 'string' },
          criterion: { type: 'string' },
          summary: { type: 'string' },
          findingId: { type: 'string' },
        },
      },
    },
  },
};

const COMMON_WRITE_TOOLS = ['read', 'grep', 'glob', 'ls', 'edit', 'write', 'bash', 'lsp'];
const COMMON_READ_TOOLS = ['read', 'grep', 'glob', 'ls', 'lsp'];

export const DEFAULT_ROLE_PROFILES: Record<WorkflowRoleName, RoleProfile> = {
  writer: {
    role: 'writer',
    modelRole: 'task',
    description: 'Implements scoped code changes against frozen contracts and declared outcomes.',
    toolFilter: { allow: [...COMMON_WRITE_TOOLS], deny: ['git_push', 'git_reset_hard', 'deploy_prod'] },
    defaultBudget: { maxCostUsd: 3, maxTokens: 200_000, maxTurns: 40 },
    outputSchema: {
      type: 'object',
      required: ['summary', 'filesChanged'],
      properties: {
        summary: { type: 'string' },
        filesChanged: { type: 'array', items: { type: 'string' } },
        notes: { type: 'string' },
      },
    },
  },
  scout: {
    role: 'scout',
    modelRole: 'smol',
    description: 'Read-only codebase reconnaissance and evidence collection without modifying files.',
    toolFilter: { allow: [...COMMON_READ_TOOLS], deny: ['edit', 'write', 'bash', 'git_commit'] },
    defaultBudget: { maxCostUsd: 0.5, maxTokens: 60_000, maxTurns: 15 },
    outputSchema: {
      type: 'object',
      required: ['findings', 'evidencePaths'],
      properties: {
        findings: { type: 'array', items: { type: 'string' } },
        evidencePaths: { type: 'array', items: { type: 'string' } },
      },
    },
  },
  reviewer: {
    role: 'reviewer',
    modelRole: 'slow',
    description: 'Independent evidence-backed review; read-only tools prevent reviewer self-patching.',
    toolFilter: { allow: [...COMMON_READ_TOOLS, 'git_diff', 'git_log'], deny: ['edit', 'write', 'git_commit'] },
    defaultBudget: { maxCostUsd: 2, maxTokens: 120_000, maxTurns: 20 },
    outputSchema: REVIEW_OUTPUT_SCHEMA,
  },
  diagnostician: {
    role: 'diagnostician',
    modelRole: 'slow',
    description: 'Classifies failures from logs/crashes/traces into product_fail vs infrastructure_error with minimal repro.',
    toolFilter: { allow: [...COMMON_READ_TOOLS, 'bash_readonly', 'log_query', 'crash_symbolicate'], deny: ['edit', 'write', 'git_commit'] },
    defaultBudget: { maxCostUsd: 2, maxTokens: 140_000, maxTurns: 25 },
    outputSchema: {
      type: 'object',
      required: ['category', 'reasonCode', 'summary'],
      properties: {
        category: { type: 'string', enum: ['product_fail', 'infrastructure_error', 'inconclusive'] },
        reasonCode: { type: 'string' },
        summary: { type: 'string' },
        suggestedFixScope: { type: 'array', items: { type: 'string' } },
      },
    },
  },
  advisor: {
    role: 'advisor',
    modelRole: 'plan',
    description: 'Shapes task intake, specification, plan and critical trade-off analysis before implementation.',
    toolFilter: { allow: [...COMMON_READ_TOOLS, 'context_query'], deny: ['edit', 'write', 'git_commit'] },
    defaultBudget: { maxCostUsd: 2.5, maxTokens: 150_000, maxTurns: 20 },
    outputSchema: {
      type: 'object',
      required: ['summary', 'plan'],
      properties: {
        summary: { type: 'string' },
        plan: { type: 'array', items: { type: 'string' } },
        risks: { type: 'array', items: { type: 'string' } },
      },
    },
  },
  integrator: {
    role: 'integrator',
    modelRole: 'task',
    description: 'Integrates verified changesets, resolves bounded conflicts and prepares local delivery artifacts.',
    toolFilter: { allow: [...COMMON_WRITE_TOOLS, 'git_diff', 'git_log', 'git_commit'], deny: ['git_push', 'git_reset_hard'] },
    defaultBudget: { maxCostUsd: 3, maxTokens: 180_000, maxTurns: 35 },
    outputSchema: {
      type: 'object',
      required: ['integrated', 'summary'],
      properties: {
        integrated: { type: 'boolean' },
        summary: { type: 'string' },
        commitSha: { type: 'string' },
      },
    },
  },
};

export const ROLE_NAMES: readonly WorkflowRoleName[] = ['writer', 'scout', 'reviewer', 'diagnostician', 'advisor', 'integrator'];
export const LOGICAL_MODEL_ROLES: readonly LogicalModelRole[] = ['plan', 'slow', 'task', 'smol'];

export function getRoleProfile(role: string): RoleProfile {
  if (Object.prototype.hasOwnProperty.call(DEFAULT_ROLE_PROFILES, role)) {
    return DEFAULT_ROLE_PROFILES[role as WorkflowRoleName];
  }
  throw new Error(`Unknown workflow role profile '${role}' (expected one of ${ROLE_NAMES.join(', ')})`);
}

export interface HarnessToolCapabilities {
  tools?: Iterable<string> | undefined;
  capabilities?: Iterable<string> | undefined;
}

export function filterToolsForProfile(
  profileOrRole: RoleProfile | string,
  harness: Iterable<string> | HarnessToolCapabilities,
): string[] {
  const profile = typeof profileOrRole === 'string' ? getRoleProfile(profileOrRole) : profileOrRole;
  const available = new Set<string>();
  const caps: Iterable<string> | undefined = Symbol.iterator in Object(harness) ? (harness as Iterable<string>) : undefined;
  if (caps) {
    for (const t of caps) available.add(t);
  } else {
    const h = harness as HarnessToolCapabilities;
    if (h.tools) for (const t of h.tools) available.add(t);
    if (h.capabilities) for (const t of h.capabilities) available.add(t);
  }
  const deny = new Set(profile.toolFilter.deny);
  return [...new Set(profile.toolFilter.allow.filter((t) => available.has(t) && !deny.has(t)))].sort();
}

export function resolveHarnessToolWhitelist(profile: RoleProfile, harnessCapabilities: Iterable<string>): string[] {
  return filterToolsForProfile(profile, harnessCapabilities);
}
