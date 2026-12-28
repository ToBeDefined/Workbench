import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import type { CommandAnalyzerPort, ShellRiskAssessment } from './shell-guard.js';
import { checkPathInRoots, matchProtectedWriteTarget } from './path-guard.js';

export interface RuleContext {
  analyzer?: CommandAnalyzerPort;
  assessShell: (cmd: string, analyzer?: CommandAnalyzerPort) => ShellRiskAssessment;
}

export type PolicyRuleFn = (req: PolicyRequest, ctx: RuleContext) => PolicyDecision | null;

const READ_ONLY_TOOL_KINDS = new Set([
  'read', 'fs.read', 'grep', 'glob', 'search', 'list', 'lsp', 'web_search', 'webfetch_read',
  'git_read', 'inspect', 'view', 'code_read',
]);

const WRITE_TOOL_KINDS = new Set([
  'write', 'edit', 'apply_patch', 'fs.write', 'fs.edit', 'file_write', 'notebook_edit',
]);

const SHELL_TOOL_KINDS = new Set(['bash', 'shell', 'command', 'exec', 'terminal', 'eval']);

const FORBIDDEN_SHELL_PATTERNS: Array<{ re: RegExp; reasonCode: string; summary: string }> = [
  { re: /\bcurl\b[^\n|]*\|\s*(?:sudo\s+)?(?:ba)?sh\b/i, reasonCode: 'pipe_to_shell', summary: 'curl/wget piped directly into shell interpreter' },
  { re: /\b(?:rm\s+-[a-zA-Z]*r[a-zA-Z]*f[a-zA-Z]*|rm\s+-[a-zA-Z]*f[a-zA-Z]*r[a-zA-Z]*)\s+\/(?:\s|$|\.)/, reasonCode: 'rm_root_destructive', summary: 'recursive force delete targeting filesystem root' },
  { re: /\bmkfs\b|\bdd\s+.*of=\/dev\//, reasonCode: 'disk_format_or_raw_write', summary: 'disk format or raw block device write' },
];

export const READ_ONLY_TOOLS_SET = READ_ONLY_TOOL_KINDS;

export function createDefaultPolicyRules(): PolicyRuleFn[] {
  return [
    // R0: Explicit protectedPaths write ban (never overridden by writeRoots auto-allow)
    (req) => {
      const protectedPaths = req.protectedPaths;
      if (!protectedPaths || protectedPaths.length === 0) return null;
      if (WRITE_TOOL_KINDS.has(req.toolKind)) {
        const candidates: string[] = [];
        if (req.paths) candidates.push(...req.paths);
        if (req.input) {
          if (typeof req.input.path === 'string') candidates.push(req.input.path);
          if (typeof req.input.filePath === 'string') candidates.push(req.input.filePath);
        }
        for (const target of candidates) {
          const hit = matchProtectedWriteTarget(target, req.cwd ?? req.worktreeRoot, protectedPaths);
          if (hit.protected) {
            return {
              decision: 'deny',
              reasonCode: 'protected_path_write_forbidden',
              ruleId: 'protected-path-guard',
              matchedSummary: `write to protected path '${target}' forbidden by protectedPaths rule '${hit.matched}'`,
            };
          }
        }
      }
      if (SHELL_TOOL_KINDS.has(req.toolKind) && req.command) {
        const redirectRe = /(?:>>?|>\|)\s*["']?([^\s"';|&]+)/g;
        let m: RegExpExecArray | null;
        while ((m = redirectRe.exec(req.command)) !== null) {
          const target = m[1]!;
          const hit = matchProtectedWriteTarget(target, req.cwd ?? req.worktreeRoot, protectedPaths);
          if (hit.protected) {
            return {
              decision: 'deny',
              reasonCode: 'protected_path_write_forbidden',
              ruleId: 'protected-path-guard',
              matchedSummary: `shell redirection to protected path '${target}' forbidden`,
            };
          }
        }
      }
      return null;
    },

    // R1: Sub-agent cannot trigger external push or MR writes (architecture §12.2)
    (req) => {
      if (req.agentKind === 'sub') {
        const cmd = (req.command ?? req.argv?.join(' ') ?? '').toLowerCase();
        if (req.toolKind === 'forge_write' || req.toolKind === 'git_push' || /\bgit\s+push\b/.test(cmd) || req.toolKind === 'mr_write') {
          return {
            decision: 'deny',
            reasonCode: 'subagent_external_write_forbidden',
            ruleId: 'subagent-external-write',
            matchedSummary: 'sub-agent attempted external push / MR write',
          };
        }
      }
      return null;
    },

    // R2: Hard catastrophic shell patterns -> deny regardless of autonomy
    (req) => {
      if (!SHELL_TOOL_KINDS.has(req.toolKind)) return null;
      const cmd = req.command ?? req.argv?.join(' ') ?? '';
      for (const p of FORBIDDEN_SHELL_PATTERNS) {
        if (p.re.test(cmd)) {
          return { decision: 'deny', reasonCode: p.reasonCode, ruleId: 'hard-catastrophic-deny', matchedSummary: p.summary };
        }
      }
      return null;
    },

    // R3: A4 high-explosion items never auto-allow even at A4 (architecture §12.1 A4)
    (req) => {
      const cmd = req.command ?? req.argv?.join(' ') ?? '';
      const isMerge = req.toolKind === 'pr_merge' || req.toolKind === 'mr_merge' || /\b(?:gh|glab)\s+(?:pr|mr)\s+merge\b/.test(cmd);
      const isForcePush = /\bgit\s+push\b[^\n]*(?:--force\b|-f\b|--force-with-lease)/.test(cmd);
      const isProtectedPush = /\bgit\s+push\b/.test(cmd) && /\b(?:main|master|release(?:\/|$))\b/.test(cmd) && !/\bwb\//.test(cmd);
      const isProdDeploy = req.toolKind === 'prod_deploy' || req.toolKind === 'testflight_upload' || /\bfastlane\s+(?:release|beta)\b/.test(cmd);
      if (isProtectedPush) {
        return { decision: 'deny', reasonCode: 'protected_branch_push_denied', ruleId: 'protected-branch-push', matchedSummary: 'push to protected main/release branch denied' };
      }
      if (isMerge || isForcePush || isProdDeploy) {
        return {
          decision: 'ask_user',
          reasonCode: isForcePush ? 'force_push_requires_human' : 'a4_explosive_requires_human',
          ruleId: 'a4-always-human',
          matchedSummary: 'A4 high-explosion action (merge / force-push / release) requires explicit human confirmation',
        };
      }
      return null;
    },

    // R4: Path guard for read/write tools with explicit target paths
    (req) => {
      if (!req.paths || req.paths.length === 0) return null;
      if (READ_ONLY_TOOL_KINDS.has(req.toolKind)) {
        const roots = req.readRoots ?? req.writeRoots ?? (req.worktreeRoot ? [req.worktreeRoot] : []);
        for (const p of req.paths) {
          const check = checkPathInRoots(p, roots, { mustExist: false, allowWrite: false });
          if (!check.ok) {
            return {
              decision: 'deny',
              reasonCode: check.reasonCode ?? 'read_path_denied',
              ruleId: 'path-guard-read',
              matchedSummary: `read path rejected: ${check.reason ?? check.reasonCode}`,
            };
          }
        }
        return null;
      }
      if (WRITE_TOOL_KINDS.has(req.toolKind)) {
        const roots = req.writeRoots ?? (req.worktreeRoot ? [req.worktreeRoot] : []);
        for (const p of req.paths) {
          const check = checkPathInRoots(p, roots, { mustExist: false, allowWrite: true });
          if (!check.ok) {
            return {
              decision: 'deny',
              reasonCode: check.reasonCode ?? 'write_path_denied',
              ruleId: 'path-guard-write',
              matchedSummary: `write path rejected: ${check.reason ?? check.reasonCode}`,
            };
          }
        }
      }
      return null;
    },

    // R5: Read-only tool kinds allowed for all levels once paths clean
    (req) => {
      if (READ_ONLY_TOOL_KINDS.has(req.toolKind)) {
        return { decision: 'allow', reasonCode: 'read_only_tool', ruleId: 'read-only-allow', matchedSummary: `read-only tool ${req.toolKind}` };
      }
      return null;
    },

    // R6: Write tool with no paths -> cannot verify root containment
    (req) => {
      if (WRITE_TOOL_KINDS.has(req.toolKind) && (!req.paths || req.paths.length === 0)) {
        if (req.autonomyProfile === 'A0') {
          return { decision: 'deny', reasonCode: 'a0_read_only', ruleId: 'a0-deny', matchedSummary: 'A0 autonomy profile forbids file writes' };
        }
        return { decision: 'ask_user', reasonCode: 'missing_write_paths', ruleId: 'write-path-required', matchedSummary: 'write tool call without explicit target paths cannot be auto-approved' };
      }
      return null;
    },

    // R7: Write inside verified roots -> A1+ allow (A0 deny), else ask
    (req) => {
      if (WRITE_TOOL_KINDS.has(req.toolKind)) {
        if (req.autonomyProfile === 'A0') {
          return { decision: 'deny', reasonCode: 'a0_read_only', ruleId: 'a0-deny', matchedSummary: 'A0 autonomy profile forbids file writes' };
        }
        return { decision: 'allow', reasonCode: 'workspace_write_allowed', ruleId: 'workspace-write-allow', matchedSummary: 'write target inside verified allowed roots' };
      }
      return null;
    },

    // R8: Shell command policy by autonomy & shell risk assessment
    (req, ctx) => {
      if (!SHELL_TOOL_KINDS.has(req.toolKind)) return null;
      const cmd = req.command ?? req.argv?.join(' ') ?? '';
      const risk = ctx.assessShell(cmd, ctx.analyzer);

      if (req.autonomyProfile === 'A0') {
        if (risk.parseOk && risk.isReadOnly && risk.riskLevel === 'low') {
          return { decision: 'allow', reasonCode: 'a0_readonly_shell', ruleId: 'a0-readonly-shell', matchedSummary: risk.summary };
        }
        return { decision: 'deny', reasonCode: 'a0_read_only_shell_deny', ruleId: 'a0-deny', matchedSummary: `A0 shell denied: ${risk.summary}` };
      }

      if (req.autonomyProfile === 'A1') {
        if (risk.parseOk && risk.riskLevel === 'low' && (risk.isReadOnly || risk.isWhitelistedTest)) {
          return { decision: 'allow', reasonCode: 'a1_low_risk_whitelisted', ruleId: 'a1-safe-shell', matchedSummary: risk.summary };
        }
        return {
          decision: risk.riskLevel === 'high' ? 'deny' : 'ask_user',
          reasonCode: !risk.parseOk ? 'shell_parse_failed' : 'a1_non_whitelisted_shell',
          ruleId: 'a1-shell-gate',
          matchedSummary: risk.summary,
        };
      }

      // A2 / A3 / A4 automatic allow scope (subject to A4 overrides above)
      if (!risk.parseOk) {
        return {
          decision: 'ask_user',
          reasonCode: 'shell_parse_failed',
          ruleId: 'shell-parse-fail-closed',
          matchedSummary: `command failed safe parsing (${risk.summary}); never auto-allowed`,
        };
      }
      if (risk.riskLevel === 'high') {
        return { decision: 'ask_user', reasonCode: 'high_risk_shell', ruleId: 'shell-high-risk', matchedSummary: risk.summary };
      }
      if (risk.riskLevel === 'low') {
        return { decision: 'allow', reasonCode: 'low_risk_shell_allowed', ruleId: 'shell-low-risk-allow', matchedSummary: risk.summary };
      }

      // medium risk
      if (req.autonomyProfile === 'A3' || req.autonomyProfile === 'A4') {
        // A3 auto allows git commit/push to wb/* feature branches
        if (/\bgit\s+(?:commit|add|push)\b/.test(cmd) && (req.autonomyProfile === 'A4' || /\bwb\//.test(cmd) || !/\bpush\b/.test(cmd))) {
          return { decision: 'allow', reasonCode: 'a3_git_delivery_allowed', ruleId: 'a3-git-branch-scope', matchedSummary: 'git local commit / push within wb/ branch scope' };
        }
      }
      return {
        decision: 'ask_user',
        reasonCode: 'medium_risk_shell_requires_approval',
        ruleId: 'shell-medium-risk-ask',
        matchedSummary: risk.summary,
      };
    },

    // R9: Explicit policy floor by autonomy for remaining tool kinds (e.g. mcp, fetch, git_push)
    (req) => {
      if (req.toolKind === 'git_push') {
        if (req.autonomyProfile === 'A3' || req.autonomyProfile === 'A4') {
          const branch = typeof req.input?.branch === 'string' ? req.input.branch : '';
          if (!branch || branch.startsWith('wb/')) {
            return { decision: 'allow', reasonCode: 'a3_push_wb_branch', ruleId: 'a3-push-wb', matchedSummary: 'push scoped to wb/ task branches' };
          }
        }
        return { decision: 'ask_user', reasonCode: 'push_non_wb_branch', ruleId: 'push-scope', matchedSummary: 'push outside wb/ branch prefix' };
      }
      if (req.autonomyProfile === 'A0') {
        return { decision: 'deny', reasonCode: 'a0_read_only_default', ruleId: 'a0-default-deny', matchedSummary: `A0 denies non-read-only tool '${req.toolKind}'` };
      }
      return null;
    },
  ];
}
