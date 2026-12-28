import { z } from 'zod';
import { ContextRecordsRepo } from '../records-repo.js';
import { errResult, isThreadAuthorized, okResult, provenanceFor, resolveAuthorizedThread, type ContextToolDef, type ContextToolsDeps } from './capsule-tools.js';

function repoErrorMessage(err: unknown): { code: string; message: string } {
  if (err && typeof err === 'object') {
    const e = err as { code?: unknown; message?: unknown };
    if (typeof e.code === 'string') return { code: e.code, message: String(e.message ?? e.code) };
  }
  return { code: 'INTERNAL_ERROR', message: err instanceof Error ? err.message : String(err) };
}

export function buildDecisionRecordTool(deps: ContextToolsDeps): ContextToolDef {
  const schema = z
    .object({
      threadId: z.string().min(1).optional(),
      title: z.string().min(1).max(300),
      decision: z.string().min(1).max(4000),
      rationale: z.string().min(1).max(8000),
      status: z.enum(['proposed', 'accepted']).default('proposed'),
      supersedesAdrId: z.string().min(1).optional(),
    })
    .strict();

  return {
    name: 'wb_decision_record',
    description: 'Record an architecture/design decision (ADR) or supersede an earlier ADR with provenance. Use for durable technical choices, not status chatter.',
    inputSchema: schema,
    requiredScopes: ['context:write'],
    destructive: false,
    handler: async (rawArgs, ctx) => {
      const args = rawArgs as z.infer<typeof schema>;
      const repo = deps.recordsRepo ?? new ContextRecordsRepo(deps.db, (deps.now !== undefined ? { now: deps.now } : {}));
      try {
        if (args.supersedesAdrId) {
          const old = deps.db.prepare('SELECT thread_id FROM adr_records WHERE id = ?').get(args.supersedesAdrId) as { thread_id: string } | undefined;
          if (!old) return errResult('NOT_FOUND', `ADR '${args.supersedesAdrId}' not found`);
          if (!(await isThreadAuthorized(deps, ctx, old.thread_id))) {
            return errResult('FORBIDDEN', `ADR '${args.supersedesAdrId}' is outside caller's authorized threads`);
          }
          const { oldAdr, newAdr } = repo.supersedeAdr(args.supersedesAdrId, {
            title: args.title,
            decision: args.decision,
            rationale: args.rationale,
            status: args.status,
            provenance: provenanceFor(ctx, old.thread_id),
          });
          return okResult({ ok: true, adrId: newAdr.id, id: newAdr.id, version: repo.getAdrChain(newAdr.id).length, status: newAdr.status, supersedesId: oldAdr.id, threadId: newAdr.threadId });
        }

        const th = await resolveAuthorizedThread(deps, ctx, args.threadId);
        if (!th.ok) return th.result;
        const adr = repo.createAdr({
          threadId: th.threadId,
          title: args.title,
          decision: args.decision,
          rationale: args.rationale,
          status: args.status,
          provenance: provenanceFor(ctx, th.threadId),
        });
        return okResult({ ok: true, adrId: adr.id, id: adr.id, version: repo.getAdrChain(adr.id).length, status: adr.status, threadId: adr.threadId });
      } catch (err) {
        const e = repoErrorMessage(err);
        return errResult(e.code, e.message);
      }
    },
  };
}

export function buildHypothesisNoteTool(deps: ContextToolsDeps): ContextToolDef {
  const schema = z
    .object({
      threadId: z.string().min(1).optional(),
      hypothesisId: z.string().min(1).optional(),
      statement: z.string().min(1).max(2000).optional(),
      note: z.string().min(1).max(4000).optional(),
      status: z.enum(['open', 'confirmed', 'ruled_out']).optional(),
      evidenceArtifactIds: z.array(z.string().min(1).max(128)).max(20).optional(),
    })
    .strict();

  return {
    name: 'wb_hypothesis_note',
    description: 'Open a hypothesis or append status/note/evidence-artifact references to an existing hypothesis during investigation. Never marks tests passed.',
    inputSchema: schema,
    requiredScopes: ['context:write'],
    destructive: false,
    handler: async (rawArgs, ctx) => {
      const args = rawArgs as z.infer<typeof schema>;
      const repo = deps.recordsRepo ?? new ContextRecordsRepo(deps.db, (deps.now !== undefined ? { now: deps.now } : {}));
      try {
        if (args.hypothesisId) {
          const row = deps.db.prepare('SELECT thread_id FROM hypothesis_records WHERE id = ?').get(args.hypothesisId) as { thread_id: string } | undefined;
          if (!row) return errResult('NOT_FOUND', `hypothesis '${args.hypothesisId}' not found`);
          if (!(await isThreadAuthorized(deps, ctx, row.thread_id))) {
            return errResult('FORBIDDEN', `hypothesis '${args.hypothesisId}' is outside caller's authorized threads`);
          }
          if (args.status !== undefined) {
            repo.updateHypothesisStatus(args.hypothesisId, args.status, args.note);
          }
          for (const aid of args.evidenceArtifactIds ?? []) {
            repo.addHypothesisEvidence(args.hypothesisId, aid);
          }
          if (args.status === undefined && args.note !== undefined) {
            repo.updateHypothesisStatus(args.hypothesisId, rowStatusOf(deps.db, args.hypothesisId), args.note);
          }
          return okResult({ ok: true, hypothesisId: args.hypothesisId, updated: true });
        }

        if (!args.statement) return errResult('INVALID_INPUT', 'statement is required when creating a new hypothesis');
        const th = await resolveAuthorizedThread(deps, ctx, args.threadId);
        if (!th.ok) return th.result;
        const rec = repo.createHypothesis({
          threadId: th.threadId,
          statement: args.statement,
          status: args.status ?? 'open',
          ...(args.evidenceArtifactIds !== undefined ? { evidenceArtifactIds: args.evidenceArtifactIds } : {}),
          ...(args.note !== undefined ? { note: args.note } : {}),
          provenance: provenanceFor(ctx, th.threadId),
        });
        return okResult({ ok: true, hypothesisId: rec.id, id: rec.id, status: rec.status, updated: false });
      } catch (err) {
        const e = repoErrorMessage(err);
        return errResult(e.code, e.message);
      }
    },
  };
}

function rowStatusOf(db: ContextToolsDeps['db'], id: string): 'open' | 'confirmed' | 'ruled_out' {
  const r = db.prepare('SELECT status FROM hypothesis_records WHERE id = ?').get(id) as { status: string } | undefined;
  if (r?.status === 'confirmed' || r?.status === 'ruled_out') return r.status;
  return 'open';
}
