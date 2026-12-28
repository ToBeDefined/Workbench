import path from 'node:path';
import { PolicyRequestSchema, RiskClassSchema } from '@wb/contracts/policy';
import type { PolicyDecision, PolicyRequest, RiskClass } from '@wb/contracts/policy';
import type { AutonomyProfile } from '@wb/contracts/task';
import {
  classifyPolicyRisk,
  isPathLexicallyWithin,
  isPathSensitiveConfig,
} from './risk.js';
import type { PolicyRiskCategory, RiskClassification } from './risk.js';
import {
  AUTONOMY_PROFILES,
  ApprovalTimeoutPolicySchema,
  resolvePolicyRuleSet,
} from './autonomy.js';
import type { ApprovalTimeoutPolicy, PolicyRuleSet, PolicyRuleSetInput } from './autonomy.js';
import { resolveTimeoutAction } from './approval-policy.js';

export type { PolicyRuleSet, PolicyRuleSetInput } from './autonomy.js';
export { PolicyRuleSetSchema, AUTONOMY_PROFILES } from './autonomy.js';
export { classifyPolicyRisk, RISK_CATEGORIES, A4_RISK_CATEGORIES } from './risk.js';
export type { PolicyRiskCategory, RiskClassification } from './risk.js';

export interface PolicyEvaluationDetails {
  action: 'allow_once' | 'deny' | 'ask_user';
  outcome: 'allow_once' | 'deny' | 'ask_user';
  riskClass: RiskClass;
  riskCategory: PolicyRiskCategory;
  isA4: boolean;
  autoAllowed: boolean;
  requiresHuman: boolean;
  yoloIgnored: boolean;
  remediation?: string;
  timeoutPolicy: ApprovalTimeoutPolicy;
  timeoutAction: ApprovalTimeoutPolicy['timeoutAction'];
}

export type PolicyEvaluationResult = PolicyDecision & PolicyEvaluationDetails;

interface MakeDecisionArgs {
  decision: PolicyDecision['decision'];
  reasonCode: string;
  ruleId: string;
  matchedSummary: string;
  risk: RiskClassification;
  yoloIgnored: boolean;
  remediation?: string;
  timeoutPolicy?: ApprovalTimeoutPolicy;
}

function buildTimeoutPolicy(riskClass: RiskClass, timeoutMs: number): ApprovalTimeoutPolicy {
  return ApprovalTimeoutPolicySchema.parse({ riskClass, timeoutAction: 'pause_safe', timeoutMs });
}

function makeDecision(args: MakeDecisionArgs): PolicyEvaluationResult {
  const action = args.decision === 'allow' ? 'allow_once' : args.decision;
  const timeoutPolicy = args.timeoutPolicy ?? buildTimeoutPolicy(args.risk.riskClass, 600_000);
  const base: PolicyDecision = {
    decision: args.decision,
    reasonCode: args.reasonCode,
    ruleId: args.ruleId,
    matchedSummary: args.matchedSummary,
  };
  const details: PolicyEvaluationDetails = {
    action,
    outcome: action,
    riskClass: args.risk.riskClass,
    riskCategory: args.risk.category,
    isA4: args.risk.isA4,
    autoAllowed: args.decision === 'allow',
    requiresHuman: args.decision === 'ask_user',
    yoloIgnored: args.yoloIgnored,
    timeoutPolicy,
    timeoutAction: resolveTimeoutAction(timeoutPolicy, args.risk.riskClass),
  };
  if (args.remediation !== undefined) details.remediation = args.remediation;
  return { ...base, ...details };
}

function matchSimplePattern(value: string, pattern: string): boolean {
  if (pattern === value) return true;
  if (!pattern.includes("*")) return value.startsWith(pattern.endsWith("/") ? pattern : pattern + "/");
  return globToRegExp(pattern).test(value);
}

function globToRegExp(pattern: string): RegExp {
  const escaped = pattern
    .split('**')
    .map((part) =>
      part
        .split('*')
        .map((seg) => seg.replace(/[.+?^${}()|[\]\\]/g, '\\$&'))
        .join('[^/]*')
    )
    .join('.*');
  return new RegExp(`(^|/)${escaped}($|/)`);
}

function protectedWriteHit(req: PolicyRequest, targetPaths: string[], command: string): string | undefined {
  const protectedPaths = req.protectedPaths ?? [];
  if (protectedPaths.length === 0) return undefined;
  const cwd = req.cwd ?? req.worktreeRoot ?? '/';
  const targets = [...targetPaths.map((t) => path.resolve(cwd, t))];
  if (command) {
    const re = /(?:>>?|>\|)\s*["']?([^\s"';|&]+)/g;
    let m: RegExpExecArray | null;
    while ((m = re.exec(command)) !== null) {
      targets.push(path.resolve(cwd, m[1]!));
    }
  }
  for (const target of targets) {
    const rel = path.relative(cwd, target);
    for (const p of protectedPaths) {
      if (target.includes(p) || matchSimplePattern(rel, p) || matchSimplePattern(target, p) || globToRegExp(p).test(rel)) {
        return target;
      }
    }
  }
  return undefined;
}

function isProtectedBranch(branch: string | undefined): boolean {
  if (!branch) return false;
  const b = branch.replace(/^refs\/heads\//, '');
  return b === 'main' || b === 'master' || b.startsWith('release/') || b === 'release' || b === 'develop';
}

function repoAllowed(repo: string | undefined, allowedRepos: readonly string[]): boolean {
  if (allowedRepos.length === 0) return true;
  if (!repo) return false;
  return allowedRepos.some((r) => repo === r || repo.endsWith(`/${r}`) || repo.includes(r));
}

function branchAllowed(branch: string | undefined, prefixes: readonly string[]): boolean {
  if (!branch) return false;
  const clean = branch.replace(/^refs\/heads\//, '');
  return prefixes.some((p) => clean.startsWith(p));
}

function urlAllowed(urlHost: string | undefined, allowedHosts: readonly string[], cmd: string): boolean {
  if (urlHost) {
    const host = urlHost.toLowerCase();
    if (allowedHosts.some((h) => host === h.toLowerCase() || host.endsWith(`.${h.toLowerCase()}`))) return true;
    return false;
  }
  return /\b(?:pnpm|npm)\s+(?:install|i|ci)\b|\byarn\s+install\b/.test(cmd) && !/--registry(?:=|\s+)(?!https?:\/\/registry\.npmjs\.org)/.test(cmd);
}

export function isYoloRequested(req: PolicyRequest): boolean {
  const m = req.metadata ?? {};
  const i = req.input ?? {};
  return m.yolo === true || m.globalYolo === true || m.yoloMode === true || i.yolo === true;
}

export function evaluatePolicyDetailed(
  req: PolicyRequest,
  profile: AutonomyProfile = req.autonomyProfile,
  rules?: PolicyRuleSet | Partial<PolicyRuleSetInput>
): PolicyEvaluationResult {
  const parsed = PolicyRequestSchema.parse({ ...req, autonomyProfile: profile });
  const rset = resolvePolicyRuleSet(rules);
  const risk = classifyPolicyRisk(parsed);
  const yolo = isYoloRequested(parsed);
  const cmd = parsed.command ?? parsed.argv?.join(' ') ?? (typeof parsed.input?.command === 'string' ? parsed.input.command : '');
  const input = parsed.input ?? {};
  const meta = parsed.metadata ?? {};
  const cwd = parsed.cwd ?? parsed.worktreeRoot;

  const finish = (
    decision: PolicyDecision['decision'],
    reasonCode: string,
    ruleId: string,
    matchedSummary: string,
    remediation?: string,
    timeoutOverride?: ApprovalTimeoutPolicy
  ): PolicyEvaluationResult => {
    const baseArgs: MakeDecisionArgs = {
      decision,
      reasonCode,
      ruleId,
      matchedSummary,
      risk,
      yoloIgnored: yolo && decision !== 'allow',
    };
    if (remediation !== undefined) baseArgs.remediation = remediation;
    if (timeoutOverride !== undefined) baseArgs.timeoutPolicy = timeoutOverride;
    return makeDecision(baseArgs);
  };

  const protectedHit = protectedWriteHit(parsed, risk.targetPaths, cmd);
  if (protectedHit !== undefined && (risk.category !== 'read_only' || cmd.includes('>'))) {
    return finish(
      'deny',
      'protected_path_write_forbidden',
      'hard-protected-path-write',
      `write to protected path '${protectedHit}' is forbidden by protectedPaths`
    );
  }

  if (risk.signals.includes('catastrophic_fs')) {
    return finish('deny', 'catastrophic_command_denied', 'hard-catastrophic-fs', risk.reasons[0] ?? 'catastrophic filesystem command');
  }
  if (risk.signals.includes('simctl_erase_non_wb')) {
    return finish('deny', 'non_wb_device_erase_denied', 'hard-device-erase-guard', 'simctl erase / wipe on a device not owned by Workbench is always denied');
  }
  if (risk.signals.includes('pm_clear_wrong_package')) {
    return finish('deny', 'pm_clear_non_target_package', 'hard-pm-clear-guard', risk.reasons[0] ?? 'pm clear non-target package');
  }

  if (risk.category === 'external_git_push' && isProtectedBranch(risk.branch)) {
    const prefix = rset.allowedBranchPrefixes[0] ?? 'wb/';
    return finish(
      'deny',
      'protected_branch_push_denied',
      'protected-branch-push',
      `direct push to protected branch '${risk.branch}' is denied`,
      `请 push 到 ${prefix}<task-slug> 任务分支并通过 Draft MR 合并，禁止直接 push 到 main/master/release`
    );
  }

  if (parsed.agentKind === 'sub' && (risk.category === 'external_git_push' || risk.category === 'mr_comment' || risk.category === 'ci_retry')) {
    return finish('deny', 'subagent_external_write_forbidden', 'subagent-external-write', 'sub-agent attempted external push / MR comment / CI mutation');
  }

  const targetPaths = risk.targetPaths;
  if (targetPaths.length > 0) {
    if (risk.category === 'read_only') {
      const roots = parsed.readRoots ?? parsed.writeRoots ?? (parsed.worktreeRoot ? [parsed.worktreeRoot] : []);
      if (roots.length > 0) {
        const outside = targetPaths.find((t) => !roots.some((r) => isPathLexicallyWithin(t, r)));
        if (outside) {
          return finish('deny', 'read_path_outside_roots_denied', 'path-guard-read', `read target '${outside}' is outside allowed read roots`);
        }
      }
    } else if (risk.category === 'workspace_write') {
      const roots = parsed.writeRoots ?? (parsed.worktreeRoot ? [parsed.worktreeRoot] : []);
      if (roots.length > 0) {
        const outside = targetPaths.find((t) => !roots.some((r) => isPathLexicallyWithin(t, r)));
        if (outside) {
          return finish('deny', 'write_path_outside_roots_denied', 'path-guard-write', `write target '${outside}' is outside allowed workspace write roots`);
        }
      }
    }
  }

  if (risk.isA4) {
    return finish(
      'ask_user',
      `a4_requires_human_${risk.category}`,
      'a4-always-human-or-deny',
      `A4 high-blast-radius action (${risk.category}) never auto-executes at any autonomy profile: ${risk.reasons[0] ?? ''}`.trim(),
      '高风险操作需通过人工审批 Gate 显式确认（allow_once），或改用受限的 wb/* 分支与 Draft MR 流程'
    );
  }

  if (risk.category === 'read_only') {
    const res = finish('allow', 'read_only_allowed', 'read-only-allow', `read-only operation '${parsed.toolKind}' allowed at all profiles`);
    return applyCustomTightening(res, parsed, risk, rset, finish);
  }

  if (profile === 'A0') {
    return finish(
      'deny',
      'a0_non_read_denied',
      'a0-read-only-floor',
      `A0 read-only profile denies non-read-only action '${risk.category}' (${parsed.toolKind})`,
      '如需执行写文件、测试构建或设备操作，请将任务自治档位提升至 A1/A2/A3'
    );
  }

  if (profile === 'A4') {
    return finish(
      'ask_user',
      'a4_profile_no_default_auto',
      'a4-no-default-auto',
      `A4 profile has no default auto-execute items ('${risk.category}' requires explicit confirmation)`,
      'A4 档位默认无自动执行项；如希望自动执行 wb/* 分支交付请显式选择 A3'
    );
  }

  let result: PolicyEvaluationResult;

  switch (risk.category) {
    case 'workspace_write': {
      const hasSensitiveConfig =
        risk.signals.includes('sensitive_repo_config_write') || targetPaths.some(isPathSensitiveConfig);
      if (hasSensitiveConfig) {
        result = finish(
          'ask_user',
          'sensitive_config_write_requires_approval',
          'sensitive-config-write',
          'write to git hooks / CI workflow / agent config path requires human approval',
          '如确需修改 CI 或 hooks 配置，请经人工 Gate 批准后单次执行'
        );
      } else if (risk.signals.includes('unclassified_shell') && profile === 'A1') {
        result = finish(
          'ask_user',
          'a1_unclassified_shell_ask',
          'a1-shell-allowlist',
          'A1 only auto-allows workspace file edits and whitelisted test/build commands; other shell commands need approval'
        );
      } else if (targetPaths.length === 0 && !parsed.worktreeRoot && cwd === undefined && parsed.toolKind !== 'bash' && parsed.toolKind !== 'shell') {
        result = finish('ask_user', 'write_root_unknown_ask', 'write-root-missing', 'write tool has no paths or worktreeRoot to verify containment');
      } else {
        result = finish('allow', 'workspace_write_allowed', 'workspace-write-allow', `${profile} allows workspace-scoped write '${parsed.toolKind}' within task roots`);
      }
      break;
    }
    case 'test_build': {
      result = finish('allow', 'test_build_allowed', 'test-build-allow', `${profile} allows test / build / static check execution`);
      break;
    }
    case 'wb_device_action': {
      if (profile === 'A1') {
        result = finish('ask_user', 'a1_device_op_ask', 'a1-device-ask', 'A1 profile does not auto-run simulator/device operations');
      } else {
        const leaseId = input.leaseId ?? input.deviceLeaseId ?? meta.leaseId;
        const hasLease = typeof leaseId === 'string' && leaseId.length > 0;
        if (input.ownedByWorkbench === true || meta.ownedByWorkbench === true || risk.ownedByWorkbench === true) {
          if (!rset.requireDeviceLease || hasLease) {
            result = finish('allow', 'a2_wb_device_auto_allowed', 'a2-wb-device-lease', `${profile} auto-allows Workbench-owned simulator operation with active lease`);
          } else {
            result = finish('ask_user', 'wb_device_lease_required', 'wb-device-lease-required', 'WB simulator operation requires an active device leaseId before auto-execution');
          }
        } else {
          result = finish('ask_user', 'wb_device_ownership_unverified', 'wb-device-owned-check', 'device ownedByWorkbench flag is not true');
        }
      }
      break;
    }
    case 'non_wb_device_action': {
      result = finish(
        'ask_user',
        'non_wb_device_op_ask',
        'non-wb-device-guard',
        risk.reasons[0] ?? 'operation targets a non-Workbench-owned device',
        '请改用 DeviceBroker 租用的 WB-*/wb_* 前缀专用模拟器，避免触碰用户个人设备'
      );
      break;
    }
    case 'network_download': {
      if (profile === 'A1') {
        result = finish('ask_user', 'a1_network_download_ask', 'a1-network-ask', 'A1 profile requires approval for network downloads');
      } else if (urlAllowed(risk.urlHost, rset.allowedDownloadHosts, cmd)) {
        result = finish('allow', 'a2_allowlisted_download_allowed', 'a2-download-allowlist', `${profile} allows dependency download from allowlisted registry/host`);
      } else {
        result = finish('ask_user', 'download_host_not_allowlisted', 'download-allowlist', `download target host '${risk.urlHost ?? '<unknown>'}' is not in allowedDownloadHosts`);
      }
      break;
    }
    case 'external_git_push': {
      if (profile !== 'A3') {
        result = finish('ask_user', 'push_requires_a3_or_human', 'push-profile-gate', `${profile} profile requires human approval for git push`);
      } else if (branchAllowed(risk.branch, rset.allowedBranchPrefixes) && repoAllowed(risk.repo, rset.allowedRepos)) {
        result = finish('allow', 'a3_push_wb_branch_allowed', 'a3-branch-repo-scope', `A3 auto-allows fast-forward push to branch '${risk.branch}' within allowed branch prefixes/repos`);
      } else {
        const prefix = rset.allowedBranchPrefixes[0] ?? 'wb/';
        result = finish(
          'ask_user',
          'push_branch_or_repo_outside_scope',
          'a3-push-scope-guard',
          `push branch '${risk.branch ?? '<unset>'}' or repo '${risk.repo ?? '<unset>'}' is outside allowed prefixes [${rset.allowedBranchPrefixes.join(', ')}]`,
          `请将任务分支命名为 ${prefix}<slug> 并推送到已授权的 allowedRepos 仓库`
        );
      }
      break;
    }
    case 'mr_comment': {
      if (profile !== 'A3') {
        result = finish('ask_user', 'mr_comment_requires_a3_or_human', 'mr-comment-profile-gate', `${profile} profile requires human approval for MR comments`);
        break;
      }
      const isOwnDraft = input.ownTaskMr === true || input.ownDraftMr === true || input.reportComment === true || parsed.toolKind === 'forge_report_comment' || meta.ownTaskMr === true;
      if (isOwnDraft) {
        result = finish('allow', 'a3_own_draft_mr_comment_allowed', 'a3-own-mr-comment', 'A3 auto-allows updating task-owned Draft MR / verification report comment');
      } else if (rset.commentOnExistingMr === 'deny') {
        result = finish('deny', 'comment_on_existing_mr_denied', 'mr-comment-policy-deny', 'PolicyRuleSet.commentOnExistingMr = deny forbids commenting on existing MRs');
      } else if (rset.commentOnExistingMr === 'allow') {
        result = finish('allow', 'a3_comment_on_existing_mr_policy_allowed', 'mr-comment-policy-allow', 'PolicyRuleSet.commentOnExistingMr = allow permits MR comment');
      } else {
        result = finish('ask_user', 'comment_on_existing_mr_ask', 'mr-comment-default-ask', 'commenting on non-task-owned / existing MR defaults to ask_user');
      }
      break;
    }
    case 'destructive_git_or_fs': {
      result = finish(
        'ask_user',
        'destructive_command_requires_approval',
        'destructive-git-or-fs-guard',
        risk.reasons[0] ?? 'destructive git/fs or unanalyzable shell construct requires approval',
        '优先使用可恢复替代操作（如 git stash、移入任务临时目录或新建 worktree/快照），或经人工 Gate 确认后仅本次执行'
      );
      break;
    }
    case 'ci_retry': {
      if (profile !== 'A3') {
        result = finish('ask_user', 'ci_retry_requires_a3_or_human', 'ci-retry-profile-gate', `${profile} profile requires human approval for CI retry`);
      } else if (input.declaredJob === false) {
        result = finish('ask_user', 'ci_retry_undeclared_job_ask', 'ci-retry-declared-only', 'CI retry for undeclared job requires approval');
      } else {
        result = finish('allow', 'a3_non_prod_ci_retry_allowed', 'a3-ci-retry-allow', 'A3 auto-allows retry of declared non-production CI job');
      }
      break;
    }
    default: {
      result = finish('ask_user', 'fallback_ask_user', 'fallback-ask', `category '${risk.category}' defaulted to ask_user`);
    }
  }

  return applyCustomTightening(result, parsed, risk, rset, finish);
}

function applyCustomTightening(
  current: PolicyEvaluationResult,
  req: PolicyRequest,
  risk: RiskClassification,
  rset: PolicyRuleSet,
  finish: (decision: PolicyDecision['decision'], reasonCode: string, ruleId: string, matchedSummary: string) => PolicyEvaluationResult
): PolicyEvaluationResult {
  for (const rule of rset.customRules) {
    if (rule.toolKind !== undefined && rule.toolKind !== req.toolKind) continue;
    if (rule.riskCategory !== undefined && rule.riskCategory !== risk.category) continue;
    return finish(
      rule.decision,
      rule.reasonCode ?? `custom_rule_${rule.id}`,
      `custom-rule:${rule.id}`,
      `custom policy rule '${rule.id}' tightened decision to ${rule.decision}`
    );
  }
  return current;
}

export function evaluatePolicy(
  req: PolicyRequest,
  profile: AutonomyProfile = req.autonomyProfile,
  rules?: PolicyRuleSet | Partial<PolicyRuleSetInput>
): PolicyDecision {
  const r = evaluatePolicyDetailed(req, profile, rules);
  return { decision: r.decision, reasonCode: r.reasonCode, ruleId: r.ruleId, matchedSummary: r.matchedSummary };
}

export function evaluateAutonomyMatrix(
  cases: Readonly<Record<string, PolicyRequest>>,
  profiles: readonly AutonomyProfile[] = AUTONOMY_PROFILES,
  rules?: PolicyRuleSet | Partial<PolicyRuleSetInput>
): Record<AutonomyProfile, Record<string, { decision: string; action: string; reasonCode: string; riskClass: string }>> {
  const matrix = {} as Record<AutonomyProfile, Record<string, { decision: string; action: string; reasonCode: string; riskClass: string }>>;
  for (const profile of profiles) {
    matrix[profile] = {};
    for (const [caseName, req] of Object.entries(cases)) {
      const d = evaluatePolicyDetailed(req, profile, rules);
      matrix[profile]![caseName] = {
        decision: d.decision,
        action: d.action,
        reasonCode: d.reasonCode,
        riskClass: d.riskClass,
      };
    }
  }
  return matrix;
}

export { RiskClassSchema };
