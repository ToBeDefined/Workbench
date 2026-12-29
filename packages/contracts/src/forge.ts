import { z } from 'zod';
import { RiskClassSchema } from './policy.js';
import type { RiskClass } from './policy.js';
import { DiffAnnotationSchema, DiffPositionSchema } from './viewer.js';

export type { DiffPosition, DiffAnnotation } from './viewer.js';

export const ForgeKindSchema = z.string().min(1);
export type ForgeKind = string;

export const ForgeSpecificSchema = z.record(z.string(), z.unknown());

export const NormalizedCiStatusSchema = z.enum([
  'queued',
  'running',
  'passed',
  'failed',
  'canceled',
  'skipped',
  'manual_blocked',
  'infra_waiting',
]);
export type NormalizedCiStatus = z.infer<typeof NormalizedCiStatusSchema>;

export const CiStatusNormalizationSchema = z
  .object({
    normalized: NormalizedCiStatusSchema,
    blocking: z.boolean(),
  })
  .strict();

export type CiStatusNormalization = z.infer<typeof CiStatusNormalizationSchema>;

export const DiffRefsSchema = z
  .object({
    base_sha: z.string().optional(),
    start_sha: z.string().optional(),
    head_sha: z.string().optional(),
    baseSha: z.string().optional(),
    startSha: z.string().optional(),
    headSha: z.string().optional(),
  })
  .strict();

export type DiffRefs = z.infer<typeof DiffRefsSchema>;

export const PipelineJobSchema = z
  .object({
    id: z.union([z.number().int().positive(), z.string().min(1)]),
    name: z.string().min(1),
    status: z.string().min(1),
    stage: z.string().optional(),
    normalized: NormalizedCiStatusSchema.optional(),
    blocking: z.boolean().optional(),
    allowFailure: z.boolean().optional(),
    webUrl: z.string().optional(),
    failureReason: z.string().optional(),
    startedAt: z.string().optional(),
    finishedAt: z.string().optional(),
    forgeSpecific: ForgeSpecificSchema.optional(),
  })
  .strict();

export type PipelineJob = z.infer<typeof PipelineJobSchema>;

export const PipelineSchema = z
  .object({
    id: z.union([z.number().int().positive(), z.string().min(1)]).optional(),
    sha: z.string().min(1),
    ref: z.string().optional(),
    status: z.string().min(1),
    normalized: NormalizedCiStatusSchema.optional(),
    blocking: z.boolean().optional(),
    webUrl: z.string().optional(),
    createdAt: z.string().optional(),
    updatedAt: z.string().optional(),
    source: z.string().optional(),
    jobs: z.array(PipelineJobSchema).optional(),
    forgeSpecific: ForgeSpecificSchema.optional(),
  })
  .strict();

export type Pipeline = z.infer<typeof PipelineSchema>;
export const CheckRunSchema = PipelineJobSchema;
export type CheckRun = PipelineJob;

export const ChangeRequestStateSchema = z.enum(['opened', 'closed', 'merged', 'locked', 'draft']);
export const ChangeRequestSchema = z
  .object({
    forge: z.string().min(1).default('gitlab'),
    projectId: z.union([z.string().min(1), z.number().int().positive()]).optional(),
    projectPath: z.string().optional(),
    iid: z.number().int().positive(),
    title: z.string().default(''),
    description: z.string().default(''),
    state: z.string().min(1).default('opened'),
    draft: z.boolean().default(false),
    sha: z.string().default(''),
    url: z.string().optional(),
    sourceBranch: z.string().default(''),
    targetBranch: z.string().default(''),
    sourceProjectId: z.union([z.string(), z.number()]).optional(),
    targetProjectId: z.union([z.string(), z.number()]).optional(),
    detailedMergeStatus: z.string().optional(),
    hasConflicts: z.boolean().optional(),
    blockingDiscussionsResolved: z.boolean().optional(),
    diffRefs: DiffRefsSchema.optional(),
    headPipeline: PipelineSchema.optional(),
    authorUsername: z.string().optional(),
    updatedAt: z.string().optional(),
    forgeSpecific: ForgeSpecificSchema.optional(),
  })
  .strict();

export type ChangeRequest = z.infer<typeof ChangeRequestSchema>;
export const MergeRequestSchema = ChangeRequestSchema;
export type MergeRequest = ChangeRequest;

export const FileDiffSchema = z
  .object({
    oldPath: z.string().optional(),
    newPath: z.string().min(1),
    status: z.enum(['added', 'modified', 'deleted', 'renamed']),
    patch: z.string(),
    additions: z.number().int().nonnegative().optional(),
    deletions: z.number().int().nonnegative().optional(),
    collapsed: z.boolean().optional(),
    tooLarge: z.boolean().optional(),
    nextCursor: z.string().optional(),
    forgeSpecific: ForgeSpecificSchema.optional(),
  })
  .strict();

export type FileDiff = z.infer<typeof FileDiffSchema>;

export const DiffSummarySchema = z
  .object({
    baseSha: z.string().optional(),
    startSha: z.string().optional(),
    headSha: z.string().optional(),
    mergeBaseSha: z.string().optional(),
    diffRefs: DiffRefsSchema.optional(),
    filesCount: z.number().int().nonnegative().default(0),
    additions: z.number().int().nonnegative().optional(),
    deletions: z.number().int().nonnegative().optional(),
    hasTooLargeDiff: z.boolean().optional(),
    files: z
      .array(
        z
          .object({
            oldPath: z.string().optional(),
            newPath: z.string().min(1),
            status: z.enum(['added', 'modified', 'deleted', 'renamed']).optional(),
            additions: z.number().int().nonnegative().optional(),
            deletions: z.number().int().nonnegative().optional(),
            collapsed: z.boolean().optional(),
            tooLarge: z.boolean().optional(),
          })
          .strict()
      )
      .optional(),
    forgeSpecific: ForgeSpecificSchema.optional(),
  })
  .strict();

export type DiffSummary = z.infer<typeof DiffSummarySchema>;

export const DiscussionNoteSchema = z
  .object({
    id: z.union([z.number().int(), z.string().min(1)]),
    author: z.string().optional(),
    body: z.string(),
    createdAt: z.union([z.string(), z.number()]).optional(),
    updatedAt: z.string().optional(),
    system: z.boolean().optional(),
    forgeSpecific: ForgeSpecificSchema.optional(),
  })
  .strict();

export type DiscussionNote = z.infer<typeof DiscussionNoteSchema>;

export const DiscussionPositionSchema = DiffPositionSchema;

export const DiscussionSchema = z
  .object({
    id: z.string().min(1),
    notes: z.array(DiscussionNoteSchema).default([]),
    resolved: z.boolean().optional(),
    resolvable: z.boolean().optional(),
    individualNote: z.boolean().optional(),
    position: DiscussionPositionSchema.optional(),
    outdatedPosition: z.boolean().optional(),
    outdated: z.boolean().optional(),
    annotations: z.array(DiffAnnotationSchema).optional(),
    forgeSpecific: ForgeSpecificSchema.optional(),
  })
  .strict();

export type Discussion = z.infer<typeof DiscussionSchema>;

export const ProjectRefSchema = z.union([z.string().min(1), z.number().int().positive()]);
export type ProjectRef = z.infer<typeof ProjectRefSchema>;

const ProjectInput = { project: ProjectRefSchema };
const WriteRiskInput = { riskClass: RiskClassSchema.optional() };

export const CreateOrUpdateDraftMrInputSchema = z
  .object({
    ...ProjectInput,
    sourceBranch: z.string().min(1),
    targetBranch: z.string().min(1),
    title: z.string().min(1),
    description: z.string().optional(),
    keepDraft: z.boolean().optional(),
    ...WriteRiskInput,
  })
  .strict();
export type CreateOrUpdateDraftMrInput = z.infer<typeof CreateOrUpdateDraftMrInputSchema>;

export const UpsertReportCommentInputSchema = z
  .object({
    ...ProjectInput,
    iid: z.number().int().positive(),
    logicalKey: z.string().min(1),
    body: z.string().min(1),
    uploads: z.array(z.string()).optional(),
    ...WriteRiskInput,
  })
  .strict();
export type UpsertReportCommentInput = z.infer<typeof UpsertReportCommentInputSchema>;

export const ReplyDiscussionInputSchema = z
  .object({
    ...ProjectInput,
    iid: z.number().int().positive(),
    discussionId: z.string().min(1),
    body: z.string().min(1),
    ...WriteRiskInput,
  })
  .strict();
export type ReplyDiscussionInput = z.infer<typeof ReplyDiscussionInputSchema>;

export const ReportCommentResultSchema = z
  .object({
    commentId: z.union([z.number().int(), z.string().min(1)]),
    url: z.string().optional(),
    created: z.boolean(),
    updated: z.boolean().optional(),
  })
  .strict();
export type ReportCommentResult = z.infer<typeof ReportCommentResultSchema>;

export const JobLogTailSchema = z
  .object({
    text: z.string(),
    truncated: z.boolean(),
    jobId: z.union([z.number().int(), z.string().min(1)]),
    totalBytes: z.number().int().nonnegative().optional(),
  })
  .strict();
export type JobLogTail = z.infer<typeof JobLogTailSchema>;

export const FORGE_METHOD_RISK_CLASS: Readonly<Record<string, RiskClass>> = Object.freeze({
  getChangeRequest: 'low',
  getDiffSummary: 'low',
  getFileDiff: 'low',
  getDiscussions: 'low',
  listPipelines: 'low',
  getJobLogTail: 'low',
  listChecks: 'low',
  createOrUpdateDraftMr: 'medium',
  upsertReportComment: 'medium',
  replyDiscussion: 'medium',
});

export interface ForgeProvider {
  readonly kind?: string;
  getChangeRequest(input: { project: ProjectRef; iid: number }): Promise<ChangeRequest>;
  getDiffSummary(input: { project: ProjectRef; iid: number }): Promise<DiffSummary>;
  getFileDiff(input: {
    project: ProjectRef;
    iid: number;
    path?: string;
    oldPath?: string;
    cursor?: string;
  }): Promise<FileDiff[]>;
  getDiscussions(input: { project: ProjectRef; iid: number }): Promise<Discussion[]>;
  listPipelines(input: { project: ProjectRef; iid?: number; sha?: string; ref?: string }): Promise<Pipeline[]>;
  getJobLogTail(input: {
    project: ProjectRef;
    jobId: number | string;
    maxBytes?: number;
  }): Promise<JobLogTail>;
  createOrUpdateDraftMr(input: CreateOrUpdateDraftMrInput): Promise<ChangeRequest>;
  upsertReportComment(input: UpsertReportCommentInput): Promise<ReportCommentResult>;
  replyDiscussion?(input: ReplyDiscussionInput): Promise<DiscussionNote>;
  listChecks?(input: { project: ProjectRef; sha?: string; iid?: number }): Promise<CheckRun[]>;
}
