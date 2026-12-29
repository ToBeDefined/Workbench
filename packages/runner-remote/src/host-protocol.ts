import { z } from 'zod';
import {
  ContentBlockSchema,
  PermissionOrUserResponseSchema,
  SteerAckSchema,
} from '@wb/contracts/agent';

export const PromptInputWireSchema = z.object({
  text: z.string().optional(),
  prompt: z.string().optional(),
  content: z.array(ContentBlockSchema).optional(),
  images: z.array(z.object({
    data: z.string().optional(),
    mimeType: z.string(),
    artifactId: z.string().optional(),
  }).passthrough()).optional(),
  localPromptId: z.string().optional(),
  logicalTurnKey: z.string().optional(),
  metadata: z.record(z.string(), z.unknown()).optional(),
}).passthrough();

export const DomainErrorWireSchema = z.object({
  code: z.string().min(1).max(128),
  message: z.string().max(4096),
  reasonCode: z.string().max(128).optional(),
  retryable: z.boolean().optional(),
  details: z.record(z.string(), z.unknown()).optional(),
}).strict();

export const RuntimeEventWireSchema = z.object({
  type: z.string().min(1),
}).passthrough();

const baseFields = {
  bindingId: z.string().min(1),
  generation: z.number().int().nonnegative(),
};

export const SessionOpenMessageSchema = z.object({
  type: z.literal('session.open'),
  callId: z.string().min(1),
  ...baseFields,
  driverKind: z.string().min(1),
  sessionSpec: z.record(z.string(), z.unknown()),
  principalId: z.string().optional(),
  afterBindingSeq: z.number().int().nonnegative().optional(),
}).strict();

export const SessionOpenedMessageSchema = z.object({
  type: z.literal('session.opened'),
  ...baseFields,
  callId: z.string(),
  ok: z.boolean(),
  nativeRef: z.object({ sessionId: z.string().optional(), sessionFile: z.string().optional() }).optional(),
  capabilities: z.record(z.string(), z.unknown()).optional(),
  error: DomainErrorWireSchema.optional(),
}).strict();

export const SessionSendMessageSchema = z.object({
  type: z.literal('session.send'),
  callId: z.string().min(1),
  ...baseFields,
  input: PromptInputWireSchema,
  principalId: z.string().optional(),
}).strict();

export const SessionSendAckMessageSchema = z.object({
  type: z.literal('session.send_ack'),
  ...baseFields,
  callId: z.string(),
  ok: z.boolean(),
  ack: z.object({
    localPromptId: z.string(),
    nativePromptId: z.string().optional(),
    queued: z.boolean().optional(),
  }).optional(),
  error: DomainErrorWireSchema.optional(),
}).strict();

export const SessionSteerMessageSchema = z.object({
  type: z.literal('session.steer'),
  callId: z.string().min(1),
  ...baseFields,
  input: PromptInputWireSchema,
}).strict();

export const SessionSteerAckMessageSchema = z.object({
  type: z.literal('session.steer_ack'),
  ...baseFields,
  callId: z.string(),
  ok: z.boolean(),
  ack: SteerAckSchema.optional(),
  error: DomainErrorWireSchema.optional(),
}).strict();

export const SessionInterruptMessageSchema = z.object({
  type: z.literal('session.interrupt'),
  callId: z.string().min(1),
  ...baseFields,
  reason: z.string(),
}).strict();

export const SessionInterruptSettledMessageSchema = z.object({
  type: z.literal('session.interrupt_settled'),
  ...baseFields,
  callId: z.string(),
  ok: z.boolean(),
  settledAt: z.number().optional(),
  error: DomainErrorWireSchema.optional(),
}).strict();

export const SessionRequestMessageSchema = z.object({
  type: z.literal('session.request'),
  ...baseFields,
  requestId: z.string().min(1),
  kind: z.enum(['permission', 'user_input', 'policy_check']),
  request: z.unknown(),
  principalId: z.string().optional(),
  timeoutMs: z.number().int().positive().optional(),
}).strict();

export const SessionRespondMessageSchema = z.object({
  type: z.literal('session.respond'),
  ...baseFields,
  callId: z.string().optional(),
  requestId: z.string().min(1),
  response: PermissionOrUserResponseSchema,
  principalId: z.string().optional(),
}).strict();

export const SessionEventMessageSchema = z.object({
  type: z.literal('session.event'),
  ...baseFields,
  bindingSeq: z.number().int().positive(),
  event: RuntimeEventWireSchema,
}).strict();

export const SessionClosedMessageSchema = z.object({
  type: z.literal('session.closed'),
  ...baseFields,
  reason: z.string().min(1),
  code: z.string().optional(),
  detail: z.string().optional(),
}).strict();

export const SessionCloseMessageSchema = z.object({
  type: z.literal('session.close'),
  callId: z.string().min(1),
  ...baseFields,
  park: z.boolean().optional(),
}).strict();

export const SessionCloseAckMessageSchema = z.object({
  type: z.literal('session.close_ack'),
  ...baseFields,
  callId: z.string(),
  ok: z.boolean(),
  error: DomainErrorWireSchema.optional(),
}).strict();

export const SessionCallMessageSchema = z.object({
  type: z.literal('session.call'),
  callId: z.string().min(1),
  ...baseFields,
  method: z.enum(['configure', 'compact', 'handoff', 'fork', 'readMessages']),
  args: z.array(z.unknown()).optional(),
}).strict();

export const SessionCallResultMessageSchema = z.object({
  type: z.literal('session.call_result'),
  ...baseFields,
  callId: z.string(),
  ok: z.boolean(),
  result: z.unknown().optional(),
  error: DomainErrorWireSchema.optional(),
}).strict();

export const HostProtocolMessageSchema = z.discriminatedUnion('type', [
  SessionOpenMessageSchema,
  SessionOpenedMessageSchema,
  SessionSendMessageSchema,
  SessionSendAckMessageSchema,
  SessionSteerMessageSchema,
  SessionSteerAckMessageSchema,
  SessionInterruptMessageSchema,
  SessionInterruptSettledMessageSchema,
  SessionRequestMessageSchema,
  SessionRespondMessageSchema,
  SessionEventMessageSchema,
  SessionClosedMessageSchema,
  SessionCloseMessageSchema,
  SessionCloseAckMessageSchema,
  SessionCallMessageSchema,
  SessionCallResultMessageSchema,
]);

export type HostProtocolMessage = z.infer<typeof HostProtocolMessageSchema>;
export type SessionOpenMessage = z.infer<typeof SessionOpenMessageSchema>;
export type SessionSendMessage = z.infer<typeof SessionSendMessageSchema>;
export type SessionSteerMessage = z.infer<typeof SessionSteerMessageSchema>;
export type SessionInterruptMessage = z.infer<typeof SessionInterruptMessageSchema>;
export type SessionRequestMessage = z.infer<typeof SessionRequestMessageSchema>;
export type SessionRespondMessage = z.infer<typeof SessionRespondMessageSchema>;
export type SessionEventMessage = z.infer<typeof SessionEventMessageSchema>;
export type SessionClosedMessage = z.infer<typeof SessionClosedMessageSchema>;

export const HOST_PROTOCOL_MESSAGE_TYPES = [
  'session.open',
  'session.opened',
  'session.send',
  'session.send_ack',
  'session.steer',
  'session.steer_ack',
  'session.interrupt',
  'session.interrupt_settled',
  'session.request',
  'session.respond',
  'session.event',
  'session.closed',
] as const;

export function parseHostMessage(raw: unknown): HostProtocolMessage {
  const value = typeof raw === 'string' || raw instanceof Uint8Array
    ? JSON.parse(typeof raw === 'string' ? raw : Buffer.from(raw).toString('utf8'))
    : raw;
  return HostProtocolMessageSchema.parse(value);
}

export function asDomainErrorInstance(code: string, message: string, extra?: Record<string, unknown>): Error & { code: string } {
  const err = new Error(message) as Error & { code: string };
  err.name = code || 'DomainError';
  err.code = code;
  if (extra) Object.assign(err, extra);
  return err;
}

export function domainLikeToError(input: unknown, fallbackCode = 'INTERNAL_ERROR'): Error & { code: string } {
  if (input instanceof Error) {
    const code = typeof (input as { code?: unknown }).code === 'string' ? String((input as { code?: unknown }).code) : fallbackCode;
    const out = input as Error & { code: string };
    out.code = code;
    return out;
  }
  if (input && typeof input === 'object') {
    const r = input as Record<string, unknown>;
    const code = typeof r.code === 'string' ? r.code : fallbackCode;
    const message = typeof r.message === 'string' ? r.message : String(input);
    return asDomainErrorInstance(code, message, { reasonCode: r.reasonCode, retryable: r.retryable, details: r.details });
  }
  return asDomainErrorInstance(fallbackCode, String(input ?? 'unknown error'));
}

export interface SessionHostChannel {
  send(frame: HostProtocolMessage | Record<string, unknown>): void | Promise<void>;
  onMessage(cb: (frame: unknown) => void): () => void;
}

export interface MemoryHostLink {
  host: SessionHostChannel;
  control: SessionHostChannel;
  close(): void;
  readonly closed: boolean;
  dropFilter?: (frame: Record<string, unknown>) => boolean;
}

export function createMemoryHostChannelPair(): MemoryHostLink {
  const hostHandlers = new Set<(f: unknown) => void>();
  const controlHandlers = new Set<(f: unknown) => void>();
  let closed = false;

  const link: MemoryHostLink = {
    get closed() { return closed; },
    host: {
      send(frame) {
        if (closed) throw new Error('host channel closed');
        if (link.dropFilter && link.dropFilter(frame as Record<string, unknown>)) return;
        for (const cb of controlHandlers) cb(frame);
      },
      onMessage(cb) {
        hostHandlers.add(cb);
        return () => hostHandlers.delete(cb);
      },
    },
    control: {
      send(frame) {
        if (closed) throw new Error('control channel closed');
        if (link.dropFilter && link.dropFilter(frame as Record<string, unknown>)) return;
        for (const cb of hostHandlers) cb(frame);
      },
      onMessage(cb) {
        controlHandlers.add(cb);
        return () => controlHandlers.delete(cb);
      },
    },
    close() {
      closed = true;
    },
  };
  return link;
}
