import { z } from 'zod';

export const AcceptanceCriterionKindSchema = z.enum([
  'command',
  'test',
  'build',
  'ui_flow',
  'screenshot',
  'review',
  'assertion',
  'manual',
  'job',
]);

export type AcceptanceCriterionKind = z.infer<typeof AcceptanceCriterionKindSchema>;

export const AcceptanceCriterionSchema = z
  .object({
    id: z.string().min(1).max(128),
    kind: AcceptanceCriterionKindSchema,
    text: z.string().min(1),
    required: z.boolean().default(true),
    protectedPaths: z.array(z.string().min(1)).optional(),
    params: z.record(z.string(), z.unknown()).optional(),
  })
  .strict();

export type AcceptanceCriterion = z.infer<typeof AcceptanceCriterionSchema>;

export const AcceptanceContractSchema = z
  .object({
    schemaVersion: z.literal(1).default(1),
    version: z.number().int().positive().default(1),
    criteria: z.array(AcceptanceCriterionSchema).min(1),
    protectedPaths: z.array(z.string().min(1)).default([]),
    createdAt: z.number().int().nonnegative().optional(),
  })
  .strict();

export type AcceptanceContract = z.infer<typeof AcceptanceContractSchema>;

export function collectProtectedPaths(contract: AcceptanceContract): string[] {
  const set = new Set<string>(contract.protectedPaths);
  for (const c of contract.criteria) {
    for (const p of c.protectedPaths ?? []) set.add(p);
  }
  return [...set].sort();
}
