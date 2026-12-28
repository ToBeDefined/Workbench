import type { DatabaseSync } from 'node:sqlite';
import { z, type ZodType } from 'zod';
import type { CallerScope } from '@wb/contracts/policy';
import type { ContextStore } from '../store.js';
import type { ContextRecordsRepo } from '../records-repo.js';

export type ScopeCarrier = CallerScope & { grants?: readonly string[] };

export interface ToolBindingContextLike {
  taskId?: string;
  threadId?: string;
  bindingId?: string;
  sessionId?: string;
  workspaceRoot?: string;
  allowedTaskIds?: readonly string[];
  allowedThreadIds?: readonly string[];
  role?: string;
}

export interface ToolCallContextLike {
  callerScope: ScopeCarrier;
  signal: AbortSignal;
  reportProgress(textOrData: string | Record<string, unknown>): void;
  auditId: string;
  now(): number;
  bindingContext?: ToolBindingContextLike;
  toolFilter?: unknown;
  role?: string;
}

export interface ContextToolContentBlock {
  type: 'text';
  text: string;
}

export interface ContextToolResult {
  content: ContextToolContentBlock[];
  isError?: boolean;
  details?: unknown;
  structuredContent?: Record<string, unknown>;
  truncated?: boolean;
  [key: string]: unknown;
}

export interface ContextToolDef {
  name: string;
  description: string;
  inputSchema: ZodType;
  requiredScopes: string[];
  destructive: boolean;
  handler(args: never, ctx: ToolCallContextLike): Promise<ContextToolResult>;
  maxInlineBytes?: number;
  timeoutMs?: number;
}

export interface ToolRegistryLike {
  register(def: ContextToolDef, opts?: { override?: boolean }): void;
}

export interface ArtifactSliceLike {
  sha256: string;
  mimeType: string;
  isBinary?: boolean;
  binary?: boolean;
  bytesRead: number;
  byteOffset: number;
  text: string | null;
  base64?: string;
  truncated: boolean;
}

export interface ArtifactStoreLike {
  readSlice(input: { sha256: string; byteOffset?: number; byteLength?: number }): ArtifactSliceLike;
}

export interface OutcomeReportRecord {
  reportId: string;
  attemptId: string;
  outcomeReportKey: string;
  outcome: string;
  summary: string;
  threadId: string;
  workUnitId?: string;
  evidenceArtifactIds: string[];
  reportedAt: number;
  deduplicated?: boolean;
}

export interface ContextToolsDeps {
  db: DatabaseSync;
  contextStore?: ContextStore;
  recordsRepo?: ContextRecordsRepo;
  artifactStore?: ArtifactStoreLike;
  now?: () => number;
  coordinator?: boolean;
  coordinatorScope?: boolean | readonly string[];
  callerScope?: ScopeCarrier;
  authorizeThread?: (ctx: ToolCallContextLike, threadId: string) => boolean | Promise<boolean>;
  authorizeArtifact?: (ctx: ToolCallContextLike, artifactId: string, sha256: string) => boolean | Promise<boolean>;
  resolveArtifactSha256?: (artifactId: string) => string | undefined;
  resolveAllowedOutcomes?: (
    args: { attemptId: string; workUnitId?: string; threadId?: string },
    ctx: ToolCallContextLike,
  ) => readonly string[] | undefined | Promise<readonly string[] | undefined>;
  onOutcomeReported?: (report: OutcomeReportRecord, ctx: ToolCallContextLike) => void | Promise<void>;
  onPlanProposed?: (proposal: { threadId: string; planId: string; version: number; summary: string; steps: string[] }) => void | Promise<void>;
  onDelegate?: (args: { threadId: string; role?: string; objective: string }, ctx: ToolCallContextLike) => unknown | Promise<unknown>;
  queryEvidence?: (args: { threadId: string; limit: number; cursor: number }, ctx: ToolCallContextLike) => Promise<unknown[]>;
}

export function scopeList(scope: ScopeCarrier): string[] {
  return [...scope.scopes, ...(Array.isArray(scope.grants) ? scope.grants : [])];
}

export function isLocalOwnerScope(scope: ScopeCarrier): boolean {
  const s = scopeList(scope);
  return s.includes('local:all') || s.includes('*') || s.includes('scope:cross') || scope.kind === 'local-owner';
}

export function hasScopeGrant(scope: ScopeCarrier, required: string): boolean {
  const s = scopeList(scope);
  return s.includes(required) || s.includes('*') || s.includes('local:all');
}

export function okResult(data: Record<string, unknown>, summaryText?: string): ContextToolResult {
  return {
    content: [{ type: 'text', text: summaryText ?? JSON.stringify(data) }],
    isError: false,
    details: data,
    structuredContent: data,
  };
}

export function errResult(code: string, message: string, extra: Record<string, unknown> = {}): ContextToolResult {
  const payload = { ok: false, code, error: message, ...extra };
  return {
    content: [{ type: 'text', text: JSON.stringify(payload) }],
    isError: true,
    details: payload,
    structuredContent: payload,
  };
}

export function utf8Len(s: string): number {
  return Buffer.byteLength(s, 'utf8');
}

export function safeJsonParse(text: string): unknown {
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return text;
  }
}

function allowedTaskIdsOf(ctx: ToolCallContextLike): Set<string> {
  const bc = ctx.bindingContext;
  return new Set([...(bc?.taskId ? [bc.taskId] : []), ...(bc?.allowedTaskIds ?? [])]);
}

export async function isThreadAuthorized(deps: ContextToolsDeps, ctx: ToolCallContextLike, threadId: string): Promise<boolean> {
  if (deps.authorizeThread) return Boolean(await deps.authorizeThread(ctx, threadId));
  if (isLocalOwnerScope(ctx.callerScope)) return true;

  const bc = ctx.bindingContext;
  const allowedThreads = new Set([...(bc?.threadId ? [bc.threadId] : []), ...(bc?.allowedThreadIds ?? [])]);
  const allowedTasks = allowedTaskIdsOf(ctx);

  const row = deps.db.prepare('SELECT id, task_id, parent_thread_id FROM threads WHERE id = ?').get(threadId) as
    | { id: string; task_id: string | null; parent_thread_id: string | null }
    | undefined;
  if (!row) return false;
  if (row.task_id && allowedTasks.has(row.task_id)) return true;
  if (allowedThreads.has(row.id)) return true;

  // Child threads of an allowed thread are authorized (bounded ancestor walk, cycle-safe).
  const visited = new Set<string>([row.id]);
  let parent = row.parent_thread_id;
  for (let i = 0; i < 32 && parent && !visited.has(parent); i++) {
    if (allowedThreads.has(parent)) return true;
    visited.add(parent);
    const pRow = deps.db.prepare('SELECT parent_thread_id FROM threads WHERE id = ?').get(parent) as { parent_thread_id: string | null } | undefined;
    parent = pRow?.parent_thread_id ?? null;
  }
  return false;
}

export async function resolveAuthorizedThread(
  deps: ContextToolsDeps,
  ctx: ToolCallContextLike,
  requestedThreadId?: string,
): Promise<{ ok: true; threadId: string } | { ok: false; result: ContextToolResult }> {
  const bound = ctx.bindingContext?.threadId;
  const threadId = requestedThreadId ?? bound;
  if (!threadId) {
    return { ok: false, result: errResult('INVALID_INPUT', 'threadId is required when caller has no bound thread') };
  }
  if (!(await isThreadAuthorized(deps, ctx, threadId))) {
    return {
      ok: false,
      result: errResult('FORBIDDEN', `threadId '${threadId}' is outside caller's authorized threads/tasks`, { threadId, reasonCode: 'thread_scope_mismatch' }),
    };
  }
  return { ok: true, threadId };
}

export function provenanceFor(ctx: ToolCallContextLike, threadId: string): { authorKind: 'agent'; threadId: string; bindingId?: string } {
  const bindingId = ctx.bindingContext?.bindingId;
  return { authorKind: 'agent', threadId, ...(bindingId !== undefined ? { bindingId } : {}) };
}

export async function resolveAuthorizedArtifactSha(
  deps: ContextToolsDeps,
  ctx: ToolCallContextLike,
  artifactId: string,
  requestedThreadId?: string,
): Promise<{ ok: true; sha256: string } | { ok: false; result: ContextToolResult }> {
  let sha256: string | undefined;
  if (/^[0-9a-f]{64}$/.test(artifactId)) {
    sha256 = artifactId;
  } else {
    sha256 = deps.resolveArtifactSha256?.(artifactId);
    if (!sha256) {
      const byRel = deps.db.prepare('SELECT sha256 FROM artifacts WHERE rel_path = ? LIMIT 1').get(artifactId) as { sha256: string } | undefined;
      if (byRel) sha256 = byRel.sha256;
    }
    if (!sha256) {
      const byLink = deps.db.prepare('SELECT sha256 FROM artifact_links WHERE owner_id = ? LIMIT 1').get(artifactId) as { sha256: string } | undefined;
      if (byLink) sha256 = byLink.sha256;
    }
  }
  if (!sha256) {
    return { ok: false, result: errResult('NOT_FOUND', `artifact '${artifactId}' was not found`) };
  }
  const exists = deps.db.prepare('SELECT sha256 FROM artifacts WHERE sha256 = ?').get(sha256);
  if (!exists) {
    return { ok: false, result: errResult('NOT_FOUND', `artifact '${artifactId}' blob is not in CAS index`) };
  }

  if (deps.authorizeArtifact) {
    const ok = await deps.authorizeArtifact(ctx, artifactId, sha256);
    if (!ok) return { ok: false, result: errResult('FORBIDDEN', `artifact '${artifactId}' is outside caller's authorized scope`) };
    return { ok: true, sha256 };
  }
  if (isLocalOwnerScope(ctx.callerScope)) return { ok: true, sha256 };

  const links = deps.db.prepare('SELECT owner_kind, owner_id FROM artifact_links WHERE sha256 = ?').all(sha256) as Array<{ owner_kind: string; owner_id: string }>;
  const allowedTasks = allowedTaskIdsOf(ctx);
  for (const tid of [ctx.bindingContext?.threadId, requestedThreadId]) {
    if (!tid) continue;
    const tr = deps.db.prepare('SELECT task_id FROM threads WHERE id = ?').get(tid) as { task_id: string | null } | undefined;
    if (tr?.task_id) allowedTasks.add(tr.task_id);
  }
  let restrictedLinkFound = false;
  let matchedLink = false;
  for (const l of links) {
    if (l.owner_kind === 'task') {
      restrictedLinkFound = true;
      if (allowedTasks.has(l.owner_id)) matchedLink = true;
    } else if (l.owner_kind === 'thread') {
      restrictedLinkFound = true;
      if (await isThreadAuthorized(deps, ctx, l.owner_id)) matchedLink = true;
    } else if (l.owner_kind === 'work_unit') {
      const wu = deps.db.prepare('SELECT task_id FROM work_units WHERE id = ?').get(l.owner_id) as { task_id: string } | undefined;
      if (wu) {
        restrictedLinkFound = true;
        if (allowedTasks.has(wu.task_id)) matchedLink = true;
      }
    } else if (l.owner_kind === 'session_binding') {
      const sb = deps.db.prepare('SELECT thread_id FROM session_bindings WHERE id = ?').get(l.owner_id) as { thread_id: string } | undefined;
      if (sb) {
        restrictedLinkFound = true;
        if (await isThreadAuthorized(deps, ctx, sb.thread_id)) matchedLink = true;
      }
    } else if (l.owner_kind === 'event') {
      const ev = deps.db.prepare('SELECT thread_id FROM events WHERE event_id = ?').get(l.owner_id) as { thread_id: string | null } | undefined;
      if (ev?.thread_id) {
        restrictedLinkFound = true;
        if (await isThreadAuthorized(deps, ctx, ev.thread_id)) matchedLink = true;
      }
    }
  }
  if (restrictedLinkFound) {
    if (!matchedLink) {
      return { ok: false, result: errResult('FORBIDDEN', `artifact '${artifactId}' belongs to another task/thread`, { reasonCode: 'artifact_scope_mismatch' }) };
    }
    return { ok: true, sha256 };
  }

  // Unlinked blobs (256-bit content hash) still require an authorized caller thread context.
  const threadCheck = await resolveAuthorizedThread(deps, ctx, requestedThreadId);
  if (!threadCheck.ok) {
    return { ok: false, result: errResult('FORBIDDEN', `artifact '${artifactId}' requires an authorized thread context`, { reasonCode: 'artifact_scope_mismatch' }) };
  }
  return { ok: true, sha256 };
}

export const threadIdField = z.string().min(1).max(200).optional();

export function buildContextGetTool(deps: ContextToolsDeps): ContextToolDef {
  const schema = z
    .object({
      threadId: threadIdField,
      kinds: z.array(z.string().regex(/^[a-z][a-z0-9_]*$/)).max(20).optional(),
      includeAdrs: z.boolean().default(true),
      includeHypotheses: z.boolean().default(true),
      byteBudget: z.number().int().min(1024).max(65_536).default(16_384),
    })
    .strict();

  return {
    name: 'wb_context_get',
    description: 'Read active ContextFabric blocks, ADRs and open hypotheses for an authorized thread. Use small kinds filter or byteBudget; do not dump whole history.',
    inputSchema: schema,
    requiredScopes: ['context:read'],
    destructive: false,
    maxInlineBytes: 96 * 1024,
    handler: async (rawArgs, ctx) => {
      const args = rawArgs as z.infer<typeof schema>;
      const th = await resolveAuthorizedThread(deps, ctx, args.threadId);
      if (!th.ok) return th.result;

      const blocks: Array<{ kind: string; version: number; content: unknown; createdAt: number }> = [];
      if (args.kinds && args.kinds.length > 0) {
        for (const k of args.kinds) {
          const b = deps.db
            .prepare("SELECT kind, version, content_json, created_at FROM context_blocks WHERE thread_id = ? AND kind = ? AND status = 'active' ORDER BY version DESC LIMIT 1")
            .get(th.threadId, k) as { kind: string; version: number; content_json: string; created_at: number } | undefined;
          if (b) blocks.push({ kind: b.kind, version: b.version, content: safeJsonParse(b.content_json), createdAt: b.created_at });
        }
      } else {
        const rows = deps.db
          .prepare("SELECT kind, version, content_json, created_at FROM context_blocks WHERE thread_id = ? AND status = 'active' ORDER BY kind ASC")
          .all(th.threadId) as Array<{ kind: string; version: number; content_json: string; created_at: number }>;
        for (const b of rows) blocks.push({ kind: b.kind, version: b.version, content: safeJsonParse(b.content_json), createdAt: b.created_at });
      }

      const adrs = args.includeAdrs
        ? deps.db
            .prepare("SELECT id, title, decision, status FROM adr_records WHERE thread_id = ? AND status != 'superseded' ORDER BY created_at ASC LIMIT 50")
            .all(th.threadId)
        : [];
      const hypotheses = args.includeHypotheses
        ? deps.db
            .prepare('SELECT id, statement, status, note FROM hypothesis_records WHERE thread_id = ? ORDER BY created_at ASC LIMIT 50')
            .all(th.threadId)
        : [];

      const payload: Record<string, unknown> = { ok: true, threadId: th.threadId, blocks, adrs, hypotheses, truncated: false };
      while (utf8Len(JSON.stringify(payload)) > args.byteBudget && (blocks.length > 0 || adrs.length > 0 || hypotheses.length > 0)) {
        if (blocks.length > 0) blocks.pop();
        else if (hypotheses.length > 0) hypotheses.pop();
        else if (adrs.length > 0) adrs.pop();
        payload.truncated = true;
      }
      return okResult(payload);
    },
  };
}

export function buildDelegateTool(deps: ContextToolsDeps): ContextToolDef {
  const schema = z
    .object({
      threadId: threadIdField,
      objective: z.string().min(1).max(4000),
      role: z.enum(['scout', 'planner', 'critic', 'writer', 'verifier', 'test_author']).optional(),
    })
    .strict();
  return {
    name: 'wb_delegate',
    description: 'Coordinator-only: delegate a bounded subtask objective to orchestration. Not available to worker bindings.',
    inputSchema: schema,
    requiredScopes: ['context:delegate'],
    destructive: true,
    handler: async (rawArgs, ctx) => {
      const args = rawArgs as z.infer<typeof schema>;
      if (!isLocalOwnerScope(ctx.callerScope) && !hasScopeGrant(ctx.callerScope, 'context:delegate')) {
        return errResult('FORBIDDEN', 'wb_delegate requires coordinator scope');
      }
      const th = await resolveAuthorizedThread(deps, ctx, args.threadId);
      if (!th.ok) return th.result;
      if (!deps.onDelegate) {
        return okResult({ ok: true, accepted: true, queued: false, threadId: th.threadId, objective: args.objective, ...(args.role !== undefined ? { role: args.role } : {}) });
      }
      const res = await deps.onDelegate({ threadId: th.threadId, objective: args.objective, ...(args.role !== undefined ? { role: args.role } : {}) }, ctx);
      return okResult({ ok: true, accepted: true, threadId: th.threadId, result: res ?? null });
    },
  };
}
