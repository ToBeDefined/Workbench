import { forgeMrControlSpecs } from '@wb/contracts/control/forge';
import type { ControlMethodSpec, ControlRouter } from '@wb/contracts/control/core';
import { FileDiffSchema, type ForgeProvider, type ProjectRef } from '@wb/contracts/forge';
import type { ViewerModel } from '@wb/contracts/viewer';
import type { ForgeRegistry } from '@wb/forge-core/register';

interface M4LikeContext {
  forgeProvider?: ForgeProvider | undefined;
  forgeRegistry?: ForgeRegistry | undefined;
  defaultProject?: ProjectRef | undefined;
  m4Services?: { forgeProvider?: ForgeProvider; forgeRegistry?: ForgeRegistry } | undefined;
}

function resolveProvider(ctx: Record<string, unknown>): ForgeProvider | undefined {
  const m4Ctx = ctx as M4LikeContext;
  return ctx.forgeProvider as ForgeProvider | undefined ?? m4Ctx.m4Services?.forgeProvider ?? m4Ctx.forgeProvider;
}

function resolveRegistry(ctx: Record<string, unknown>): ForgeRegistry | undefined {
  const m4Ctx = ctx as M4LikeContext;
  return (ctx.forgeRegistry as ForgeRegistry | undefined) ?? m4Ctx.m4Services?.forgeRegistry ?? m4Ctx.forgeRegistry;
}

function resolveProject(project: unknown, repoRoot: unknown, ctx: Record<string, unknown>): ProjectRef {
  if (typeof project === 'string' && project.length > 0) return project;
  if (typeof project === 'number' && Number.isFinite(project)) return project;
  if (typeof repoRoot === 'string' && repoRoot.length > 0) {
    const reg = resolveRegistry(ctx);
    const target = reg?.resolveForRepo(repoRoot);
    if (target?.remote?.projectPath) return target.remote.projectPath;
  }
  const def = (ctx.defaultProject as ProjectRef | undefined) ?? (ctx.m4Services as { defaultProject?: ProjectRef } | undefined)?.defaultProject;
  if (def !== undefined) return def;
  return 'default';
}

function resolveProviderForInput(project: unknown, repoRoot: unknown, ctx: Record<string, unknown>): ForgeProvider {
  const reg = resolveRegistry(ctx);
  if (reg && typeof repoRoot === 'string' && repoRoot.length > 0) {
    const found = reg.resolveForRepo(repoRoot);
    if (found?.provider) return found.provider;
  }
  const p = resolveProvider(ctx);
  if (!p) throw new Error('forge provider is not configured on daemon M4 context');
  return p;
}

function clampPatchToBudget(patch: string, budgetBytes: number | undefined): { patch: string; nextCursor?: string } {
  if (budgetBytes === undefined || budgetBytes <= 0) return { patch };
  const buf = Buffer.from(patch, 'utf8');
  if (buf.length <= budgetBytes) return { patch };
  let end = budgetBytes;
  while (end > 0 && (buf[end] & 0xc0) === 0x80) end -= 1;
  return { patch: buf.subarray(0, end).toString('utf8'), nextCursor: String(end) };
}

export function buildMrDiffViewerModel(input: {
  iid: number;
  diffs: Array<{ oldPath?: string | undefined; newPath: string; status: 'added' | 'modified' | 'deleted' | 'renamed'; patch: string; additions?: number | undefined; deletions?: number | undefined; nextCursor?: string | undefined; collapsed?: boolean | undefined; tooLarge?: boolean | undefined }>;
  baseSha?: string | undefined;
  headSha?: string | undefined;
  maxInlineBytes?: number | undefined;
}): ViewerModel {
  const perFileBudget = input.maxInlineBytes;
  const files = input.diffs.map((f) => {
    const sliced = clampPatchToBudget(f.patch, perFileBudget);
    const nextCursor = sliced.nextCursor ?? f.nextCursor;
    return {
      ...(f.oldPath !== undefined ? { oldPath: f.oldPath } : {}),
      newPath: f.newPath,
      status: f.status,
      patch: sliced.patch,
      ...(nextCursor !== undefined ? { nextCursor } : {}),
      ...(f.additions !== undefined ? { additions: f.additions } : {}),
      ...(f.deletions !== undefined ? { deletions: f.deletions } : {}),
    };
  });
  return {
    kind: 'diff',
    title: `MR !${input.iid} diff (${files.length} file(s))`,
    files,
    ...(input.baseSha !== undefined ? { baseSha: input.baseSha } : {}),
    ...(input.headSha !== undefined ? { headSha: input.headSha } : {}),
  };
}

export async function dispatchForgeMethod(
  method: string,
  req: Record<string, unknown>,
  ctx: Record<string, unknown>,
): Promise<unknown> {
  const project = resolveProject(req.project, req.repoRoot, ctx);
  const provider = resolveProviderForInput(req.project, req.repoRoot, ctx);
  const iid = typeof req.iid === 'number' ? req.iid : Number(req.iid);

  switch (method) {
    case 'mr.get':
      return provider.getChangeRequest({ project, iid });

    case 'mr.listDiff': {
      const [summary, diffs] = await Promise.all([
        provider.getDiffSummary({ project, iid }).catch(() => undefined),
        provider.getFileDiff({ project, iid }),
      ]);
      const baseSha = summary?.baseSha ?? summary?.diffRefs?.base_sha;
      const headSha = summary?.headSha ?? summary?.diffRefs?.head_sha;
      return buildMrDiffViewerModel({
        iid,
        diffs,
        ...(baseSha !== undefined ? { baseSha } : {}),
        ...(headSha !== undefined ? { headSha } : {}),
        ...(typeof req.maxInlineBytes === 'number' ? { maxInlineBytes: req.maxInlineBytes } : {}),
      });
    }

    case 'mr.getFileDiff':
      return provider.getFileDiff({
        project,
        iid,
        ...(typeof req.path === 'string' ? { path: req.path } : {}),
        ...(typeof req.oldPath === 'string' ? { oldPath: req.oldPath } : {}),
        ...(typeof req.cursor === 'string' ? { cursor: req.cursor } : {}),
      }).then((files) => files.map((f) => FileDiffSchema.parse(f)));

    case 'mr.discussions':
      return provider.getDiscussions({ project, iid });

    case 'mr.listPipelines':
      return {
        pipelines: await provider.listPipelines({
          project,
          ...(typeof req.iid === 'number' ? { iid: req.iid } : {}),
          ...(typeof req.sha === 'string' ? { sha: req.sha } : {}),
          ...(typeof req.ref === 'string' ? { ref: req.ref } : {}),
        }),
      };

    case 'mr.createDraft':
      return provider.createOrUpdateDraftMr({
        project,
        sourceBranch: String(req.sourceBranch),
        targetBranch: String(req.targetBranch),
        title: String(req.title),
        ...(typeof req.description === 'string' ? { description: req.description } : {}),
        ...(typeof req.keepDraft === 'boolean' ? { keepDraft: req.keepDraft } : {}),
        ...(req.riskClass !== undefined ? { riskClass: req.riskClass as 'low' | 'medium' | 'high' } : {}),
      });

    case 'mr.reply': {
      if (!provider.replyDiscussion) throw new Error('forge provider does not support replyDiscussion');
      return provider.replyDiscussion({
        project,
        iid,
        discussionId: String(req.discussionId),
        body: String(req.body),
        ...(req.riskClass !== undefined ? { riskClass: req.riskClass as 'low' | 'medium' | 'high' } : {}),
      });
    }

    case 'mr.postReport':
      return provider.upsertReportComment({
        project,
        iid,
        logicalKey: String(req.logicalKey),
        body: String(req.body),
        ...(Array.isArray(req.uploads) ? { uploads: req.uploads as string[] } : {}),
        ...(req.riskClass !== undefined ? { riskClass: req.riskClass as 'low' | 'medium' | 'high' } : {}),
      });

    default:
      throw new Error(`Unsupported forge control method '${method}'`);
  }
}

export function register(router: ControlRouter, ctx: Record<string, unknown>): void {
  const specs = Object.values(forgeMrControlSpecs) as ControlMethodSpec[];
  for (const spec of specs) {
    router.register(spec, async (req) => {
      return dispatchForgeMethod(spec.name, (req ?? {}) as Record<string, unknown>, ctx);
    });
  }
}

export const registerForgeRoutes = register;
