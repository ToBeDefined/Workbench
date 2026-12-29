export interface ParallelWriteSubtask {
  id: string;
  contractFrozen?: boolean | undefined;
  contractsFrozen?: boolean | undefined;
  interfaceContractFrozen?: boolean | undefined;
  contract?: { frozen?: boolean | undefined } | string | undefined;
  ownsGlobs?: string[] | undefined;
  owns?: string[] | undefined;
  verifyCommand?: string | undefined;
  verify?: string | { command?: string | undefined } | undefined;
  verifyCommands?: string[] | undefined;
  worktreeIsolation?: string | undefined;
  workspaceMode?: string | undefined;
}

export interface ParallelWriteEligibility {
  allowed: boolean;
  ok: boolean;
  reasons: string[];
  conflicts: Array<{ subtaskA: string; subtaskB: string; globA: string; globB: string }>;
}

type SegToken =
  | { kind: 'lit'; ch: string }
  | { kind: 'any' }
  | { kind: 'star' }
  | { kind: 'class'; chars: Set<string>; negated: boolean };

function parseSegmentPattern(pat: string): SegToken[] {
  const tokens: SegToken[] = [];
  let i = 0;
  while (i < pat.length) {
    const c = pat[i];
    if (c === '\\' && i + 1 < pat.length) {
      tokens.push({ kind: 'lit', ch: pat[i + 1] });
      i += 2;
      continue;
    }
    if (c === '*') {
      tokens.push({ kind: 'star' });
      i += 1;
      continue;
    }
    if (c === '?') {
      tokens.push({ kind: 'any' });
      i += 1;
      continue;
    }
    if (c === '[') {
      const close = pat.indexOf(']', i + 1);
      if (close > i + 1) {
        let inner = pat.slice(i + 1, close);
        let negated = false;
        if (inner.startsWith('!') || inner.startsWith('^')) {
          negated = true;
          inner = inner.slice(1);
        }
        const chars = new Set<string>();
        for (let k = 0; k < inner.length; k++) {
          if (k + 2 < inner.length && inner[k + 1] === '-') {
            const from = inner.charCodeAt(k);
            const to = inner.charCodeAt(k + 2);
            for (let cc = from; cc <= to; cc++) chars.add(String.fromCharCode(cc));
            k += 2;
          } else {
            chars.add(inner[k]);
          }
        }
        tokens.push({ kind: 'class', chars, negated });
        i = close + 1;
        continue;
      }
    }
    tokens.push({ kind: 'lit', ch: c });
    i += 1;
  }
  return tokens;
}

function closure(tokens: SegToken[], pos: number): Set<number> {
  const out = new Set<number>([pos]);
  const stack = [pos];
  while (stack.length > 0) {
    const p = stack.pop()!;
    if (p < tokens.length && tokens[p].kind === 'star' && !out.has(p + 1)) {
      out.add(p + 1);
      stack.push(p + 1);
    }
  }
  return out;
}

function advance(tokens: SegToken[], positions: Set<number>, ch: string): Set<number> {
  const raw = new Set<number>();
  for (const p of positions) {
    if (p >= tokens.length) continue;
    const t = tokens[p];
    if (t.kind === 'star') raw.add(p);
    else if (t.kind === 'any') raw.add(p + 1);
    else if (t.kind === 'lit' && t.ch === ch) raw.add(p + 1);
    else if (t.kind === 'class' && (t.negated ? !t.chars.has(ch) : t.chars.has(ch))) raw.add(p + 1);
  }
  const result = new Set<number>();
  for (const p of raw) for (const q of closure(tokens, p)) result.add(q);
  return result;
}

function expandBraces(pattern: string): string[] {
  const open = pattern.indexOf('{');
  if (open < 0) return [pattern];
  const close = pattern.indexOf('}', open + 1);
  if (close < 0) return [pattern];
  const before = pattern.slice(0, open);
  const after = pattern.slice(close + 1);
  const parts = pattern.slice(open + 1, close).split(',');
  const out: string[] = [];
  for (const part of parts) {
    for (const sub of expandBraces(`${before}${part}${after}`)) {
      out.push(sub);
      if (out.length >= 64) return out;
    }
  }
  return out;
}

export function segmentPatternsOverlap(a: string, b: string): boolean {
  if (a === b) return true;
  const ta = parseSegmentPattern(a);
  const tb = parseSegmentPattern(b);
  const alphabet = new Set<string>(['a', 'b', 'x', '0', '.', '-', '_', 'Z']);
  for (const t of [...ta, ...tb]) {
    if (t.kind === 'lit') alphabet.add(t.ch);
    if (t.kind === 'class') for (const ch of t.chars) alphabet.add(ch);
  }
  const chars = [...alphabet];

  const keyOf = (s: Set<number>) => [...s].sort((x, y) => x - y).join(',');
  const startA = closure(ta, 0);
  const startB = closure(tb, 0);
  const startKey = `${keyOf(startA)}|${keyOf(startB)}`;
  const visited = new Set<string>([startKey]);
  const queue: Array<[Set<number>, Set<number>]> = [[startA, startB]];

  while (queue.length > 0) {
    const [sa, sb] = queue.shift()!;
    if (sa.has(ta.length) && sb.has(tb.length)) return true;
    for (const ch of chars) {
      const na = advance(ta, sa, ch);
      if (na.size === 0) continue;
      const nb = advance(tb, sb, ch);
      if (nb.size === 0) continue;
      const k = `${keyOf(na)}|${keyOf(nb)}`;
      if (!visited.has(k)) {
        visited.add(k);
        queue.push([na, nb]);
      }
    }
  }
  return false;
}

function normalizeGlob(g: string): string {
  let s = g.trim().replace(/\\/g, '/');
  while (s.startsWith('./')) s = s.slice(2);
  return s.replace(/^\/+/, '').replace(/\/+$/, '');
}

export function singleGlobPairOverlap(rawA: string, rawB: string): boolean {
  const listA = expandBraces(normalizeGlob(rawA));
  const listB = expandBraces(normalizeGlob(rawB));
  for (const ga of listA) {
    for (const gb of listB) {
      const t1 = ga === '' ? [] : ga.split('/');
      const t2 = gb === '' ? [] : gb.split('/');
      const memo = new Map<string, boolean>();
      const solve = (i: number, j: number): boolean => {
        const k = `${i},${j}`;
        const cached = memo.get(k);
        if (cached !== undefined) return cached;
        let ans: boolean;
        if (i === t1.length && j === t2.length) ans = true;
        else if (i < t1.length && t1[i] === '**') {
          ans = solve(i + 1, j) || (j < t2.length && solve(i, j + 1));
        } else if (j < t2.length && t2[j] === '**') {
          ans = solve(i, j + 1) || (i < t1.length && solve(i + 1, j));
        } else if (i === t1.length || j === t2.length) {
          ans = false;
        } else {
          ans = segmentPatternsOverlap(t1[i], t2[j]) && solve(i + 1, j + 1);
        }
        memo.set(k, ans);
        return ans;
      };
      if (solve(0, 0)) return true;
    }
  }
  return false;
}

export function globsOverlap(globA: string, globB: string): boolean {
  return singleGlobPairOverlap(globA, globB);
}

function ownsOf(s: ParallelWriteSubtask): string[] {
  const raw = s.ownsGlobs ?? s.owns ?? [];
  return raw.map((g) => g.trim()).filter(Boolean);
}

function hasIndependentVerify(s: ParallelWriteSubtask): boolean {
  if (typeof s.verifyCommand === 'string' && s.verifyCommand.trim() !== '') return true;
  if (typeof s.verify === 'string' && s.verify.trim() !== '') return true;
  if (s.verify && typeof s.verify === 'object' && typeof s.verify.command === 'string' && s.verify.command.trim() !== '') return true;
  if (Array.isArray(s.verifyCommands) && s.verifyCommands.some((c) => typeof c === 'string' && c.trim() !== '')) return true;
  return false;
}

function isContractFrozen(s: ParallelWriteSubtask): boolean {
  if (s.contractFrozen === true || s.contractsFrozen === true || s.interfaceContractFrozen === true) return true;
  if (s.contract && typeof s.contract === 'object' && s.contract.frozen === true) return true;
  return false;
}

export function evaluateParallelWrites(subtasks: readonly ParallelWriteSubtask[]): ParallelWriteEligibility {
  const reasons: string[] = [];
  const conflicts: ParallelWriteEligibility['conflicts'] = [];

  if (subtasks.length < 2) reasons.push('parallel_write_requires_at_least_two_subtasks');

  const seenIds = new Set<string>();
  for (const s of subtasks) {
    if (!s.id || seenIds.has(s.id)) reasons.push(`duplicate_or_missing_subtask_id:${s.id || '<empty>'}`);
    seenIds.add(s.id);
    if (!isContractFrozen(s)) reasons.push(`${s.id}:interface_contract_not_frozen`);
    if (s.worktreeIsolation !== 'required') reasons.push(`${s.id}:worktreeIsolation_must_be_required`);
    if (!hasIndependentVerify(s)) reasons.push(`${s.id}:missing_independent_verify_command`);
    const globs = ownsOf(s);
    if (globs.length === 0) reasons.push(`${s.id}:ownsGlobs_empty`);
  }

  for (let i = 0; i < subtasks.length; i++) {
    for (let j = i + 1; j < subtasks.length; j++) {
      const a = subtasks[i];
      const b = subtasks[j];
      for (const ga of ownsOf(a)) {
        for (const gb of ownsOf(b)) {
          if (singleGlobPairOverlap(ga, gb)) {
            conflicts.push({ subtaskA: a.id, subtaskB: b.id, globA: ga, globB: gb });
            reasons.push(`owns_overlap:${a.id}(${ga})<->${b.id}(${gb})`);
          }
        }
      }
    }
  }

  return { allowed: reasons.length === 0, ok: reasons.length === 0, reasons, conflicts };
}

export function canParallelizeWrites(subtasks: readonly ParallelWriteSubtask[]): boolean {
  return evaluateParallelWrites(subtasks).allowed;
}
