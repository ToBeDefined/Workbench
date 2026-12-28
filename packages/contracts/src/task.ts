import { z } from 'zod';
import { AcceptanceContractSchema } from './acceptance.js';

export const AutonomyProfileSchema = z.enum(['A0', 'A1', 'A2', 'A3', 'A4']);
export type AutonomyProfile = z.infer<typeof AutonomyProfileSchema>;

export const TaskBudgetSchema = z
  .object({
    maxCostUsd: z.number().nonnegative().optional(),
    maxTokens: z.number().int().nonnegative().optional(),
    maxWallMs: z.number().int().nonnegative().optional(),
    maxTurns: z.number().int().nonnegative().optional(),
    maxLoops: z.number().int().nonnegative().optional(),
  })
  .strict();

export type TaskBudget = z.infer<typeof TaskBudgetSchema>;

export const TaskStatusSchema = z.enum([
  'draft',
  'planning',
  'ready',
  'running',
  'verifying',
  'waiting_human',
  'paused_human',
  'stagnated',
  'budget_exhausted',
  'done',
  'failed',
  'cancelled',
]);

export type TaskStatus = z.infer<typeof TaskStatusSchema>;

export const TERMINAL_TASK_STATUSES: readonly TaskStatus[] = Object.freeze([
  'done',
  'failed',
  'stagnated',
  'budget_exhausted',
  'cancelled',
]);

export const TASK_STATUS_TRANSITIONS: Readonly<Record<TaskStatus, readonly TaskStatus[]>> = Object.freeze({
  draft: ['planning', 'ready', 'cancelled'],
  planning: ['ready', 'failed', 'cancelled'],
  ready: ['running', 'cancelled'],
  running: ['verifying', 'waiting_human', 'paused_human', 'budget_exhausted', 'stagnated', 'done', 'failed', 'cancelled'],
  verifying: ['running', 'waiting_human', 'paused_human', 'done', 'failed', 'stagnated', 'cancelled'],
  waiting_human: ['ready', 'running', 'paused_human', 'cancelled', 'failed'],
  paused_human: ['ready', 'running', 'cancelled'],
  stagnated: ['ready', 'cancelled'],
  budget_exhausted: ['ready', 'paused_human', 'cancelled'],
  done: [],
  failed: ['ready'],
  cancelled: [],
});

export function isTerminalTaskStatus(status: TaskStatus): boolean {
  return TERMINAL_TASK_STATUSES.includes(status);
}

export function canTransitionTaskStatus(from: TaskStatus, to: TaskStatus): boolean {
  if (from === to) return true;
  return TASK_STATUS_TRANSITIONS[from].includes(to);
}

export const TaskSpecSchema = z
  .object({
    title: z.string().min(1),
    objective: z.string().min(1),
    autonomyProfile: AutonomyProfileSchema.default('A2'),
    budget: TaskBudgetSchema.default({}),
    acceptanceContract: AcceptanceContractSchema.optional(),
    projectKey: z.string().min(1).optional(),
    workspaceSetId: z.string().min(1).optional(),
    cwd: z.string().min(1).optional(),
    driverKind: z.string().min(1).optional(),
    labels: z.array(z.string().min(1)).default([]),
    metadata: z.record(z.string(), z.unknown()).optional(),
  })
  .strict();

export type TaskSpec = z.infer<typeof TaskSpecSchema>;

export const TaskSchema = z
  .object({
    id: z.string().min(1),
    title: z.string().min(1),
    objective: z.string().min(1),
    status: TaskStatusSchema,
    autonomyProfile: AutonomyProfileSchema,
    budget: TaskBudgetSchema,
    spec: TaskSpecSchema,
    createdAt: z.number().int().nonnegative(),
    updatedAt: z.number().int().nonnegative(),
    terminalAt: z.number().int().nonnegative().optional(),
  })
  .strict();

export type Task = z.infer<typeof TaskSchema>;

export const PrioritySchema = z.number().int().min(0).max(100);
