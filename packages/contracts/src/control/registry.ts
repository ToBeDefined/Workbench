import { z } from 'zod';
import type { ControlMethodSpec } from './core.js';
import { coreControlSpecs } from './core.js';
import { sessionControlSpecs } from './session.js';
import { gateControlSpecs } from './gates.js';
import { verifyControlSpecs } from './verify.js';
import { poolControlSpecs } from './pool.js';
import { dataControlSpecs } from './data.js';
import { forgeControlSpecs } from './forge.js';
import { remote } from './remote.js';
import { LOCAL_CONTROL_SCOPE, LOCAL_READ_SCOPE } from '../policy.js';
import { AcceptanceContractSchema } from '../acceptance.js';

export type { ControlMethodSpec } from './core.js';
export type SpecGroupInput =
  | readonly Record<string, ControlMethodSpec>[]
  | Record<string, Record<string, ControlMethodSpec>>
  | Iterable<Record<string, ControlMethodSpec>>;

export class ControlSpecRegistry {
  readonly specs: readonly ControlMethodSpec[];
  readonly byName: Readonly<Record<string, ControlMethodSpec>>;

  constructor(list: ControlMethodSpec[]) {
    const byName: Record<string, ControlMethodSpec> = {};
    for (const s of list) {
      if (Object.prototype.hasOwnProperty.call(byName, s.name)) {
        throw new Error(`Duplicate control method name '${s.name}' in registry`);
      }
      byName[s.name] = s;
    }
    this.byName = Object.freeze(byName);
    this.specs = Object.freeze([...list]);
    Object.freeze(this);
  }

  get size(): number {
    return this.specs.length;
  }

  methods(): string[] {
    return Object.keys(this.byName).sort();
  }

  has(name: string): boolean {
    return Object.prototype.hasOwnProperty.call(this.byName, name);
  }

  get(name: string): ControlMethodSpec | undefined {
    return this.byName[name];
  }

  entries(): Array<[string, ControlMethodSpec]> {
    return Object.entries(this.byName);
  }

  [Symbol.iterator](): Iterator<ControlMethodSpec> {
    return this.specs[Symbol.iterator]();
  }
}

function flattenGroups(groups: SpecGroupInput): ControlMethodSpec[] {
  if (Array.isArray(groups)) {
    return (groups as readonly Record<string, ControlMethodSpec>[]).flatMap((g) => collectFromGroup(g));
  }
  const maybeIterable = (groups as Iterable<Record<string, ControlMethodSpec>>)[Symbol.iterator];
  if (typeof maybeIterable === 'function') {
    return [...(groups as Iterable<Record<string, ControlMethodSpec>>)].flatMap((g) => collectFromGroup(g));
  }
  return Object.values(groups as Record<string, Record<string, ControlMethodSpec>>).flatMap((g) =>
    collectFromGroup(g)
  );
}

function collectFromGroup(group: Record<string, ControlMethodSpec> | undefined | null): ControlMethodSpec[] {
  if (!group || typeof group !== 'object') return [];
  return Object.entries(group).map(([key, spec]) => {
    if (!spec || typeof spec.name !== 'string') {
      throw new Error(`Invalid ControlMethodSpec under key '${key}'`);
    }
    if (spec.name !== key) {
      throw new Error(`ControlMethodSpec key '${key}' does not match spec.name '${spec.name}'`);
    }
    return spec;
  });
}

export function composeControlSpecs(groups: SpecGroupInput): ControlSpecRegistry {
  return new ControlSpecRegistry(flattenGroups(groups));
}

export function assertRegistryMatchesRouterMethods(registryLike: ControlSpecRegistry | { methods(): string[] } | readonly ControlMethodSpec[], routerMethods: string[]): void {
  const expected = (
    registryLike instanceof ControlSpecRegistry
      ? registryLike.methods()
      : 'methods' in (registryLike as object) && typeof (registryLike as { methods?: unknown }).methods === 'function'
        ? (registryLike as { methods(): string[] }).methods()
        : (registryLike as readonly ControlMethodSpec[]).map((s) => s.name).sort()
  ).slice().sort();
  const actual = [...routerMethods].sort();
  const missingInRouter = expected.filter((m) => !actual.includes(m));
  const extraInRouter = actual.filter((m) => !expected.includes(m));
  if (missingInRouter.length || extraInRouter.length) {
    throw new Error(
      `Control router methods do not match registry. Only in registry: [${missingInRouter.join(', ')}]; only in router: [${extraInRouter.join(', ')}]`
    );
  }
}

const WorkflowRunRefResponse = z
  .object({
    runId: z.string().min(1),
    status: z.string().min(1),
  })
  .passthrough();

export const workflowStartSpec: ControlMethodSpec = {
  name: 'workflow.start',
  request: z
    .object({
      template: z.string().min(1).optional(),
      task: z.string().min(1).max(200_000),
      taskId: z.string().min(1).optional(),
      cwd: z.string().min(1).optional(),
      driverKind: z.string().min(1).optional(),
      runId: z.string().min(1).optional(),
      inputs: z.record(z.string(), z.unknown()).optional(),
      commands: z.record(z.string(), z.array(z.string().min(1)).min(1)).optional(),
      profileOptions: z.record(z.string(), z.unknown()).optional(),
      autoStart: z.boolean().optional(),
    })
    .strict(),
  response: WorkflowRunRefResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const workflowStatusSpec: ControlMethodSpec = {
  name: 'workflow.status',
  request: z.object({ runId: z.string().min(1) }).strict(),
  response: WorkflowRunRefResponse,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const workflowPauseSpec: ControlMethodSpec = {
  name: 'workflow.pause',
  request: z
    .object({
      runId: z.string().min(1),
      reason: z.string().max(2_000).optional(),
    })
    .strict(),
  response: WorkflowRunRefResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const workflowResumeSpec: ControlMethodSpec = {
  name: 'workflow.resume',
  request: z
    .object({
      runId: z.string().min(1),
      reason: z.string().max(2_000).optional(),
    })
    .strict(),
  response: WorkflowRunRefResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const workflowCancelSpec: ControlMethodSpec = {
  name: 'workflow.cancel',
  request: z
    .object({
      runId: z.string().min(1),
      reason: z.string().max(2_000).optional(),
    })
    .strict(),
  response: WorkflowRunRefResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const workflowSubscribeSpec: ControlMethodSpec = {
  name: 'workflow.subscribe',
  request: z.object({ runId: z.string().min(1) }).strict(),
  response: z
    .object({
      runId: z.string().min(1),
      status: z.string().min(1),
    })
    .passthrough(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'subscription',
};

export const workflowReportOutcomeSpec: ControlMethodSpec = {
  name: 'workflow.reportOutcome',
  request: z
    .object({
      runId: z.string().min(1).optional(),
      attemptId: z.string().min(1).optional(),
      executionId: z.string().min(1).optional(),
      threadId: z.string().min(1).optional(),
      nodeId: z.string().min(1).optional(),
      generation: z.number().int().nonnegative().optional(),
      outcome: z.string().min(1).max(80),
      output: z.unknown().optional(),
    })
    .strict(),
  response: z.object({ accepted: z.boolean() }).passthrough(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const workflowControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [workflowStartSpec.name]: workflowStartSpec,
  [workflowStatusSpec.name]: workflowStatusSpec,
  [workflowPauseSpec.name]: workflowPauseSpec,
  [workflowResumeSpec.name]: workflowResumeSpec,
  [workflowCancelSpec.name]: workflowCancelSpec,
  [workflowSubscribeSpec.name]: workflowSubscribeSpec,
  [workflowReportOutcomeSpec.name]: workflowReportOutcomeSpec,
});

export const capabilityEnableSpec: ControlMethodSpec = {
  name: 'capability.enable',
  request: z.object({ packId: z.string().min(1) }).strict(),
  response: z.object({ packId: z.string().min(1), enabled: z.boolean(), tools: z.array(z.string()).optional() }).strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const capabilityDisableSpec: ControlMethodSpec = {
  name: 'capability.disable',
  request: z.object({ packId: z.string().min(1) }).strict(),
  response: z.object({ packId: z.string().min(1), enabled: z.boolean(), tools: z.array(z.string()).optional() }).strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const capabilityLifecycleControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [capabilityEnableSpec.name]: capabilityEnableSpec,
  [capabilityDisableSpec.name]: capabilityDisableSpec,
});

export const workbenchLaunchSpec: ControlMethodSpec = {
  name: 'workbench.launch',
  request: z
    .object({
      goal: z.string().min(1).max(200_000),
      title: z.string().min(1).max(200).optional(),
      taskId: z.string().min(1).optional(),
      cwd: z.string().min(1).optional(),
      mode: z.enum(['autonomy', 'workflow', 'session']).default('autonomy'),
      driverKind: z.string().min(1).optional(),
      autonomyProfile: z.enum(['A0', 'A1', 'A2', 'A3', 'A4']).default('A2'),
      isolationMode: z.enum(['auto', 'worktree', 'pool', 'in-place']).default('auto'),
      template: z.string().min(1).optional(),
      model: z.string().min(1).optional(),
      acceptanceContract: AcceptanceContractSchema.optional(),
      verifyCommands: z.array(z.string().min(1)).optional(),
      protectedPaths: z.array(z.string().min(1)).optional(),
      commands: z.record(z.string(), z.array(z.string().min(1)).min(1)).optional(),
      workflowInputs: z.record(z.string(), z.unknown()).optional(),
      idempotencyKey: z.string().min(1).max(200).optional(),
      autoStart: z.boolean().default(true),
    })
    .strict(),
  response: z
    .object({
      taskId: z.string().min(1),
      mode: z.enum(['autonomy', 'workflow', 'session']),
      status: z.string().min(1),
      runId: z.string().optional(),
      workflowRunId: z.string().optional(),
      threadId: z.string().optional(),
      bindingId: z.string().optional(),
      reused: z.boolean(),
    })
    .passthrough(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const workbenchOverviewSpec: ControlMethodSpec = {
  name: 'workbench.overview',
  request: z.object({ limit: z.number().int().min(1).max(200).default(100) }).strict(),
  response: z.object({}).passthrough(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const workbenchMissionSpec: ControlMethodSpec = {
  name: 'workbench.mission',
  request: z.object({ taskId: z.string().min(1) }).strict(),
  response: z.object({}).passthrough(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const workbenchResourcesSpec: ControlMethodSpec = {
  name: 'workbench.resources',
  request: z.object({}).strict(),
  response: z.object({}).passthrough(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const workbenchControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [workbenchLaunchSpec.name]: workbenchLaunchSpec,
  [workbenchOverviewSpec.name]: workbenchOverviewSpec,
  [workbenchMissionSpec.name]: workbenchMissionSpec,
  [workbenchResourcesSpec.name]: workbenchResourcesSpec,
});

export const registry: ControlSpecRegistry = composeControlSpecs([
  coreControlSpecs,
  sessionControlSpecs,
  gateControlSpecs,
  verifyControlSpecs,
  poolControlSpecs,
  dataControlSpecs,
  workflowControlSpecs,
  forgeControlSpecs,
  capabilityLifecycleControlSpecs,
  workbenchControlSpecs,
  remote,
]);
