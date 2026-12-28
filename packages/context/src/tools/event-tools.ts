import { z } from 'zod';
import { okResult, resolveAuthorizedThread, safeJsonParse, utf8Len, type ContextToolDef, type ContextToolsDeps } from './capsule-tools.js';

export function buildEventQueryTool(deps: ContextToolsDeps): ContextToolDef {
  const schema = z
    .object({
      threadId: z.string().min(1).optional(),
      afterSeq: z.number().int().nonnegative().default(0),
      beforeSeq: z.number().int().positive().optional(),
      limit: z.number().int().min(1).max(200).default(50),
      types: z.array(z.string().min(1).max(120)).max(20).optional(),
    })
    .strict();

  return {
    name: 'wb_event_query',
    description: 'Query canonical thread events by seq cursor (afterSeq/beforeSeq) with bounded limit. Page with nextAfterSeq instead of re-pulling history.',
    inputSchema: schema,
    requiredScopes: ['context:read'],
    destructive: false,
    maxInlineBytes: 96 * 1024,
    handler: async (rawArgs, ctx) => {
      const args = rawArgs as z.infer<typeof schema>;
      const th = await resolveAuthorizedThread(deps, ctx, args.threadId);
      if (!th.ok) return th.result;

      const where: string[] = ['thread_id = ?', 'seq > ?'];
      const params: Array<string | number> = [th.threadId, args.afterSeq];
      if (args.beforeSeq !== undefined) {
        where.push('seq < ?');
        params.push(args.beforeSeq);
      }
      if (args.types && args.types.length > 0) {
        where.push(`type IN (${args.types.map(() => '?').join(', ')})`);
        params.push(...args.types);
      }
      params.push(args.limit + 1);
      const rows = deps.db
        .prepare(`SELECT seq, event_id, type, occurred_at, payload_json FROM events WHERE ${where.join(' AND ')} ORDER BY seq ASC LIMIT ?`)
        .all(...params) as Array<{ seq: number; event_id: string; type: string; occurred_at: number; payload_json: string }>;

      const hasMore = rows.length > args.limit;
      const slice = hasMore ? rows.slice(0, args.limit) : rows;
      const events = slice.map((r) => ({
        seq: r.seq,
        eventId: r.event_id,
        type: r.type,
        occurredAt: r.occurred_at,
        payload: safeJsonParse(r.payload_json),
      }));

      let nextAfterSeq = events.length > 0 ? events[events.length - 1]!.seq : args.afterSeq;
      const out: Record<string, unknown> = { ok: true, threadId: th.threadId, events, nextAfterSeq, hasMore };
      while (utf8Len(JSON.stringify(out)) > 48 * 1024 && events.length > 1) {
        events.pop();
        nextAfterSeq = events[events.length - 1]!.seq;
        out.nextAfterSeq = nextAfterSeq;
        out.hasMore = true;
        out.truncated = true;
      }
      return okResult(out);
    },
  };
}
