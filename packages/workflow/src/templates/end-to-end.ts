import type { WorkflowIR, WorkflowNode, WorkflowEdge } from '../ir.js';
import { compileWorkflowIR } from '../ir.js';
import { validateWorkflowIR } from '../validate.js';
import { DEFAULT_ROLE_PROFILES } from '../profiles.js';
import type { WorkflowRoleName } from '../profiles.js';

export const END_TO_END_TEMPLATE_ID = 'end-to-end';

export interface EndToEndProfileOptions {
  templateId?: string | undefined;
  name?: string | undefined;
  maxRepairLoops?: number | undefined;
  maxReviewLoops?: number | undefined;
  maxPlanCriticLoops?: number | undefined;
  maxConcurrency?: number | undefined;
  maxFanOutItems?: number | undefined;
  pace?: string | undefined;
  maxCostUsd?: number | undefined;
  maxWallTimeMs?: number | undefined;
}

export const DEFAULT_END_TO_END_RESOURCE_LIMITS = {
  maxConcurrency: 4,
  maxFanOutItems: 8,
  maxIterations: 16,
  pace: '2s',
} as const;

function boundedLoopOpt(value: number | undefined, fallback: number, cap: number): number {
  if (value === undefined || !Number.isFinite(value)) return fallback;
  return Math.max(1, Math.min(cap, Math.floor(value)));
}

export function resolveEndToEndResourcePolicy(profileOptions: EndToEndProfileOptions = {}): { maxConcurrency: number; maxFanOutItems: number; maxIterations: number; pace: string } {
  return {
    maxConcurrency: boundedLoopOpt(profileOptions.maxConcurrency, DEFAULT_END_TO_END_RESOURCE_LIMITS.maxConcurrency, 16),
    maxFanOutItems: boundedLoopOpt(profileOptions.maxFanOutItems, DEFAULT_END_TO_END_RESOURCE_LIMITS.maxFanOutItems, 32),
    maxIterations: DEFAULT_END_TO_END_RESOURCE_LIMITS.maxIterations,
    pace: profileOptions.pace ?? DEFAULT_END_TO_END_RESOURCE_LIMITS.pace,
  };
}

function buildLimits(maxConcurrency: number, maxFanOutItems: number, maxCostUsd?: number, maxWallTimeMs?: number): WorkflowIR['limits'] {
  const limits: WorkflowIR['limits'] = {
    maxConcurrency,
    maxFanOutItems,
    maxIterations: DEFAULT_END_TO_END_RESOURCE_LIMITS.maxIterations,
  };
  if (maxCostUsd !== undefined) limits.maxCostUsd = maxCostUsd;
  if (maxWallTimeMs !== undefined) limits.maxWallTimeMs = maxWallTimeMs;
  return limits;
}

export function buildEndToEndWorkflow(profileOptions: EndToEndProfileOptions = {}): WorkflowIR {
  const repairLoops = boundedLoopOpt(profileOptions.maxRepairLoops, 4, 10);
  const reviewLoops = boundedLoopOpt(profileOptions.maxReviewLoops, 3, 6);
  const criticLoops = boundedLoopOpt(profileOptions.maxPlanCriticLoops, 2, 4);
  const resourcePolicy = resolveEndToEndResourcePolicy(profileOptions);
  const maxConcurrency = resourcePolicy.maxConcurrency;
  const maxFanOutItems = resourcePolicy.maxFanOutItems;

  const profileNode = (
    id: string,
    role: WorkflowRoleName,
    outcomes: string[],
    extra: Partial<Extract<WorkflowNode, { kind: 'agent_task' }>> = {},
  ): WorkflowNode => {
    const prof = DEFAULT_ROLE_PROFILES[role];
    return {
      id,
      kind: 'agent_task',
      role,
      profileId: `wb:${role}`,
      modelRole: prof.modelRole,
      prompt: `Execute ${role} stage using role profile ${prof.role} (modelRole=${prof.modelRole}) and report declared outcomes via wb_outcome_report.`,
      outcomes,
      budget: { ...prof.defaultBudget },
      outcomeSchema: prof.outputSchema,
      ...extra,
    };
  };

  const verifyJob = (id: string, gateId: string, commandRef: string, jobKind = 'verify', maxLoops?: number): WorkflowNode => {
    const node: Extract<WorkflowNode, { kind: 'job' }> = {
      id,
      kind: 'job',
      jobKind,
      gateId,
      commandRef,
      outcomes: ['pass', 'fail'],
    };
    if (maxLoops !== undefined) {
      node.maxLoops = maxLoops;
      node.onMaxLoopsExceeded = 'escalation_gate';
    }
    return node;
  };

  const nodes: WorkflowNode[] = [
    profileNode('intake', 'advisor', ['pass', 'fail'], { prompt: 'Intake: analyze user request, constraints, repo context and acceptance criteria.' }),
    profileNode('spec', 'advisor', ['pass', 'fail'], { prompt: 'Spec: produce verifiable specification with explicit criteria and non-goals.' }),
    profileNode('plan', 'advisor', ['pass', 'fail'], {
      prompt: 'Plan: decompose specification into ordered work units and verification gates.',
      maxLoops: criticLoops,
      onMaxLoopsExceeded: 'plan_critic',
    }),
    profileNode('plan_critic', 'reviewer', ['approved', 'revise'], {
      prompt: 'Plan Critic: challenge plan completeness, scope boundaries and verification sufficiency (at most 1-2 critique rounds).',
      maxLoops: criticLoops,
      onMaxLoopsExceeded: 'provision',
    }),
    {
      id: 'provision',
      kind: 'job',
      jobKind: 'workspace_provision',
      commandRef: 'workspace:provision',
      outcomes: ['pass', 'fail'],
      timeoutMs: 300_000,
    },
    profileNode('write', 'writer', ['pass', 'fail'], {
      prompt: 'Milestone Write: implement scoped changes against frozen plan contracts.',
      maxLoops: repairLoops,
      onMaxLoopsExceeded: 'escalation_gate',
    }),
    verifyJob('static_gate', 'static_gate', 'verify:static', 'verify', repairLoops),
    verifyJob('mobile_build', 'mobile_build', 'mobile:build', 'mobile_build', repairLoops),
    verifyJob('mobile_ui_gate', 'mobile_ui_gate', 'mobile:ui-gate', 'mobile_verify', repairLoops),
    profileNode('diagnose', 'diagnostician', ['repair', 'fail'], {
      prompt: 'Diagnose failing gate evidence: classify product_fail vs infrastructure_error and produce minimal repair brief.',
      maxLoops: repairLoops,
      onMaxLoopsExceeded: 'escalation_gate',
    }),
    verifyJob('full_regression', 'full_regression', 'verify:full', 'verify', repairLoops),
    profileNode('independent_review', 'reviewer', ['approve', 'request_changes'], {
      prompt: 'Independent Review: verify diff against spec criteria and gate evidence without modifying code.',
      maxLoops: reviewLoops,
      onMaxLoopsExceeded: 'delivery_prep',
    }),
    {
      id: 'escalation_gate',
      kind: 'gate',
      gateId: 'milestone_escalation',
      riskClass: 'high',
      choices: ['abort', 'accept_risk'],
      recommended: 'abort',
      timeoutMs: 3_600_000,
      onTimeout: 'halt_failed',
      outcomes: ['abort', 'accept_risk'],
    },
    {
      id: 'delivery_prep',
      kind: 'job',
      jobKind: 'delivery_prep',
      commandRef: 'delivery:prepare-local',
      timeoutMs: 300_000,
    },
    {
      id: 'halt_failed',
      kind: 'job',
      jobKind: 'workflow_halt',
      commandRef: 'workflow:fail',
      timeoutMs: 60_000,
    },
  ];

  const edges: WorkflowEdge[] = [
    { from: 'intake', to: 'spec', on: 'pass' },
    { from: 'intake', to: 'halt_failed', on: 'fail' },
    { from: 'spec', to: 'plan', on: 'pass' },
    { from: 'spec', to: 'halt_failed', on: 'fail' },
    { from: 'plan', to: 'plan_critic', on: 'pass' },
    { from: 'plan', to: 'halt_failed', on: 'fail' },
    { from: 'plan_critic', to: 'provision', on: 'approved' },
    { from: 'plan_critic', to: 'plan', on: 'revise' },
    { from: 'provision', to: 'write', on: 'pass' },
    { from: 'provision', to: 'halt_failed', on: 'fail' },
    { from: 'write', to: 'static_gate', on: 'pass' },
    { from: 'write', to: 'diagnose', on: 'fail' },
    { from: 'static_gate', to: 'mobile_build', on: 'pass' },
    { from: 'static_gate', to: 'diagnose', on: 'fail' },
    { from: 'mobile_build', to: 'mobile_ui_gate', on: 'pass' },
    { from: 'mobile_build', to: 'diagnose', on: 'fail' },
    { from: 'mobile_ui_gate', to: 'full_regression', on: 'pass' },
    { from: 'mobile_ui_gate', to: 'diagnose', on: 'fail' },
    { from: 'diagnose', to: 'write', on: 'repair' },
    { from: 'diagnose', to: 'escalation_gate', on: 'fail' },
    { from: 'full_regression', to: 'independent_review', on: 'pass' },
    { from: 'full_regression', to: 'diagnose', on: 'fail' },
    { from: 'independent_review', to: 'delivery_prep', on: 'approve' },
    { from: 'independent_review', to: 'write', on: 'request_changes' },
    { from: 'escalation_gate', to: 'halt_failed', on: 'abort' },
    { from: 'escalation_gate', to: 'delivery_prep', on: 'accept_risk' },
  ];

  const candidate = {
    schemaVersion: 1,
    id: profileOptions.templateId ?? END_TO_END_TEMPLATE_ID,
    name: profileOptions.name ?? 'Workbench End-to-End Delivery (Mobile + Static Verified)',
    entryNodeId: 'intake',
    nodes,
    edges,
    limits: buildLimits(maxConcurrency, maxFanOutItems, profileOptions.maxCostUsd, profileOptions.maxWallTimeMs),
  };

  const compiled = compileWorkflowIR(candidate);
  if (!compiled.ok) {
    throw new Error(`buildEndToEndWorkflow produced invalid IR schema: ${JSON.stringify(compiled.errors)}`);
  }
  const report = validateWorkflowIR(compiled.ir);
  if (!report.ok) {
    throw new Error(`buildEndToEndWorkflow failed validateWorkflowIR: ${JSON.stringify(report.errors)}`);
  }
  return compiled.ir;
}
