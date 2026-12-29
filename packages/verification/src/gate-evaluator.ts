export interface GateUnmet {
  gateId: string;
  reason: string;
}

export interface GateEvaluationOutput {
  pass: boolean;
  verdict: 'pass' | 'fail' | 'inconclusive';
  unmet: GateUnmet[];
  staleEvidenceIds: string[];
}

export interface GatePolicyRule {
  allowFlakyPass?: boolean;
}

export interface GatePolicyLike {
  gates?: Record<string, GatePolicyRule | undefined> | Array<GatePolicyRule & { gateId?: string; id?: string }>;
  gateRules?: Array<GatePolicyRule & { gateId?: string; id?: string }>;
  allowFlakyPass?: boolean;
  [key: string]: unknown;
}

export interface EvaluateGatesInput {
  requiredGateIds: readonly string[];
  currentTreeHash: string;
  currentTreeHashRecheck?: string | null;
  evidences: readonly Record<string, unknown>[];
  blockingFindingsCount?: number | null;
  policy?: GatePolicyLike | null;
  now?: number;
}

function allowFlakyForGate(policy: GatePolicyLike | null | undefined, gateId: string): boolean {
  if (!policy) return false;
  if (isRecord(policy.gates)) {
    const g = policy.gates[gateId];
    if (isRecord(g) && g.allowFlakyPass === true) return true;
  }
  if (Array.isArray(policy.gates)) {
    for (const g of policy.gates) {
      if (isRecord(g) && (g.gateId === gateId || g.id === gateId) && g.allowFlakyPass === true) return true;
    }
  }
  if (Array.isArray(policy.gateRules)) {
    for (const g of policy.gateRules) {
      if (isRecord(g) && (g.gateId === gateId || g.id === gateId) && g.allowFlakyPass === true) return true;
    }
  }
  if (isRecord(policy[gateId])) {
    const g = policy[gateId] as Record<string, unknown>;
    if (g.allowFlakyPass === true) return true;
  }
  return false;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function evidenceMatchesGate(ev: Record<string, unknown>, gateId: string): boolean {
  if (typeof ev.gateId === 'string' && ev.gateId === gateId) return true;
  if ((ev.gateId === undefined || ev.gateId === null) && typeof ev.criterionId === 'string' && ev.criterionId === gateId) return true;
  return false;
}

function cmpEvidenceLatest(a: Record<string, unknown>, b: Record<string, unknown>): number {
  const ca = typeof a.createdAt === 'number' ? a.createdAt : 0;
  const cb = typeof b.createdAt === 'number' ? b.createdAt : 0;
  if (cb !== ca) return cb - ca;
  const ia = String(a.id ?? '');
  const ib = String(b.id ?? '');
  return ia < ib ? -1 : ia > ib ? 1 : 0;
}

/**
 * Deterministic pure GateEvaluator: invariant to permutations of `evidences` and free of wall-clock reads.
 */
export function evaluateGates(input: EvaluateGatesInput): GateEvaluationOutput {
  const currentTreeHash = typeof input.currentTreeHash === 'string' ? input.currentTreeHash : '';
  const required = [...new Set(input.requiredGateIds ?? [])].sort();
  const evidences = [...(input.evidences ?? [])];
  const policy = input.policy ?? undefined;
  const now = typeof input.now === 'number' ? input.now : 0;

  const unmetByGate = new Map<string, string>();
  const staleSet = new Set<string>();
  let globalFailReason: string | null = null;

  const setUnmet = (gateId: string, reason: string) => {
    if (!unmetByGate.has(gateId)) unmetByGate.set(gateId, reason);
  };

  if (!currentTreeHash) {
    globalFailReason = 'missing_current_tree_hash';
    for (const g of required) setUnmet(g, 'missing_current_tree_hash');
  }

  if (input.currentTreeHashRecheck !== undefined && input.currentTreeHashRecheck !== null) {
    if (input.currentTreeHashRecheck !== currentTreeHash) {
      globalFailReason = 'tree_hash_recheck_mismatch';
      unmetByGate.set('tree_hash_recheck', 'tree_hash_recheck_mismatch');
      for (const g of required) setUnmet(g, 'tree_hash_recheck_mismatch');
    }
  }

  const blocking = typeof input.blockingFindingsCount === 'number' ? input.blockingFindingsCount : 0;
  if (Number.isFinite(blocking) && blocking > 0) {
    unmetByGate.set('review_blocking_findings', `blocking_review_findings:${Math.floor(blocking)}`);
  }

  for (const gateId of required) {
    const candidates = evidences.filter((ev) => isRecord(ev) && evidenceMatchesGate(ev, gateId));
    if (candidates.length === 0) {
      setUnmet(gateId, 'no_evidence');
      continue;
    }

    for (const ev of candidates) {
      const treeHash = typeof ev.treeHash === 'string' ? ev.treeHash : '';
      const expired = typeof ev.expiresAt === 'number' && now > 0 && now >= ev.expiresAt;
      if ((currentTreeHash && treeHash !== currentTreeHash) || expired) {
        if (typeof ev.id === 'string' && ev.id) staleSet.add(ev.id);
      }
    }

    const sorted = [...candidates].sort(cmpEvidenceLatest);
    const latest = sorted[0];
    const evTree = typeof latest.treeHash === 'string' ? latest.treeHash : '';
    const expired = typeof latest.expiresAt === 'number' && now > 0 && now >= latest.expiresAt;

    if (currentTreeHash && evTree !== currentTreeHash) {
      setUnmet(gateId, 'stale_tree_hash');
      continue;
    }
    if (expired) {
      setUnmet(gateId, 'evidence_expired');
      continue;
    }

    const verdict = typeof latest.verdict === 'string' ? latest.verdict : 'unknown';
    if (verdict !== 'pass') {
      setUnmet(gateId, `evidence_verdict:${verdict}`);
      continue;
    }

    if (latest.originalFailureSeen === true && !allowFlakyForGate(policy, gateId)) {
      setUnmet(gateId, 'original_failure_seen_flaky_pass_disallowed');
      continue;
    }
  }

  const unmet: GateUnmet[] = [...unmetByGate.entries()]
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([gateId, reason]) => ({ gateId, reason }));

  const staleEvidenceIds = [...staleSet].sort();
  const pass = unmet.length === 0 && globalFailReason === null;
  return {
    pass,
    verdict: pass ? 'pass' : !currentTreeHash ? 'inconclusive' : 'fail',
    unmet,
    staleEvidenceIds,
  };
}
