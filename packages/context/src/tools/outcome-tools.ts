import crypto from 'node:crypto';
import { z } from 'zod';
import { inTransaction } from '@wb/storage/tx';
import { ensureThreadRowInTx } from '@wb/storage/projections';
import { errResult, okResult, resolveAuthorizedThread, safeJsonParse, type ContextToolDef, type ContextToolsDeps } from './capsule-tools.js';

const DEFAULT_ALLOWED_OUTCOMES = ['completed', 'needs_repair', 'needs_human', 'blocked', 'failed'] as const;

export function buildOutcomeReportTool(deps: ContextToolsDeps): ContextToolDef {
  const schema = z
    .object({
      threadId: z.string().min(1).optional(),
      attemptId: z.string().min(1).max(200),
      workUnitId: z.string().min(1).max(200).optional(),
      outcome: z.string().min(1).max(80),
      summary: z.string().min(1).max(4000),
      outcomeReportKey: z.string().min(1).max(200).optional(),
      evidenceArtifactIds: z.array(z.string().min(1).max(128)).max(20).optional(),
    })
    .strict();

  return {
    name: 'wb_outcome_report',
    description: 'Report an attempt outcome to orchestration for verification. Outcome must be one of the WorkUnit allowed outcomes; reports are idempotent per attemptId+outcomeReportKey and never directly mark tests passed.',
    inputSchema: schema,
    requiredScopes: ['context:write'],
    destructive: false,
    handler: async (rawArgs, ctx) => {
      const args = rawArgs as z.infer<typeof schema>;
      const th = await resolveAuthorizedThread(deps, ctx, args.threadId);
      if (!th.ok) return th.result;

      let allowed: readonly string[] | undefined;
      if (deps.resolveAllowedOutcomes) {
        allowed = await deps.resolveAllowedOutcomes(
          {
            attemptId: args.attemptId,
            ...(args.workUnitId !== undefined ? { workUnitId: args.workUnitId } : {}),
            threadId: th.threadId,
          },
          ctx,
        );
      }
      if (!allowed && args.workUnitId) {
        const wu = deps.db.prepare('SELECT spec_json FROM work_units WHERE id = ?').get(args.workUnitId) as { spec_json: string } | undefined;
        if (wu) {
          const spec = safeJsonParse(wu.spec_json) as { allowedOutcomes?: unknown; outcomes?: unknown } | string;
          if (spec && typeof spec === 'object') {
            const cand = Array.isArray(spec.allowedOutcomes) ? spec.allowedOutcomes : Array.isArray(spec.outcomes) ? spec.outcomes : undefined;
            if (cand && cand.every((x) => typeof x === 'string')) allowed = cand as string[];
          }
        }
      }
      if (!allowed || allowed.length === 0) allowed = DEFAULT_ALLOWED_OUTCOMES;

      if (!allowed.includes(args.outcome)) {
        return errResult('INVALID_OUTCOME', `outcome '${args.outcome}' is not in allowed outcomes for this WorkUnit`, {
          outcome: args.outcome,
          allowedOutcomes: [...allowed],
        });
      }

      const reportKey = args.outcomeReportKey ?? 'default';
      const dedupeKey = `wb_outcome_report:${args.attemptId}:${reportKey}`;
      const existing = deps.db.prepare('SELECT event_id, payload_json FROM events WHERE dedupe_key = ?').get(dedupeKey) as
        | { event_id: string; payload_json: string }
        | undefined;
      if (existing) {
        const stored = safeJsonParse(existing.payload_json) as { result?: Record<string, unknown> } | string;
        if (stored && typeof stored === 'object' && stored.result && typeof stored.result === 'object') {
          const prev = stored.result as Record<string, unknown>;
          return okResult(prev);
        }
      }

      const now = deps.now?.() ?? Date.now();
      const reportId = `rep_${crypto.randomUUID().slice(0, 12)}`;
      const payloadResult: Record<string, unknown> = {
        ok: true,
        reportId,
        attemptId: args.attemptId,
        outcome: args.outcome,
        threadId: th.threadId,
        accepted: true,
        status: 'pending_verification',
        attemptRemainsRunning: true,
      };

      const eventId = `ev_${crypto.createHash('sha256').update(dedupeKey).digest('hex').slice(0, 32)}`;
      const payloadJson = JSON.stringify({
        originKind: 'model_outcome_report',
        reportId,
        attemptId: args.attemptId,
        outcome: args.outcome,
        summary: args.summary,
        outcomeReportKey: reportKey,
        evidenceArtifactIds: args.evidenceArtifactIds ?? [],
        result: payloadResult,
      });

      inTransaction(deps.db, () => {
        ensureThreadRowInTx(deps.db, th.threadId, now);
        deps.db
          .prepare(
            `INSERT OR IGNORE INTO events
               (event_id, epoch, thread_id, run_id, work_unit_id, type, schema_version, dedupe_key, causation_id, tree_hash, occurred_at, payload_json)
             VALUES (?, 'default', ?, NULL, ?, 'outcome_report_requested', 1, ?, NULL, NULL, ?, ?)`,
          )
          .run(eventId, th.threadId, args.workUnitId ?? null, dedupeKey, now, payloadJson);
      });

      await deps.onOutcomeReported?.(
        {
          reportId,
          attemptId: args.attemptId,
          outcomeReportKey: reportKey,
          outcome: args.outcome,
          summary: args.summary,
          threadId: th.threadId,
          ...(args.workUnitId !== undefined ? { workUnitId: args.workUnitId } : {}),
          evidenceArtifactIds: args.evidenceArtifactIds ?? [],
          reportedAt: now,
        },
        ctx,
      );

      return okResult(payloadResult);
    },
  };
}
