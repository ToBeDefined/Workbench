import { z } from 'zod';
import { LOCAL_CONTROL_SCOPE, LOCAL_READ_SCOPE } from '../policy.js';
import {
  ChangeRequestSchema,
  CreateOrUpdateDraftMrInputSchema,
  DiffSummarySchema,
  DiscussionNoteSchema,
  DiscussionSchema,
  FileDiffSchema,
  PipelineSchema,
  ProjectRefSchema,
  ReportCommentResultSchema,
} from '../forge.js';
import { CapabilitySummarySchema } from '../capability.js';
import { ViewerModelSchema } from '../viewer.js';
import type { ControlMethodSpec } from './core.js';

const OptionalProject = {
  project: ProjectRefSchema.optional(),
  repoRoot: z.string().min(1).optional(),
};

export const mrGetSpec: ControlMethodSpec = {
  name: 'mr.get',
  request: z
    .object({
      ...OptionalProject,
      iid: z.number().int().positive(),
    })
    .strict(),
  response: ChangeRequestSchema,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const mrListDiffSpec: ControlMethodSpec = {
  name: 'mr.listDiff',
  request: z
    .object({
      ...OptionalProject,
      iid: z.number().int().positive(),
      maxInlineBytes: z.number().int().positive().optional(),
    })
    .strict(),
  response: ViewerModelSchema,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const mrGetFileDiffSpec: ControlMethodSpec = {
  name: 'mr.getFileDiff',
  request: z
    .object({
      ...OptionalProject,
      iid: z.number().int().positive(),
      path: z.string().optional(),
      oldPath: z.string().optional(),
      cursor: z.string().optional(),
    })
    .strict(),
  response: z.union([FileDiffSchema, z.array(FileDiffSchema)]),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const mrDiscussionsSpec: ControlMethodSpec = {
  name: 'mr.discussions',
  request: z
    .object({
      ...OptionalProject,
      iid: z.number().int().positive(),
    })
    .strict(),
  response: z.array(DiscussionSchema),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const mrListPipelinesSpec: ControlMethodSpec = {
  name: 'mr.listPipelines',
  request: z
    .object({
      ...OptionalProject,
      iid: z.number().int().positive().optional(),
      sha: z.string().min(1).optional(),
      ref: z.string().min(1).optional(),
    })
    .strict(),
  response: z
    .object({
      pipelines: z.array(PipelineSchema),
      diffSummary: DiffSummarySchema.optional(),
    })
    .strict(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const mrCreateDraftSpec: ControlMethodSpec = {
  name: 'mr.createDraft',
  request: CreateOrUpdateDraftMrInputSchema,
  response: ChangeRequestSchema,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const mrReplySpec: ControlMethodSpec = {
  name: 'mr.reply',
  request: z
    .object({
      ...OptionalProject,
      iid: z.number().int().positive(),
      discussionId: z.string().min(1),
      body: z.string().min(1),
      riskClass: z.enum(['low', 'medium', 'high']).optional(),
    })
    .strict(),
  response: DiscussionNoteSchema,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const mrPostReportSpec: ControlMethodSpec = {
  name: 'mr.postReport',
  request: z
    .object({
      ...OptionalProject,
      iid: z.number().int().positive(),
      logicalKey: z.string().min(1),
      body: z.string().min(1),
      uploads: z.array(z.string()).optional(),
      riskClass: z.enum(['low', 'medium', 'high']).optional(),
    })
    .strict(),
  response: ReportCommentResultSchema,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const capabilityListSpec: ControlMethodSpec = {
  name: 'capability.list',
  request: z.object({ includeDisabled: z.boolean().optional() }).strict(),
  response: z.object({ capabilities: z.array(CapabilitySummarySchema) }).strict(),
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const capabilityReloadSpec: ControlMethodSpec = {
  name: 'capability.reload',
  request: z.object({ packId: z.string().min(1).optional() }).strict(),
  response: z
    .object({
      reloaded: z.array(z.string()),
      capabilities: z.array(CapabilitySummarySchema).optional(),
    })
    .strict(),
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const forgeMrControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [mrGetSpec.name]: mrGetSpec,
  [mrListDiffSpec.name]: mrListDiffSpec,
  [mrGetFileDiffSpec.name]: mrGetFileDiffSpec,
  [mrDiscussionsSpec.name]: mrDiscussionsSpec,
  [mrListPipelinesSpec.name]: mrListPipelinesSpec,
  [mrCreateDraftSpec.name]: mrCreateDraftSpec,
  [mrReplySpec.name]: mrReplySpec,
  [mrPostReportSpec.name]: mrPostReportSpec,
});

export const capabilityControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [capabilityListSpec.name]: capabilityListSpec,
  [capabilityReloadSpec.name]: capabilityReloadSpec,
});

export const forgeControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  ...forgeMrControlSpecs,
  ...capabilityControlSpecs,
});
