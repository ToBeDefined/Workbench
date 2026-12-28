import { z } from 'zod';
import { TaskBudgetSchema } from './task.js';

export const WorkUnitStatusSchema = z.enum([
  'pending',
  'ready',
  'running',
  'waiting_gate',
  'blocked',
  'succeeded',
  'failed',
  'cancelled',
]);

export type WorkUnitStatus = z.infer<typeof WorkUnitStatusSchema>;

export const TERMINAL_WORK_UNIT_STATUSES: readonly WorkUnitStatus[] = Object.freeze([
  'succeeded',
  'failed',
  'cancelled',
]);

export const WORK_UNIT_STATUS_TRANSITIONS: Readonly<Record<WorkUnitStatus, readonly WorkUnitStatus[]>> = Object.freeze({
  pending: ['ready', 'running', 'cancelled', 'blocked'],
  ready: ['running', 'blocked', 'cancelled'],
  running: ['succeeded', 'failed', 'waiting_gate', 'blocked', 'cancelled'],
  waiting_gate: ['ready', 'running', 'cancelled', 'failed'],
  blocked: ['ready', 'running', 'cancelled'],
  succeeded: [],
  failed: ['ready'],
  cancelled: [],
});

export function isTerminalWorkUnitStatus(status: WorkUnitStatus): boolean {
  return TERMINAL_WORK_UNIT_STATUSES.includes(status);
}

export function canTransitionWorkUnitStatus(from: WorkUnitStatus, to: WorkUnitStatus): boolean {
  if (from === to) return true;
  return WORK_UNIT_STATUS_TRANSITIONS[from].includes(to);
}

export const WorkUnitKindSchema = z.enum(['agent_task', 'implement', 'verify', 'job', 'gate', 'delivery', 'integration']);
export type WorkUnitKind = z.infer<typeof WorkUnitKindSchema>;

export const WorkUnitSpecSchema = z
  .object({
    title: z.string().min(1),
    kind: WorkUnitKindSchema.default('agent_task'),
    objective: z.string().optional(),
    dependsOn: z.array(z.string().min(1)).default([]),
    ownerProfile: z.string().optional(),
    driverKind: z.string().optional(),
    acceptanceCheckIds: z.array(z.string().min(1)).default([]),
    filesHint: z.array(z.string().min(1)).default([]),
    protectedPaths: z.array(z.string().min(1)).optional(),
    maxLoops: z.number().int().nonnegative().optional(),
    budget: TaskBudgetSchema.optional(),
  })
  .strict();

export type WorkUnitSpec = z.infer<typeof WorkUnitSpecSchema>;

export const WorkUnitSchema = z
  .object({
    id: z.string().min(1),
    taskId: z.string().min(1),
    parentId: z.string().min(1).optional(),
    title: z.string().min(1),
    kind: WorkUnitKindSchema,
    status: WorkUnitStatusSchema,
    dependsOn: z.array(z.string()),
    outcome: z.string().optional(),
    generation: z.number().int().nonnegative(),
    treeHash: z.string().optional(),
    spec: WorkUnitSpecSchema,
    createdAt: z.number().int().nonnegative(),
    updatedAt: z.number().int().nonnegative(),
  })
  .strict();

export type WorkUnit = z.infer<typeof WorkUnitSchema>;

export const AttemptStatusSchema = z.enum(['queued', 'running', 'completed', 'failed', 'cancelled', 'interrupted_unknown']);
export type AttemptStatus = z.infer<typeof AttemptStatusSchema>;

export const AttemptSchema = z
  .object({
    id: z.string().min(1),
    workUnitId: z.string().min(1),
    runId: z.string().min(1),
    attemptNo: z.number().int().positive(),
    generation: z.number().int().nonnegative(),
    status: AttemptStatusSchema,
    bindingId: z.string().optional(),
    startedAt: z.number().int().nonnegative(),
    endedAt: z.number().int().nonnegative().optional(),
    outcome: z.string().optional(),
    treeHash: z.string().optional(),
    summary: z.string().optional(),
    errorCode: z.string().optional(),
  })
  .strict();

export type Attempt = z.infer<typeof AttemptSchema>;

export function findDependencyCycle(nodes: ReadonlyArray<{ id: string; dependsOn: readonly string[] }>): string[] | null {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const state = new Map<string, 'visiting' | 'done'>();
  const stack: string[] = [];

  const visit = (id: string): string[] | null => {
    const st = state.get(id);
    if (st === 'done') return null;
    if (st === 'visiting') {
      const start = stack.indexOf(id);
      return [...stack.slice(start), id];
    }
    state.set(id, 'visiting');
    stack.push(id);
    const node = byId.get(id);
    if (node) {
      for (const dep of node.dependsOn) {
        if (!byId.has(dep)) continue;
        const cycle = visit(dep);
        if (cycle) return cycle;
      }
    }
    stack.pop();
    state.set(id, 'done');
    return null;
  };

  for (const n of nodes) {
    const cycle = visit(n.id);
    if (cycle) return cycle;
  }
  return null;
}
