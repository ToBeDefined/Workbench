import { z } from 'zod';
import { CallerScopeSchema } from '@wb/contracts/policy';

export const COMMAND_TYPES = [
  'task.create',
  'run.start',
  'prompt.submit',
  'run.cancel',
  'run.resume',
  'run.reconcileResult',
  'gate.resolve',
  'budget.recordUsage',
  'effect_failed',
  'effect_succeeded',
  'hypothesis.record',
  'hypothesis.resolve',
  'decision.record',
  'plan.propose',
  'plan.patch',
] as const;

export const CommandTypeSchema = z.enum(COMMAND_TYPES);
export type CommandType = (typeof COMMAND_TYPES)[number];

export const CommandEnvelopeSchema = z
  .object({
    commandId: z.string().min(1).max(200),
    type: z.string().min(1).max(64),
    payload: z.record(z.string(), z.unknown()).default({}),
    issuedAt: z.number().int().nonnegative(),
    principal: z.union([z.string().min(1), CallerScopeSchema]),
  })
  .strict();

export type CommandEnvelope = z.infer<typeof CommandEnvelopeSchema>;

export function principalIdOf(p: string | { principalId: string }): string {
  return typeof p === 'string' ? p : p.principalId;
}

/** Deterministic pure FNV-1a 32-bit hex hash (no node:crypto in kernel). */
export function fnv1aHex(input: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < input.length; i++) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, '0');
}

export function deterministicEventId(commandId: string, index: number): string {
  const clean = commandId.replace(/[^a-zA-Z0-9_-]/g, '_').slice(0, 60);
  return `evt_${clean}_${fnv1aHex(commandId).slice(0, 6)}_${index}`;
}
