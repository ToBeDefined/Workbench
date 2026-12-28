import { z } from 'zod';
import { SCHEMA_VERSION } from './version.js';

export const DOMAIN_EVENT_TYPES = [
  'task_created',
  'task_spec_updated',
  'task_status_changed',
  'task_cancelled',
  'task_reopened',
  'plan_updated',
  'work_unit_created',
  'work_unit_status_changed',
  'work_unit_treehash_recorded',
  'run_started',
  'run_paused',
  'run_resumed',
  'run_completed',
  'run_failed',
  'run_cancelled',
  'run_status_changed',
  'attempt_started',
  'attempt_completed',
  'attempt_failed',
  'attempt_cancelled',
  'binding_opened',
  'binding_state_changed',
  'binding_closed',
  'prompt_intent',
  'prompt_queued',
  'prompt_sent',
  'prompt_delivered',
  'prompt_uncertain',
  'prompt_superseded',
  'prompt_failed',
  'turn_started',
  'turn_completed',
  'turn_failed',
  'tool_started',
  'tool_completed',
  'message_completed',
  'permission_requested',
  'user_input_requested',
  'request_resolved',
  'gate_opened',
  'gate_resolved',
  'gate_expired',
  'gate_cancelled',
  'budget_reserved',
  'budget_spent',
  'budget_warning',
  'budget_exhausted',
  'delivery_prepared',
  'delivery_sent',
  'delivery_delivered',
  'delivery_uncertain',
  'delivery_superseded',
  'checkpoint_created',
  'checkpoint_restored',
  'effect_failed',
  'reconcile_required',
  'session_settled',
  'hypothesis_recorded',
  'hypothesis_updated',
  'decision_recorded',
  'plan_activated',
  'plan_patched',
  'verification_started',
  'verification_completed',
  'outcome_reported',
] as const;

export const DomainEventTypeSchema = z.enum(DOMAIN_EVENT_TYPES);
export type DomainEventType = (typeof DOMAIN_EVENT_TYPES)[number];

const EnvelopeBaseShape = {
  eventId: z.string().min(1).max(128),
  seq: z.number().int().positive().optional(),
  epoch: z.string().min(1).max(128),
  threadId: z.string().min(1).max(128).optional(),
  taskId: z.string().min(1).max(128).optional(),
  runId: z.string().min(1).max(128).optional(),
  workUnitId: z.string().min(1).max(128).optional(),
  type: DomainEventTypeSchema,
  schemaVersion: z.literal(SCHEMA_VERSION),
  dedupeKey: z.string().min(1).max(256).optional(),
  causationId: z.string().min(1).max(128).optional(),
  treeHash: z.string().min(1).max(128).optional(),
  occurredAt: z.number().int().nonnegative(),
  payload: z.record(z.string(), z.unknown()),
  _meta: z.record(z.string(), z.unknown()).optional(),
};

export const DomainEventSchema = z.object(EnvelopeBaseShape).strict();

export type DomainEvent = z.infer<typeof DomainEventSchema>;

export const DomainEventEnvelopeSchema = z
  .object({
    ...EnvelopeBaseShape,
    type: z.string().min(1).max(128),
    schemaVersion: z.number().int().min(1),
  })
  .strict();

export type DomainEventEnvelope = z.infer<typeof DomainEventEnvelopeSchema>;

export type DomainEventParseResult =
  | { status: 'ok'; event: DomainEvent }
  | { status: 'upgrade_required'; schemaVersion: number; reason: string }
  | { status: 'invalid'; reason: string };

export function parseDomainEventEnvelope(raw: unknown): DomainEventParseResult {
  if (!raw || typeof raw !== 'object') return { status: 'invalid', reason: 'event envelope must be an object' };
  const sv = (raw as Record<string, unknown>).schemaVersion;
  if (typeof sv !== 'number' || !Number.isInteger(sv) || sv < 1) {
    return { status: 'invalid', reason: 'schemaVersion must be a positive integer' };
  }
  if (sv > SCHEMA_VERSION) {
    return { status: 'upgrade_required', schemaVersion: sv, reason: `schemaVersion ${sv} > supported ${SCHEMA_VERSION}` };
  }
  const parsed = DomainEventSchema.safeParse(raw);
  if (!parsed.success) {
    return { status: 'invalid', reason: parsed.error.issues.slice(0, 3).map((i) => `${i.path.join('.')}: ${i.message}`).join('; ') };
  }
  return { status: 'ok', event: parsed.data };
}
