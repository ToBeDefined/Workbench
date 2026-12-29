import { SidecarClient } from './sidecar-client.js';
import { ShellAnalysisSchema } from './types.js';
import type { ShellAnalysis, ShellInvocation } from './types.js';

export interface RiskAssessmentLite {
  riskLevel: 'low' | 'medium' | 'high';
  isReadOnly: boolean;
  isWhitelistedTest: boolean;
  reason: string;
}

const READONLY_PROGRAMS = new Set(['ls', 'pwd', 'cat', 'head', 'tail', 'wc', 'grep', 'rg', 'file', 'stat', 'which', 'echo', 'true']);
const SAFE_GIT_SUBCOMMANDS = new Set(['status', 'diff', 'log', 'show', 'rev-parse', 'ls-files', 'branch', 'describe']);

function basenameProgram(p: string): string {
  return p.split(/[\\/]/).pop() || p;
}

/** Mirrors packages/policy/src/shell-guard.ts classification (local pure copy to keep native-bridge dependency surface minimal). */
export function classifyRiskLevelOfAnalysis(a: ShellAnalysis): RiskAssessmentLite {
  if (!a.parseOk) {
    return { riskLevel: 'high', isReadOnly: false, isWhitelistedTest: false, reason: a.reason || 'parseOk=false (fail-safe high)' };
  }
  const signals = new Set(a.riskSignals);
  const riskyDestructive = a.riskSignals.some(
    (s) =>
      s.startsWith('dangerous_program:') ||
      s === 'git_force_push' ||
      s === 'git_reset' ||
      s === 'git_clean' ||
      s === 'shell_dash_c' ||
      s === 'no_verify_flag' ||
      s === 'pipe_to_shell' ||
      s === 'eval_usage' ||
      s === 'command_substitution' ||
      s === 'dynamic_program_name',
  );
  if (riskyDestructive) {
    return { riskLevel: 'high', isReadOnly: false, isWhitelistedTest: false, reason: 'destructive or bypass command signal' };
  }

  if (a.invocations.length === 0) {
    return { riskLevel: 'medium', isReadOnly: false, isWhitelistedTest: false, reason: 'no concrete invocation' };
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
          isWhitelistedTest = false;
          continue;
        }
        hasMediumRisk = true;
      }
      continue;
    }

    if (prog === 'vitest' || prog === 'tsc' || prog === 'node') {
      if (prog === 'node' && argv[1] !== '--test' && !argv.slice(1).every((x) => x.startsWith('-'))) {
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
        return { riskLevel: 'high', isReadOnly: false, isWhitelistedTest: false, reason: 'find with -exec/-delete' };
      }
      continue;
    }

    if (READONLY_PROGRAMS.has(prog)) {
      if (prog === 'echo' && a.redirectTargets.length > 0) allReadOnly = false;
      continue;
    }

    if (['curl', 'wget', 'ssh', 'scp', 'nc', 'ncat'].includes(prog)) {
      hasMediumRisk = true;
      allReadOnly = false;
      continue;
    }

    allReadOnly = false;
    hasMediumRisk = true;
  }

  const riskLevel: 'low' | 'medium' = hasMediumRisk ? 'medium' : 'low';
  return {
    riskLevel,
    isReadOnly: allReadOnly,
    isWhitelistedTest: isWhitelistedTest && riskLevel === 'low',
    reason: riskLevel === 'low' ? 'low-risk command' : 'medium complexity or unlisted program',
  };
}

export function riskLevelRank(level: 'low' | 'medium' | 'high'): number {
  if (level === 'low') return 0;
  if (level === 'medium') return 1;
  return 2;
}

export interface AnalyzeRustOptions {
  timeoutMs?: number | undefined;
}

const pool = new Map<string, SidecarClient>();

function clientFor(sidecarPath: string, timeoutMs: number): SidecarClient {
  let c = pool.get(sidecarPath);
  if (!c) {
    c = new SidecarClient({ binaryPath: sidecarPath, requestTimeoutMs: timeoutMs, crashThreshold: 3 });
    pool.set(sidecarPath, c);
  }
  return c;
}

export async function analyzeCmdViaRust(
  sidecarPath: string,
  cmd: string,
  opts: AnalyzeRustOptions = {},
): Promise<ShellAnalysis> {
  const timeoutMs = opts.timeoutMs ?? 10_000;
  const client = clientFor(sidecarPath, timeoutMs);
  const resp = await client.request('cmd.analyze', { source: cmd }, { timeoutMs });
  const raw = resp.result;
  // Accept either direct ShellAnalysis object or { analysis: ... } envelope.
  const candidate = raw && typeof raw === 'object' && 'analysis' in (raw as Record<string, unknown>)
    ? (raw as Record<string, unknown>).analysis
    : raw;
  return ShellAnalysisSchema.parse(candidate);
}

export class RustCommandAnalyzer {
  readonly sidecarPath: string;
  readonly opts: AnalyzeRustOptions;

  constructor(sidecarPath: string, opts: AnalyzeRustOptions = {}) {
    this.sidecarPath = sidecarPath;
    this.opts = opts;
  }

  async analyzeAsync(cmd: string): Promise<ShellAnalysis> {
    return analyzeCmdViaRust(this.sidecarPath, cmd, this.opts);
  }

  async analyzeInvocation(cmd: string): Promise<ShellInvocation | undefined> {
    const a = await this.analyzeAsync(cmd);
    return a.invocations[0];
  }
}

export async function closeRustAnalyzerPool(): Promise<void> {
  const all = Array.from(pool.values());
  pool.clear();
  await Promise.all(all.map((c) => c.close().catch(() => undefined)));
}
