import { z } from 'zod';
import { ContextStore } from '../store.js';
import { errResult, okResult, provenanceFor, resolveAuthorizedThread, type ContextToolDef, type ContextToolsDeps } from './capsule-tools.js';

export function buildPlanProposeTool(deps: ContextToolsDeps): ContextToolDef {
  const schema = z
    .object({
      threadId: z.string().min(1).optional(),
      summary: z.string().min(1).max(2000),
      steps: z.array(z.string().min(1).max(1000)).min(1).max(40),
      constraints: z.array(z.string().min(1).max(500)).max(20).optional(),
      expectedBaseVersion: z.number().int().nonnegative().optional(),
    })
    .strict();

  return {
    name: 'wb_plan_propose',
    description: 'Propose a structured plan for the current thread (stored as a versioned plan_proposal block). Does not mark tasks or tests complete.',
    inputSchema: schema,
    requiredScopes: ['context:write'],
    destructive: false,
    handler: async (rawArgs, ctx) => {
      const args = rawArgs as z.infer<typeof schema>;
      const th = await resolveAuthorizedThread(deps, ctx, args.threadId);
      if (!th.ok) return th.result;
      const store = deps.contextStore ?? new ContextStore(deps.db, (deps.now !== undefined ? { now: deps.now } : {}));
      const res = store.putBlock({
        threadId: th.threadId,
        kind: 'plan_proposal',
        content: {
          summary: args.summary,
          steps: args.steps,
          ...(args.constraints !== undefined ? { constraints: args.constraints } : {}),
          status: 'proposed',
          source: 'model_tool',
        },
        ...(args.expectedBaseVersion !== undefined ? { expectedBaseVersion: args.expectedBaseVersion } : {}),
        provenance: provenanceFor(ctx, th.threadId),
        callerChannel: 'model-tool',
      });
      if (!res.ok) {
        return errResult(res.code, res.message, { reasonCode: res.reasonCode, latestVersion: res.latestVersion });
      }
      await deps.onPlanProposed?.({
        threadId: th.threadId,
        planId: res.block.id,
        version: res.block.version,
        summary: args.summary,
        steps: args.steps,
      });
      return okResult({
        ok: true,
        threadId: th.threadId,
        planId: res.block.id,
        blockId: res.block.id,
        version: res.block.version,
        status: 'proposed',
      });
    },
  };
}
