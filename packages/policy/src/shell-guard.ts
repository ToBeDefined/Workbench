export interface CommandAnalysisShape {
  parseOk: boolean;
  invocations: Array<{ program: string; argv: string[]; subcommand?: string }>;
  redirectTargets: string[];
  networkUrls: string[];
  flags: string[];
  riskSignals: string[];
  reason?: string;
}

export interface CommandAnalyzerPort {
  analyze(cmd: string): CommandAnalysisShape;
}

export type ShellRiskLevel = 'low' | 'medium' | 'high';

export interface ShellRiskAssessment {
  parseOk: boolean;
  riskLevel: ShellRiskLevel;
  isReadOnly: boolean;
  isWhitelistedTest: boolean;
  riskSignals: string[];
  reason: string;
  summary: string;
}

const READONLY_PROGRAMS = new Set(['ls', 'pwd', 'cat', 'head', 'tail', 'wc', 'grep', 'rg', 'file', 'stat', 'which', 'echo', 'true']);
const SAFE_GIT_SUBCOMMANDS = new Set(['status', 'diff', 'log', 'show', 'rev-parse', 'ls-files', 'branch', 'describe']);

function basenameProgram(p: string): string {
  return p.split(/[\\/]/).pop() || p;
}

export function classifyShellRiskWithAnalysis(a: CommandAnalysisShape): ShellRiskAssessment {
  if (!a.parseOk) {
    return {
      parseOk: false,
      riskLevel: 'high',
      isReadOnly: false,
      isWhitelistedTest: false,
      riskSignals: a.riskSignals,
      reason: a.reason || 'command analysis parseOk=false (fail toward ask/deny)',
      summary: `unparsed shell command (${(a.reason || 'parseOk=false').slice(0, 120)})`,
    };
  }

  const signals = new Set(a.riskSignals);
  const riskyDestructive = a.riskSignals.some(
    (s) =>
      s.startsWith('dangerous_program:') ||
      s === 'git_force_push' ||
      s === 'git_reset' ||
      s === 'git_clean' ||
      s === 'shell_dash_c' ||
      s === 'no_verify_flag'
  );

  if (riskyDestructive) {
    return {
      parseOk: true,
      riskLevel: 'high',
      isReadOnly: false,
      isWhitelistedTest: false,
      riskSignals: a.riskSignals,
      reason: 'destructive or bypass command signal',
      summary: `high-risk signals: ${[...signals].slice(0, 5).join(', ')}`,
    };
  }

  if (a.invocations.length === 0) {
    return { parseOk: true, riskLevel: 'medium', isReadOnly: false, isWhitelistedTest: false, riskSignals: a.riskSignals, reason: 'no concrete invocation', summary: 'empty or assignment-only command' };
  }

  let isWhitelistedTest = false;
  let allReadOnly = a.redirectTargets.length === 0;
  let hasMediumRisk = a.redirectTargets.length > 0 || signals.has('compound_command') || signals.has('env_assignment_prefix') || signals.has('background_job');

  for (const inv of a.invocations) {
    const prog = basenameProgram(inv.program);
    const sub = inv.subcommand;
    const argv = inv.argv;

    if (prog === 'git') {
      if (sub && SAFE_GIT_SUBCOMMANDS.has(sub)) {
        // `git branch` without -d/-D/-m is read-only; with -d/-m is write
        if (sub === 'branch' && argv.some((x) => ['-d', '-D', '-m', '-M', '-c'].includes(x))) {
          allReadOnly = false;
          hasMediumRisk = true;
        }
        continue;
      }
      if (sub && ['add', 'commit', 'checkout', 'switch', 'worktree', 'fetch', 'stash', 'apply'].includes(sub)) {
        allReadOnly = false;
        if (sub === 'fetch') hasMediumRisk = true;
        continue;
      }
      allReadOnly = false;
      hasMediumRisk = true;
      continue;
    }

    if (prog === 'pnpm' || prog === 'npm' || prog === 'npx' || prog === 'yarn' || prog === 'bun') {
      const runIdx = argv.indexOf('run');
      const firstNonFlag = argv.slice(1).find((t) => !t.startsWith('-'));
      const scriptName = runIdx !== -1 ? argv[runIdx + 1] : firstNonFlag === 'exec' ? argv[argv.indexOf('exec') + 1] : firstNonFlag;
      const isTestScript =
        scriptName === 'test' ||
        scriptName === 'vitest' ||
        scriptName === 'typecheck' ||
        scriptName === 'tsc' ||
        scriptName === 'lint' ||
        (prog === 'npm' && firstNonFlag === 'test') ||
        (prog === 'npx' && (firstNonFlag === 'vitest' || firstNonFlag === 'tsc'));
      if (isTestScript && !signals.has('compound_command')) {
        isWhitelistedTest = true;
        allReadOnly = false;
        continue;
      }
      allReadOnly = false;
      if (firstNonFlag === 'install' || firstNonFlag === 'i' || firstNonFlag === 'ci') {
        if (argv.includes('--ignore-scripts')) {
          // lockfile install without scripts allowed as low risk test tooling
          isWhitelistedTest = false;
          continue;
        }
        hasMediumRisk = true;
        riskSignalsSafeAdd(signals, 'package_install_scripts');
      }
      continue;
    }

    if (prog === 'vitest' || prog === 'tsc' || prog === 'node') {
      if (prog === 'node' && argv[1] !== '--test' && !argv.slice(1).every((x) => x.startsWith('-'))) {
        // node -e or node script.js -> execute arbitrary code: medium/high
        hasMediumRisk = true;
        allReadOnly = false;
        continue;
      }
      if (prog === 'node' && argv.includes('--test')) {
        isWhitelistedTest = true;
        allReadOnly = false;
        continue;
      }
      if (prog === 'vitest' || prog === 'tsc') {
        if (!signals.has('compound_command')) isWhitelistedTest = true;
        allReadOnly = false;
        continue;
      }
    }

    if (prog === 'find') {
      if (argv.includes('-exec') || argv.includes('-execdir') || argv.includes('-delete') || argv.includes('-ok')) {
        return { parseOk: true, riskLevel: 'high', isReadOnly: false, isWhitelistedTest: false, riskSignals: [...signals], reason: 'find with -exec/-delete', summary: 'find command executes or deletes' };
      }
      continue;
    }

    if (READONLY_PROGRAMS.has(prog)) {
      if (prog === 'echo' && a.redirectTargets.length > 0) allReadOnly = false;
      continue;
    }

    // Network exfiltration / remote download tools -> medium/high
    if (['curl', 'wget', 'ssh', 'scp', 'nc', 'ncat'].includes(prog)) {
      hasMediumRisk = true;
      allReadOnly = false;
      riskSignalsSafeAdd(signals, 'network_command');
      continue;
    }

    allReadOnly = false;
    hasMediumRisk = true;
  }

  const riskLevel: ShellRiskLevel = hasMediumRisk ? 'medium' : 'low';
  const signalList = [...signals];
  const summary = riskLevel === 'low'
    ? `low-risk ${allReadOnly ? 'read-only' : 'whitelisted'} command: ${a.invocations.map((i) => i.program).join(', ')}`
    : `medium-risk command: ${a.invocations.map((i) => i.argv.join(' ')).join(' ; ').slice(0, 200)}`;

  return {
    parseOk: true,
    riskLevel,
    isReadOnly: allReadOnly,
    isWhitelistedTest: isWhitelistedTest && riskLevel === 'low',
    riskSignals: signalList,
    reason: riskLevel === 'low' ? 'simple command within known safe grammar' : 'medium complexity or unlisted program',
    summary,
  };
}

function riskSignalsSafeAdd(set: Set<string>, s: string): void {
  set.add(s);
}

function fallbackLocalAnalysis(cmd: string): CommandAnalysisShape {
  // Conservative internal fallback when no external CommandAnalyzer is injected.
  const trimmed = cmd.trim();
  if (!trimmed) return { parseOk: false, invocations: [], redirectTargets: [], networkUrls: [], flags: [], riskSignals: [], reason: 'empty command' };
  if (/[\n;&|<>$`()]/.test(trimmed) || /["']/.test(trimmed)) {
    // Try simple whitespace words only when strictly alphanumeric safe args
    return { parseOk: false, invocations: [], redirectTargets: [], networkUrls: [], flags: [], riskSignals: [], reason: 'complex shell metacharacters without full analyzer' };
  }
  const parts = trimmed.split(/\s+/);
  return {
    parseOk: true,
    invocations: [{ program: parts[0], argv: parts }],
    redirectTargets: [],
    networkUrls: [],
    flags: parts.filter((p) => p.startsWith('-')),
    riskSignals: [],
  };
}

export function assessShellRisk(command: string, analyzer?: CommandAnalyzerPort): ShellRiskAssessment {
  const analysis = analyzer ? analyzer.analyze(command) : fallbackLocalAnalysis(command);
  const assessment = classifyShellRiskWithAnalysis(analysis);
  // Guardrail rule from card: parseOk=false can never be low risk
  if (!assessment.parseOk && assessment.riskLevel === 'low') assessment.riskLevel = 'high';
  return assessment;
}
