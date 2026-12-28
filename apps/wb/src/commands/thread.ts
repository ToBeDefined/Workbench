import type { FlagSpec, ParsedArgs, WbCommand, CommandRunContext } from '../cli-kit.js';

const EXIT_USAGE = 2;

const flags: Record<string, FlagSpec> = {
  'thread-id': { type: 'string', description: 'Thread id (alternative to positional <threadId>)', placeholder: '<threadId>' },
  'task-id': { type: 'string', description: 'Task id to associate with opened thread', placeholder: '<taskId>' },
  cwd: { type: 'string', description: 'Working directory for the managed session (default: CLI cwd)', placeholder: '<dir>' },
  driver: { type: 'string', description: 'Driver kind for open/fork (e.g. omp-rpc, acp-v1)', placeholder: '<driverKind>' },
  to: { type: 'string', description: 'Target driver kind for switch-driver (or fork override)', placeholder: '<driverKind>' },
  strategy: {
    type: 'string',
    description: 'Context strategy: auto | portable_capsule | native_fork | native_resume_or_load | fresh_from_capsule | structured_capsule_delta | native_continue | foreign_import_to_omp',
    placeholder: 'auto',
    default: 'auto',
  },
  mode: { type: 'string', description: 'Session mode for open: managed | observed (default managed)', placeholder: 'managed', default: 'managed' },
  source: { type: 'string', description: 'omp session JSONL path for mode=observed', placeholder: '<path.jsonl>' },
  text: { type: 'string', description: 'Prompt text (alternative to trailing positional text)', placeholder: '<text>' },
  title: { type: 'string', description: 'Title for forked child thread', placeholder: '<title>' },
  limit: { type: 'string', description: 'Max events for transcript (default 50)', placeholder: '50', default: '50' },
  'after-seq': { type: 'string', description: 'Return events with seq > afterSeq (default 0)', placeholder: '0', default: '0' },
};

const HELP = [
  'Usage: wb thread <subcommand> [args] [flags]',
  '',
  'Subcommands:',
  '  wb thread open [--driver <driverKind>] [--cwd <dir>] [--mode managed|observed] [--source <path.jsonl>]',
  '  wb thread prompt <threadId> <text...> [--text <text>]',
  '  wb thread switch-driver <threadId> --to <driverKind> [--strategy auto|portable_capsule|native_fork]',
  '  wb thread fork <threadId> [--to <driverKind>] [--strategy <strategy>] [--title <title>]',
  '  wb thread transcript <threadId> [--limit <n>] [--after-seq <seq>]',
  '',
  'Common flags: --json, --no-spawn, --socket <path>, --home <dir>',
].join('\n');

const VALID_STRATEGIES = new Set([
  'auto',
  'native_continue',
  'native_resume_or_load',
  'native_fork',
  'foreign_import_to_omp',
  'structured_capsule_delta',
  'fresh_from_capsule',
  'portable_capsule',
]);

function str(args: ParsedArgs, key: string): string | undefined {
  const v = args.flags[key];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function usageFail(ctx: CommandRunContext, message: string): number {
  if (ctx.json) {
    ctx.writeJson({ ok: false, error: { message, exitCode: EXIT_USAGE }, help: HELP });
  } else {
    ctx.writeHuman(`error: ${message}`);
    ctx.writeHuman(HELP);
  }
  return EXIT_USAGE;
}

function parseNonNegInt(raw: string | undefined, fallback: number, label: string): number {
  if (raw === undefined) return fallback;
  if (!/^\d+$/.test(raw)) throw new Error(`${label} must be a non-negative integer, got ${raw}`);
  return Number(raw);
}

export const command: WbCommand = {
  name: 'thread',
  summary: 'Cross-harness thread lifecycle: open, prompt, switch-driver, fork, transcript',
  flags,
  examples: [
    'wb thread open --driver omp-rpc --cwd /path/to/repo --json',
    'wb thread prompt <threadId> "fix the failing login test" --json',
    'wb thread switch-driver <threadId> --to acp-v1 --strategy auto --json',
    'wb thread transcript <threadId> --limit 50 --json',
  ],
  async run(args, ctx): Promise<number> {
    const sub = args.positionals[0];
    const rest = args.positionals.slice(1);

    if (!sub || sub === 'help') {
      return usageFail(ctx, 'thread requires a subcommand: open | prompt | switch-driver | fork | transcript');
    }

    try {
      if (sub === 'open') {
        const mode = str(args, 'mode') ?? 'managed';
        if (mode !== 'managed' && mode !== 'observed') return usageFail(ctx, `invalid --mode '${mode}' (expected managed or observed)`);
        const params: Record<string, unknown> = {
          cwd: str(args, 'cwd') ?? ctx.cwd,
          driverKind: str(args, 'driver') ?? 'omp-rpc',
          mode,
        };
        const tid = str(args, 'thread-id');
        const taskId = str(args, 'task-id');
        const source = str(args, 'source');
        if (tid) params.threadId = tid;
        if (taskId) params.taskId = taskId;
        if (source) params.sourceFile = source;

        const res = await ctx.client.request<Record<string, unknown>>('thread.open', params, { timeoutMs: 60_000 });
        if (ctx.json) ctx.writeJson({ ok: true, ...res });
        else {
          ctx.writeHuman(`threadId: ${String(res.threadId)}`);
          ctx.writeHuman(`bindingId: ${String(res.bindingId)}`);
          ctx.writeHuman(`driverKind: ${String(res.driverKind)}  mode: ${String(res.mode)}  status: ${String(res.status)}`);
        }
        return 0;
      }

      if (sub === 'prompt') {
        const threadId = rest[0] ?? str(args, 'thread-id');
        if (!threadId) return usageFail(ctx, 'thread prompt requires <threadId>');
        const text = str(args, 'text') ?? rest.slice(1).join(' ').trim();
        if (!text) return usageFail(ctx, 'thread prompt requires prompt text (positional or --text)');
        const res = await ctx.client.request<Record<string, unknown>>('thread.prompt', { threadId, text }, { timeoutMs: 60_000 });
        if (ctx.json) ctx.writeJson({ ok: true, ...res });
        else ctx.writeHuman(`prompt ${String(res.status ?? 'sent')} (binding ${String(res.bindingId ?? '')}, delivery ${String(res.deliveryId ?? res.localPromptId ?? '')})`);
        return 0;
      }

      if (sub === 'switch-driver') {
        const threadId = rest[0] ?? str(args, 'thread-id');
        const target = str(args, 'to');
        if (!threadId) return usageFail(ctx, 'thread switch-driver requires <threadId>');
        if (!target) return usageFail(ctx, 'thread switch-driver requires --to <driverKind>');
        const strategy = str(args, 'strategy') ?? 'auto';
        if (!VALID_STRATEGIES.has(strategy)) {
          return usageFail(ctx, `invalid --strategy '${strategy}' (expected auto | portable_capsule | native_fork | native_resume_or_load | fresh_from_capsule | structured_capsule_delta)`);
        }
        const res = await ctx.client.request<Record<string, unknown>>(
          'thread.switchDriver',
          { threadId, targetDriverKind: target, strategy },
          { timeoutMs: 120_000 },
        );
        const out = {
          ok: true,
          threadId: res.threadId ?? threadId,
          fromBinding: res.oldBindingId ?? res.fromBindingId ?? null,
          toBinding: res.newBindingId ?? res.toBindingId ?? null,
          oldBindingId: res.oldBindingId ?? res.fromBindingId ?? null,
          newBindingId: res.newBindingId ?? res.toBindingId ?? null,
          targetDriverKind: target,
          strategy: res.strategy ?? strategy,
          capsuleBudget: {
            estimatedTokens: res.estimatedTokens ?? null,
            capsuleHash: res.capsuleHash ?? null,
          },
          capsuleHash: res.capsuleHash ?? null,
          estimatedTokens: res.estimatedTokens ?? null,
          deliveryId: res.deliveryId ?? null,
          treeHash: res.treeHash ?? null,
          raw: res,
        };
        if (ctx.json) ctx.writeJson(out);
        else {
          ctx.writeHuman(`Switched driver for thread ${String(out.threadId)} -> ${target}`);
          ctx.writeHuman(`  binding: ${String(out.fromBinding ?? '(none)')} -> ${String(out.toBinding)}`);
          ctx.writeHuman(`  strategy: ${String(out.strategy)}`);
          ctx.writeHuman(`  capsule budget: estimatedTokens=${String(out.capsuleBudget.estimatedTokens ?? 'n/a')} hash=${String(out.capsuleBudget.capsuleHash ?? 'n/a')}`);
        }
        return 0;
      }

      if (sub === 'fork') {
        const threadId = rest[0] ?? str(args, 'thread-id');
        if (!threadId) return usageFail(ctx, 'thread fork requires <threadId>');
        const params: Record<string, unknown> = { threadId };
        const target = str(args, 'to') ?? str(args, 'driver');
        if (target) params.targetDriverKind = target;
        const strategy = str(args, 'strategy');
        if (strategy && strategy !== 'auto') params.strategy = strategy;
        const title = str(args, 'title');
        if (title) params.title = title;

        const res = await ctx.client.request<Record<string, unknown>>('thread.fork', params, { timeoutMs: 60_000 });
        if (ctx.json) ctx.writeJson({ ok: true, ...res });
        else ctx.writeHuman(`forked thread ${threadId} -> ${String(res.threadId ?? res.childThreadId)} (binding ${String(res.bindingId)}, strategy ${String(res.strategy)})`);
        return 0;
      }

      if (sub === 'transcript') {
        const threadId = rest[0] ?? str(args, 'thread-id');
        if (!threadId) return usageFail(ctx, 'thread transcript requires <threadId>');
        const limit = parseNonNegInt(str(args, 'limit'), 50, '--limit');
        if (limit <= 0) return usageFail(ctx, '--limit must be > 0');
        const afterSeq = parseNonNegInt(str(args, 'after-seq'), 0, '--after-seq');

        const res = await ctx.client.request<{ events: Array<Record<string, unknown>>; nextAfterSeq: number; hasMore: boolean }>(
          'context.events',
          { threadId, afterSeq, limit },
        );
        if (ctx.json) ctx.writeJson({ ok: true, threadId, ...res });
        else if (res.events.length === 0) ctx.writeHuman('(no events)');
        else {
          for (const ev of res.events) {
            const p = (ev.payload ?? {}) as Record<string, unknown>;
            const text = typeof p.text === 'string' ? p.text : typeof p.summary === 'string' ? p.summary : JSON.stringify(p);
            ctx.writeHuman(`[${String(ev.seq)}] ${String(ev.type)} ${text.slice(0, 180)}`);
          }
        }
        return 0;
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      if (message.startsWith('--limit') || message.startsWith('--after-seq')) {
        return usageFail(ctx, message);
      }
      throw err;
    }

    return usageFail(ctx, `unknown thread subcommand '${sub}'`);
  },
};
