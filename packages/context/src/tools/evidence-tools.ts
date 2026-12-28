import { z } from 'zod';
import { okResult, resolveAuthorizedThread, safeJsonParse, utf8Len, type ContextToolDef, type ContextToolsDeps } from './capsule-tools.js';

const EVIDENCE_EVENT_TYPES = ['verification_completed', 'evidence_recorded', 'evidence_added', 'job_completed', 'gate_resolved', 'run_completed'] as const;

export function buildEvidenceQueryTool(deps: ContextToolsDeps): ContextToolDef {
  const schema = z
    .object({
      threadId: z.string().min(1).optional(),
      limit: z.number().int().min(1).max(100).default(30),
      cursor: z.number().int().nonnegative().default(0),
    })
    .strict();

  return {
    name: 'wb_evidence_query',
    description: 'Read-only query of recorded verification evidence and gate/job outcomes. Models cannot write pass/fail evidence through tools.',
    inputSchema: schema,
    requiredScopes: ['context:read'],
    destructive: false,
    handler: async (rawArgs, ctx) => {
      const args = rawArgs as z.infer<typeof schema>;
      const th = await resolveAuthorizedThread(deps, ctx, args.threadId);
      if (!th.ok) return th.result;

      const typesSql = EVIDENCE_EVENT_TYPES.map(() => '?').join(', ');
      const evRows = deps.db
        .prepare(
          `SELECT seq, type, occurred_at, payload_json FROM events
           WHERE thread_id = ? AND type IN (${typesSql}) ORDER BY seq DESC LIMIT ? OFFSET ?`,
        )
        .all(th.threadId, ...EVIDENCE_EVENT_TYPES, args.limit, args.cursor) as Array<{ seq: number; type: string; occurred_at: number; payload_json: string }>;

      const blockRows = deps.db
        .prepare(
          `SELECT id, kind, version, content_json, created_at FROM context_blocks
           WHERE thread_id = ? AND kind IN ('verification_evidence', 'evidence_summary', 'evidence') AND status = 'active'
           ORDER BY version DESC LIMIT ? OFFSET ?`,
        )
        .all(th.threadId, args.limit, args.cursor) as Array<{ id: string; kind: string; version: number; content_json: string; created_at: number }>;

      const extra = deps.queryEvidence ? await deps.queryEvidence({ threadId: th.threadId, limit: args.limit, cursor: args.cursor }, ctx) : [];

      const items = [
        ...evRows.map((r) => ({ source: 'event', seq: r.seq, type: r.type, occurredAt: r.occurred_at, data: safeJsonParse(r.payload_json) })),
        ...blockRows.map((b) => ({ source: 'context_block', id: b.id, kind: b.kind, version: b.version, occurredAt: b.created_at, data: safeJsonParse(b.content_json) })),
        ...extra.map((e) => ({ source: 'evidence_store', data: e })),
      ];

      const nextCursor = args.cursor + Math.min(args.limit, evRows.length + blockRows.length);
      const payload: Record<string, unknown> = { ok: true, readOnly: true, threadId: th.threadId, items, nextCursor, hasMore: evRows.length === args.limit };
      while (utf8Len(JSON.stringify(payload)) > 48 * 1024 && items.length > 1) {
        items.pop();
        payload.truncated = true;
        payload.hasMore = true;
      }
      return okResult(payload);
    },
  };
}
