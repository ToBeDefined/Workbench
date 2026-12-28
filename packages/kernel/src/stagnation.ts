export interface RoundHistoryItem {
  round: number;
  treeHash?: string;
  failureSignature?: string;
  passedCount: number;
  failedCount: number;
  diffLines?: number;
}

export type StagnationAction = 'none' | 'change_strategy' | 'advisory_consult' | 'rollback_best' | 'escalate_human';

export interface StagnationResult {
  stagnated: boolean;
  signals: string[];
  recommendedAction: StagnationAction;
  bestRoundIndex: number;
}

export function scoreRound(r: RoundHistoryItem): number {
  const base = r.passedCount * 100 - r.failedCount * 100;
  const cleanBonus = r.passedCount > 0 && r.failedCount === 0 ? 1_000 : 0;
  const diffPenalty = Math.round((r.diffLines ?? 0) * 0.01 * 100) / 100;
  return base + cleanBonus - diffPenalty;
}

export function selectBestRoundIndex(rounds: readonly RoundHistoryItem[]): number {
  if (rounds.length === 0) return -1;
  let bestIdx = 0;
  let bestScore = scoreRound(rounds[0]!);
  for (let i = 1; i < rounds.length; i++) {
    const s = scoreRound(rounds[i]!);
    if (s > bestScore) {
      bestScore = s;
      bestIdx = i;
    }
  }
  return bestIdx;
}

function allNonEmptyEqual(values: Array<string | undefined>): boolean {
  if (values.length === 0 || values.some((v) => typeof v !== 'string' || v.length === 0)) return false;
  return values.every((v) => v === values[0]);
}

export function detectStagnation(rounds: readonly RoundHistoryItem[]): StagnationResult {
  const n = rounds.length;
  const bestRoundIndex = selectBestRoundIndex(rounds);
  if (n === 0) {
    return { stagnated: false, signals: [], recommendedAction: 'none', bestRoundIndex };
  }

  const signals: string[] = [];
  const last3 = rounds.slice(-3);

  if (n >= 3 && last3.every((r) => r.failedCount > 0) && allNonEmptyEqual(last3.map((r) => r.failureSignature))) {
    signals.push('repeated_failure_signature');
  }
  if (n >= 3 && allNonEmptyEqual(last3.map((r) => r.treeHash))) {
    signals.push('no_diff_progress');
  }

  if (n >= 4) {
    const last4 = rounds.slice(-4).map((r) => r.treeHash);
    if (
      last4.every((t) => typeof t === 'string' && t.length > 0) &&
      last4[0] === last4[2] &&
      last4[1] === last4[3] &&
      last4[0] !== last4[1]
    ) {
      signals.push('ping_pong_cycle');
    }
  }

  if (n >= 6) {
    const last6 = rounds.slice(-6).map((r) => r.treeHash);
    if (
      last6.every((t) => typeof t === 'string' && t.length > 0) &&
      last6[0] === last6[3] &&
      last6[1] === last6[4] &&
      last6[2] === last6[5] &&
      (last6[0] !== last6[1] || last6[1] !== last6[2])
    ) {
      if (!signals.includes('ping_pong_cycle')) signals.push('ping_pong_cycle');
    }
  }

  if (n >= 4) {
    const last3Failed = last3.map((r) => r.failedCount);
    if (last3Failed[0]! < last3Failed[1]! && last3Failed[1]! < last3Failed[2]!) {
      signals.push('worsening_regressions');
    }
  }

  let recommendedAction: StagnationAction = 'none';
  if (signals.includes('ping_pong_cycle') || signals.includes('worsening_regressions')) {
    recommendedAction = 'rollback_best';
  } else if (signals.includes('repeated_failure_signature')) {
    recommendedAction = 'advisory_consult';
  } else if (signals.includes('no_diff_progress')) {
    recommendedAction = 'change_strategy';
  }

  return {
    stagnated: signals.length > 0,
    signals: signals.sort(),
    recommendedAction,
    bestRoundIndex,
  };
}
