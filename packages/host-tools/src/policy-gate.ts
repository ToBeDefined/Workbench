import path from 'node:path';
import type { AutonomyProfile } from '@wb/contracts/task';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import { extractRootStrings, isPathContainedWithin, type RootSetInput } from './paths.js';

export interface HostPolicyEnginePort {
  evaluate(request: PolicyRequest): PolicyDecision;
}

export interface FsPolicyGateInput {
  mode: 'read' | 'write';
  resolvedPath: string;
  rootSet: RootSetInput;
  sessionId: string;
  policy?: HostPolicyEnginePort;
  protectedPaths?: readonly string[];
  baseCwd?: string;
  autonomyProfile?: AutonomyProfile;
  approveAsk?: (decision: PolicyDecision, request: PolicyRequest) => boolean | Promise<boolean>;
}

export interface FsPolicyGateResult {
  allowed: boolean;
  reasonCode: string;
  message: string;
  policyDecision?: PolicyDecision;
}

export const PRIVATE_KEY_BASENAMES = new Set(['id_rsa', 'id_ed25519', 'id_ecdsa', 'id_dsa', 'identity']);

export const AGENT_CONFIG_SUFFIXES = [
  '/.claude/settings.json',
  '/.claude/settings.local.json',
  '/.claude.json',
  '/.omp/settings.json',
  '/.omp/config.yml',
  '/.codex/config.toml',
  '/.gemini/settings.json',
  '/.cursor/mcp.json',
  '/.vscode/mcp.json',
] as const;

function globToRegExp(pattern: string): RegExp {
  let out = '^';
  for (let i = 0; i < pattern.length; i++) {
    const ch = pattern[i]!;
    if (ch === '*') out += '.*';
    else out += ch.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  }
  return new RegExp(`${out}$`);
}

function matchesExtraProtected(resolvedPath: string, rules: readonly string[] | undefined, baseCwd: string): string | undefined {
  if (!rules || rules.length === 0) return undefined;
  const relPosix = path.relative(baseCwd, resolvedPath).split(path.sep).join('/');
  for (const raw of rules) {
    if (!raw || typeof raw !== 'string') continue;
    const rule = raw.replace(/\/+$/, '');
    if (!rule) continue;
    if (rule.includes('*')) {
      const re = globToRegExp(rule.replace(/^\.\//, ''));
      if (re.test(relPosix) || re.test(path.basename(resolvedPath))) return raw;
      continue;
    }
    const abs = path.isAbsolute(rule) ? path.resolve(rule) : path.resolve(baseCwd, rule);
    if (isPathContainedWithin(resolvedPath, abs, { caseInsensitive: true })) return raw;
  }
  return undefined;
}

export function findBuiltinProtectedViolation(resolvedPath: string, mode: 'read' | 'write'): { reasonCode: string; message: string } | undefined {
  const norm = resolvedPath.split(path.sep).join('/');
  const lower = norm.toLowerCase();
  const base = path.basename(norm).toLowerCase();

  if (mode === 'write') {
    if (lower.includes('/.git/hooks/') || lower.endsWith('/.git/hooks')) {
      return { reasonCode: 'protected_git_hooks', message: 'writing to .git/hooks is forbidden (code execution persistence risk)' };
    }
    if (lower.endsWith('/.git/config') || lower.endsWith('/.git/head') || lower.includes('/.git/refs/') || lower.includes('/.git/objects/')) {
      return { reasonCode: 'protected_git_internal', message: 'writing to git internal config/HEAD/refs/objects is forbidden via host fs' };
    }
    if (lower.includes('/.ssh/') || lower.endsWith('/.ssh')) {
      return { reasonCode: 'protected_ssh_directory', message: 'writing inside .ssh is forbidden' };
    }
    if (lower.includes('/.gnupg/')) {
      return { reasonCode: 'protected_gnupg_directory', message: 'writing inside .gnupg is forbidden' };
    }
    if (lower.includes('/.aws/credentials')) {
      return { reasonCode: 'protected_cloud_credentials', message: 'writing to cloud credential files is forbidden' };
    }
    if (base === '.mcp.json' || AGENT_CONFIG_SUFFIXES.some((s) => lower.endsWith(s))) {
      return { reasonCode: base === '.mcp.json' ? 'protected_mcp_config' : 'protected_agent_config', message: `writing agent/MCP configuration '${base}' is forbidden` };
    }
    if (base === '.env' || base.startsWith('.env.')) {
      return { reasonCode: 'protected_env_file', message: `writing dotenv file '${base}' is forbidden` };
    }
    if (PRIVATE_KEY_BASENAMES.has(base) || /\.(pem|key|p12|pfx)$/.test(base)) {
      return { reasonCode: 'protected_private_key', message: `writing private key file '${base}' is forbidden` };
    }
    return undefined;
  }

  // Read-side credential protection (private keys never served to model context via host fs)
  if (PRIVATE_KEY_BASENAMES.has(base) || (lower.includes('/.ssh/') && !base.endsWith('.pub') && base !== 'known_hosts' && base !== 'config')) {
    return { reasonCode: 'protected_credential_read', message: 'reading private SSH/key files is forbidden' };
  }
  return undefined;
}

export async function checkFsPolicy(input: FsPolicyGateInput): Promise<FsPolicyGateResult> {
  const builtin = findBuiltinProtectedViolation(input.resolvedPath, input.mode);
  if (builtin) {
    return { allowed: false, reasonCode: builtin.reasonCode, message: builtin.message };
  }

  const baseCwd = input.baseCwd ?? extractRootStrings(input.rootSet, input.mode)[0] ?? process.cwd();
  const extraHit = matchesExtraProtected(input.resolvedPath, input.protectedPaths, baseCwd);
  if (extraHit) {
    return {
      allowed: false,
      reasonCode: 'protected_path_rule',
      message: `path '${input.resolvedPath}' matches protected path rule '${extraHit}'`,
    };
  }

  if (!input.policy) {
    return { allowed: true, reasonCode: 'builtin_policy_ok', message: 'builtin root and protected path checks passed' };
  }

  const roots = extractRootStrings(input.rootSet, input.mode).map((r) => path.resolve(r));
  const req: PolicyRequest = {
    toolKind: input.mode === 'write' ? 'fs.write' : 'fs.read',
    toolName: input.mode === 'write' ? 'fs/write_text_file' : 'fs/read_text_file',
    paths: [input.resolvedPath],
    ...(input.mode === 'write' ? { writeRoots: roots } : { readRoots: roots }),
    ...(roots[0] !== undefined ? { worktreeRoot: roots[0] } : {}),
    sessionId: input.sessionId,
    autonomyProfile: input.autonomyProfile ?? 'A2',
    ...(input.protectedPaths && input.protectedPaths.length > 0 ? { protectedPaths: [...input.protectedPaths] } : {}),
  };

  let decision: PolicyDecision;
  try {
    decision = input.policy.evaluate(req);
  } catch (err) {
    return {
      allowed: false,
      reasonCode: 'policy_engine_error',
      message: `policy evaluation failed (fail-closed): ${err instanceof Error ? err.message : String(err)}`,
    };
  }

  if (decision.decision === 'allow') {
    return { allowed: true, reasonCode: decision.reasonCode, message: decision.matchedSummary, policyDecision: decision };
  }

  if (decision.decision === 'ask_user' && input.approveAsk) {
    try {
      const approved = await input.approveAsk(decision, req);
      if (approved) return { allowed: true, reasonCode: 'ask_user_approved', message: decision.matchedSummary, policyDecision: decision };
    } catch {
      // approval callback error -> fall through to deny
    }
  }

  return {
    allowed: false,
    reasonCode: decision.decision === 'ask_user' ? `approval_required:${decision.reasonCode}` : decision.reasonCode,
    message: `policy ${decision.decision} (${decision.ruleId}): ${decision.matchedSummary}`,
    policyDecision: decision,
  };
}
