import path from 'node:path';
import { existsSync, statSync } from 'node:fs';
import {
  CreateOrUpdateDraftMrInputSchema,
  UpsertReportCommentInputSchema,
  ReplyDiscussionInputSchema,
  ReportCommentResultSchema,
  type ChangeRequest,
  type CreateOrUpdateDraftMrInput,
  type DiscussionNote,
  type ReplyDiscussionInput,
  type ReportCommentResult,
  type UpsertReportCommentInput,
} from '@wb/contracts/forge';
const FORGE_WRITE_SCOPE = 'forge:write';
import { buildProjectEndpoint } from './fields.js';
import { getDefaultGlabRunner, type GlabJsonOptions, type GlabPaginatedOptions, type GlabRunner } from './glab-runner.js';
import {
  DiscussionNoteModelSchema,
  MrModelSchema,
  collectFlatItems,
  isDraftMr,
  resolveMergeStatus,
  type MrModel,
} from './models.js';
import { composeReportBodyWithMarker, hasCommentMarkerFor } from './comment-marker.js';
import { uploadMrAttachment, type UploadTransport } from './uploads.js';
import { runGit } from './secure-fetch.js';

export const FORGE_PUSH_SCOPE = 'forge:push';
export const MR_WRITE_REQUIRED_SCOPES = Object.freeze([FORGE_WRITE_SCOPE]);
export const MR_PUSH_REQUIRED_SCOPES = Object.freeze([FORGE_PUSH_SCOPE]);

export interface ForgeWriteTransport {
  glabJson<T = unknown>(opts: GlabJsonOptions): Promise<T>;
  glabPaginatedNdjson?(opts: GlabPaginatedOptions): AsyncIterable<Record<string, unknown>> | Promise<Record<string, unknown>[]> | Iterable<Record<string, unknown>>;
  glabUpload?<T = Record<string, unknown>>(opts: Parameters<GlabRunner['glabUpload']>[0]): Promise<T>;
}

export interface MrWriteDeps {
  runner?: ForgeWriteTransport | GlabRunner | undefined;
  transport?: ForgeWriteTransport | undefined;
  hostname?: string | undefined;
  uploadTransport?: UploadTransport | undefined;
}

function resolveWriteTransport(deps: MrWriteDeps): ForgeWriteTransport {
  const t = deps.transport ?? deps.runner;
  if (t) {
    const anyT = t as ForgeWriteTransport;
    const out: ForgeWriteTransport = {
      glabJson: (opts) => anyT.glabJson(opts),
    };
    if (typeof anyT.glabPaginatedNdjson === 'function') {
      out.glabPaginatedNdjson = (opts) => anyT.glabPaginatedNdjson!(opts);
    }
    if (typeof anyT.glabUpload === 'function') {
      out.glabUpload = (opts) => anyT.glabUpload!(opts);
    }
    return out;
  }
  const def = getDefaultGlabRunner();
  return {
    glabJson: (opts) => def.glabJson(opts),
    glabPaginatedNdjson: (opts) => def.glabPaginatedNdjson(opts),
    glabUpload: (opts) => def.glabUpload(opts),
  };
}

async function listItems(
  transport: ForgeWriteTransport,
  args: { endpoint: string; query?: Record<string, string | number | boolean | undefined>; hostname?: string },
): Promise<Record<string, unknown>[]> {
  if (typeof transport.glabPaginatedNdjson === 'function') {
    try {
      const items = await collectFlatItems(transport.glabPaginatedNdjson({ endpoint: args.endpoint, query: args.query, ...(args.hostname ? { hostname: args.hostname } : {}) }));
      return items.filter((x): x is Record<string, unknown> => Boolean(x) && typeof x === 'object');
    } catch {
      // fall back to single-page glabJson below (useful for minimal fakes)
    }
  }
  const raw = await transport.glabJson({
    method: 'GET',
    endpoint: args.endpoint,
    ...(args.query ? { query: args.query } : {}),
    ...(args.hostname ? { hostname: args.hostname } : {}),
  });
  if (Array.isArray(raw)) return raw.filter((x): x is Record<string, unknown> => Boolean(x) && typeof x === 'object');
  if (raw && typeof raw === 'object') {
    const rec = raw as Record<string, unknown>;
    if (Array.isArray(rec.items)) return rec.items as Record<string, unknown>[];
    return [rec];
  }
  return [];
}

function isUnknownMutationOutcome(err: unknown): boolean {
  if (!err || typeof err !== 'object') return false;
  const code = (err as { code?: unknown }).code;
  return code === 'UNKNOWN_MUTATION_OUTCOME' || (err as { name?: string }).name === 'UnknownMutationOutcomeError';
}

function ensureDraftTitle(title: string, draft: boolean): string {
  const trimmed = title.trim();
  const withoutPrefix = trimmed.replace(/^(?:draft:\s*)+/i, '').trim();
  if (!draft) return withoutPrefix;
  return `Draft: ${withoutPrefix}`;
}

export function mrModelToChangeRequest(mr: MrModel, extraForgeSpecific: Record<string, unknown> = {}): ChangeRequest {
  const state = isDraftMr(mr) ? (mr.state === 'opened' ? 'draft' : mr.state) : mr.state;
  const mergeStatus = resolveMergeStatus(mr);
  const dr = mr.diff_refs;
  const diffRefs = dr
    ? {
        ...(dr.base_sha !== undefined ? { base_sha: dr.base_sha } : {}),
        ...(dr.start_sha !== undefined ? { start_sha: dr.start_sha } : {}),
        ...(dr.head_sha !== undefined ? { head_sha: dr.head_sha } : {}),
      }
    : undefined;
  return {
    forge: 'gitlab',
    ...(mr.project_id !== undefined ? { projectId: mr.project_id } : {}),
    iid: mr.iid,
    title: mr.title ?? '',
    description: mr.description ?? '',
    state: state === 'locked' ? 'locked' : state,
    draft: isDraftMr(mr),
    sha: mr.diff_refs?.head_sha ?? mr.sha ?? '',
    ...(mr.web_url !== undefined ? { url: mr.web_url } : {}),
    sourceBranch: mr.source_branch,
    targetBranch: mr.target_branch,
    ...(mr.source_project_id !== undefined && mr.source_project_id !== null ? { sourceProjectId: mr.source_project_id } : {}),
    ...(mr.target_project_id !== undefined && mr.target_project_id !== null ? { targetProjectId: mr.target_project_id } : {}),
    ...(mergeStatus !== undefined ? { detailedMergeStatus: mergeStatus } : {}),
    ...(mr.has_conflicts !== undefined ? { hasConflicts: mr.has_conflicts } : {}),
    ...(mr.blocking_discussions_resolved !== undefined ? { blockingDiscussionsResolved: mr.blocking_discussions_resolved } : {}),
    ...(diffRefs ? { diffRefs } : {}),
    ...(mr.updated_at !== undefined ? { updatedAt: mr.updated_at } : {}),
    forgeSpecific: { requiredScopes: [...MR_WRITE_REQUIRED_SCOPES], ...extraForgeSpecific },
  };
}

export interface MrUpsertOutcome {
  mr: ChangeRequest;
  iid: number;
  created: boolean;
  updated: boolean;
  recoveredAfterTimeout: boolean;
  action: 'created' | 'updated';
}

async function findOpenMrBySourceBranch(
  transport: ForgeWriteTransport,
  project: string | number,
  sourceBranch: string,
  targetBranch: string,
  hostname?: string | undefined,
): Promise<MrModel | undefined> {
  const endpoint = buildProjectEndpoint(project, 'merge_requests');
  const rawItems = await listItems(transport, {
    endpoint,
    query: { source_branch: sourceBranch, state: 'opened', per_page: 100 },
    ...(hostname !== undefined ? { hostname } : {}),
  });
  const candidates: MrModel[] = [];
  for (const item of rawItems) {
    const parsed = MrModelSchema.safeParse(item);
    if (!parsed.success) continue;
    const mr = parsed.data;
    if (mr.state !== 'opened') continue;
    if (mr.source_branch !== sourceBranch) continue;
    if (targetBranch && mr.target_branch !== targetBranch) continue;
    candidates.push(mr);
  }
  candidates.sort((a, b) => a.iid - b.iid);
  return candidates[0];
}

export async function upsertDraftMr(input: CreateOrUpdateDraftMrInput, deps: MrWriteDeps = {}): Promise<MrUpsertOutcome> {
  const parsedInput = CreateOrUpdateDraftMrInputSchema.parse(input);
  const transport = resolveWriteTransport(deps);
  const hostname = deps.hostname;
  const baseEndpoint = buildProjectEndpoint(parsedInput.project, 'merge_requests');
  const baseDescription = parsedInput.description ?? '';

  const performUpdate = async (existing: MrModel): Promise<MrUpsertOutcome> => {
    const existingDraft = isDraftMr(existing);
    const keepDraft = parsedInput.keepDraft ?? true;
    const targetDraft = existingDraft || keepDraft;
    const nextTitle = ensureDraftTitle(parsedInput.title, targetDraft);
    const body: Record<string, unknown> = {
      title: nextTitle,
      description: baseDescription,
    };
    if (targetDraft) body.draft = true;
    const updatedRaw = await transport.glabJson({
      method: 'PUT',
      endpoint: `${baseEndpoint}/${existing.iid}`,
      bodyJson: body,
      ...(hostname !== undefined ? { hostname } : {}),
    });
    const updatedMr = MrModelSchema.parse(updatedRaw ?? { ...existing, ...body });
    return {
      mr: mrModelToChangeRequest(updatedMr, { created: false, updated: true, recoveredAfterTimeout: false, draftPolicy: targetDraft ? 'keep_draft' : 'preserve_existing' }),
      iid: updatedMr.iid,
      created: false,
      updated: true,
      recoveredAfterTimeout: false,
      action: 'updated',
    };
  };

  const existing = await findOpenMrBySourceBranch(transport, parsedInput.project, parsedInput.sourceBranch, parsedInput.targetBranch, hostname);
  if (existing) return performUpdate(existing);

  const keepDraft = parsedInput.keepDraft !== false;
  const createBody: Record<string, unknown> = {
    source_branch: parsedInput.sourceBranch,
    target_branch: parsedInput.targetBranch,
    title: ensureDraftTitle(parsedInput.title, keepDraft),
    description: baseDescription,
    draft: true,
  };
  if (parsedInput.keepDraft !== undefined) createBody.draft = Boolean(parsedInput.keepDraft);

  try {
    const createdRaw = await transport.glabJson({
      method: 'POST',
      endpoint: baseEndpoint,
      bodyJson: createBody,
      ...(hostname !== undefined ? { hostname } : {}),
    });
    const createdMr = MrModelSchema.parse(createdRaw);
    return {
      mr: mrModelToChangeRequest(createdMr, { created: true, updated: false, recoveredAfterTimeout: false }),
      iid: createdMr.iid,
      created: true,
      updated: false,
      recoveredAfterTimeout: false,
      action: 'created',
    };
  } catch (err) {
    if (!isUnknownMutationOutcome(err)) throw err;
    // Never blind-retry POST: re-query open MRs and update the already-created MR if present.
    const recovered = await findOpenMrBySourceBranch(transport, parsedInput.project, parsedInput.sourceBranch, parsedInput.targetBranch, hostname);
    if (!recovered) throw err;
    const outcome = await performUpdate(recovered);
    outcome.recoveredAfterTimeout = true;
    outcome.mr = {
      ...outcome.mr,
      forgeSpecific: { ...outcome.mr.forgeSpecific, recoveredAfterTimeout: true },
    };
    return outcome;
  }
}

export async function createOrUpdateDraftMr(input: CreateOrUpdateDraftMrInput, deps: MrWriteDeps = {}): Promise<ChangeRequest> {
  const outcome = await upsertDraftMr(input, deps);
  return outcome.mr;
}

export async function markReadyMr(
  input: { project: string | number; iid: number },
  deps: MrWriteDeps = {},
): Promise<ChangeRequest> {
  const transport = resolveWriteTransport(deps);
  const endpoint = `${buildProjectEndpoint(input.project, 'merge_requests')}/${input.iid}`;
  const currentRaw = await transport.glabJson({ method: 'GET', endpoint, ...(deps.hostname ? { hostname: deps.hostname } : {}) });
  const current = MrModelSchema.parse(currentRaw);
  const nextTitle = ensureDraftTitle(current.title ?? `MR !${input.iid}`, false);
  const updatedRaw = await transport.glabJson({
    method: 'PUT',
    endpoint,
    bodyJson: { title: nextTitle, draft: false },
    ...(deps.hostname ? { hostname: deps.hostname } : {}),
  });
  return mrModelToChangeRequest(MrModelSchema.parse(updatedRaw), { markedReady: true });
}

export async function upsertReportComment(input: UpsertReportCommentInput, deps: MrWriteDeps = {}): Promise<ReportCommentResult> {
  const parsed = UpsertReportCommentInputSchema.parse(input);
  const transport = resolveWriteTransport(deps);
  const hostname = deps.hostname;
  const notesEndpoint = buildProjectEndpoint(parsed.project, `merge_requests/${parsed.iid}/notes`);

  const uploadParts: string[] = [];
  for (const u of parsed.uploads ?? []) {
    if (!u) continue;
    if (existsSync(u) && statSync(u).isFile() && transport.glabUpload) {
      const up = await uploadMrAttachment({ project: parsed.project, filePath: u, allowSensitive: true }, { transport: { glabUpload: (opts) => transport.glabUpload!(opts) } });
      uploadParts.push(up.markdown);
    } else {
      uploadParts.push(u);
    }
  }
  const bodyText = uploadParts.length > 0 ? `${parsed.body}\n\n${uploadParts.join('\n\n')}` : parsed.body;
  const fullBody = composeReportBodyWithMarker(bodyText, {
    projectId: parsed.project,
    mrIid: parsed.iid,
    logicalKey: parsed.logicalKey,
  });

  const findExistingNote = async (): Promise<{ id: number; body: string; web_url?: string } | undefined> => {
    const items = await listItems(transport, {
      endpoint: notesEndpoint,
      query: { per_page: 100, sort: 'desc', order_by: 'updated_at' },
      ...(hostname !== undefined ? { hostname } : {}),
    });
    for (const item of items) {
      if (item.system === true) continue;
      const body = typeof item.body === 'string' ? item.body : '';
      if (!hasCommentMarkerFor(body, { logicalKey: parsed.logicalKey, projectId: parsed.project, mrIid: parsed.iid })) continue;
      if (typeof item.id !== 'number') continue;
      return { id: item.id, body, ...(typeof item.web_url === 'string' ? { web_url: item.web_url } : {}) };
    }
    return undefined;
  };

  const existing = await findExistingNote();
  if (existing) {
    const updated = await transport.glabJson<Record<string, unknown>>({
      method: 'PUT',
      endpoint: `${notesEndpoint}/${existing.id}`,
      bodyJson: { body: fullBody },
      ...(hostname !== undefined ? { hostname } : {}),
    });
    const id = typeof updated?.id === 'number' ? updated.id : existing.id;
    return ReportCommentResultSchema.parse({
      commentId: id,
      ...(typeof updated?.web_url === 'string' ? { url: updated.web_url } : existing.web_url ? { url: existing.web_url } : {}),
      created: false,
      updated: true,
    });
  }

  try {
    const created = await transport.glabJson<Record<string, unknown>>({
      method: 'POST',
      endpoint: notesEndpoint,
      bodyJson: { body: fullBody },
      ...(hostname !== undefined ? { hostname } : {}),
    });
    const id = typeof created?.id === 'number' ? created.id : Number(created?.id);
    return ReportCommentResultSchema.parse({
      commentId: id,
      ...(typeof created?.web_url === 'string' ? { url: created.web_url } : {}),
      created: true,
      updated: false,
    });
  } catch (err) {
    if (!isUnknownMutationOutcome(err)) throw err;
    const recovered = await findExistingNote();
    if (!recovered) throw err;
    const updated = await transport.glabJson<Record<string, unknown>>({
      method: 'PUT',
      endpoint: `${notesEndpoint}/${recovered.id}`,
      bodyJson: { body: fullBody },
      ...(hostname !== undefined ? { hostname } : {}),
    });
    return ReportCommentResultSchema.parse({
      commentId: typeof updated?.id === 'number' ? updated.id : recovered.id,
      created: false,
      updated: true,
    });
  }
}

export async function replyDiscussion(input: ReplyDiscussionInput, deps: MrWriteDeps = {}): Promise<DiscussionNote> {
  const parsed = ReplyDiscussionInputSchema.parse(input);
  const transport = resolveWriteTransport(deps);
  const endpoint = buildProjectEndpoint(parsed.project, `merge_requests/${parsed.iid}/discussions/${encodeURIComponent(parsed.discussionId)}/notes`);
  const raw = await transport.glabJson({
    method: 'POST',
    endpoint,
    bodyJson: { body: parsed.body },
    ...(deps.hostname !== undefined ? { hostname: deps.hostname } : {}),
  });
  const note = DiscussionNoteModelSchema.parse(raw);
  return {
    id: note.id,
    body: note.body,
    ...(note.author && typeof note.author.username === 'string' ? { author: note.author.username } : {}),
    ...(note.created_at !== undefined ? { createdAt: note.created_at } : {}),
    ...(note.updated_at !== undefined ? { updatedAt: note.updated_at } : {}),
    ...(note.system !== undefined ? { system: note.system } : {}),
    forgeSpecific: { discussionId: parsed.discussionId, requiredScopes: [...MR_WRITE_REQUIRED_SCOPES] },
  };
}

export interface PushBranchInput {
  repoRoot: string;
  remote?: string | undefined;
  branch: string;
  expectedRemoteSha?: string | undefined;
  allowForceWithLease?: boolean | undefined;
  forceWithLeasePolicy?: { allowForceWithLease?: boolean | undefined } | undefined;
  localSha?: string | undefined;
  gitBin?: string | undefined;
  timeoutMs?: number | undefined;
}

export interface PushBranchDeps {
  gitBin?: string | undefined;
  timeoutMs?: number | undefined;
  policy?: { allowForceWithLease?: boolean | undefined } | undefined;
}

export interface PushBranchResult {
  ok: boolean;
  pushed: boolean;
  code: 'OK' | 'POLICY_DENIED';
  status: 'OK' | 'POLICY_DENIED';
  reasonCode?: string | undefined;
  error?: string | undefined;
  remote: string;
  branch: string;
  localSha: string;
  remoteShaBefore?: string | undefined;
  remoteShaAfter?: string | undefined;
  forcedWithLease: boolean;
  requiredScopes: readonly string[];
}

function deniedPush(input: PushBranchInput, remote: string, localSha: string, remoteShaBefore: string | undefined, reasonCode: string, message: string): PushBranchResult {
  return {
    ok: false,
    pushed: false,
    code: 'POLICY_DENIED',
    status: 'POLICY_DENIED',
    reasonCode,
    error: message,
    remote,
    branch: input.branch,
    localSha,
    ...(remoteShaBefore !== undefined ? { remoteShaBefore } : {}),
    forcedWithLease: false,
    requiredScopes: [...MR_PUSH_REQUIRED_SCOPES],
  };
}

export async function pushBranch(input: PushBranchInput, deps: PushBranchDeps = {}): Promise<PushBranchResult> {
  const repoRoot = path.resolve(input.repoRoot);
  const remote = input.remote ?? 'origin';
  const branch = input.branch;
  if (!branch || branch.includes('..') || branch.startsWith('-')) {
    throw new Error(`invalid push branch name: ${branch}`);
  }
  const gitBin = input.gitBin ?? deps.gitBin;
  const timeoutMs = input.timeoutMs ?? deps.timeoutMs ?? 120_000;

  const localHead = input.localSha ?? (await runGit(['rev-parse', 'HEAD'], { cwd: repoRoot, gitBin, timeoutMs })).stdout.trim();
  const targetRef = `refs/heads/${branch}`;

  const lsRemote = (await runGit(['ls-remote', remote, targetRef], { cwd: repoRoot, gitBin, timeoutMs })).stdout;
  let remoteShaBefore: string | undefined;
  for (const line of lsRemote.split('\n')) {
    const parts = line.trim().split(/\s+/);
    if (parts.length === 2 && parts[1] === targetRef && /^[0-9a-f]{7,64}$/i.test(parts[0])) {
      remoteShaBefore = parts[0];
      break;
    }
  }

  const expected = input.expectedRemoteSha;
  if (expected !== undefined && remoteShaBefore !== expected) {
    return deniedPush(input, remote, localHead, remoteShaBefore, 'push_remote_sha_mismatch', `remote sha ${String(remoteShaBefore)} != expectedRemoteSha ${expected}`);
  }

  if (remoteShaBefore && remoteShaBefore !== localHead) {
    let isAncestor = false;
    try {
      await runGit(['cat-file', '-e', `${remoteShaBefore}^{commit}`], { cwd: repoRoot, gitBin, timeoutMs });
      const r = await runGit(['merge-base', '--is-ancestor', remoteShaBefore, localHead], { cwd: repoRoot, gitBin, timeoutMs }).catch((err: unknown) => err);
      isAncestor = r !== null && typeof r === 'object' && 'stdout' in r;
    } catch {
      isAncestor = false;
    }
    if (!isAncestor) {
      const policyAllowsForce =
        (input.allowForceWithLease === true || input.forceWithLeasePolicy?.allowForceWithLease === true || deps.policy?.allowForceWithLease === true) &&
        typeof expected === 'string' &&
        expected.length > 0 &&
        remoteShaBefore === expected;
      if (!policyAllowsForce) {
        return deniedPush(
          input,
          remote,
          localHead,
          remoteShaBefore,
          'push_non_fast_forward',
          `push to ${remote}/${branch} is not a fast-forward (remote ${remoteShaBefore} is not an ancestor of ${localHead}); force push denied by policy`,
        );
      }
      const leaseArg = `--force-with-lease=${targetRef}:${expected}`;
      await runGit(['push', leaseArg, remote, `${localHead}:${targetRef}`], { cwd: repoRoot, gitBin, timeoutMs });
      const afterForce = (await runGit(['ls-remote', remote, targetRef], { cwd: repoRoot, gitBin, timeoutMs })).stdout;
      const remoteShaAfter = afterForce.trim().split(/\s+/)[0] || undefined;
      return {
        ok: true,
        pushed: true,
        code: 'OK',
        status: 'OK',
        remote,
        branch,
        localSha: localHead,
        remoteShaBefore,
        ...(remoteShaAfter ? { remoteShaAfter } : {}),
        forcedWithLease: true,
        requiredScopes: [...MR_PUSH_REQUIRED_SCOPES],
      };
    }
  }

  await runGit(['push', remote, `${localHead}:${targetRef}`], { cwd: repoRoot, gitBin, timeoutMs });
  const after = (await runGit(['ls-remote', remote, targetRef], { cwd: repoRoot, gitBin, timeoutMs })).stdout;
  const remoteShaAfter = after.trim() ? after.trim().split(/\s+/)[0] : undefined;

  return {
    ok: true,
    pushed: true,
    code: 'OK',
    status: 'OK',
    remote,
    branch,
    localSha: localHead,
    ...(remoteShaBefore !== undefined ? { remoteShaBefore } : {}),
    ...(remoteShaAfter !== undefined ? { remoteShaAfter } : {}),
    forcedWithLease: false,
    requiredScopes: [...MR_PUSH_REQUIRED_SCOPES],
  };
}

export async function retryCiJob(
  input: { project: string | number; jobId: number | string },
  deps: MrWriteDeps = {},
): Promise<Record<string, unknown>> {
  const transport = resolveWriteTransport(deps);
  const ep = buildProjectEndpoint(input.project, `jobs/${input.jobId}/retry`);
  return transport.glabJson<Record<string, unknown>>({
    method: 'POST',
    endpoint: ep,
    bodyJson: {},
    ...(deps.hostname !== undefined ? { hostname: deps.hostname } : {}),
  });
}
