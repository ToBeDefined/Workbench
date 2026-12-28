import { z } from 'zod';

export const ViewerModelKindSchema = z.enum([
  'markdown',
  'code',
  'diff',
  'table',
  'timeline',
  'metrics',
  'gallery',
  'dag',
  'device_live',
  'html_sandbox',
  'stack',
]);
export type ViewerModelKind = z.infer<typeof ViewerModelKindSchema>;

export const DiffSideSchema = z.enum(['old', 'new']);
export type DiffSide = z.infer<typeof DiffSideSchema>;

export const DiffPositionSchema = z
  .object({
    positionType: z.string().optional(),
    position_type: z.string().optional(),
    baseSha: z.string().optional(),
    startSha: z.string().optional(),
    headSha: z.string().optional(),
    base_sha: z.string().optional(),
    start_sha: z.string().optional(),
    head_sha: z.string().optional(),
    oldLine: z.number().int().positive().optional(),
    newLine: z.number().int().positive().optional(),
    old_line: z.number().int().positive().optional(),
    new_line: z.number().int().positive().optional(),
    oldPath: z.string().optional(),
    newPath: z.string().optional(),
    old_path: z.string().optional(),
    new_path: z.string().optional(),
  })
  .strict();

export type DiffPosition = z.infer<typeof DiffPositionSchema>;

export const DiffAnnotationSchema = z
  .object({
    path: z.string().min(1),
    side: DiffSideSchema,
    line: z.number().int().positive(),
    title: z.string(),
    body: z.string(),
    tone: z.string().optional(),
    findingId: z.string().optional(),
    discussionId: z.string().optional(),
    oldSha: z.string().optional(),
    newSha: z.string().optional(),
    baseSha: z.string().optional(),
    outdated: z.boolean().optional(),
    outdatedPosition: z.boolean().optional(),
    position: DiffPositionSchema.optional(),
  })
  .strict();

export type DiffAnnotation = z.infer<typeof DiffAnnotationSchema>;

const MarkdownViewerSchema = z
  .object({
    kind: z.literal('markdown'),
    text: z.string(),
    basePath: z.string().optional(),
  })
  .strict();

const CodeViewerSchema = z
  .object({
    kind: z.literal('code'),
    fileName: z.string().min(1),
    lang: z.string().optional(),
    content: z.string().optional(),
    artifactId: z.string().optional(),
    lineStart: z.number().int().positive().optional(),
    highlights: z
      .array(
        z
          .object({
            from: z.number().int().positive(),
            to: z.number().int().positive(),
            tone: z.string(),
            note: z.string().optional(),
          })
          .strict()
      )
      .optional(),
  })
  .strict();

const DiffFileEntrySchema = z
  .object({
    oldPath: z.string().optional(),
    newPath: z.string(),
    status: z.enum(['added', 'modified', 'deleted', 'renamed']),
    patch: z.string(),
    nextCursor: z.string().optional(),
    additions: z.number().int().nonnegative().optional(),
    deletions: z.number().int().nonnegative().optional(),
  })
  .strict();

const DiffViewerSchema = z
  .object({
    kind: z.literal('diff'),
    title: z.string().optional(),
    files: z.array(DiffFileEntrySchema),
    annotations: z.array(DiffAnnotationSchema).optional(),
    baseSha: z.string().optional(),
    headSha: z.string().optional(),
    treeHash: z.string().optional(),
  })
  .strict();

const TableViewerSchema = z
  .object({
    kind: z.literal('table'),
    columns: z.array(
      z
        .object({
          key: z.string(),
          title: z.string(),
          align: z.enum(['start', 'center', 'end']).optional(),
        })
        .strict()
    ),
    rows: z.array(
      z
        .object({
          id: z.string(),
          cells: z.record(z.string(), z.union([z.string(), z.object({ badge: z.string(), tone: z.string() }).strict()])),
        })
        .strict()
    ),
    nextCursor: z.string().optional(),
  })
  .strict();

const MetricsViewerSchema = z
  .object({
    kind: z.literal('metrics'),
    stats: z.array(z.object({ label: z.string(), value: z.string(), tone: z.string().optional() }).strict()),
    series: z.array(z.object({ name: z.string(), points: z.array(z.array(z.number())) }).strict()).optional(),
  })
  .strict();

const GalleryViewerSchema = z
  .object({
    kind: z.literal('gallery'),
    items: z.array(
      z
        .object({
          id: z.string(),
          caption: z.string().optional(),
          imageArtifactId: z.string(),
          thumbArtifactId: z.string().optional(),
          videoArtifactId: z.string().optional(),
        })
        .strict()
    ),
  })
  .strict();

const DagViewerSchema = z
  .object({
    kind: z.literal('dag'),
    nodes: z.array(
      z
        .object({
          id: z.string(),
          label: z.string(),
          status: z.string(),
          subtitle: z.string().optional(),
        })
        .strict()
    ),
    edges: z.array(z.object({ from: z.string(), to: z.string(), label: z.string().optional() }).strict()),
  })
  .strict();

const DeviceLiveViewerSchema = z
  .object({
    kind: z.literal('device_live'),
    provider: z.literal('baguette-web'),
    url: z.string(),
    deviceNativeId: z.string(),
  })
  .strict();

const HtmlSandboxViewerSchema = z
  .object({
    kind: z.literal('html_sandbox'),
    htmlArtifactId: z.string(),
    csp: z.string(),
    allowedMessageTypes: z.array(z.string()),
  })
  .strict();

export interface TimelineViewerModel {
  kind: 'timeline';
  items: Array<{
    id: string;
    at: number;
    title: string;
    body?: string | undefined;
    tone?: string | undefined;
    artifactRefs?: string[] | undefined;
    nested?: ViewerModel | undefined;
  }>;
  nextCursor?: string | undefined;
}

export interface StackViewerModel {
  kind: 'stack';
  children: ViewerModel[];
  layout?: 'vertical' | 'split' | 'tabs' | undefined;
}

export type ViewerModel =
  | z.infer<typeof MarkdownViewerSchema>
  | z.infer<typeof CodeViewerSchema>
  | z.infer<typeof DiffViewerSchema>
  | z.infer<typeof TableViewerSchema>
  | TimelineViewerModel
  | z.infer<typeof MetricsViewerSchema>
  | z.infer<typeof GalleryViewerSchema>
  | z.infer<typeof DagViewerSchema>
  | z.infer<typeof DeviceLiveViewerSchema>
  | z.infer<typeof HtmlSandboxViewerSchema>
  | StackViewerModel;

const TimelineViewerSchema = z
  .object({
    kind: z.literal('timeline'),
    items: z.array(
      z
        .object({
          id: z.string(),
          at: z.number(),
          title: z.string(),
          body: z.string().optional(),
          tone: z.string().optional(),
          artifactRefs: z.array(z.string()).optional(),
          nested: z.lazy((): z.ZodType<ViewerModel> => ViewerModelSchema).optional(),
        })
        .strict()
    ),
    nextCursor: z.string().optional(),
  })
  .strict();

const StackViewerSchema = z
  .object({
    kind: z.literal('stack'),
    children: z.array(z.lazy((): z.ZodType<ViewerModel> => ViewerModelSchema)),
    layout: z.enum(['vertical', 'split', 'tabs']).optional(),
  })
  .strict();

export const ViewerModelSchema: z.ZodType<ViewerModel> = z.discriminatedUnion('kind', [
  MarkdownViewerSchema,
  CodeViewerSchema,
  DiffViewerSchema,
  TableViewerSchema,
  TimelineViewerSchema,
  MetricsViewerSchema,
  GalleryViewerSchema,
  DagViewerSchema,
  DeviceLiveViewerSchema,
  HtmlSandboxViewerSchema,
  StackViewerSchema,
]);

export function safeParseViewerModel(value: unknown): { success: true; data: ViewerModel } | { success: false; error: z.ZodError } {
  const r = ViewerModelSchema.safeParse(value);
  if (r.success) return { success: true, data: r.data };
  return { success: false, error: r.error };
}
