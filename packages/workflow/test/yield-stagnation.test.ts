import { describe, expect, it } from 'vitest';
import { governYield } from '../src/yield-governor.js';
import { NoProgressDetector, detectStagnation, canonicalArgsHash } from '../src/stagnation.js';
import { mapRepairLadder } from '../src/repair-ladder.js';

describe('governYield core verification & budget rules', () => {
  it('model self-reported completion without current treeHash gate pass evidence returns run_verification_gate, never accept', () => {
    const d = governYield(
      { outcome: 'milestone_done', summary: 'I think everything is finished' },
      {
        currentTreeHash: 'tree-current-1',
        requiredGateIds: ['unit-tests', 'ios-ui'],
        evidences: [
          { id: 'old-ev', gateId: 'unit-tests', verdict: 'pass', treeHash: 'tree-OLD' },
          { id: 'other-ev', gateId: 'ios-ui', verdict: 'pass', treeHash: 'tree-current-1' },
        ],
      },
    );
    expect(d.kind).toBe('run_verification_gate');
    expect(d.kind).not.toBe('accept_candidate');
    expect(d.gateIds).toEqual(['unit-tests']);
    expect(d.ruleId.length).toBeGreaterThan(0);
    expect(d.evidenceSummary.length).toBeGreaterThan(0);
  });

  it('accepts candidate when all required gates have pass evidence on current treeHash and zero blocking findings', () => {
    const d = governYield(
      { outcome: 'milestone_done' },
      {
        currentTreeHash: 'T9',
        requiredGateIds: ['g1', 'g2'],
        evidences: [
          { id: 'e1', gateId: 'g1', verdict: 'pass', treeHash: 'T9' },
          { id: 'e2', gateId: 'g2', verdict: 'pass', treeHash: 'T9' },
        ],
        blockingFindingsCount: 0,
      },
    );
    expect(d.kind).toBe('accept_candidate');
    expect(d.ruleId).toBeTruthy();
  });

  it('returns every YieldDecision kind with ruleId and evidenceSummary attached for UI review', () => {
    const samples = [
      governYield({ outcome: 'done' }, { currentTreeHash: 'T', requiredGateIds: ['g'], evidences: [{ gateId: 'g', verdict: 'pass', treeHash: 'T' }] }),
      governYield({ outcome: 'needs_repair' }, {}),
      governYield({ outcome: 'done' }, { currentTreeHash: 'T', requiredGateIds: ['g'], evidences: [] }),
      governYield({ stopReason: 'refusal' }, {}),
      governYield({ outcome: 'done' }, { currentTreeHash: 'T', maxCostUsd: 5, usedCostUsd: 5 }),
      governYield({ outcome: 'continue' }, { rounds: [{ treeHash: 'A' }, { treeHash: 'B' }, { treeHash: 'A' }, { treeHash: 'B' }], stagnationLevel: 2 }),
    ];
    for (const s of samples) {
      expect(s.ruleId).toBeTruthy();
      expect(s.evidenceSummary).toBeTruthy();
      expect(['accept_candidate', 'continue_same_session', 'run_verification_gate', 'handoff_new_session', 'escalate_gate', 'terminate']).toContain(s.kind);
    }
  });

  it('budget 100% exhaustion returns terminate with status budget_exhausted and ResumePacket', () => {
    const d = governYield(
      { outcome: 'milestone_done' },
      { currentTreeHash: 'T1', requiredGateIds: ['g'], evidences: [{ gateId: 'g', verdict: 'pass', treeHash: 'T1' }], budgetEntries: [{ rootRunId: 'root', costUsd: 5.01, bindingId: 'root' }], budgetLimits: { maxCostUsd: 5 }, rootRunId: 'root' },
    );
    expect(d.kind).toBe('terminate');
    expect(d.status).toBe('budget_exhausted');
    expect(d.resumePacket).toBeTruthy();
    expect(d.report).toBeTruthy();
  });

  it('truncated max_tokens turn never counts as completion and continues same session', () => {
    const d = governYield({ stopReason: 'max_tokens' }, { currentTreeHash: 'T' });
    expect(d.kind).toBe('continue_same_session');
  });
});

describe('NoProgressDetector 4 stagnation patterns and L1-L4 ladder mapping', () => {
  it('detects A->B->A->B treeHash oscillation in last 6 and maps L1..L4 interventions with bounded single replan at L3', () => {
    const r = detectStagnation([{ treeHash: 'A' }, { treeHash: 'B' }, { treeHash: 'A' }, { treeHash: 'B' }]);
    expect(r.stagnant).toBe(true);
    expect(r.signalTypes).toContain('tree_hash_oscillation');

    const gy = governYield({ outcome: 'continue' }, { currentTreeHash: 'B', rounds: [{ treeHash: 'A' }, { treeHash: 'B' }, { treeHash: 'A' }, { treeHash: 'B' }], stagnationLevel: 1 });
    expect(gy.kind).toBe('continue_same_session');
    expect(gy.ladderLevel).toBe(1);

    const l1 = mapRepairLadder(1, { failureSignatureSetHash: 'sig1', excludedHypotheses: ['tried X'] });
    expect(l1.kind).toBe('inject_breaker_prompt');
    expect(l1.prompt).toContain('tried X');

    const l2 = mapRepairLadder(2, {});
    expect(l2.kind).toBe('diagnose_or_handoff');
    expect(l2.spawnRole).toBe('diagnostician');

    const l3 = mapRepairLadder(3, { lastVerifiedTreeHash: 'good-tree', replanAlreadyUsed: false });
    expect(l3.kind).toBe('rollback_and_bounded_replan');
    expect(l3.replanLimit).toBe(1);
    expect(l3.rollbackToTreeHash).toBe('good-tree');

    // L3 replan already used -> cannot replan a second time, escalates to L4 terminate.
    const l3Again = mapRepairLadder(3, { replanAlreadyUsed: true });
    expect(l3Again.level).toBe(4);
    expect(l3Again.kind).toBe('terminate');
    expect(l3Again.status).toBe('stagnated');
    expect(l3Again.resumePacket).toBeDefined();
    expect(l3Again.notifyHuman).toBe(true);
  });

  it('detects unchanged treeHash, unchanged failure signature without count drop, tool repeat and unchanged UI fingerprint', () => {
    const det = new NoProgressDetector({ thresholds: { failureSignatureMinRounds: 3, toolRepeatThreshold: 4, uiUnchangedMinSteps: 3 } });
    const rounds = [
      { treeHash: 'SAME', failureSignatureSetHash: 'FSIG', failureCount: 3, uiFingerprint: 'U1', toolCalls: [{ toolName: 'Read', args: { path: './a.ts', offset: 0 } }] },
      { treeHash: 'SAME', failureSignatureSetHash: 'FSIG', failureCount: 3, uiFingerprint: 'U1', toolCalls: [{ toolName: 'Read', args: { offset: 0, path: './a.ts' } }] },
      { treeHash: 'SAME', failureSignatureSetHash: 'FSIG', failureCount: 3, uiFingerprint: 'U1', uiChanged: false, toolCalls: [{ toolName: 'Read', args: { path: './a.ts', offset: 0 } }] },
      { treeHash: 'SAME', failureSignatureSetHash: 'FSIG', failureCount: 3, uiFingerprint: 'U1', uiChanged: false, toolCalls: [{ toolName: 'Read', args: { path: './a.ts', offset: 0 } }] },
    ];
    for (const r of rounds) det.recordRound(r);
    const rep = det.evaluate();
    expect(rep.stagnant).toBe(true);
    expect(rep.signalTypes).toEqual(expect.arrayContaining(['tree_hash_unchanged', 'failure_signature_unchanged', 'tool_repeat', 'ui_fingerprint_unchanged']));
    expect(canonicalArgsHash({ b: 2, a: 1 })).toBe(canonicalArgsHash({ a: 1, b: 2 }));

    // Failure count decreased -> failure_signature_unchanged NOT triggered even with same hash.
    const improving = detectStagnation([
      { failureSignatureSetHash: 'F', failureCount: 10 },
      { failureSignatureSetHash: 'F', failureCount: 6 },
      { failureSignatureSetHash: 'F', failureCount: 2 },
    ], { failureSignatureMinRounds: 3 });
    expect(improving.signalTypes).not.toContain('failure_signature_unchanged');
  });
});
