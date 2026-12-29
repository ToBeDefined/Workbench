import type { DiffAnnotation, Discussion, DiscussionNote, DiffPosition } from '@wb/contracts/forge';
import type { DiscussionReadModel, DiscussionNoteModel } from './models.js';
type DiscussionModel = DiscussionReadModel;
type DiscussionPosition = DiffPosition;

export interface CurrentDiffRefsLike {
  head_sha?: string | undefined;
  base_sha?: string | undefined;
  start_sha?: string | undefined;
  headSha?: string | undefined;
  baseSha?: string | undefined;
  startSha?: string | undefined;
}

export interface DiscussionAnnotationMapping {
  discussionId: string;
  id: string;
  outdatedPosition: boolean;
  outdated: boolean;
  annotatable: boolean;
  body: string;
  title: string;
  resolved?: boolean | undefined;
  notes: DiscussionNote[];
  position?: DiscussionPosition | undefined;
  path?: string | undefined;
  side?: 'old' | 'new' | undefined;
  line?: number | undefined;
  oldLine?: number | undefined;
  newLine?: number | undefined;
  annotation?: DiffAnnotation | undefined;
  annotations: DiffAnnotation[];
}

function firstNoteRaw(discussion: unknown): Record<string, unknown> | undefined {
  const d = discussion as { notes?: Array<Record<string, unknown>> };
  return Array.isArray(d.notes) && d.notes.length > 0 ? d.notes[0] : undefined;
}

function extractPosition(discussion: unknown): Record<string, unknown> | undefined {
  const d = discussion as { position?: unknown };
  if (d.position && typeof d.position === 'object') return d.position as Record<string, unknown>;
  const note = firstNoteRaw(discussion);
  if (note?.position && typeof note.position === 'object') return note.position as Record<string, unknown>;
  return undefined;
}

function toContractPosition(raw: Record<string, unknown> | undefined): DiscussionPosition | undefined {
  if (!raw) return undefined;
  const str = (k: string): string | undefined => (typeof raw[k] === 'string' && (raw[k] as string).length > 0 ? (raw[k] as string) : undefined);
  const num = (k: string): number | undefined => (typeof raw[k] === 'number' && (raw[k] as number) > 0 ? (raw[k] as number) : undefined);
  const positionType = str('position_type') ?? str('positionType');
  const out: DiscussionPosition = {
    ...(positionType !== undefined ? { position_type: positionType, positionType } : {}),
    ...(str('base_sha') !== undefined ? { base_sha: str('base_sha') } : {}),
    ...(str('start_sha') !== undefined ? { start_sha: str('start_sha') } : {}),
    ...(str('head_sha') !== undefined ? { head_sha: str('head_sha') } : {}),
    ...(str('baseSha') !== undefined ? { baseSha: str('baseSha') } : {}),
    ...(str('startSha') !== undefined ? { startSha: str('startSha') } : {}),
    ...(str('headSha') !== undefined ? { headSha: str('headSha') } : {}),
    ...(num('old_line') !== undefined ? { old_line: num('old_line') } : {}),
    ...(num('new_line') !== undefined ? { new_line: num('new_line') } : {}),
    ...(num('oldLine') !== undefined ? { oldLine: num('oldLine') } : {}),
    ...(num('newLine') !== undefined ? { newLine: num('newLine') } : {}),
    ...(str('old_path') !== undefined ? { old_path: str('old_path') } : {}),
    ...(str('new_path') !== undefined ? { new_path: str('new_path') } : {}),
    ...(str('oldPath') !== undefined ? { oldPath: str('oldPath') } : {}),
    ...(str('newPath') !== undefined ? { newPath: str('newPath') } : {}),
  };
  return Object.keys(out).length > 0 ? out : undefined;
}

function mapNotes(discussion: unknown): DiscussionNote[] {
  const d = discussion as { notes?: Array<Record<string, unknown>> };
  if (!Array.isArray(d.notes)) return [];
  return d.notes.map((n) => {
    const authorObj = n.author && typeof n.author === 'object' ? (n.author as Record<string, unknown>) : undefined;
    const author = typeof n.author === 'string' ? n.author : (typeof authorObj?.username === 'string' ? authorObj.username : undefined);
    return {
      id: typeof n.id === 'number' || (typeof n.id === 'string' && n.id) ? (n.id as number | string) : String(n.id ?? '0'),
      body: typeof n.body === 'string' ? n.body : '',
      ...(author !== undefined ? { author } : {}),
      ...(typeof n.created_at === 'string' ? { createdAt: n.created_at } : {}),
      ...(typeof n.updated_at === 'string' ? { updatedAt: n.updated_at } : {}),
      ...(typeof n.system === 'boolean' ? { system: n.system } : {}),
    };
  });
}

export function mapDiscussionToAnnotation(
  discussion: DiscussionModel | Discussion | Record<string, unknown>,
  currentDiffRefs: CurrentDiffRefsLike,
): DiscussionAnnotationMapping {
  const d = discussion as Record<string, unknown>;
  const id = typeof d.id === 'string' ? d.id : String(d.id ?? '');
  const notes = mapNotes(discussion);
  const body = notes.map((n) => n.body).filter(Boolean).join('\n\n') || (typeof d.body === 'string' ? d.body : '');
  const titleSource = notes[0]?.body ?? body;
  const title = titleSource.split('\n')[0].slice(0, 80) || 'Discussion';
  const rawPosition = extractPosition(discussion);
  const position = toContractPosition(rawPosition);
  const resolved = typeof d.resolved === 'boolean' ? d.resolved : (typeof notes[0]?.forgeSpecific?.resolved === 'boolean' ? notes[0].forgeSpecific.resolved : undefined);
  const resolvedFromRaw = typeof (d.notes as Array<Record<string, unknown>> | undefined)?.[0]?.resolved === 'boolean'
    ? ((d.notes as Array<Record<string, unknown>>)[0].resolved as boolean)
    : undefined;
  const resolvedValue = resolved ?? resolvedFromRaw;

  const curHead = currentDiffRefs.head_sha ?? currentDiffRefs.headSha;
  const curBase = currentDiffRefs.base_sha ?? currentDiffRefs.baseSha;
  const curStart = currentDiffRefs.start_sha ?? currentDiffRefs.startSha;

  let outdatedPosition = true;
  let side: 'old' | 'new' | undefined;
  let line: number | undefined;
  let oldLine: number | undefined;
  let newLine: number | undefined;
  let path: string | undefined;

  if (rawPosition) {
    const positionType = rawPosition.position_type ?? rawPosition.positionType;
    const headSha = (rawPosition.head_sha ?? rawPosition.headSha) as string | undefined;
    const baseSha = (rawPosition.base_sha ?? rawPosition.baseSha) as string | undefined;
    const startSha = (rawPosition.start_sha ?? rawPosition.startSha) as string | undefined;
    const newL = rawPosition.new_line ?? rawPosition.newLine;
    const oldL = rawPosition.old_line ?? rawPosition.oldLine;
    newLine = typeof newL === 'number' && newL > 0 ? newL : undefined;
    oldLine = typeof oldL === 'number' && oldL > 0 ? oldL : undefined;
    line = newLine ?? oldLine;
    side = newLine !== undefined ? 'new' : (oldLine !== undefined ? 'old' : undefined);
    path = (rawPosition.new_path ?? rawPosition.newPath ?? rawPosition.old_path ?? rawPosition.oldPath) as string | undefined;

    let shaMatches = false;
    if (typeof headSha === 'string' && headSha.length > 0) {
      shaMatches = Boolean(curHead) && headSha === curHead;
    } else {
      const baseOk = Boolean(baseSha && curBase && baseSha === curBase);
      const startOk = Boolean(startSha && curStart && startSha === curStart);
      shaMatches = baseOk || startOk;
    }

    if (positionType === 'text' && shaMatches && line !== undefined && side !== undefined && path) {
      outdatedPosition = false;
    } else {
      side = undefined;
      line = undefined;
      oldLine = undefined;
      newLine = undefined;
      path = undefined;
    }
  }

  if (outdatedPosition) {
    return {
      discussionId: id,
      id,
      outdatedPosition: true,
      outdated: true,
      annotatable: false,
      body,
      title,
      ...(resolvedValue !== undefined ? { resolved: resolvedValue } : {}),
      notes,
      ...(position !== undefined ? { position } : {}),
      annotations: [],
    };
  }

  const annotation: DiffAnnotation = {
    path: path!,
    side: side!,
    line: line!,
    title,
    body,
    tone: 'info',
    discussionId: id,
    ...(curHead !== undefined ? { newSha: curHead } : {}),
    ...(curBase !== undefined ? { baseSha: curBase } : {}),
    outdated: false,
    outdatedPosition: false,
    ...(position !== undefined ? { position } : {}),
  };

  return {
    discussionId: id,
    id,
    outdatedPosition: false,
    outdated: false,
    annotatable: true,
    body,
    title,
    ...(resolvedValue !== undefined ? { resolved: resolvedValue } : {}),
    notes,
    ...(position !== undefined ? { position } : {}),
    path,
    side,
    line,
    ...(oldLine !== undefined ? { oldLine } : {}),
    ...(newLine !== undefined ? { newLine } : {}),
    annotation,
    annotations: [annotation],
  };
}

export function mapDiscussions(
  discussions: Array<DiscussionModel | Discussion | Record<string, unknown>>,
  currentDiffRefs: CurrentDiffRefsLike,
): DiscussionAnnotationMapping[] {
  return discussions.map((d) => mapDiscussionToAnnotation(d, currentDiffRefs));
}

export function collectAnnotations(mappings: DiscussionAnnotationMapping[]): DiffAnnotation[] {
  return mappings.flatMap((m) => m.annotations);
}

export function discussionToContract(
  discussion: DiscussionModel | Record<string, unknown>,
  currentDiffRefs: CurrentDiffRefsLike,
): Discussion {
  const mapping = mapDiscussionToAnnotation(discussion, currentDiffRefs);
  const raw = discussion as Record<string, unknown>;
  const rawNotes = Array.isArray(raw.notes) ? (raw.notes as DiscussionNoteModel[]) : [];
  const resolvable = rawNotes.some((n) => n?.resolvable === true);
  return {
    id: mapping.discussionId,
    notes: mapping.notes,
    individualNote: Boolean(raw.individual_note),
    resolvable,
    ...(mapping.resolved !== undefined ? { resolved: mapping.resolved } : {}),
    ...(mapping.position !== undefined ? { position: mapping.position } : {}),
    outdatedPosition: mapping.outdatedPosition,
    outdated: mapping.outdatedPosition,
    annotations: mapping.annotations,
    forgeSpecific: {
      annotatable: mapping.annotatable,
      ...(mapping.path !== undefined ? { path: mapping.path, line: mapping.line, side: mapping.side } : {}),
    },
  };
}
