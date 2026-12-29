import { z } from 'zod';

export const DiffRefsModelSchema = z
  .object({
    base_sha: z.string().optional(),
    start_sha: z.string().optional(),
    head_sha: z.string().optional(),
  })
  .passthrough();

export type DiffRefsModel = z.infer<typeof DiffRefsModelSchema>;

const HeadPipelineSchema = z
  .object({
    id: z.number(),
    iid: z.number().optional(),
    sha: z.string().optional(),
    ref: z.string().optional(),
    status: z.string().optional(),
    web_url: z.string().optional(),
    created_at: z.string().optional(),
    updated_at: z.string().optional(),
  })
  .passthrough();

export const MrModelSchema = z
  .object({
    id: z.number().optional(),
    iid: z.number(),
    project_id: z.number().optional(),
    sha: z.string().optional(),
    diff_refs: DiffRefsModelSchema.nullable().optional(),
    source_branch: z.string(),
    target_branch: z.string(),
    source_project_id: z.number().nullable().optional(),
    target_project_id: z.number().nullable().optional(),
    state: z.string(),
    draft: z.boolean().optional(),
    work_in_progress: z.boolean().optional(),
    title: z.string().optional(),
    description: z.string().nullable().optional(),
    merge_status: z.string().optional(),
    detailed_merge_status: z.string().optional(),
    has_conflicts: z.boolean().optional(),
    blocking_discussions_resolved: z.boolean().optional(),
    updated_at: z.string().optional(),
    created_at: z.string().optional(),
    web_url: z.string().optional(),
    head_pipeline: HeadPipelineSchema.nullable().optional(),
  })
  .passthrough();

export type MrModel = z.infer<typeof MrModelSchema>;
export const MergeRequestReadModelSchema = MrModelSchema;
export type MergeRequestReadModel = MrModel;

export const DiffFileModelSchema = z
  .object({
    old_path: z.string(),
    new_path: z.string(),
    a_mode: z.string().optional(),
    b_mode: z.string().optional(),
    diff: z.string().default(''),
    new_file: z.boolean().optional(),
    renamed_file: z.boolean().optional(),
    deleted_file: z.boolean().optional(),
    collapsed: z.boolean().optional(),
    too_large: z.boolean().optional(),
    generated_file: z.boolean().optional(),
  })
  .passthrough();

export type MrDiffFileModel = z.infer<typeof DiffFileModelSchema>;
export const DiffFileReadModelSchema = DiffFileModelSchema;

export const PipelineModelSchema = z
  .object({
    id: z.number(),
    iid: z.number().optional(),
    project_id: z.number().optional(),
    sha: z.string(),
    ref: z.string().optional(),
    status: z.string(),
    source: z.string().optional(),
    created_at: z.string().optional(),
    updated_at: z.string().optional(),
    web_url: z.string().optional(),
  })
  .passthrough();

export type PipelineReadModel = z.infer<typeof PipelineModelSchema>;

export const PipelineJobModelSchema = z
  .object({
    id: z.number(),
    name: z.string(),
    status: z.string(),
    stage: z.string().optional(),
    allow_failure: z.boolean().optional(),
    created_at: z.string().optional(),
    started_at: z.string().nullable().optional(),
    finished_at: z.string().nullable().optional(),
    duration: z.number().nullable().optional(),
    web_url: z.string().optional(),
    runner: z.record(z.string(), z.unknown()).nullable().optional(),
    pipeline: z
      .object({
        id: z.number().optional(),
        iid: z.number().optional(),
        sha: z.string().optional(),
        ref: z.string().optional(),
        status: z.string().optional(),
      })
      .passthrough()
      .optional(),
  })
  .passthrough();

export type PipelineJobReadModel = z.infer<typeof PipelineJobModelSchema>;

export const DiscussionNoteModelSchema = z
  .object({
    id: z.number(),
    body: z.string(),
    system: z.boolean().optional(),
    resolvable: z.boolean().optional(),
    resolved: z.boolean().optional(),
    author: z.record(z.string(), z.unknown()).optional(),
    position: z.record(z.string(), z.unknown()).nullable().optional(),
    created_at: z.string().optional(),
    updated_at: z.string().optional(),
  })
  .passthrough();

export type DiscussionNoteModel = z.infer<typeof DiscussionNoteModelSchema>;

export const DiscussionModelSchema = z
  .object({
    id: z.string(),
    individual_note: z.boolean().optional(),
    notes: z.array(DiscussionNoteModelSchema).default([]),
  })
  .passthrough();

export type DiscussionReadModel = z.infer<typeof DiscussionModelSchema>;

export class IncompleteDiffRefsError extends Error {
  readonly code = 'INCOMPLETE_DIFF_REFS';
  readonly reasonCode = 'diff_refs_incomplete';
  readonly retryable = true;
  readonly iid: number;
  readonly project: string | number;

  constructor(project: string | number, iid: number, detail?: string) {
    super(`MR ${String(project)}!${iid} has incomplete diff_refs (missing diff_refs/base_sha/head_sha)${detail ? `: ${detail}` : ''}; refusing to fabricate SHAs`);
    this.name = 'IncompleteDiffRefsError';
    this.iid = iid;
    this.project = project;
  }
}

export function hasCompleteDiffRefs(mr: MrModel): boolean {
  const dr = mr.diff_refs;
  if (!dr) return false;
  const head = dr.head_sha ?? mr.sha;
  return typeof dr.base_sha === 'string' && dr.base_sha.length > 0 && typeof head === 'string' && head.length > 0;
}

export function assertCompleteDiffRefs(mr: MrModel, project: string | number = '?'): void {
  if (!hasCompleteDiffRefs(mr)) {
    throw new IncompleteDiffRefsError(project, mr.iid, 'missing diff_refs or base_sha');
  }
}

export function collectFlatItems(source: AsyncIterable<unknown> | Iterable<unknown> | Promise<AsyncIterable<unknown> | Iterable<unknown>>): Promise<unknown[]> {
  return (async () => {
    const resolved = await source;
    const out: unknown[] = [];
    if (Symbol.asyncIterator in Object(resolved)) {
      for await (const item of resolved as AsyncIterable<unknown>) {
        if (Array.isArray(item)) out.push(...item);
        else out.push(item);
      }
      return out;
    }
    for (const item of resolved as Iterable<unknown>) {
      if (Array.isArray(item)) out.push(...item);
      else out.push(item);
    }
    return out;
  })();
}

/**
 * Safe compatibility between legacy merge_status and newer detailed_merge_status.
 * Returns undefined when API provided neither (never invents 'mergeable').
 */
export function resolveMergeStatus(mr: Pick<MrModel, 'detailed_merge_status' | 'merge_status'>): string | undefined {
  if (typeof mr.detailed_merge_status === 'string' && mr.detailed_merge_status.length > 0) return mr.detailed_merge_status;
  if (typeof mr.merge_status === 'string' && mr.merge_status.length > 0) return mr.merge_status;
  return undefined;
}

export function isDraftMr(mr: Pick<MrModel, 'draft' | 'work_in_progress' | 'title'>): boolean {
  if (typeof mr.draft === 'boolean') return mr.draft;
  if (typeof mr.work_in_progress === 'boolean') return mr.work_in_progress;
  return typeof mr.title === 'string' && /^draft:/i.test(mr.title.trim());
}

export async function collectAllPages<T>(source: AsyncIterable<T> | Iterable<T> | Promise<AsyncIterable<T> | Iterable<T>>): Promise<T[]> {
  const resolved = await source;
  const out: T[] = [];
  if (Symbol.asyncIterator in Object(resolved)) {
    for await (const item of resolved as AsyncIterable<T>) out.push(item);
    return out;
  }
  for (const item of resolved as Iterable<T>) out.push(item);
  return out;
}
