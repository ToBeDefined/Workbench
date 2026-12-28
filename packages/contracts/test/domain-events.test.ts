import { describe, expect, it } from 'vitest';
import {
  TaskSpecSchema,
  TaskStatusSchema,
  canTransitionTaskStatus,
  isTerminalTaskStatus,
} from '../src/task.js';
import {
  WorkUnitStatusSchema,
  WorkUnitSpecSchema,
  canTransitionWorkUnitStatus,
  findDependencyCycle,
} from '../src/plan.js';
import {
  AcceptanceContractSchema,
  AcceptanceCriterionSchema,
  collectProtectedPaths,
} from '../src/acceptance.js';
import {
  VerificationEvidenceSchema,
  isEvidenceStale,
  evaluateAcceptanceGate,
  canWriteHumanProvenance,
} from '../src/evidence.js';
import {
  DOMAIN_EVENT_TYPES,
  DomainEventSchema,
  DomainEventEnvelopeSchema,
  parseDomainEventEnvelope,
} from '../src/events.js';

const baseEvent = {
  eventId: 'evt_01',
  epoch: 'epoch-1',
  taskId: 'task_01',
  threadId: 'thr_01',
  type: 'task_created',
  schemaVersion: 1,
  occurredAt: 1_700_000_000_000,
  payload: { title: 'demo' },
};

describe('task/plan status & transitions', () => {
  it('parses TaskSpec defaults and validates status transitions', () => {
    const spec = TaskSpecSchema.parse({ title: 'Fix bug', objective: 'Fix bug X' });
    expect(spec.autonomyProfile).toBe('A2');
    expect(spec.budget).toEqual({});
    expect(TaskStatusSchema.safeParse('running').success).toBe(true);
    expect(TaskStatusSchema.safeParse('unknown_state').success).toBe(false);
    expect(canTransitionTaskStatus('draft', 'ready')).toBe(true);
    expect(canTransitionTaskStatus('done', 'running')).toBe(false);
    expect(canTransitionTaskStatus('budget_exhausted', 'ready')).toBe(true);
    expect(isTerminalTaskStatus('done')).toBe(true);
    expect(isTerminalTaskStatus('running')).toBe(false);
  });

  it('work unit statuses and DAG cycle detection work', () => {
    expect(WorkUnitStatusSchema.safeParse('waiting_gate').success).toBe(true);
    expect(canTransitionWorkUnitStatus('succeeded', 'running')).toBe(false);
    const wu = WorkUnitSpecSchema.parse({ title: 'Implement' });
    expect(wu.dependsOn).toEqual([]);
    expect(findDependencyCycle([{ id: 'a', dependsOn: ['b'] }, { id: 'b', dependsOn: ['a'] }])).not.toBeNull();
    expect(findDependencyCycle([{ id: 'a', dependsOn: [] }, { id: 'b', dependsOn: ['a'] }])).toBeNull();
  });
});

describe('acceptance & evidence binding', () => {
  it('validates AcceptanceCriterion & protectedPaths collection', () => {
    const c = AcceptanceCriterionSchema.parse({
      id: 'ac-1',
      kind: 'test',
      text: 'Unit tests pass',
      required: true,
      protectedPaths: ['src/__tests__/login.test.ts'],
    });
    expect(c.protectedPaths).toContain('src/__tests__/login.test.ts');
    const contract = AcceptanceContractSchema.parse({
      criteria: [c],
      protectedPaths: ['vitest.config.ts'],
    });
    expect(collectProtectedPaths(contract)).toEqual(['src/__tests__/login.test.ts', 'vitest.config.ts']);
  });

  it('VerificationEvidence binds treeHash & buildArtifactSha and marks stale after treeHash change', () => {
    const ev = VerificationEvidenceSchema.parse({
      id: 'ev_1',
      taskId: 'task_01',
      criterionId: 'ac-1',
      kind: 'unit_test',
      verdict: 'pass',
      treeHash: 'a'.repeat(40),
      buildArtifactSha: 'b'.repeat(64),
      createdAt: 100,
      provenance: { authorKind: 'system', threadId: 'thr_01' },
    });
    expect(isEvidenceStale(ev, 'a'.repeat(40))).toBe(false);
    expect(isEvidenceStale(ev, 'c'.repeat(40))).toBe(true);

    const contract = AcceptanceContractSchema.parse({ criteria: [{ id: 'ac-1', kind: 'test', text: 'tests' }] });
    expect(evaluateAcceptanceGate({ contract, currentTreeHash: 'a'.repeat(40), evidence: [ev] }).verdict).toBe('pass');
    expect(evaluateAcceptanceGate({ contract, currentTreeHash: 'c'.repeat(40), evidence: [ev] }).verdict).toBe('inconclusive');
    expect(canWriteHumanProvenance('model-tool')).toBe(false);
    expect(canWriteHumanProvenance('local-control')).toBe(true);
  });
});

describe('DomainEvent union & schemaVersion envelope', () => {
  it('accepts valid M0 domain events with optional _meta', () => {
    for (const type of DOMAIN_EVENT_TYPES) {
      const e = { ...baseEvent, type, _meta: { trace: 'abc' } };
      const r = parseDomainEventEnvelope(e);
      expect(r.status).toBe('ok');
    }
    expect(DomainEventSchema.safeParse({ ...baseEvent, unexpectedTopLevel: true }).success).toBe(false);
  });

  it('rejects invalid event boundaries (negative seq, missing epoch, empty payload array, unknown type)', () => {
    expect(parseDomainEventEnvelope({ ...baseEvent, seq: -1 }).status).toBe('invalid');
    expect(parseDomainEventEnvelope({ ...baseEvent, epoch: '' }).status).toBe('invalid');
    expect(parseDomainEventEnvelope({ ...baseEvent, type: 'not_a_real_domain_event' }).status).toBe('invalid');
    expect(parseDomainEventEnvelope({ ...baseEvent, payload: ['not-object'] }).status).toBe('invalid');
    expect(DomainEventEnvelopeSchema.safeParse({ ...baseEvent, seq: 0 }).success).toBe(false);
  });

  it('flags newer schemaVersion on outer envelope as upgrade_required rather than silently parsing', () => {
    const future = { ...baseEvent, schemaVersion: 2, type: 'brand_new_future_event' };
    const r = parseDomainEventEnvelope(future);
    expect(r.status).toBe('upgrade_required');
    if (r.status === 'upgrade_required') expect(r.schemaVersion).toBe(2);
    expect(DomainEventSchema.safeParse(future).success).toBe(false);
  });
});
