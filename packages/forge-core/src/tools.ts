import { z } from 'zod';
import { callerHasScope } from '@wb/contracts/policy';
import { ProjectRefSchema, type ForgeProvider, type ProjectRef } from '@wb/contracts/forge';
import type { ToolCallContext, ToolDef, ToolResult } from '@wb/tool-gateway/types';
import type { ToolRegistry } from '@wb/tool-gateway/registry';

export const FORGE_READ_SCOPE = 'forge:read';
export const FORGE_WRITE_SCOPE = 'forge:write';

export const FORGE_TOOL_NAMES = Object.freeze([
  'forge_mr_get',
  'forge_mr_diff_files',
  'forge_mr_file_diff',
  'forge_mr_discussions',
  'forge_ci_jobs',
  'forge_ci_trace_tail',
  'forge_mr_reply',
  'forge_ci_retry',
] as const);

export const DEFAULT_BYTE_BUDGET = 16 * 1024;
export const MAX_BYTE_BUDGET = 64 * 1024;
export const DEFAULT_TRACE_MAX_BYTES = 16 * 1024;
export const MAX_TRACE_BYTES = 32 * 1024;

export interface ForgeToolProvider extends ForgeProvider {
  listJobs?(input: { project: ProjectRef; pipelineId?: number | string }): Promise<unknown[]>;
  retryJob?(input: { project: ProjectRef; jobId: number | string }): Promise<unknown>;
  retryPipeline?(input: { project: ProjectRef; pipelineId: number | string }): Promise<unknown>;
}

export interface AuthorizedMrEntry {
  project: string | number;
  iid: number;
  draft?: boolean | undefined;
}

export interface ForgeWriteAuthRequest {
  toolName: string;
  project: ProjectRef;
  iid: number;
  ctx: ToolCallContext;
}

export interface CreateForgeToolsOptions {
  provider?: ForgeToolProvider | undefined;
  resolveProvider?: ((args: Record<string, unknown>, ctx: ToolCallContext) => ForgeToolProvider) | undefined;
  authorizedMrs?: readonly AuthorizedMrEntry[] | undefined;
  getAuthorizedMrs?: ((ctx: ToolCallContext) => Promise<readonly AuthorizedMrEntry[]> | readonly AuthorizedMrEntry[]) | undefined;
  authorizeMr?: ((req: ForgeWriteAuthRequest) => boolean | Promise<boolean>) | undefined;
  /** Default true: write tools only operate on Draft MRs. */
  requireDraft?: boolean | undefined;
  defaultByteBudget?: number | undefined;
  maxByteBudget?: number | undefined;
}

function clampBudget(b: number | undefined, opts: CreateForgeToolsOptions, fallback?: number): number {
  const def = fallback ?? opts.defaultByteBudget ?? DEFAULT_BYTE_BUDGET;
  const maxCap = opts.maxByteBudget ?? MAX_BYTE_BUDGET;
  if (b === undefined || !Number.isFinite(b)) return Math.max(512, Math.min(maxCap, def));
  return Math.max(512, Math.min(maxCap, Math.floor(b)));
}

function utf8Len(s: string): number {
  return Buffer.byteLength(s, 'utf8');
}

function toTextPayload(payload: Record<string, unknown>, isError = false): ToolResult {
  return {
    content: [{ type: 'text', text: JSON.stringify(payload) }],
    ...(isError ? { isError: true } : {}),
    details: payload,
    structuredContent: payload,
  };
}

function errResult(code: string, message: string, extra: Record<string, unknown> = {}): ToolResult {
  return toTextPayload({ ok: false, code, reasonCode: code.toLowerCase(), error: message, ...extra }, true);
}

function permissionDenied(reasonCode: string, message: string): ToolResult {
  return toTextPayload({
    ok: false,
    code: 'POLICY_DENIED',
    domainCode: 'POLICY_DENIED',
    reasonCode,
    forbidden: true,
    error: message,
  }, true);
}

function callerHasGrant(ctx: ToolCallContext, scope: string): boolean {
  const c = ctx.callerScope;
  if (!c) return false;
  if (Array.isArray(c.grants) && (c.grants.includes(scope) || c.grants.includes('*'))) return true;
  return callerHasScope(c, scope);
}

function isLocalOwnerScope(ctx: ToolCallContext): boolean {
  const c = ctx.callerScope;
  if (!c) return false;
  return c.kind === 'local-owner' || (c.scopes.includes('local:all') && c.channelKind === 'uds-owner');
}

function resolveProvider(opts: CreateForgeToolsOptions, args: Record<string, unknown>, ctx: ToolCallContext): ForgeToolProvider | ToolResult {
  const p = opts.resolveProvider ? opts.resolveProvider(args, ctx) : opts.provider;
  if (!p || typeof p.getChangeRequest !== 'function') {
    return errResult('FORGE_PROVIDER_UNAVAILABLE', 'No forge provider configured/resolved for this request');
  }
  return p;
}

function isToolResult(v: unknown): v is ToolResult {
  return Boolean(v && typeof v === 'object' && Array.isArray((v as ToolResult).content));
}

function clampPageArgs(raw: { cursor?: string; limit?: number }): { offset: number; limit: number } {
  const offset = raw.cursor !== undefined && /^\d+$/.test(raw.cursor) ? Number(raw.cursor) : 0;
  const limit = raw.limit !== undefined && Number.isFinite(raw.limit)
    ? Math.max(1, Math.min(200, Math.floor(raw.limit)))
    : 50;
  return { offset: Math.max(0, Math.floor(offset)), limit };
}

function fitListToBudget(
  pageItems: unknown[],
  totalAvailable: number,
  baseOffset: number,
  budget: number,
  extraMeta: Record<string, unknown>,
  collectionKey: string,
): ToolResult {
  const build = (k: number): Record<string, unknown> => {
    const slice = pageItems.slice(0, k);
    const hasMore = baseOffset + k < baseOffset + totalAvailable || totalAvailable > pageItems.length;
    const nextIdx = baseOffset + k;
    const out: Record<string, unknown> = {
      ok: true,
      [collectionKey]: slice,
      returned: slice.length,
      totalAvailable: baseOffset + totalAvailable,
      truncated: hasMore,
      byteBudget: budget,
      ...extraMeta,
    };
    if (hasMore) out.nextCursor = String(nextIdx);
    return out;
  };

  let lo = 0;
  let hi = pageItems.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (utf8Len(JSON.stringify(build(mid))) <= budget) lo = mid;
    else hi = mid - 1;
  }
  const finalPayload = build(lo);
  return toTextPayload(finalPayload, utf8Len(JSON.stringify(finalPayload)) > budget);
}

function fitObjectToBudget(obj: Record<string, unknown>, budget: number): Record<string, unknown> {
  if (utf8Len(JSON.stringify(obj)) <= budget) return obj;
  const clone: Record<string, unknown> = { ...obj, truncated: true };
  const stringKeys = Object.keys(clone).filter((k) => typeof clone[k] === 'string').sort((a, b) => String(clone[b]).length - String(clone[a]).length);
  for (let round = 0; round < 40; round++) {
    if (utf8Len(JSON.stringify(clone)) <= budget) return clone;
    const longestKey = stringKeys[0];
    if (!longestKey) break;
    const cur = String(clone[longestKey]);
    if (cur.length <= 120) break;
    clone[longestKey] = cur.slice(0, Math.max(60, Math.floor(cur.length / 2))) + '…[truncated]';
    stringKeys.sort((a, b) => String(clone[b]).length - String(clone[a]).length);
  }
  return clone;
}

function sliceUtf8Tail(text: string, maxBytes: number): { text: string; truncatedPrefix: boolean } {
  const buf = Buffer.from(text, 'utf8');
  if (buf.length <= maxBytes) return { text, truncatedPrefix: false };
  let start = buf.length - maxBytes;
  // Advance to next UTF-8 code point boundary so re-encoded length never exceeds maxBytes.
  while (start < buf.length && (buf[start] & 0xc0) === 0x80) start += 1;
  return { text: buf.subarray(start).toString('utf8'), truncatedPrefix: true };
}

function safeErrorText(err: unknown): string {
  return String(err instanceof Error ? err.message : String(err)).slice(0, 500);
}

async function checkWriteAuthorization(
  toolName: string,
  project: ProjectRef,
  iid: number,
  ctx: ToolCallContext,
  provider: ForgeToolProvider,
  opts: CreateForgeToolsOptions,
): Promise<ToolResult | null> {
  if (!callerHasGrant(ctx, FORGE_WRITE_SCOPE)) {
    return permissionDenied('missing_forge_write_scope', `tool '${toolName}' requires '${FORGE_WRITE_SCOPE}' external write scope`);
  }

  if (opts.authorizeMr) {
    const allowed = await opts.authorizeMr({ toolName, project, iid, ctx });
    if (!allowed) return permissionDenied('authorize_hook_denied', `write tool '${toolName}' denied for MR ${String(project)}!${iid} by task authorizer`);
  } else {
    const list = opts.getAuthorizedMrs ? await opts.getAuthorizedMrs(ctx) : opts.authorizedMrs;
    if (list) {
      const entry = list.find((e) => String(e.project) === String(project) && e.iid === iid);
      if (!entry) {
        return permissionDenied('mr_outside_task_authorized_scope', `MR ${String(project)}!${iid} is not in the current task's authorized Draft MR list`);
      }
      if (entry.draft === false) {
        return permissionDenied('mr_not_draft_authorized', `MR ${String(project)}!${iid} is authorized only as non-Draft (write tools require Draft MR)`);
      }
    } else if (!isLocalOwnerScope(ctx)) {
      // Fail closed for agent callers when no task-authorized MR scope was injected by harness.
      return permissionDenied('task_mr_scope_unconfigured', 'agent write tools require harness-injected authorized Draft MR scope');
    }
  }

  if (opts.requireDraft !== false) {
    let mr;
    try {
      mr = await provider.getChangeRequest({ project, iid });
    } catch (err) {
      return errResult('MR_LOOKUP_FAILED', `failed to load MR metadata before write authorization: ${safeErrorText(err)}`);
    }
    if (!(mr.draft === true || mr.state === 'draft')) {
      return permissionDenied('target_mr_not_draft', `MR ${String(project)}!${iid} is not a Draft MR (draft=${String(mr.draft)}, state=${mr.state}); default write scope only allows task-owned Draft MRs`);
    }
  }

  return null;
}

const PagingInput = {
  cursor: z.string().max(100).optional(),
  limit: z.number().int().positive().max(200).optional(),
  byteBudget: z.number().int().positive().optional(),
};

export function createForgeToolDefs(opts: CreateForgeToolsOptions): ToolDef[] {
  const defs: ToolDef[] = [
    {
      name: 'forge_mr_get',
      description: 'Get normalized merge request metadata (read-only, byte-budgeted).',
      inputSchema: z.object({ project: ProjectRefSchema, iid: z.number().int().positive() }).strict(),
      requiredScopes: [FORGE_READ_SCOPE],
      destructive: false,
      handler: async (raw, ctx) => {
        const a = raw as { project: ProjectRef; iid: number };
        const p = resolveProvider(opts, raw as Record<string, unknown>, ctx);
        if (isToolResult(p)) return p;
        try {
          const mr = await p.getChangeRequest({ project: a.project, iid: a.iid });
          const obj = { ok: true, mergeRequest: mr as unknown as Record<string, unknown> };
          return toTextPayload(fitObjectToBudget(obj, clampBudget(undefined, opts)));
        } catch (err) {
          return errResult('FORGE_READ_FAILED', safeErrorText(err));
        }
      },
    },
    {
      name: 'forge_mr_diff_files',
      description: 'List changed file entries of an MR diff (paginated, byte-budgeted, no full patch bodies by default).',
      inputSchema: z.object({ project: ProjectRefSchema, iid: z.number().int().positive(), ...PagingInput }).strict(),
      requiredScopes: [FORGE_READ_SCOPE],
      destructive: false,
      handler: async (raw, ctx) => {
        const a = raw as { project: ProjectRef; iid: number; cursor?: string; limit?: number; byteBudget?: number };
        const p = resolveProvider(opts, raw as Record<string, unknown>, ctx);
        if (isToolResult(p)) return p;
        const { offset, limit } = clampPageArgs(a);
        const budget = clampBudget(a.byteBudget, opts);
        try {
          const summary = await p.getDiffSummary({ project: a.project, iid: a.iid });
          const allFiles = (summary.files ?? []) as unknown[];
          const page = allFiles.slice(offset, offset + limit);
          return fitListToBudget(page, Math.max(page.length, allFiles.length - offset), offset, budget, {
            filesCount: summary.filesCount,
            ...(summary.baseSha !== undefined ? { baseSha: summary.baseSha } : {}),
            ...(summary.headSha !== undefined ? { headSha: summary.headSha } : {}),
          }, 'files');
        } catch (err) {
          return errResult('FORGE_DIFF_FILES_FAILED', safeErrorText(err));
        }
      },
    },
    {
      name: 'forge_mr_file_diff',
      description: 'Get patch diff for one file of an MR (paginated via cursor, byte-budgeted).',
      inputSchema: z
        .object({ project: ProjectRefSchema, iid: z.number().int().positive(), path: z.string().min(1).optional(), oldPath: z.string().min(1).optional(), cursor: z.string().max(200).optional(), byteBudget: z.number().int().positive().optional() })
        .strict(),
      requiredScopes: [FORGE_READ_SCOPE],
      destructive: false,
      handler: async (raw, ctx) => {
        const a = raw as { project: ProjectRef; iid: number; path?: string; oldPath?: string; cursor?: string; byteBudget?: number };
        const p = resolveProvider(opts, raw as Record<string, unknown>, ctx);
        if (isToolResult(p)) return p;
        const budget = clampBudget(a.byteBudget, opts);
        try {
          const files = await p.getFileDiff({
            project: a.project,
            iid: a.iid,
            ...(a.path !== undefined ? { path: a.path } : {}),
            ...(a.oldPath !== undefined ? { oldPath: a.oldPath } : {}),
            ...(a.cursor !== undefined ? { cursor: a.cursor } : {}),
          });
          // Fit full file diffs into budget; if even one full file exceeds budget, trim its patch to fit with byte cursor.
          const fullFit = fitListToBudget(files, files.length, 0, budget, {}, 'files');
          const firstPayload = fullFit.structuredContent as Record<string, unknown>;
          if (files.length > 0 && (firstPayload.returned as number) === 0) {
            const f = files[0] as unknown as Record<string, unknown>;
            const patch = typeof f.patch === 'string' ? f.patch : '';
            // Binary search maximum patch prefix length that fits budget along with envelope.
            let lo = 0;
            let hi = patch.length;
            const buildPatchPayload = (n: number) => {
              const hasMore = n < patch.length;
              const out: Record<string, unknown> = {
                ok: true,
                files: [{ ...f, patch: patch.slice(0, n) }],
                returned: 1,
                totalAvailable: files.length,
                truncated: hasMore,
                patchBytesTotal: utf8Len(patch),
                byteBudget: budget,
              };
              if (hasMore) out.nextCursor = String(n);
              return out;
            };
            while (lo < hi) {
              const mid = Math.ceil((lo + hi) / 2);
              if (utf8Len(JSON.stringify(buildPatchPayload(mid))) <= budget) lo = mid;
              else hi = mid - 1;
            }
            return toTextPayload(buildPatchPayload(lo));
          }
          return fullFit;
        } catch (err) {
          return errResult('FORGE_FILE_DIFF_FAILED', safeErrorText(err));
        }
      },
    },
    {
      name: 'forge_mr_discussions',
      description: 'List MR discussions/notes (paginated, byte-budgeted).',
      inputSchema: z.object({ project: ProjectRefSchema, iid: z.number().int().positive(), ...PagingInput }).strict(),
      requiredScopes: [FORGE_READ_SCOPE],
      destructive: false,
      handler: async (raw, ctx) => {
        const a = raw as { project: ProjectRef; iid: number; cursor?: string; limit?: number; byteBudget?: number };
        const p = resolveProvider(opts, raw as Record<string, unknown>, ctx);
        if (isToolResult(p)) return p;
        const { offset, limit } = clampPageArgs(a);
        const budget = clampBudget(a.byteBudget, opts);
        try {
          const all = (await p.getDiscussions({ project: a.project, iid: a.iid })) as unknown[];
          const page = all.slice(offset, offset + limit);
          return fitListToBudget(page, Math.max(page.length, all.length - offset), offset, budget, {}, 'discussions');
        } catch (err) {
          return errResult('FORGE_DISCUSSIONS_FAILED', safeErrorText(err));
        }
      },
    },
    {
      name: 'forge_ci_jobs',
      description: 'List CI jobs for a pipeline (paginated, byte-budgeted).',
      inputSchema: z
        .object({
          project: ProjectRefSchema,
          pipelineId: z.union([z.number(), z.string().min(1)]).optional(),
          ...PagingInput,
        })
        .strict(),
      requiredScopes: [FORGE_READ_SCOPE],
      destructive: false,
      handler: async (raw, ctx) => {
        const a = raw as { project: ProjectRef; pipelineId?: number | string; cursor?: string; limit?: number; byteBudget?: number };
        const p = resolveProvider(opts, raw as Record<string, unknown>, ctx);
        if (isToolResult(p)) return p;
        const { offset, limit } = clampPageArgs(a);
        const budget = clampBudget(a.byteBudget, opts);
        try {
          let jobs: unknown[];
          if (p.listJobs) {
            jobs = (await p.listJobs({ project: a.project, ...(a.pipelineId !== undefined ? { pipelineId: a.pipelineId } : {}) })) as unknown[];
          } else if (p.listChecks) {
            jobs = (await p.listChecks({ project: a.project })) as unknown[];
          } else {
            return errResult('UNSUPPORTED_CAPABILITY', 'provider does not implement listJobs or listChecks');
          }
          const page = jobs.slice(offset, offset + limit);
          return fitListToBudget(page, Math.max(page.length, jobs.length - offset), offset, budget, {}, 'jobs');
        } catch (err) {
          return errResult('FORGE_JOBS_FAILED', safeErrorText(err));
        }
      },
    },
    {
      name: 'forge_ci_trace_tail',
      description: 'Fetch tail of a CI job trace with strict byte cap (default 16KB tail) and job metadata; never returns full trace.',
      inputSchema: z
        .object({
          project: ProjectRefSchema,
          jobId: z.union([z.number(), z.string().min(1)]),
          maxBytes: z.number().int().positive().optional(),
        })
        .strict(),
      requiredScopes: [FORGE_READ_SCOPE],
      destructive: false,
      handler: async (raw, ctx) => {
        const a = raw as { project: ProjectRef; jobId: number | string; maxBytes?: number };
        const p = resolveProvider(opts, raw as Record<string, unknown>, ctx);
        if (isToolResult(p)) return p;
        const maxBytes = Math.max(256, Math.min(MAX_TRACE_BYTES, a.maxBytes ?? DEFAULT_TRACE_MAX_BYTES));
        try {
          const res = (await p.getJobLogTail({ project: a.project, jobId: a.jobId, maxBytes })) as unknown as Record<string, unknown> & { text: string };
          const rawText = typeof res.text === 'string' ? res.text : String(res.text ?? '');
          const tail = sliceUtf8Tail(rawText, maxBytes);
          const payload: Record<string, unknown> = {
            ...res,
            ok: true,
            text: tail.text,
            jobId: res.jobId ?? a.jobId,
            truncated: Boolean(res.truncated) || tail.truncatedPrefix || rawText.length !== tail.text.length || utf8Len(rawText) > maxBytes,
            maxBytes,
          };
          // Total JSON envelope capped well below gateway 32KB inline limit, keeping full tail text intact.
          return toTextPayload(fitObjectToBudget(payload, Math.min(maxBytes + 2_048, 31 * 1024)));
        } catch (err) {
          return errResult('FORGE_TRACE_FAILED', safeErrorText(err));
        }
      },
    },
    {
      name: 'forge_mr_reply',
      description: 'Reply to a discussion on an authorized task-owned Draft MR (external write scope forge:write + task Draft MR authorization required).',
      inputSchema: z
        .object({
          project: ProjectRefSchema,
          iid: z.number().int().positive(),
          discussionId: z.string().min(1),
          body: z.string().min(1).max(20_000),
        })
        .strict(),
      requiredScopes: [FORGE_WRITE_SCOPE],
      destructive: false,
      handler: async (raw, ctx) => {
        const a = raw as { project: ProjectRef; iid: number; discussionId: string; body: string };
        const p = resolveProvider(opts, raw as Record<string, unknown>, ctx);
        if (isToolResult(p)) return p;
        const denied = await checkWriteAuthorization('forge_mr_reply', a.project, a.iid, ctx, p, opts);
        if (denied) return denied;
        if (!p.replyDiscussion) return errResult('UNSUPPORTED_CAPABILITY', 'provider does not implement replyDiscussion');
        try {
          const r = await p.replyDiscussion({ project: a.project, iid: a.iid, discussionId: a.discussionId, body: a.body });
          return toTextPayload({ ok: true, result: r as unknown as Record<string, unknown> });
        } catch (err) {
          return errResult('FORGE_REPLY_FAILED', safeErrorText(err));
        }
      },
    },
    {
      name: 'forge_ci_retry',
      description: 'Retry a CI job or pipeline associated with an authorized task-owned Draft MR (external write scope forge:write required).',
      inputSchema: z
        .object({
          project: ProjectRefSchema,
          iid: z.number().int().positive(),
          jobId: z.union([z.number(), z.string().min(1)]).optional(),
          pipelineId: z.union([z.number(), z.string().min(1)]).optional(),
        })
        .strict(),
      requiredScopes: [FORGE_WRITE_SCOPE],
      destructive: false,
      handler: async (raw, ctx) => {
        const a = raw as { project: ProjectRef; iid: number; jobId?: number | string; pipelineId?: number | string };
        if (a.jobId === undefined && a.pipelineId === undefined) {
          return errResult('INVALID_INPUT', 'forge_ci_retry requires jobId or pipelineId');
        }
        const p = resolveProvider(opts, raw as Record<string, unknown>, ctx);
        if (isToolResult(p)) return p;
        const denied = await checkWriteAuthorization('forge_ci_retry', a.project, a.iid, ctx, p, opts);
        if (denied) return denied;
        try {
          if (a.jobId !== undefined) {
            if (!p.retryJob) return errResult('UNSUPPORTED_CAPABILITY', 'provider does not implement retryJob');
            const r = await p.retryJob({ project: a.project, jobId: a.jobId });
            return toTextPayload({ ok: true, result: r });
          }
          if (!p.retryPipeline) return errResult('UNSUPPORTED_CAPABILITY', 'provider does not implement retryPipeline');
          const r = await p.retryPipeline({ project: a.project, pipelineId: a.pipelineId as string | number });
          return toTextPayload({ ok: true, result: r });
        } catch (err) {
          return errResult('FORGE_RETRY_FAILED', safeErrorText(err));
        }
      },
    },
  ];

  return defs;
}

export function registerForgeTools(registry: ToolRegistry, opts: CreateForgeToolsOptions): ToolDef[] {
  const defs = createForgeToolDefs(opts);
  for (const d of defs) registry.register(d);
  return defs;
}
