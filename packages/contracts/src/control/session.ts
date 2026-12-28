import { z } from 'zod';
import { LOCAL_CONTROL_SCOPE, LOCAL_READ_SCOPE } from '../policy.js';
import { DomainEventEnvelopeSchema } from '../events.js';
import type { ControlMethodSpec } from './core.js';

const OpenRequest = z
  .object({
    threadId: z.string().min(1).max(128).optional(),
    taskId: z.string().min(1).max(128).optional(),
    cwd: z.string().min(1),
    driverKind: z.string().min(1).max(64),
    model: z.string().min(1).max(128).optional(),
    profile: z.string().min(1).max(64).optional(),
    mode: z.enum(['managed', 'observed']).default('managed'),
    resumeSessionId: z.string().min(1).optional(),
    resumeSessionFile: z.string().min(1).optional(),
    systemPromptAppend: z.string().max(32_000).optional(),
    sourceFile: z.string().min(1).optional(),
    sessionId: z.string().min(1).optional(),
  })
  .strict();

const PassthroughObj = z.object({}).passthrough();

export const threadOpenSpec: ControlMethodSpec = {
  name: 'thread.open',
  request: OpenRequest,
  response: PassthroughObj,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const threadPromptSpec: ControlMethodSpec = {
  name: 'thread.prompt',
  request: z
    .object({
      threadId: z.string().min(1),
      text: z.string().min(1).max(256_000),
      bindingId: z.string().min(1).optional(),
      localPromptId: z.string().min(1).optional(),
      logicalTurnKey: z.string().min(1).optional(),
      controllerId: z.string().min(1).optional(),
      mode: z.enum(['auto', 'steer', 'interrupt']).optional(),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const threadSteerSpec: ControlMethodSpec = {
  name: 'thread.steer',
  request: z
    .object({
      threadId: z.string().min(1),
      text: z.string().min(1).max(256_000),
      bindingId: z.string().min(1).optional(),
      controllerId: z.string().min(1).optional(),
      fallbackToPrompt: z.boolean().optional(),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const threadCancelSpec: ControlMethodSpec = {
  name: 'thread.cancel',
  request: z
    .object({
      threadId: z.string().min(1),
      bindingId: z.string().min(1).optional(),
      reason: z.string().max(500).optional(),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const threadSwitchDriverSpec: ControlMethodSpec = {
  name: 'thread.switchDriver',
  request: z
    .object({
      threadId: z.string().min(1),
      targetDriverKind: z.string().min(1).max(64),
      strategy: z.string().min(1).max(64).optional(),
      model: z.string().min(1).max(128).optional(),
      cwd: z.string().min(1).optional(),
      tokenBudget: z.number().int().min(1024).max(200_000).optional(),
      interruptIfRunning: z.boolean().optional(),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const threadForkSpec: ControlMethodSpec = {
  name: 'thread.fork',
  request: z
    .object({
      threadId: z.string().min(1),
      targetDriverKind: z.string().min(1).max(64).optional(),
      strategy: z.string().min(1).max(64).optional(),
      title: z.string().max(300).optional(),
      cwd: z.string().min(1).optional(),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const threadCloseSpec: ControlMethodSpec = {
  name: 'thread.close',
  request: z
    .object({
      threadId: z.string().min(1).optional(),
      bindingId: z.string().min(1).optional(),
      park: z.boolean().optional(),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const threadAttachObservedSpec: ControlMethodSpec = {
  name: 'thread.attachObserved',
  request: z
    .object({
      path: z.string().min(1),
      threadId: z.string().min(1).optional(),
      sessionId: z.string().min(1).optional(),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const threadListSpec: ControlMethodSpec = {
  name: 'thread.list',
  request: z
    .object({
      taskId: z.string().min(1).optional(),
      limit: z.number().int().min(1).max(500).default(100),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const contextPreviewSpec: ControlMethodSpec = {
  name: 'context.preview',
  request: z
    .object({
      threadId: z.string().min(1),
      targetDriverKind: z.string().min(1).max(64).default('omp-rpc'),
      strategy: z.string().min(1).max(64).optional(),
      tokenBudget: z.number().int().min(1024).max(200_000).optional(),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const threadEventsSpec: ControlMethodSpec = {
  name: 'thread.events',
  request: z
    .object({
      threadId: z.string().min(1),
      afterSeq: z.number().int().nonnegative().default(0),
      limit: z.number().int().min(1).max(500).default(200),
    })
    .strict(),
  response: DomainEventEnvelopeSchema,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'subscription',
};

export const contextGetSpec: ControlMethodSpec = {
  name: 'context.get',
  request: z
    .object({
      threadId: z.string().min(1),
      byteBudget: z.number().int().min(1024).max(131_072).default(32_768),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const contextEventsSpec: ControlMethodSpec = {
  name: 'context.events',
  request: z
    .object({
      threadId: z.string().min(1),
      afterSeq: z.number().int().nonnegative().default(0),
      beforeSeq: z.number().int().positive().optional(),
      limit: z.number().int().min(1).max(500).default(100),
    })
    .strict(),
  response: PassthroughObj,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const sessionControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [threadOpenSpec.name]: threadOpenSpec,
  [threadPromptSpec.name]: threadPromptSpec,
  [threadSteerSpec.name]: threadSteerSpec,
  [threadCancelSpec.name]: threadCancelSpec,
  [threadSwitchDriverSpec.name]: threadSwitchDriverSpec,
  [threadForkSpec.name]: threadForkSpec,
  [threadCloseSpec.name]: threadCloseSpec,
  [threadAttachObservedSpec.name]: threadAttachObservedSpec,
  [threadListSpec.name]: threadListSpec,
  [contextPreviewSpec.name]: contextPreviewSpec,
  [threadEventsSpec.name]: threadEventsSpec,
  [contextGetSpec.name]: contextGetSpec,
  [contextEventsSpec.name]: contextEventsSpec,
});

export type ThreadOpenRequest = z.infer<typeof OpenRequest>;
