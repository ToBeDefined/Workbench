export type ReviewSeverity = 'P0' | 'P1' | 'P2' | 'P3';

export interface ReviewFindingInput {
  id?: string | undefined;
  findingId?: string | undefined;
  file?: string | undefined;
  path?: string | undefined;
  line?: number | undefined;
  severity?: string | undefined;
  category?: string | undefined;
  criterion?: string | undefined;
  criterionId?: string | undefined;
  summary?: string | undefined;
  title?: string | undefined;
  message?: string | undefined;
  blocking?: boolean | undefined;
  isNewRegression?: boolean | undefined;
  isDirectRegression?: boolean | undefined;
  isRecheck?: boolean | undefined;
  isExisting?: boolean | undefined;
  introducedInRound?: number | undefined;
  status?: 'open' | 'fixed' | 'verified' | 'wontfix' | 'stale' | string | undefined;
}

export interface NormalizedReviewFinding {
  id: string;
  findingId?: string | undefined;
  file: string;
  line?: number | undefined;
  severity: ReviewSeverity;
  category: string;
  criterion?: string | undefined;
  summary: string;
  signature: string;
  isBlocking: boolean;
  isDirectRegression: boolean;
  isRecheck: boolean;
  isExisting: boolean;
  taggedAsDirectRegression: boolean;
  introducedInRound?: number | undefined;
  status: string;
  action: 'repair' | 'recheck' | 'non_blocking' | 'deferred_new_issue' | 'filtered_unsupported';
  reason: string;
}

export interface ReviewEvaluationOptions {
  priorFindings?: Iterable<ReviewFindingInput | NormalizedReviewFinding> | undefined;
}

export interface ReviewEvaluationResult {
  round: number;
  requiresRepair: boolean;
  shouldRepair: boolean;
  converge: boolean;
  verdict: 'converged' | 'repair_required';
  blocking: NormalizedReviewFinding[];
  blockingFindings: NormalizedReviewFinding[];
  active: NormalizedReviewFinding[];
  rechecked: NormalizedReviewFinding[];
  nonBlocking: NormalizedReviewFinding[];
  deferred: NormalizedReviewFinding[];
  dropped: Array<{ finding: NormalizedReviewFinding; reason: string }>;
  deduplicatedCount: number;
  nextPriorFindings: NormalizedReviewFinding[];
}

const OBJECTIVE_CATEGORIES = new Set([
  'correctness',
  'bug',
  'security',
  'crash',
  'data_loss',
  'data_corruption',
  'regression',
  'build_failure',
  'test_failure',
  'type_error',
  'memory_leak',
  'leak',
  'race_condition',
  'deadlock',
  'concurrency',
  'api_contract',
  'contract',
  'performance_regression',
  'accessibility_violation',
]);

const POLISH_CATEGORIES = new Set(['style', 'aesthetic', 'naming', 'formatting', 'nit', 'nitpick', 'subjective', 'taste']);

function normText(s: string): string {
  return s
    .toLowerCase()
    .replace(/\bline\s+\d+\b/g, ' ')
    .replace(/:\d+(:\d+)?/g, ' ')
    .replace(/0x[0-9a-f]+/g, ' ')
    .replace(/[^a-z0-9一-龥]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
    .replace(/\b(at|in|on)$/g, '')
    .trim();
}

export function normalizeIssueSummary(summary: string): string {
  return normText(summary);
}

export function normalizeSeverity(raw: string | undefined): ReviewSeverity {
  const v = (raw ?? 'P2').trim().toUpperCase();
  if (v === 'P0' || v === 'P1' || v === 'P2' || v === 'P3') return v;
  if (v === 'CRITICAL' || v === 'BLOCKER') return 'P0';
  if (v === 'HIGH') return 'P1';
  if (v === 'MEDIUM') return 'P2';
  return 'P3';
}

export function computeFindingSignature(f: { file: string; category: string; summary: string }): string {
  return `${f.file.trim().replace(/\\/g, '/')}::${f.category.toLowerCase().trim()}::${normText(f.summary)}`;
}

export function normalizeReviewFinding(input: ReviewFindingInput): NormalizedReviewFinding {
  const file = (input.file ?? input.path ?? 'unknown').trim();
  const category = (input.category ?? '').trim().toLowerCase();
  const summary = (input.summary ?? input.title ?? input.message ?? '').trim();
  const criterionRaw = input.criterion ?? input.criterionId;
  const criterion = criterionRaw && criterionRaw.trim() !== '' ? criterionRaw.trim() : undefined;
  const severity = normalizeSeverity(input.severity);
  const signature = computeFindingSignature({ file, category, summary });
  const isDirectRegression = Boolean(input.isDirectRegression || input.isNewRegression || category === 'regression');
  const isRecheck = Boolean(input.isRecheck || input.findingId);
  const isExisting = Boolean(
    input.isExisting ||
      isRecheck ||
      (input.introducedInRound !== undefined && input.introducedInRound !== null) ||
      (input.status && input.status !== 'new'),
  );
  const out: NormalizedReviewFinding = {
    id: input.id ?? input.findingId ?? signature,
    file,
    severity,
    category,
    summary,
    signature,
    isBlocking: false,
    isDirectRegression,
    isRecheck,
    isExisting,
    taggedAsDirectRegression: false,
    status: input.status ?? 'open',
    action: 'non_blocking',
    reason: '',
  };
  if (input.findingId !== undefined) out.findingId = input.findingId;
  if (input.line !== undefined) out.line = input.line;
  if (criterion !== undefined) out.criterion = criterion;
  if (input.introducedInRound !== undefined) out.introducedInRound = input.introducedInRound;
  return out;
}

export function normalizeReviewFindings(inputs: Iterable<ReviewFindingInput>): NormalizedReviewFinding[] {
  const bySig = new Map<string, NormalizedReviewFinding>();
  let order = 0;
  const orderMap = new Map<string, number>();
  for (const raw of inputs) {
    const n = normalizeReviewFinding(raw);
    const prev = bySig.get(n.signature);
    if (!prev) {
      bySig.set(n.signature, n);
      orderMap.set(n.signature, order++);
    } else {
      // Merge complementary metadata when duplicates cluster under one signature.
      if (!prev.criterion && n.criterion) prev.criterion = n.criterion;
      if (!prev.findingId && n.findingId) prev.findingId = n.findingId;
      if (prev.severity === 'P3' && n.severity !== 'P3') prev.severity = n.severity;
      if (n.isDirectRegression) prev.isDirectRegression = true;
      if (n.isRecheck) prev.isRecheck = true;
      if (n.isExisting) prev.isExisting = true;
      if (raw.blocking === true) prev.isBlocking = true;
    }
    if (raw.blocking === true) bySig.get(n.signature)!.isBlocking = true;
  }
  return [...bySig.values()].sort((a, b) => orderMap.get(a.signature)! - orderMap.get(b.signature)!);
}

export function evaluateReviewFindings(
  findings: Iterable<ReviewFindingInput>,
  round: number,
  options: ReviewEvaluationOptions = {},
): ReviewEvaluationResult {
  const effRound = Math.max(1, Math.floor(round));
  const rawList = [...findings];

  const normalized = normalizeReviewFindings(rawList);
  const priorIds = new Set<string>();
  const priorSigs = new Set<string>();
  if (options.priorFindings) {
    for (const p of options.priorFindings) {
      const pn = 'signature' in p && typeof p.signature === 'string' ? (p as NormalizedReviewFinding) : normalizeReviewFinding(p);
      priorIds.add(pn.id);
      priorIds.add(pn.signature);
      if (pn.findingId) priorIds.add(pn.findingId);
      priorSigs.add(pn.signature);
    }
  }

  const blocking: NormalizedReviewFinding[] = [];
  const active: NormalizedReviewFinding[] = [];
  const rechecked: NormalizedReviewFinding[] = [];
  const nonBlocking: NormalizedReviewFinding[] = [];
  const deferred: NormalizedReviewFinding[] = [];
  const dropped: Array<{ finding: NormalizedReviewFinding; reason: string }> = [];

  for (const f of normalized) {
    const hasCriterion = Boolean(f.criterion);
    const hasObjectiveCategory = OBJECTIVE_CATEGORIES.has(f.category);
    const hasSupport = hasCriterion || hasObjectiveCategory || f.isDirectRegression;
    const isPolish = f.severity === 'P3' || (POLISH_CATEGORIES.has(f.category) && !hasCriterion);
    const knownExisting =
      f.isExisting ||
      (f.findingId !== undefined && (priorIds.has(f.findingId) || priorIds.size === 0 || Boolean(f.status))) ||
      priorSigs.has(f.signature) ||
      (f.introducedInRound !== undefined && f.introducedInRound < effRound) ||
      priorIds.has(f.id) ||
      priorIds.has(f.signature);

    if (f.status === 'fixed' || f.status === 'verified' || f.status === 'wontfix') {
      f.action = 'recheck';
      f.reason = `status_${f.status}`;
      f.isBlocking = false;
      rechecked.push(f);
      continue;
    }

    // Unsubstantiated non-blocking opinions never force a repair cycle.
    if (!hasSupport) {
      f.action = 'filtered_unsupported';
      f.isBlocking = false;
      f.reason = 'no_criterion_or_objective_category';
      dropped.push({ finding: f, reason: f.reason });
      nonBlocking.push(f);
      continue;
    }

    if (isPolish && !(f.isDirectRegression && hasSupport)) {
      f.action = 'non_blocking';
      f.isBlocking = false;
      f.reason = 'polish_or_p3_non_blocking';
      nonBlocking.push(f);
      continue;
    }

    if (effRound >= 2 && !knownExisting && !f.isDirectRegression) {
      f.action = 'deferred_new_issue';
      f.isBlocking = false;
      f.reason = 'late_round_new_non_regression_deferred';
      deferred.push(f);
      nonBlocking.push(f);
      continue;
    }

    const severityEligible = f.severity === 'P0' || f.severity === 'P1' || f.severity === 'P2' || f.isDirectRegression;
    if (!severityEligible) {
      f.action = 'non_blocking';
      f.isBlocking = false;
      f.reason = 'severity_non_blocking';
      nonBlocking.push(f);
      continue;
    }

    if (f.isDirectRegression) f.taggedAsDirectRegression = true;
    f.isBlocking = true;
    if (effRound >= 2 && !knownExisting && f.isDirectRegression) {
      f.action = 'repair';
      f.reason = 'new_direct_regression_tagged';
    } else if (effRound >= 2 && knownExisting) {
      f.action = 'repair';
      f.reason = 'existing_finding_still_open';
      rechecked.push(f);
    } else {
      f.action = 'repair';
      f.reason = f.isDirectRegression ? 'direct_regression' : 'evidence_backed_blocking';
    }
    blocking.push(f);
    active.push(f);
  }

  const requiresRepair = blocking.length > 0;
  return {
    round: effRound,
    requiresRepair,
    shouldRepair: requiresRepair,
    converge: !requiresRepair,
    verdict: requiresRepair ? 'repair_required' : 'converged',
    blocking,
    blockingFindings: blocking,
    active,
    rechecked,
    nonBlocking,
    deferred,
    dropped,
    deduplicatedCount: rawList.length - normalized.length,
    nextPriorFindings: [...active, ...deferred, ...nonBlocking],
  };
}
