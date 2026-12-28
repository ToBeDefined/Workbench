import type { DomainEvent } from '@wb/contracts/events';
import type { FlagSpec, ParsedArgs, WbCommand, CommandRunContext } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  'run-id': { type: 'string', description: 'Target run id', placeholder: '<runId>' },
  'task-id': { type: 'string', description: 'Target task id (used to resolve runId)', placeholder: '<taskId>' },
  'after-seq': { type: 'string', description: 'Subscribe starting after this event seq (default 0)', placeholder: '0' },
  reason: { type: 'string', description: 'Reason for cancel', placeholder: '<reason>' },
};

const TERMINAL_RUN_EVENT_TYPES = new Set(['run_completed', 'run_failed', 'run_cancelled']);

function str(args: ParsedArgs, key: string): string | undefined {
  const v = args.flags[key];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function failOut(ctx: CommandRunContext, message: string, exitCode: number): number {
  if (ctx.json) ctx.writeJson({ ok: false, error: { message, exitCode } });
  else ctx.writeHuman(`error: ${message}`);
  return exitCode;
}

function extractMessageText(payload: Record<string, unknown>): string {
  if (typeof payload.text === 'string') return payload.text;
  const blocks = payload.blocks;
  if (Array.isArray(blocks)) {
    const texts: string[] = [];
    for (const b of blocks) {
      if (b && typeof b === 'object' && typeof (b as { text?: unknown }).text === 'string') {
        texts.push((b as { text: string }).text);
      }
    }
    if (texts.length > 0) return texts.join('');
  }
  if (payload.message && typeof payload.message === 'object') {
    return extractMessageText(payload.message as Record<string, unknown>);
  }
  return '';
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

export const command: WbCommand = {
  name: 'run',
  summary: 'Watch, cancel or resume runs (watch/cancel/resume)',
  flags,
  examples: [
    'wb run watch <runId>',
    'wb run watch <runId> --json',
    'wb run cancel <runId>',
    'wb run resume <runId>',
  ],
  async run(args, ctx): Promise<number> {
    const sub = args.positionals[0];
    const rest = args.positionals.slice(1);

    if (!sub || sub === 'help') {
      return failOut(ctx, 'run requires a subcommand: watch | cancel | resume', 2);
    }

    if (sub === 'cancel' || sub === 'resume') {
      const runId = str(args, 'run-id') ?? rest[0];
      if (!runId) return failOut(ctx, `run ${sub} requires <runId> or --run-id <id>`, 2);
      if (sub === 'cancel') {
        const params: Record<string, unknown> = { runId };
        const reason = str(args, 'reason');
        if (reason) params.reason = reason;
        const res = await ctx.client.request<Record<string, unknown>>('run.cancel', params);
        if (ctx.json) ctx.writeJson({ ok: true, ...res });
        else ctx.writeHuman(`Cancelled run ${runId} (status: ${String(res.status)})`);
        return 0;
      }
      const res = await ctx.client.request<Record<string, unknown>>('run.resume', { runId });
      if (ctx.json) ctx.writeJson({ ok: true, ...res });
      else ctx.writeHuman(`Resumed run ${runId} (status: ${String(res.status)})`);
      return 0;
    }

    if (sub === 'watch') {
      let runId = str(args, 'run-id') ?? rest[0];
      let taskId = str(args, 'task-id');
      if (!runId && !taskId) return failOut(ctx, 'run watch requires <runId>, --run-id <id> or --task-id <id>', 2);

      if (!runId && taskId) {
        const detail = await ctx.client.request<{ recentRuns: Array<Record<string, unknown>> }>('task.get', { taskId });
        const first = detail.recentRuns[0];
        if (first) runId = String(first.id ?? first.runId ?? '');
        if (!runId) return failOut(ctx, `task ${taskId} has no runs to watch`, 3);
      }

      let afterSeq = 0;
      const rawAfter = str(args, 'after-seq');
      if (rawAfter !== undefined) {
        if (!/^\d+$/.test(rawAfter)) return failOut(ctx, `invalid --after-seq '${rawAfter}'`, 2);
        afterSeq = Number(rawAfter);
      }

      let timeoutMs = 120_000;
      const rawTimeout = str(args, 'timeout-ms');
      if (rawTimeout !== undefined) {
        if (!/^\d+$/.test(rawTimeout) || Number(rawTimeout) <= 0) return failOut(ctx, `invalid --timeout-ms '${rawTimeout}'`, 2);
        timeoutMs = Number(rawTimeout);
      }

      const filter: Record<string, unknown> = { afterSeq };
      if (runId) filter.runId = runId;
      else if (taskId) filter.taskId = taskId;

      const events: DomainEvent[] = [];
      let terminalSeen = false;
      const sub = await ctx.client.subscribe<DomainEvent>('events.subscribe', filter, (ev) => {
        events.push(ev);
        if (!taskId) {
          const tid = ev.taskId ?? (ev.payload.taskId as string | undefined) ?? (ev.payload.task as { id?: string } | undefined)?.id ?? (ev.payload.run as { taskId?: string } | undefined)?.taskId;
          if (tid) taskId = tid;
        }
        const evRunId = ev.runId ?? (ev.payload.runId as string | undefined) ?? ((ev.payload.run as { id?: string } | undefined)?.id);
        if (TERMINAL_RUN_EVENT_TYPES.has(ev.type) && (!runId || !evRunId || evRunId === runId)) {
          terminalSeen = true;
        }
      });

      const deadline = Date.now() + timeoutMs;
      try {
        while (!terminalSeen && Date.now() < deadline) {
          if (ctx.signal.aborted) {
            if (ctx.json) ctx.writeJson({ ok: false, interrupted: true, runId });
            return 130;
          }
          await sleep(50);
        }

        for (const ev of events) {
          if (ctx.json) {
            if (ev.type === 'message_completed' || ev.type === 'tool_started' || ev.type === 'tool_completed' || ev.type === 'turn_completed') {
              const item: Record<string, unknown> = { kind: 'event', type: ev.type, seq: ev.seq ?? null };
              if (ev.type === 'message_completed') item.text = extractMessageText(ev.payload);
              ctx.writeJson(item);
            }
          } else if (ev.type === 'message_completed') {
            const text = extractMessageText(ev.payload);
            if (text) ctx.writeHuman(text);
          }
        }

        if (ctx.signal.aborted) {
          if (ctx.json) ctx.writeJson({ ok: false, interrupted: true, runId });
          return 130;
        }

        const lastTerminalType = events.findLast((e) => TERMINAL_RUN_EVENT_TYPES.has(e.type))?.type;
        const terminalStatusMap: Record<string, string> = {
          run_completed: 'succeeded',
          run_failed: 'failed',
          run_cancelled: 'cancelled',
        };
        let finalStatus = terminalSeen && lastTerminalType ? (terminalStatusMap[lastTerminalType] ?? 'succeeded') : 'watch_timeout';
        let diffStat = '';
        let sessionFile: string | null = null;
        let checkpointTreeHash: string | null = null;
        let worktreePath: string | null = null;

        const ckptEv = events.findLast((e) => e.type === 'checkpoint_created');
        if (ckptEv) {
          if (typeof ckptEv.payload.diffStat === 'string') diffStat = ckptEv.payload.diffStat;
          if (typeof ckptEv.payload.sessionFilePath === 'string') sessionFile = ckptEv.payload.sessionFilePath;
          if (typeof ckptEv.payload.treeHash === 'string') checkpointTreeHash = ckptEv.payload.treeHash;
          if (typeof ckptEv.payload.worktreePath === 'string') worktreePath = ckptEv.payload.worktreePath;
        }

        if (taskId) {
          try {
            const detail = await ctx.client.request<{
              task: { status: string };
              recentRuns: Array<Record<string, unknown>>;
            }>('task.get', { taskId });
            const r = detail.recentRuns.find((x) => String(x.id ?? x.runId) === String(runId)) ?? detail.recentRuns[0];
            if (r) {
              if (typeof r.status === 'string') finalStatus = r.status;
              if (typeof r.diffStat === 'string' && r.diffStat) diffStat = r.diffStat;
              if (typeof r.sessionFilePath === 'string' && r.sessionFilePath) sessionFile = r.sessionFilePath;
              if (typeof r.checkpointTreeHash === 'string' && r.checkpointTreeHash) checkpointTreeHash = r.checkpointTreeHash;
              if (typeof r.worktreePath === 'string' && r.worktreePath) worktreePath = r.worktreePath;
            }
          } catch {}
        }

        const result = {
          kind: 'result',
          ok: terminalSeen,
          runId: runId ?? null,
          taskId: taskId ?? null,
          status: finalStatus,
          diffStat,
          sessionFile,
          sessionFilePath: sessionFile,
          checkpointTreeHash,
          worktreePath,
        };

        if (ctx.json) {
          ctx.writeJson(result);
        } else {
          ctx.writeHuman(`run ${String(runId)} finished: ${finalStatus}`);
          ctx.writeHuman(`diffStat:\n${diffStat || '(no diff)'}`);
          ctx.writeHuman(`sessionFile: ${sessionFile ?? '(none)'}`);
        }
        return terminalSeen ? 0 : 3;
      } finally {
        try { await sub.unsubscribe(); } catch {}
      }
    }

    return failOut(ctx, `unknown run subcommand '${sub}' (expected watch | cancel | resume)`, 2);
  },
};
