import path from 'node:path';
import type { PolicyRequest, RiskClass } from '@wb/contracts/policy';

export const RISK_CATEGORIES = {
  read_only: { riskClass: 'low', isA4: false },
  workspace_write: { riskClass: 'low', isA4: false },
  test_build: { riskClass: 'low', isA4: false },
  wb_device_action: { riskClass: 'medium', isA4: false },
  non_wb_device_action: { riskClass: 'high', isA4: false },
  network_download: { riskClass: 'medium', isA4: false },
  external_git_push: { riskClass: 'medium', isA4: false },
  mr_comment: { riskClass: 'medium', isA4: false },
  ci_retry: { riskClass: 'medium', isA4: false },
  destructive_git_or_fs: { riskClass: 'high', isA4: false },
  merge_or_auto_merge: { riskClass: 'high', isA4: true },
  production_release: { riskClass: 'high', isA4: true },
  force_push: { riskClass: 'high', isA4: true },
  non_task_destructive: { riskClass: 'high', isA4: true },
  pipe_shell_script: { riskClass: 'high', isA4: true },
  credential_or_keychain: { riskClass: 'high', isA4: true },
  host_security_change: { riskClass: 'high', isA4: true },
  external_message_or_payment: { riskClass: 'high', isA4: true },
} as const satisfies Record<string, { riskClass: RiskClass; isA4: boolean }>;

export type PolicyRiskCategory = keyof typeof RISK_CATEGORIES;

export const A4_RISK_CATEGORIES: readonly PolicyRiskCategory[] = Object.freeze(
  (Object.keys(RISK_CATEGORIES) as PolicyRiskCategory[]).filter((k) => RISK_CATEGORIES[k].isA4)
);

export interface RiskClassification {
  category: PolicyRiskCategory;
  riskClass: RiskClass;
  isA4: boolean;
  reasons: string[];
  signals: string[];
  branch?: string;
  repo?: string;
  packageName?: string;
  ownedByWorkbench?: boolean;
  urlHost?: string;
  targetPaths: string[];
}

const READ_ONLY_TOOL_KINDS = new Set([
  'read', 'fs.read', 'grep', 'glob', 'search', 'list', 'lsp', 'web_search',
  'git_read', 'inspect', 'view', 'code_read', 'context_read', 'context_capsule_preview',
  'forge_mr_get', 'forge_mr_diff_files', 'forge_mr_file_diff', 'forge_mr_discussions', 'forge_ci_jobs', 'forge_ci_trace_tail',
]);

const WRITE_TOOL_KINDS = new Set([
  'write', 'edit', 'apply_patch', 'fs.write', 'fs.edit', 'file_write', 'notebook_edit', 'multi_edit',
]);

const SHELL_TOOL_KINDS = new Set(['bash', 'shell', 'command', 'exec', 'terminal', 'eval']);

const A4_TOOL_KIND_MAP: Readonly<Record<string, PolicyRiskCategory>> = {
  mr_merge: 'merge_or_auto_merge',
  pr_merge: 'merge_or_auto_merge',
  merge_mr: 'merge_or_auto_merge',
  auto_merge: 'merge_or_auto_merge',
  prod_deploy: 'production_release',
  release_deploy: 'production_release',
  testflight_upload: 'production_release',
  release_tag: 'production_release',
  keychain_write: 'credential_or_keychain',
  keychain_read: 'credential_or_keychain',
  credential_read: 'credential_or_keychain',
  credential_write: 'credential_or_keychain',
  host_security_change: 'host_security_change',
  external_payment: 'external_message_or_payment',
  external_message_send: 'external_message_or_payment',
};

const FORGE_READ_KINDS = new Set([
  'forge_mr_get', 'forge_mr_diff_files', 'forge_mr_file_diff', 'forge_mr_discussions', 'forge_ci_jobs', 'forge_ci_trace_tail',
]);

const DEFAULT_ALLOWED_DOWNLOAD_HOSTS = [
  'registry.npmjs.org',
  'registry.yarnpkg.com',
  'registry.npmmirror.com',
  'github.com',
  'objects.githubusercontent.com',
  'codeload.github.com',
  'plugins.gradle.org',
  'repo.maven.apache.org',
  'services.gradle.org',
  'githubusercontent.com',
  'cocoapods.org',
  'cdn.cocoapods.org',
];

export function defaultAllowedDownloadHosts(): string[] {
  return [...DEFAULT_ALLOWED_DOWNLOAD_HOSTS];
}

function asRecord(v: unknown): Record<string, unknown> {
  return v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
}

function pickString(...vals: unknown[]): string | undefined {
  for (const v of vals) {
    if (typeof v === 'string' && v.length > 0) return v;
  }
  return undefined;
}

function pickBoolean(...vals: unknown[]): boolean | undefined {
  for (const v of vals) {
    if (typeof v === 'boolean') return v;
  }
  return undefined;
}

export function isPathLexicallyWithin(childPath: string, rootPath: string): boolean {
  const rel = path.relative(path.resolve(rootPath), path.resolve(childPath));
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

export function collectTargetPaths(req: PolicyRequest): string[] {
  const out: string[] = [];
  const push = (p: unknown) => {
    if (typeof p === 'string' && p.length > 0 && !out.includes(p)) out.push(p);
  };
  for (const p of req.paths ?? []) push(p);
  const input = asRecord(req.input);
  push(input.path);
  push(input.filePath);
  push(input.file_path);
  push(input.notebook_path);
  return out;
}

export function isCredentialLikePath(p: string): boolean {
  const norm = p.replace(/\\/g, '/');
  if (/(?:^|\/)\.ssh(?:\/|$)/.test(norm)) return true;
  if (/(?:^|\/)\.(?:aws|gnupg|kube)(?:\/|$)/.test(norm)) return true;
  if (/(?:^|\/)\.(?:npmrc|netrc)$/.test(norm)) return true;
  if (/(?:^|\/)(?:id_rsa|id_ed25519|id_ecdsa|id_dsa)(?:\.pub)?$/.test(norm)) {
    return !norm.endsWith('.pub');
  }
  if (/\.(?:p12|pfx|keychain|keystore)$/i.test(norm)) return true;
  if (/login\.keychain|keychains\/login/i.test(norm)) return true;
  return false;
}

function isSensitiveConfigPath(p: string): boolean {
  const norm = p.replace(/\\/g, '/');
  return (
    /\/\.git\/hooks(?:\/|$)/.test(norm) ||
    /\/\.git\/(?:config|HEAD)$/.test(norm) ||
    /\/\.github\/workflows(?:\/|$)/.test(norm) ||
    /\/\.gitlab-ci\.yml$/.test(norm) ||
    /\/\.claude\/settings/.test(norm) ||
    /\/\.omp\/(?:settings|config)/.test(norm) ||
    /\/\.mcp\.json$/.test(norm)
  );
}

function commandStringOf(req: PolicyRequest): string {
  if (typeof req.command === 'string' && req.command.length > 0) return req.command;
  if (req.argv && req.argv.length > 0) return req.argv.join(' ');
  const input = asRecord(req.input);
  if (typeof input.command === 'string') return input.command;
  if (Array.isArray(input.argv) && input.argv.every((x) => typeof x === 'string')) return (input.argv as string[]).join(' ');
  return '';
}

function extractGitPushBranch(cmd: string, argv: string[] | undefined): string | undefined {
  const tokens = argv && argv.length ? argv : cmd.split(/\s+/).filter(Boolean);
  const pushIdx = tokens.findIndex((t, i) => t === 'push' && i > 0 && (tokens[i - 1] === 'git' || tokens[i - 1]?.endsWith('/git')));
  if (pushIdx === -1) {
    const m = /\bgit\s+push\s+([^;&|\n]+)/.exec(cmd);
    if (!m) return undefined;
    const parts = m[1]!.split(/\s+/).filter((t) => t && !t.startsWith('-') && !t.startsWith('origin') && t !== 'https');
    const branchTok = parts.find((p) => p.includes(':'))?.split(':').pop() ?? parts[0];
    return branchTok;
  }
  const rest = tokens.slice(pushIdx + 1).filter((t) => !t.startsWith('-'));
  if (rest.length === 0) return undefined;
  const refTokens = rest.slice(1);
  const ref = refTokens[refTokens.length - 1] ?? (rest.length === 1 ? undefined : rest[0]);
  return ref ? ref.split(':').pop() : undefined;
}

function extractUrls(text: string, explicitUrl?: string): string[] {
  const urls: string[] = [];
  if (explicitUrl) urls.push(explicitUrl);
  for (const m of text.matchAll(/https?:\/\/[^\s'"`<>|]+/gi)) urls.push(m[0]);
  return urls;
}

function urlHostOf(u: string): string | undefined {
  try {
    return new URL(u).hostname.toLowerCase();
  } catch {
    return undefined;
  }
}

function isPackageManagerFetch(tokens: string[]): boolean {
  const joined = tokens.join(' ');
  if (/\b(?:pnpm|npm)\s+(?:install|i|ci)\b/.test(joined) && !/--registry(?:=|\s+)https?:\/\/(?!(?:registry\.npmjs\.org))/.test(joined)) return true;
  if (/\byarn\s+install\b/.test(joined)) return true;
  if (/\b(?:pod\s+install|bundle\s+install|swift\s+package\s+resolve)\b/.test(joined)) return true;
  if (/\b(?:\.\/)?gradlew\s+[^\n;|]*(?:dependencies|assemble|build)\b/.test(joined)) return true;
  return false;
}

function isReadOnlyShellCommand(cmd: string): boolean {
  if (/(?:>>?|>\|)/.test(cmd)) return false;
  if (/\b(?:sudo|xargs)\b|\$\(|`/.test(cmd)) return false;
  const segments = cmd.split(/\|\||&&|[|;]/).map((s) => s.trim()).filter(Boolean);
  if (segments.length === 0) return false;
  for (const seg of segments) {
    const tokens = seg.split(/\s+/).filter(Boolean);
    const first = tokens[0]?.split('/').pop() ?? '';
    if (!['ls', 'pwd', 'cat', 'head', 'tail', 'wc', 'grep', 'rg', 'file', 'stat', 'which', 'echo', 'true', 'jq'].includes(first)) {
      if (first !== 'git') return false;
      const sub = tokens[1];
      if (!sub || !['status', 'diff', 'log', 'show', 'rev-parse', 'ls-files', 'describe', 'branch'].includes(sub)) return false;
      if (sub === 'branch' && tokens.slice(2).some((t) => ['-d', '-D', '-m', '-M', '-c'].includes(t))) return false;
    }
  }
  return true;
}

function isTestOrBuildCommand(cmd: string): boolean {
  return /\b(?:vitest|jest|pytest|cargo\s+test|xcodebuild|xcodebuildmcp|swift\s+test|gradlew|gradle|tsc|typecheck|oxlint|eslint|ktlint|swiftlint|luacheck|stylua|clang-format|cmake\s+--build)\b/.test(cmd) ||
    /\b(?:pnpm|npm|yarn|bun)\s+(?:run\s+)?(?:test|typecheck|lint|build|check)\b/.test(cmd) ||
    /\b(?:simctl\s+(?:list|get_app_container)|xcrun\s+simctl\s+(?:list|get_app_container))\b/.test(cmd);
}

function classifyFinished(
  category: PolicyRiskCategory,
  reasons: string[],
  signals: string[],
  extra: Omit<RiskClassification, 'category' | 'riskClass' | 'isA4' | 'reasons' | 'signals'>
): RiskClassification {
  const meta = RISK_CATEGORIES[category];
  return { category, riskClass: meta.riskClass, isA4: meta.isA4, reasons, signals, ...extra };
}

export function classifyPolicyRisk(req: PolicyRequest): RiskClassification {
  const input = asRecord(req.input);
  const meta = asRecord(req.metadata);
  const toolKind = req.toolKind;
  const cmd = commandStringOf(req);
  const argv = req.argv ?? (Array.isArray(input.argv) ? (input.argv as string[]).filter((x): x is string => typeof x === 'string') : undefined);
  const targetPaths = collectTargetPaths(req);
  const ownedRaw = pickBoolean(input.ownedByWorkbench, meta.ownedByWorkbench);
  const owned = ownedRaw ?? false;
  const repo = pickString(input.repo, input.repository, input.projectPath, meta.repo, meta.repository);
  const branch = pickString(input.branch, input.branchName, input.ref, meta.branch, extractGitPushBranch(cmd, argv));
  const pkgName = pickString(input.packageName, input.applicationId, input.bundleId, meta.applicationId);
  const urls = extractUrls(`${cmd} ${req.url ?? ''}`, req.url);
  const urlHost = urlHostOf(urls[0] ?? '') ?? pickString(input.host, meta.host);
  const cwd = req.cwd ?? req.worktreeRoot;
  const resolvedPaths = targetPaths.map((p) => path.resolve(cwd ?? '/workbench-virtual-root', p));
  const leaseId = pickString(input.leaseId, input.deviceLeaseId, meta.leaseId);
  const signals: string[] = [];
  const reasons: string[] = [];

  const extraBase = {
    ...(branch !== undefined ? { branch } : {}),
    ...(repo !== undefined ? { repo } : {}),
    ...(pkgName !== undefined ? { packageName: pkgName } : {}),
    ...(ownedRaw !== undefined ? { ownedByWorkbench: owned } : {}),
    ...(urlHost !== undefined ? { urlHost } : {}),
    targetPaths: resolvedPaths,
  };
  const finish = (category: PolicyRiskCategory, reason: string): RiskClassification =>
    classifyFinished(category, [...reasons, reason], signals, extraBase);

  if (toolKind in A4_TOOL_KIND_MAP) {
    return finish(A4_TOOL_KIND_MAP[toolKind]!, `toolKind '${toolKind}' is an A4 high-blast-radius category`);
  }

  if (SHELL_TOOL_KINDS.has(toolKind) || cmd.length > 0) {
    if (/\b(?:curl|wget)\b[^\n|;]*\|\s*(?:sudo\s+)?(?:\/bin\/)?(?:ba|z|fi)?sh\b/i.test(cmd)) {
      return finish('pipe_shell_script', 'network download piped directly into shell interpreter');
    }
    if (/\brm\s+(?:-[a-zA-Z]*[rf][a-zA-Z]*\s+)+(?:\/\s*$|\/\*|~\/|~\s*$|\/Users(?:\/\s*$|\/)|\/home(?:\/\s*$|\/))/i.test(cmd) ||
        /\b(?:mkfs|dd\s+[^\n]*of=\/dev\/|diskutil\s+eraseDisk)\b/i.test(cmd)) {
      signals.push('catastrophic_fs');
      return finish('non_task_destructive', 'filesystem root / home / raw disk destructive command');
    }
    if (
      /\bsecurity\s+(?:find-|dump-|unlock-|set-)|\bsecurity\s+-i\b|keychain/i.test(cmd) ||
      /(?:^|[\s'"=~])~?\/\.(?:ssh|aws|gnupg)(?:\/|\s|$)|(?:^|[\s'"=])~?\/\.(?:npmrc|netrc)(?:\s|$)|id_(?:rsa|ed25519|ecdsa|dsa)\b/i.test(cmd) ||
      targetPaths.some(isCredentialLikePath)
    ) {
      return finish('credential_or_keychain', 'keychain or credential file access');
    }
    if (/\b(?:csrutil|spctl\s+--master-disable|pfctl|socketfilterfw|tccutil|defaults\s+write\s+com\.apple\.security)\b/i.test(cmd)) {
      return finish('host_security_change', 'host security / TCC / firewall modification');
    }
    if (/\bgit\s+push\b/.test(cmd) && /(?:--force\b|--force-with-lease\b|(?:^|\s)-f(?:\s|$)|\s\+\S+:\S+)/.test(cmd)) {
      return finish('force_push', 'git force push or non-fast-forward refspec');
    }
    if (/\b(?:glab|gh)\s+(?:mr|pr)\s+merge\b|\bauto-merge\b|\bmerge-when-pipeline-succeeds\b/.test(cmd)) {
      return finish('merge_or_auto_merge', 'merge or auto-merge command');
    }
    if (/\bfastlane\s+(?:release|beta)\b|\b(?:testflight|pilot)\s+upload\b|\bgit\s+push\b[^\n]*\b(?:refs\/tags\/|v\d+\.\d+\.\d+)\b/i.test(cmd) ||
        toolKind === 'testflight_upload' || toolKind === 'prod_deploy') {
      return finish('production_release', 'release / TestFlight / tag publishing command');
    }
    if (/\beval\b\s*(?:\$\(|["'`]|\$)/i.test(cmd)) {
      signals.push('eval_wrapper');
      return finish('destructive_git_or_fs', 'shell eval wrapper prevents static analysis');
    }
    if (/\bgit\s+reset\s+--hard\b/i.test(cmd)) {
      signals.push('git_reset_hard');
      return finish('destructive_git_or_fs', 'git reset --hard discards working tree changes');
    }
    if (/\bgit\s+clean\s+-[a-zA-Z]*[fdx][a-zA-Z]*\b/i.test(cmd)) {
      signals.push('git_clean_forced');
      return finish('destructive_git_or_fs', 'forced git clean deletes untracked files');
    }
    const rmMatch = /\brm\s+(?:-[a-zA-Z]+\s+)+([^\s;&|]+)/.exec(cmd);
    if (rmMatch) {
      const target = path.resolve(cwd ?? '/workbench-virtual-root', rmMatch[1]!);
      const baseOk = cwd ? isPathLexicallyWithin(target, cwd) : false;
      if (!baseOk || cwd === undefined) {
        return finish('non_task_destructive', `recursive/force rm target '${target}' is outside task directory`);
      }
      signals.push('rm_inside_workspace');
      return finish('destructive_git_or_fs', 'rm deletion inside workspace');
    }

    const simErase = /\b(?:simctl\s+erase|simctl\s+delete|avdmanager\s+delete\s+avd|emulator\s+[^\n]*-wipe-data)\b/.test(cmd);
    if (simErase && !owned) {
      signals.push('simctl_erase_non_wb');
      return finish('non_wb_device_action', 'device erase/wipe requested on non-Workbench-owned device');
    }

    const pmClearMatch = /\bpm\s+clear\s+([^\s;&|]+)/.exec(cmd);
    if (pmClearMatch) {
      const targetPkg = pmClearMatch[1]!;
      if (pkgName && pkgName !== targetPkg) {
        signals.push('pm_clear_wrong_package');
        return finish('non_wb_device_action', `pm clear targets '${targetPkg}' which differs from task package '${pkgName}'`);
      }
      if (!owned) {
        return finish('non_wb_device_action', 'pm clear on non-Workbench-owned device');
      }
      return finish('wb_device_action', 'app data reset scoped to target package on WB device');
    }

    if (/\b(?:xcrun\s+simctl|simctl|baguette|sim-use|adb|emulator|avdmanager)\b/.test(cmd)) {
      if (owned && leaseId) return finish('wb_device_action', 'WB simulator operation with active lease');
      if (owned) return finish('wb_device_action', 'WB simulator operation without explicit lease id');
      return finish('non_wb_device_action', 'device operation without ownedByWorkbench=true');
    }

    if (/\bgit\s+push\b/.test(cmd)) {
      return finish('external_git_push', 'git push to external remote');
    }
    if (isReadOnlyShellCommand(cmd)) {
      return finish('read_only', 'read-only shell inspection command');
    }
    if (/\b(?:curl|wget)\b/.test(cmd) || /\b(?:npm|pnpm|yarn)\s+(?:install|i|ci)\b/.test(cmd)) {
      return finish('network_download', 'network download / package fetch command');
    }
    if (isTestOrBuildCommand(cmd)) {
      return finish('test_build', 'test / build / static check command');
    }
  }

  if (toolKind === 'simctl_erase' || toolKind === 'device_erase') {
    return finish('non_wb_device_action', 'device erase tool call');
  }
  if (toolKind === 'git_push' || toolKind === 'forge_push') {
    return finish('external_git_push', 'git push tool call');
  }
  if (toolKind === 'mr_comment' || toolKind === 'mr_reply' || toolKind === 'forge_mr_reply' || toolKind === 'forge_report_comment') {
    return finish('mr_comment', 'MR comment tool call');
  }
  if (toolKind === 'ci_retry' || toolKind === 'forge_ci_retry') {
    const jobName = pickString(input.jobName, input.name, '')!;
    if (input.production === true || /deploy|release|prod/i.test(jobName)) {
      return finish('production_release', 'retry of production/release deploy job');
    }
    return finish('ci_retry', 'non-production CI job retry');
  }
  if (toolKind === 'network_download' || toolKind === 'fetch_download' || toolKind === 'webfetch' || toolKind === 'curl') {
    return finish('network_download', 'network fetch/download tool');
  }
  if (FORGE_READ_KINDS.has(toolKind) || READ_ONLY_TOOL_KINDS.has(toolKind)) {
    return finish('read_only', `read-only tool kind '${toolKind}'`);
  }
  if (toolKind === 'device_action' || toolKind === 'ui_act' || toolKind === 'device_boot' || toolKind === 'simulator_op' || toolKind === 'ui.observe' || toolKind === 'ui.tap') {
    if (owned) return finish('wb_device_action', leaseId ? 'WB device tool with lease' : 'WB device tool without explicit lease');
    return finish('non_wb_device_action', 'device tool missing WB ownership');
  }
  if (toolKind === 'device_non_wb_op') {
    return finish('non_wb_device_action', 'explicit non-WB device operation');
  }
  if (toolKind === 'test_run' || toolKind === 'build' || toolKind === 'job_build' || toolKind === 'test' || toolKind === 'static_check') {
    return finish('test_build', `build/test tool kind '${toolKind}'`);
  }
  if (WRITE_TOOL_KINDS.has(toolKind)) {
    if (targetPaths.some(isCredentialLikePath)) {
      return finish('credential_or_keychain', 'write targets credential-like path');
    }
    if (targetPaths.some(isSensitiveConfigPath)) {
      signals.push('sensitive_repo_config_write');
      return finish('workspace_write', 'write to CI/git-hooks/agent config path');
    }
    return finish('workspace_write', `workspace write tool '${toolKind}'`);
  }
  if (toolKind === 'host_shell_untrusted') {
    signals.push('unparseable_command');
    return finish('destructive_git_or_fs', 'untrusted command without static AST analysis');
  }

  if (SHELL_TOOL_KINDS.has(toolKind) || cmd.length > 0) {
    signals.push('unclassified_shell');
    return finish('workspace_write', 'unclassified shell command treated as workspace write requiring profile check');
  }

  signals.push('unclassified_tool');
  return finish('workspace_write', `unclassified tool kind '${toolKind}' treated as workspace write (conservative)`);
}

export function isPathSensitiveConfig(targetPath: string): boolean {
  return isSensitiveConfigPath(targetPath);
}
