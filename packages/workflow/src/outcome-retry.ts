export const OUTCOME_REPORT_TOOL = 'wb_outcome_report';

export interface OutcomeRetryPolicyOptions {
  maxFollowUps?: number | undefined;
  maxInvalidOutcomeRetries?: number | undefined;
}

export interface InvalidOutcomeRejection {
  action: 'retry' | 'exhausted';
  attemptId: string;
  outcome: string;
  retriesUsed: number;
  remaining: number;
  followUpPrompt?: string;
}

export interface MissingOutcomeDecision {
  action: 'accept_candidate' | 'follow_up' | 'exhausted';
  candidate?: string | undefined;
  followUpCount: number;
  followUpPrompt?: string | undefined;
  reason: string;
}

interface AttemptOutcomeRetryState {
  attemptId: string;
  invalidCount: number;
  followUpsSent: number;
  exhausted: boolean;
  rejectedOutcomes: string[];
}

function canonicalDeclared(candidate: string, declaredOutcomes: readonly string[]): string | undefined {
  const trimmed = candidate.trim().replace(/^['"`]+|['"`]+$/g, '');
  if (declaredOutcomes.includes(trimmed)) return trimmed;
  const lower = trimmed.toLowerCase();
  return declaredOutcomes.find((o) => o.toLowerCase() === lower);
}

export function isDeclaredOutcome(candidate: string, declaredOutcomes: readonly string[]): boolean {
  return declaredOutcomes.length === 0 || canonicalDeclared(candidate, declaredOutcomes) !== undefined;
}

export function extractOutcomeCandidate(text: string | undefined | null, declaredOutcomes: readonly string[]): string | undefined {
  if (!text || text.trim() === '') return undefined;
  const explicitPatterns = [
    /"outcome"\s*:\s*"([^"]+)"/g,
    /\boutcome\s*[:=]\s*["'`]?([A-Za-z0-9_.:-]+)["'`]?/gi,
  ];
  for (const re of explicitPatterns) {
    for (const m of text.matchAll(re)) {
      const matched = canonicalDeclared(m[1], declaredOutcomes);
      if (matched) return matched;
    }
  }
  // Only implicit natural-language matching when candidate appears unambiguously as a declared token.
  if (declaredOutcomes.length === 0) return undefined;
  const lowerText = text.toLowerCase();
  const hits = new Set<string>();
  for (const o of declaredOutcomes) {
    const esc = o.toLowerCase().replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const re = new RegExp(`(^|[^a-z0-9_])${esc}($|[^a-z0-9_])`, 'i');
    if (re.test(lowerText)) hits.add(o);
  }
  return hits.size === 1 ? [...hits][0] : undefined;
}

export function buildOutcomeFollowUpPrompt(
  declaredOutcomes: readonly string[],
  reason: 'invalid_outcome' | 'missing_outcome',
  invalidValue?: string,
): string {
  const list = declaredOutcomes.length > 0 ? declaredOutcomes.join(', ') : 'pass, fail';
  const prefix = reason === 'invalid_outcome'
    ? `Outcome "${invalidValue ?? ''}" was rejected because it is not declared.`
    : `No outcome was reported after turn settle.`;
  return `${prefix} Call ${OUTCOME_REPORT_TOOL} now with JSON {"outcome": one of [${list}], "output": optional object}. Do not reply with prose only.`;
}

export function fallbackFailureOutcome(declaredOutcomes: readonly string[]): string {
  for (const pref of ['fail', 'failed', 'error', 'timeout']) {
    const found = declaredOutcomes.find((o) => o.toLowerCase() === pref);
    if (found) return found;
  }
  return declaredOutcomes[0] ?? 'fail';
}

export class OutcomeRetryTracker {
  private readonly maxFollowUps: number;
  private readonly maxInvalidOutcomeRetries: number;
  private readonly byAttempt = new Map<string, AttemptOutcomeRetryState>();

  constructor(opts: OutcomeRetryPolicyOptions = {}) {
    this.maxFollowUps = Math.max(0, opts.maxFollowUps ?? 2);
    this.maxInvalidOutcomeRetries = Math.max(0, opts.maxInvalidOutcomeRetries ?? 2);
  }

  private ensure(attemptId: string): AttemptOutcomeRetryState {
    let s = this.byAttempt.get(attemptId);
    if (!s) {
      s = { attemptId, invalidCount: 0, followUpsSent: 0, exhausted: false, rejectedOutcomes: [] };
      this.byAttempt.set(attemptId, s);
    }
    return s;
  }

  rejectInvalidOutcome(
    attemptId: string,
    outcome: string,
    declaredOutcomes: readonly string[],
  ): InvalidOutcomeRejection {
    const s = this.ensure(attemptId);
    s.invalidCount += 1;
    s.rejectedOutcomes.push(outcome);
    if (s.invalidCount > this.maxInvalidOutcomeRetries) {
      s.exhausted = true;
      return { action: 'exhausted', attemptId, outcome, retriesUsed: s.invalidCount, remaining: 0 };
    }
    const remaining = this.maxInvalidOutcomeRetries - s.invalidCount + 1;
    return {
      action: 'retry',
      attemptId,
      outcome,
      retriesUsed: s.invalidCount,
      remaining: Math.max(0, remaining - 1),
      followUpPrompt: buildOutcomeFollowUpPrompt(declaredOutcomes, 'invalid_outcome', outcome),
    };
  }

  recordMissingOutcome(
    attemptId: string,
    declaredOutcomes: readonly string[],
    opts: { lastReply?: string | undefined; allowImplicit?: boolean | undefined } = {},
  ): MissingOutcomeDecision {
    const s = this.ensure(attemptId);
    if (s.exhausted) {
      return { action: 'exhausted', followUpCount: s.followUpsSent, reason: 'already_exhausted' };
    }
    if (opts.allowImplicit && opts.lastReply) {
      const candidate = extractOutcomeCandidate(opts.lastReply, declaredOutcomes);
      if (candidate !== undefined) {
        return { action: 'accept_candidate', candidate, followUpCount: s.followUpsSent, reason: 'implicit_candidate_accepted' };
      }
    }
    if (s.followUpsSent < this.maxFollowUps) {
      s.followUpsSent += 1;
      return {
        action: 'follow_up',
        followUpCount: s.followUpsSent,
        followUpPrompt: buildOutcomeFollowUpPrompt(declaredOutcomes, 'missing_outcome'),
        reason: 'compact_wboutcome_followup',
      };
    }
    s.exhausted = true;
    return { action: 'exhausted', followUpCount: s.followUpsSent, reason: 'max_followups_exceeded' };
  }

  clear(attemptId: string): void {
    this.byAttempt.delete(attemptId);
  }

  snapshot(): Record<string, { invalidCount: number; followUpsSent: number; exhausted: boolean; rejectedOutcomes: string[] }> {
    const out: Record<string, { invalidCount: number; followUpsSent: number; exhausted: boolean; rejectedOutcomes: string[] }> = {};
    for (const [k, v] of this.byAttempt) {
      out[k] = { invalidCount: v.invalidCount, followUpsSent: v.followUpsSent, exhausted: v.exhausted, rejectedOutcomes: [...v.rejectedOutcomes] };
    }
    return out;
  }
}
