import { z } from 'zod';

export const JobStatusSchema = z.enum([
  'queued',
  'pending',
  'running',
  'succeeded',
  'failed',
  'timed_out',
  'cancelled',
  'spawn_error',
  'orphaned',
]);
export type JobStatus = z.infer<typeof JobStatusSchema>;

export const JobPriorityLaneSchema = z.enum(['high', 'normal', 'background']);
export type JobPriorityLane = z.infer<typeof JobPriorityLaneSchema>;

export const JobSpecSchema = z
  .object({
    id: z.string().min(1).optional(),
    kind: z.string().min(1),
    argv: z.array(z.string().min(1)).min(1),
    cwd: z.string().min(1),
    env: z.record(z.string(), z.string()).optional(),
    envAllowlist: z.array(z.string()).optional(),
    timeoutMs: z.number().int().positive(),
    idleTimeoutMs: z.number().int().positive().optional(),
    maxInlineBytes: z.number().int().positive().optional(),
    maxOutputBytesInline: z.number().int().positive().optional(),
    lane: JobPriorityLaneSchema.default('normal'),
    priorityLane: JobPriorityLaneSchema.optional(),
    ownerTaskId: z.string().min(1).optional(),
    ownerBindingId: z.string().min(1).optional(),
    expectedArtifacts: z.array(z.string().min(1)).optional(),
  })
  .strict();

export type JobSpec = z.infer<typeof JobSpecSchema>;

export const JobTailSchema = z
  .object({
    stdout: z.string(),
    stderr: z.string(),
    stdoutHead: z.string(),
    stderrHead: z.string(),
    truncated: z.boolean(),
    stdoutBytes: z.number().int().nonnegative(),
    stderrBytes: z.number().int().nonnegative(),
  })
  .strict();

export const JobResultSchema = z
  .object({
    id: z.string().optional(),
    kind: z.string().optional(),
    status: JobStatusSchema.optional(),
    exitCode: z.number().int().nullable().default(null),
    signal: z.string().nullable().default(null),
    timedOut: z.boolean().default(false),
    durationMs: z.number().nonnegative().default(0),
    stdoutSha256: z.string().default(''),
    stderrSha256: z.string().default(''),
    stdoutBytes: z.number().int().nonnegative().default(0),
    stderrBytes: z.number().int().nonnegative().default(0),
    truncated: z.boolean().default(false),
    headTailSummary: z.string().default(''),
    pid: z.number().int().optional(),
    pgid: z.number().int().optional(),
    cwd: z.string().optional(),
    startedAt: z.number().int().nonnegative().optional(),
    endedAt: z.number().int().nonnegative().optional(),
    cancelled: z.boolean().optional(),
    cancelReason: z.string().optional(),
    escalatedToSigkill: z.boolean().optional(),
    spoolPaths: z.object({ stdout: z.string(), stderr: z.string() }).strict().optional(),
    tail: JobTailSchema.optional(),
    envSnapshotRedacted: z.record(z.string(), z.string()).optional(),
    stdoutArtifactId: z.string().optional(),
    stderrArtifactId: z.string().optional(),
    treeHashBefore: z.string().optional(),
    treeHashAfter: z.string().optional(),
    error: z.string().optional(),
  })
  .passthrough();

export type JobResult = z.infer<typeof JobResultSchema>;

export interface JobHandlerContext {
  jobId: string;
  cwd?: string;
  env?: Record<string, string>;
  signal?: AbortSignal;
  logger?: (line: string) => void;
  [key: string]: unknown;
}

export type JobHandler = (spec: JobSpec, ctx: JobHandlerContext) => Promise<JobResult>;
