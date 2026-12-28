import { z } from 'zod';

const base = (type: string) => ({
  type: z.literal(type),
  eventId: z.string().min(1),
  bindingId: z.string().min(1),
  nativeSeq: z.number().int().nonnegative(),
  occurredAt: z.number().int().nonnegative(),
  nativeSessionId: z.string().optional(),
  nativeTurnId: z.string().optional(),
  _meta: z.record(z.string(), z.unknown()).optional(),
});

const LooseRecord = z.record(z.string(), z.unknown());

export const RuntimeEventSchema = z.discriminatedUnion('type', [
  z.object({ ...base('runtime_ready'), model: z.string().optional(), mode: z.string().optional() }),
  z.object({ ...base('turn_started'), inputPreview: z.string().optional() }),
  z.object({ ...base('turn_completed'), stopReason: z.string().optional(), usage: LooseRecord.optional() }),
  z.object({ ...base('session_settled'), reason: z.string().optional() }),
  z.object({ ...base('runtime_exited'), exitCode: z.number().int().nullable(), signal: z.string().optional(), stderrTailArtifact: z.string().optional() }),
  z.object({ ...base('message_delta'), messageId: z.string().min(1), contentIndex: z.number().int().nonnegative(), delta: z.string(), channel: z.enum(['text', 'thinking']).default('text') }),
  z.object({ ...base('message_completed'), messageId: z.string().min(1), role: z.string().min(1), blocks: z.array(z.unknown()), artifactId: z.string().optional() }),
  z.object({ ...base('tool_started'), toolCallId: z.string().min(1), toolName: z.string().min(1), kind: z.string().optional(), input: z.unknown().optional(), inputArtifactId: z.string().optional() }),
  z.object({ ...base('tool_progress'), toolCallId: z.string().min(1), toolName: z.string().optional(), progress: z.unknown().optional(), outputDelta: z.string().optional() }),
  z.object({ ...base('tool_completed'), toolCallId: z.string().min(1), toolName: z.string().optional(), outputSummary: z.string().optional(), outputArtifactId: z.string().optional(), isError: z.boolean().default(false), exitCode: z.number().int().optional() }),
  z.object({ ...base('plan_updated'), entries: z.array(z.unknown()), version: z.number().int().optional() }),
  z.object({ ...base('todos_updated'), todos: z.array(z.unknown()), version: z.number().int().optional() }),
  z.object({ ...base('permission_requested'), requestId: z.string().min(1), toolCallId: z.string().optional(), toolCall: z.unknown().optional(), options: z.array(z.unknown()).optional(), riskClass: z.enum(['low', 'medium', 'high']).optional(), title: z.string().optional() }),
  z.object({ ...base('user_input_requested'), requestId: z.string().min(1), questions: z.array(z.unknown()).optional(), schema: z.unknown().optional(), title: z.string().optional() }),
  z.object({ ...base('request_resolved'), requestId: z.string().min(1), outcome: z.string().min(1) }),
  z.object({ ...base('file_change_observed'), path: z.string().min(1), changeKind: z.enum(['created', 'modified', 'deleted', 'renamed', 'unknown']), diffArtifactId: z.string().optional() }),
  z.object({ ...base('subagent_announced'), childSessionId: z.string().min(1), parentSessionId: z.string().optional(), title: z.string().optional(), agentKind: z.string().optional() }),
  z.object({ ...base('subagent_state_changed'), childSessionId: z.string().min(1), state: z.enum(['running', 'idle', 'requires_action', 'unknown']), cancelable: z.boolean().optional(), capabilities: z.unknown().optional() }),
  z.object({ ...base('subagent_message'), childSessionId: z.string().min(1), message: z.unknown() }),
  z.object({ ...base('context_compaction'), summary: z.string().optional(), tokensBefore: z.number().optional(), tokensAfter: z.number().optional() }),
  z.object({ ...base('context_usage'), usedTokens: z.number().nonnegative(), maxTokens: z.number().nonnegative().optional() }),
  z.object({ ...base('cost_updated'), costAmount: z.number().nonnegative(), currency: z.string().default('USD'), isEstimated: z.boolean().default(false), scopeKind: z.enum(['root', 'own', 'child']).default('root') }),
  z.object({ ...base('model_changed'), model: z.string().min(1), previousModel: z.string().optional() }),
  z.object({ ...base('mode_changed'), mode: z.string().min(1), previousMode: z.string().optional() }),
  z.object({ ...base('extension_notice'), method: z.string().min(1), payload: z.unknown().optional() }),
  z.object({ ...base('raw_extension_observed'), method: z.string().min(1), payload: z.unknown().optional() }),
]);

export type RuntimeEvent = z.infer<typeof RuntimeEventSchema>;

export const RUNTIME_EVENT_TYPES = [
  'runtime_ready', 'turn_started', 'turn_completed', 'session_settled', 'runtime_exited',
  'message_delta', 'message_completed',
  'tool_started', 'tool_progress', 'tool_completed',
  'plan_updated', 'todos_updated',
  'permission_requested', 'user_input_requested', 'request_resolved',
  'file_change_observed',
  'subagent_announced', 'subagent_state_changed', 'subagent_message',
  'context_compaction', 'context_usage', 'cost_updated', 'model_changed', 'mode_changed',
  'extension_notice', 'raw_extension_observed',
] as const;

export type RuntimeEventType = (typeof RUNTIME_EVENT_TYPES)[number];

export const STREAM_ONLY_RUNTIME_EVENTS: readonly RuntimeEventType[] = Object.freeze(['message_delta', 'tool_progress']);
