import { z, type ZodType } from 'zod';
import type { CallerScope } from '../policy.js';
import { TaskSchema, TaskSpecSchema, TaskStatusSchema } from '../task.js';
import { DomainEventSchema } from '../events.js';
import { LOCAL_READ_SCOPE, LOCAL_CONTROL_SCOPE } from '../policy.js';

export const WEB_API_ROUTES = {
  exchange: 'POST /api/v1/session/exchange',
  gates: 'GET /api/v1/gates',
  gateResolve: 'POST /api/v1/gates/:id/resolve',
  tasks: 'GET /api/v1/tasks',
  taskCreate: 'POST /api/v1/tasks',
  taskEvidence: 'GET /api/v1/tasks/:id/evidence',
  events: 'GET /api/v1/events',
} as const;

export type WebApiRouteKey = keyof typeof WEB_API_ROUTES;

export interface ControlMethodSpec {
  name: string;
  request: ZodType;
  response: ZodType;
  requiredScope: string;
  kind: 'query' | 'command' | 'subscription';
}

export interface ControlRouteContext {
  callerScope: CallerScope;
  connectionId?: string;
  signal?: AbortSignal;
  [key: string]: unknown;
}

export type ControlHandler<TReq = unknown, TRes = unknown> = (req: TReq, ctx: ControlRouteContext) => TRes | Promise<TRes>;

export interface ControlRouter {
  register<TReq = unknown, TRes = unknown>(
    spec: ControlMethodSpec,
    handler: ControlHandler<TReq, TRes>
  ): void;
  methods(): string[];
  call?(method: string, body: unknown, ctx: ControlRouteContext): Promise<unknown>;
}

const HealthRequest = z.object({}).strict();
const HealthResponse = z
  .object({
    ok: z.boolean(),
    epoch: z.string(),
    pid: z.number().int().optional(),
    version: z.string().optional(),
    uptimeMs: z.number().nonnegative().optional(),
    pendingRpcRequests: z.number().int().nonnegative().optional(),
    overloaded: z.boolean().optional(),
  })
  .passthrough();

export const systemHealthSpec: ControlMethodSpec = {
  name: 'system.health',
  request: HealthRequest,
  response: HealthResponse,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const systemMetricsSpec: ControlMethodSpec = {
  name: 'system.metrics',
  request: z.object({}).strict(),
  response: z.object({}).passthrough(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const taskCreateSpec: ControlMethodSpec = {
  name: 'task.create',
  request: z
    .object({
      commandId: z.string().min(1).optional(),
      spec: TaskSpecSchema,
    })
    .strict(),
  response: z
    .object({
      taskId: z.string().min(1),
      status: TaskStatusSchema,
      runId: z.string().optional(),
    })
    .strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const taskListSpec: ControlMethodSpec = {
  name: 'task.list',
  request: z
    .object({
      status: TaskStatusSchema.optional(),
      limit: z.number().int().positive().max(1000).default(50),
    })
    .strict(),
  response: z.object({ tasks: z.array(TaskSchema) }).strict(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const taskGetSpec: ControlMethodSpec = {
  name: 'task.get',
  request: z.object({ taskId: z.string().min(1) }).strict(),
  response: z
    .object({
      task: TaskSchema,
      recentRuns: z.array(z.unknown()).default([]),
      openGates: z.array(z.unknown()).default([]),
    })
    .strict(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const taskCancelSpec: ControlMethodSpec = {
  name: 'task.cancel',
  request: z.object({ taskId: z.string().min(1), reason: z.string().max(512).optional() }).strict(),
  response: z.object({ taskId: z.string(), status: TaskStatusSchema, cancelled: z.boolean() }).strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const runCancelSpec: ControlMethodSpec = {
  name: 'run.cancel',
  request: z.object({ runId: z.string().min(1), reason: z.string().max(512).optional() }).strict(),
  response: z.object({ runId: z.string(), status: z.string(), cancelled: z.boolean() }).strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const runResumeSpec: ControlMethodSpec = {
  name: 'run.resume',
  request: z.object({ runId: z.string().min(1), reason: z.string().max(512).optional() }).strict(),
  response: z.object({ runId: z.string(), status: z.string() }).strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const promptSubmitSpec: ControlMethodSpec = {
  name: 'prompt.submit',
  request: z
    .object({
      commandId: z.string().min(1).optional(),
      taskId: z.string().min(1).optional(),
      threadId: z.string().min(1).optional(),
      runId: z.string().min(1).optional(),
      text: z.string().min(1),
      mode: z.enum(['auto', 'steer', 'interrupt']).default('auto'),
    })
    .strict(),
  response: z
    .object({
      localPromptId: z.string(),
      status: z.string(),
      logicalTurnKey: z.string().optional(),
    })
    .passthrough(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const gateResolveSpec: ControlMethodSpec = {
  name: 'gate.resolve',
  request: z
    .object({
      gateId: z.string().min(1),
      choice: z.string().min(1),
      note: z.string().max(4096).optional(),
      expectedRevision: z.number().int().nonnegative().optional(),
      idempotencyKey: z.string().min(1).optional(),
      actionDigest: z.string().min(8).max(128).optional(),
    })
    .strict(),
  response: z.object({ gateId: z.string(), status: z.string(), resolution: z.unknown().optional() }).passthrough(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const eventsSubscribeSpec: ControlMethodSpec = {
  name: 'events.subscribe',
  request: z
    .object({
      afterSeq: z.number().int().nonnegative().default(0),
      threadId: z.string().min(1).optional(),
      taskId: z.string().min(1).optional(),
      runId: z.string().min(1).optional(),
    })
    .strict(),
  response: DomainEventSchema,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'subscription',
};


const LiveStreamFrameBase = {
  bindingId: z.string().min(1),
  occurredAt: z.number().int().nonnegative(),
  runId: z.string().min(1).optional(),
};

/**
 * Live-only stream frames (ephemeral: never persisted to `events`, no ledger `seq`).
 * Clients combine durable `events.subscribe` replay with `live.subscribe` deltas; `gap` tells clients
 * to re-pull a snapshot when subscriber backpressure forced delta drops.
 */
export const LiveStreamFrameSchema = z.discriminatedUnion('kind', [
  z
    .object({
      ...LiveStreamFrameBase,
      kind: z.literal('message_delta'),
      messageId: z.string().min(1),
      contentIndex: z.number().int().nonnegative(),
      channel: z.enum(['text', 'thinking']),
      delta: z.string(),
      coalescedCount: z.number().int().positive(),
    })
    .strict(),
  z
    .object({
      ...LiveStreamFrameBase,
      kind: z.literal('tool_progress'),
      toolCallId: z.string().min(1),
      toolName: z.string().optional(),
      delta: z.string(),
      coalescedCount: z.number().int().positive(),
    })
    .strict(),
  z
    .object({
      ...LiveStreamFrameBase,
      kind: z.literal('gap'),
      reason: z.string().min(1),
      droppedFrames: z.number().int().nonnegative(),
    })
    .strict(),
]);

export type LiveStreamFrame = z.infer<typeof LiveStreamFrameSchema>;

export const liveSubscribeSpec: ControlMethodSpec = {
  name: 'live.subscribe',
  request: z
    .object({
      bindingId: z.string().min(1).optional(),
      taskId: z.string().min(1).optional(),
      threadId: z.string().min(1).optional(),
      runId: z.string().min(1).optional(),
    })
    .strict(),
  response: LiveStreamFrameSchema,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'subscription',
};

export const coreControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [systemHealthSpec.name]: systemHealthSpec,
  [systemMetricsSpec.name]: systemMetricsSpec,
  [taskCreateSpec.name]: taskCreateSpec,
  [taskListSpec.name]: taskListSpec,
  [taskGetSpec.name]: taskGetSpec,
  [taskCancelSpec.name]: taskCancelSpec,
  [runCancelSpec.name]: runCancelSpec,
  [runResumeSpec.name]: runResumeSpec,
  [promptSubmitSpec.name]: promptSubmitSpec,
  [gateResolveSpec.name]: gateResolveSpec,
  [eventsSubscribeSpec.name]: eventsSubscribeSpec,
  [liveSubscribeSpec.name]: liveSubscribeSpec,
});
