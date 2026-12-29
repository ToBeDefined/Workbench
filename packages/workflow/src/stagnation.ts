import crypto from 'node:crypto';

export interface StagnationRound {
  treeHash?: string | undefined;
  failureSignatureSetHash?: string | undefined;
  failureCount?: number | undefined;
  failureCountOrErrors?: number | undefined;
  uiFingerprint?: string | undefined;
  uiChanged?: boolean | undefined;
  toolCalls?: Array<{ toolName: string; argsHash?: string; args?: unknown }> | undefined;
}

export interface StagnationSignal {
  type: 'tree_hash_unchanged' | 'tree_hash_oscillation' | 'failure_signature_unchanged' | 'tool_repeat' | 'ui_fingerprint_unchanged';
  evidence: string;
  window: unknown;
}

export interface StagnationThresholds {
  unchangedTreeMinRounds?: number | undefined;
  failureSignatureMinRounds?: number | undefined;
  toolWindowSize?: number | undefined;
  toolRepeatThreshold?: number | undefined;
  uiUnchangedMinSteps?: number | undefined;
}

export interface StagnationReport {
  stagnant: boolean;
  signals: StagnationSignal[];
  signalTypes: string[];
  windowSize: number;
  suggestedLadderLevel: 0 | 1 | 2 | 3 | 4;
}

function canonicalize(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(canonicalize);
  if (v && typeof v === 'object') {
    const out: Record<string, unknown> = {};
    for (const k of Object.keys(v as Record<string, unknown>).sort()) {
      const val = (v as Record<string, unknown>)[k];
      if (val !== undefined) out[k] = canonicalize(val);
    }
    return out;
  }
  if (typeof v === 'string') return v.replace(/\s+/g, ' ').trim().replace(/^\.\//, '');
  return v;
}

export function canonicalArgsHash(args: unknown): string {
  const json = JSON.stringify(canonicalize(args ?? {}));
  return crypto.createHash('sha256').update(json).digest('hex').slice(0, 32);
}

export function detectStagnation(roundsInput: readonly StagnationRound[], thresholds: StagnationThresholds = {}): StagnationReport {
  const rounds = [...roundsInput].slice(-32);
  const signals: StagnationSignal[] = [];
  if (rounds.length === 0) return { stagnant: false, signals, signalTypes: [], windowSize: 0, suggestedLadderLevel: 0 };

  const treeHashes = rounds.map((r) => r.treeHash).filter((t): t is string => typeof t === 'string' && t.length > 0);

  // 1. TreeHash unchanged streak (excluding pure test runs is caller's annotation via toolCalls? Card explicitly detects unchanged treeHash).
  const lastTree = treeHashes[treeHashes.length - 1];
  let unchangedRun = 0;
  if (lastTree !== undefined) {
    for (let i = treeHashes.length - 1; i >= 0 && treeHashes[i] === lastTree; i--) unchangedRun += 1;
  }
  const unchangedMin = Math.max(2, thresholds.unchangedTreeMinRounds ?? 2);
  if (lastTree !== undefined && unchangedRun >= unchangedMin) {
    signals.push({
      type: 'tree_hash_unchanged',
      evidence: `treeHash ${lastTree.slice(0, 12)} unchanged for ${unchangedRun} consecutive rounds`,
      window: { treeHash: lastTree, consecutiveRounds: unchangedRun },
    });
  }

  // 2. Last 6 treeHashes A<->B oscillation ring.
  const recent6 = treeHashes.slice(-6);
  if (recent6.length >= 4) {
    const distinct = [...new Set(recent6)];
    if (distinct.length === 2) {
      let period2 = true;
      for (let i = 0; i + 2 < recent6.length; i++) if (recent6[i] !== recent6[i + 2]) period2 = false;
      if (period2) {
        signals.push({
          type: 'tree_hash_oscillation',
          evidence: `A<->B treeHash oscillation detected in last ${recent6.length} hashes: ${recent6.map((h) => h.slice(0, 6)).join('->')}`,
          window: recent6,
        });
      }
    }
  }

  // 3. failureSignatureSetHash unchanged with non-decreasing failure count.
  const fHashes = rounds.map((r) => r.failureSignatureSetHash).filter((h): h is string => typeof h === 'string' && h.length > 0);
  const lastF = fHashes[fHashes.length - 1];
  let fRun = 0;
  if (lastF !== undefined) {
    for (let i = fHashes.length - 1; i >= 0 && fHashes[i] === lastF; i--) fRun += 1;
  }
  const fMin = Math.max(2, thresholds.failureSignatureMinRounds ?? 2);
  if (lastF !== undefined && fRun >= fMin) {
    const fCounts = rounds
      .filter((r) => r.failureSignatureSetHash !== undefined)
      .map((r) => r.failureCount ?? r.failureCountOrErrors);
    let nonDecreasing = true;
    for (let i = Math.max(1, fCounts.length - fRun); i < fCounts.length; i++) {
      const prev = fCounts[i - 1];
      const cur = fCounts[i];
      if (prev !== undefined && cur !== undefined && cur < prev) nonDecreasing = false;
    }
    if (nonDecreasing) {
      signals.push({
        type: 'failure_signature_unchanged',
        evidence: `failureSignatureSetHash ${lastF.slice(0, 12)} unchanged for ${fRun} rounds without failure count decrease`,
        window: { failureSignatureSetHash: lastF, rounds: fRun, failureCounts: fCounts.slice(-fRun) },
      });
    }
  }

  // 4. Normalized (toolName, argsHash) repetition in sliding window.
  const flatTools: Array<{ toolName: string; argsHash: string }> = [];
  for (const r of rounds) {
    for (const tc of r.toolCalls ?? []) {
      flatTools.push({ toolName: String(tc.toolName), argsHash: tc.argsHash ?? canonicalArgsHash(tc.args ?? {}) });
    }
  }
  const toolWindow = flatTools.slice(-Math.max(4, thresholds.toolWindowSize ?? 20));
  const toolThreshold = Math.max(2, thresholds.toolRepeatThreshold ?? 4);
  const counts = new Map<string, number>();
  let maxTool = 0;
  let maxToolKey = '';
  for (const t of toolWindow) {
    const k = `${t.toolName}:${t.argsHash}`;
    const c = (counts.get(k) ?? 0) + 1;
    counts.set(k, c);
    if (c > maxTool) { maxTool = c; maxToolKey = k; }
  }
  if (maxTool >= toolThreshold) {
    signals.push({
      type: 'tool_repeat',
      evidence: `normalized tool call '${maxToolKey.slice(0, 48)}' repeated ${maxTool} times in last ${toolWindow.length} calls`,
      window: { toolKey: maxToolKey, repeats: maxTool, windowSize: toolWindow.length },
    });
  }

  // 5. UI fingerprint unchanged streak or repeated changed:false.
  const uiFps = rounds.map((r) => r.uiFingerprint).filter((f): f is string => typeof f === 'string' && f.length > 0);
  const lastUi = uiFps[uiFps.length - 1];
  let uiRun = 0;
  if (lastUi !== undefined) for (let i = uiFps.length - 1; i >= 0 && uiFps[i] === lastUi; i--) uiRun += 1;
  const uiMin = Math.max(2, thresholds.uiUnchangedMinSteps ?? 3);
  let falseChangedRun = 0;
  for (let i = rounds.length - 1; i >= 0 && rounds[i].uiChanged === false; i--) falseChangedRun += 1;
  if ((lastUi !== undefined && uiRun >= uiMin) || falseChangedRun >= uiMin) {
    signals.push({
      type: 'ui_fingerprint_unchanged',
      evidence: falseChangedRun >= uiMin ? `UI changed:false for ${falseChangedRun} consecutive actions` : `UI fingerprint unchanged for ${uiRun} observations`,
      window: { uiFingerprint: lastUi, unchangedCount: uiRun, falseChangedRun },
    });
  }

  const stagnant = signals.length > 0;
  return {
    stagnant,
    signals,
    signalTypes: [...new Set(signals.map((s) => s.type))],
    windowSize: rounds.length,
    suggestedLadderLevel: stagnant ? 1 : 0,
  };
}

export class NoProgressDetector {
  private readonly rounds: StagnationRound[] = [];
  private readonly thresholds: StagnationThresholds;
  private readonly maxRounds: number;
  private stagnationEscalationCount = 0;
  private lastDecisionStagnant = false;

  constructor(opts: { maxRounds?: number; thresholds?: StagnationThresholds } = {}) {
    this.maxRounds = opts.maxRounds ?? 32;
    this.thresholds = opts.thresholds ?? {};
  }

  recordRound(round: StagnationRound): void {
    this.rounds.push({ ...round });
    if (this.rounds.length > this.maxRounds) this.rounds.splice(0, this.rounds.length - this.maxRounds);
  }

  push(round: StagnationRound): void {
    this.recordRound(round);
  }

  get history(): StagnationRound[] {
    return this.rounds.map((r) => ({ ...r }));
  }

  analyze(): StagnationReport & { escalationCount: number } {
    const base = detectStagnation(this.rounds, this.thresholds);
    if (base.stagnant && !this.lastDecisionStagnant) {
      this.stagnationEscalationCount += 1;
      this.lastDecisionStagnant = true;
    } else if (!base.stagnant && this.rounds.length > 0) {
      this.lastDecisionStagnant = false;
      this.stagnationEscalationCount = 0;
    }
    const lvl = Math.min(4, Math.max(base.stagnant ? 1 : 0, this.stagnationEscalationCount)) as 0 | 1 | 2 | 3 | 4;
    return { ...base, suggestedLadderLevel: lvl, escalationCount: this.stagnationEscalationCount };
  }

  evaluate(): StagnationReport & { escalationCount: number } {
    return this.analyze();
  }
}
