import { ShellAnalysisSchema, ALGORITHM_VERSION, type CommandAnalyzer, type ShellAnalysis, type ShellInvocation } from './types.js';

const DANGEROUS_PROGRAMS = new Set(['sudo', 'dd', 'mkfs', 'diskutil', 'chmod', 'chown', 'chgrp', 'rmdir', 'shred', 'srm']);

interface ParsedSegment {
  tokens: string[];
  redirects: Array<{ op: string; target: string }>;
}

function parseSinglePass(cmd: string): { segments: ParsedSegment[]; operators: string[]; parseOk: boolean; reason?: string } {
  const segments: ParsedSegment[] = [];
  const operators: string[] = [];
  let tokens: string[] = [];
  let redirects: Array<{ op: string; target: string }> = [];
  let cur = '';
  let hasWord = false;
  let pendingRedirectOp: string | null = null;
  let inSingle = false;
  let inDouble = false;

  const pushWord = () => {
    if (!hasWord) return;
    if (pendingRedirectOp !== null) {
      redirects.push({ op: pendingRedirectOp, target: cur });
      pendingRedirectOp = null;
    } else {
      tokens.push(cur);
    }
    cur = '';
    hasWord = false;
  };

  const pushSegment = (op?: string) => {
    pushWord();
    if (pendingRedirectOp !== null) {
      return { ok: false as const, reason: 'redirection missing target' };
    }
    if (tokens.length > 0 || redirects.length > 0) {
      segments.push({ tokens, redirects });
    }
    if (op) operators.push(op);
    tokens = [];
    redirects = [];
    return { ok: true as const };
  };

  for (let i = 0; i < cmd.length; i++) {
    const ch = cmd[i];

    if (inSingle) {
      if (ch === "'") inSingle = false;
      else cur += ch;
      hasWord = true;
      continue;
    }
    if (inDouble) {
      if (ch === '"') {
        inDouble = false;
      } else if (ch === '\\' && i + 1 < cmd.length && ['"', '\\', '$', '`'].includes(cmd[i + 1])) {
        cur += cmd[i + 1];
        i++;
      } else {
        cur += ch;
      }
      hasWord = true;
      continue;
    }

    if (ch === "'") {
      inSingle = true;
      hasWord = true;
      continue;
    }
    if (ch === '"') {
      inDouble = true;
      hasWord = true;
      continue;
    }
    if (ch === '\\') {
      if (i + 1 >= cmd.length) return { segments, operators, parseOk: false, reason: 'trailing backslash' };
      cur += cmd[i + 1];
      hasWord = true;
      i++;
      continue;
    }

    if (/\s/.test(ch)) {
      if (ch === '\n') {
        const r = pushSegment(';');
        if (!r.ok) return { segments, operators, parseOk: false, reason: r.reason };
      } else {
        pushWord();
      }
      continue;
    }

    // Compound control operators
    if (ch === ';' || ch === '|' || ch === '&') {
      if (ch === '&' && cmd[i + 1] === '>') {
        // &> redirect: finish preceding word (except fd number attached like &> handled separately)
        pushWord();
        let op = '>';
        if (cmd[i + 2] === '>') {
          op = '>>';
          i++;
        }
        pendingRedirectOp = op;
        i++;
        continue;
      }
      if (ch === '|' && cmd[i + 1] === '|') {
        const r = pushSegment('||');
        if (!r.ok) return { segments, operators, parseOk: false, reason: r.reason };
        i++;
        continue;
      }
      if (ch === '&' && cmd[i + 1] === '&') {
        const r = pushSegment('&&');
        if (!r.ok) return { segments, operators, parseOk: false, reason: r.reason };
        i++;
        continue;
      }
      const r = pushSegment(ch === '|' ? '|' : ch === '&' ? '&' : ';');
      if (!r.ok) return { segments, operators, parseOk: false, reason: r.reason };
      continue;
    }

    // Redirection operators with optional leading fd digits attached directly (e.g. 2>file, 2>&1)
    if (ch === '>' || ch === '<' || (/[0-9]/.test(ch) && /^[0-9]+>>?/.test(cmd.slice(i)) && !hasWord)) {
      // Determine numeric fd prefix length only if digits immediately precede > or >>
      let fdEnd = i;
      if (/[0-9]/.test(ch)) {
        while (fdEnd < cmd.length && /[0-9]/.test(cmd[fdEnd])) fdEnd++;
        if (cmd[fdEnd] !== '>') {
          cur += ch;
          hasWord = true;
          continue;
        }
        i = fdEnd - 1;
      }
      pushWord();
      let op = cmd[i] === '<' ? '<' : '>';
      if (cmd[i + 1] === '>') {
        op = '>>';
        i++;
      }
      // Skip optional space? Let normal whitespace handling keep pendingRedirectOp
      pendingRedirectOp = op;
      continue;
    }

    if (ch === '(' || ch === ')') {
      return { segments, operators, parseOk: false, reason: `unquoted subshell parenthesis '${ch}'` };
    }

    cur += ch;
    hasWord = true;
  }

  if (inSingle || inDouble) {
    return { segments, operators, parseOk: false, reason: 'unbalanced quotes' };
  }
  const endRes = pushSegment();
  if (!endRes.ok) {
    return { segments, operators, parseOk: false, reason: endRes.reason ?? 'trailing redirection without target' };
  }
  return { segments, operators, parseOk: true };
}

export function analyzeShellCommand(cmd: string): ShellAnalysis {
  const riskSignals: string[] = [];
  const base = {
    invocations: [] as ShellInvocation[],
    redirectTargets: [] as string[],
    networkUrls: [] as string[],
    flags: [] as string[],
    riskSignals,
    controlOperators: [] as string[],
    algorithmVersion: ALGORITHM_VERSION,
  };

  if (!cmd || !cmd.trim()) {
    return ShellAnalysisSchema.parse({ parseOk: false, reason: 'empty command', ...base });
  }

  if (/\$\(/.test(cmd) || cmd.includes('`')) {
    return ShellAnalysisSchema.parse({ parseOk: false, reason: 'command substitution ($() or backticks) requires deeper analysis', ...base });
  }
  if (/\$\{|\$[A-Za-z_]/.test(cmd)) {
    return ShellAnalysisSchema.parse({ parseOk: false, reason: 'variable expansion detected', ...base });
  }
  if (/<\(|>\(/.test(cmd)) {
    return ShellAnalysisSchema.parse({ parseOk: false, reason: 'process substitution detected', ...base });
  }
  if (cmd.includes('<<')) {
    return ShellAnalysisSchema.parse({ parseOk: false, reason: 'here-document syntax not analyzed by TS fallback', ...base });
  }

  const parsed = parseSinglePass(cmd);
  if (!parsed.parseOk) {
    return ShellAnalysisSchema.parse({ parseOk: false, reason: parsed.reason ?? 'parse failure', ...base });
  }

  base.controlOperators = parsed.operators.filter((op) => op !== '|');
  if (parsed.operators.some((o) => o === '&&' || o === '||' || o === ';')) riskSignals.push('compound_command');
  if (parsed.operators.some((o) => o === '&')) riskSignals.push('background_job');

  for (const seg of parsed.segments) {
    for (const r of seg.redirects) {
      base.redirectTargets.push(r.target);
      if (r.op.includes('>')) riskSignals.push('write_redirect');
    }

    const argv = [...seg.tokens];
    for (const t of argv) {
      if (t.startsWith('-') && t !== '-') base.flags.push(t);
    }

    let startIdx = 0;
    while (startIdx < argv.length && /^[A-Za-z_][A-Za-z0-9_]*=/.test(argv[startIdx])) startIdx++;
    if (startIdx > 0) riskSignals.push('env_assignment_prefix');

    const effectiveArgv = argv.slice(startIdx);
    if (effectiveArgv.length === 0) continue;

    const program = effectiveArgv[0];
    let subcommand: string | undefined;
    if (program === 'git' || program === 'npm' || program === 'pnpm' || program === 'glab' || program === 'gh') {
      subcommand = effectiveArgv.find((t, idx) => idx > 0 && !t.startsWith('-'));
      if (subcommand) riskSignals.push(`${program}:${subcommand}`);
      if (program === 'git' && subcommand === 'push' && (effectiveArgv.includes('--force') || effectiveArgv.includes('-f') || effectiveArgv.some((a) => a.startsWith('--force-with-lease') || a.startsWith('+')))) {
        riskSignals.push('git_force_push');
      }
      if (program === 'git' && (subcommand === 'clean' || subcommand === 'reset' || subcommand === 'rebase')) {
        if (subcommand === 'clean' || effectiveArgv.includes('--hard')) riskSignals.push(`git_${subcommand}`);
      }
    }
    if (program === 'rm' || DANGEROUS_PROGRAMS.has(program)) riskSignals.push(`dangerous_program:${program}`);
    if ((program === 'sh' || program === 'bash' || program === 'zsh') && effectiveArgv.includes('-c')) {
      riskSignals.push('shell_dash_c');
    }
    if (effectiveArgv.includes('--no-verify')) riskSignals.push('no_verify_flag');

    base.invocations.push({ program, argv: effectiveArgv, ...(subcommand ? { subcommand } : {}) });
  }

  for (const inv of base.invocations) {
    for (const a of inv.argv) {
      if (/^https?:\/\//.test(a)) base.networkUrls.push(a);
    }
  }
  for (const m of cmd.matchAll(/https?:\/\/[^\s'"`\\)<>]+/g)) {
    base.networkUrls.push(m[0]);
  }

  return ShellAnalysisSchema.parse({ parseOk: true, ...base, riskSignals: [...new Set(riskSignals)], networkUrls: [...new Set(base.networkUrls)] });
}

export class TsCommandAnalyzer implements CommandAnalyzer {
  analyze(cmd: string): ShellAnalysis {
    return analyzeShellCommand(cmd);
  }
}

export function createTsCommandAnalyzer(): CommandAnalyzer {
  return new TsCommandAnalyzer();
}
