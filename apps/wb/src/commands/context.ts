import type { FlagSpec, ParsedArgs, WbCommand, CommandRunContext } from '../cli-kit.js';

const EXIT_USAGE = 2;

const flags: Record<string, FlagSpec> = {
  'thread-id': { type: 'string', description: 'Thread id (alternative to positional <threadId>)', placeholder: '<threadId>' },
  for: { type: 'string', description: 'Target driverKind for capsule-preview (e.g. omp-rpc, acp-v1)', placeholder: '<driverKind>' },
  driver: { type: 'string', description: 'Alias for --for', placeholder: '<driverKind>' },
  strategy: { type: 'string', description: 'Context strategy for preview (default auto)', placeholder: 'auto', default: 'auto' },
  'token-budget': { type: 'string', description: 'Capsule token budget override (>=1024)', placeholder: '<tokens>' },
  'byte-budget': { type: 'string', description: 'Max JSON bytes for context show (default 32768)', placeholder: '32768', default: '32768' },
  limit: { type: 'string', description: 'Max events for context events (default 50)', placeholder: '50', default: '50' },
  'after-seq': { type: 'string', description: 'Return events with seq > afterSeq (default 0)', placeholder: '0', default: '0' },
};

const HELP = [
  'Usage: wb context <subcommand> [args] [flags]',
  '',
  'Subcommands:',
  '  wb context show <threadId> [--byte-budget <bytes>] [--json]',
  '  wb context capsule-preview <threadId> --for <driverKind> [--strategy auto|portable_capsule|native_fork] [--token-budget <tokens>] [--json]',
  '  wb context events <threadId> [--after-seq <seq>] [--limit <n>] [--json]',
].join('\n');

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

function parseIntFlag(raw: string | undefined, fallback: number, label: string, min: number): number {
  if (raw === undefined) return fallback;
  if (!/^\d+$/.test(raw)) throw new Error(`${label} must be an integer >= ${min}, got ${raw}`);
  const n = Number(raw);
  if (!Number.isSafeInteger(n) || n < min) throw new Error(`${label} must be >= ${min}, got ${raw}`);
  return n;
}

export const command: WbCommand = {
  name: 'context',
  summary: 'Inspect ContextFabric context and preview cross-harness Capsules offline (read-only)',
  flags,
  examples: [
    'wb context show <threadId> --json',
    'wb context capsule-preview <threadId> --for acp-v1 --json',
    'wb context events <threadId> --after-seq 0 --limit 50 --json',
  ],
  async run(args, ctx): Promise<number> {
    const sub = args.positionals[0];
    const rest = args.positionals.slice(1);

    if (!sub || sub === 'help') {
      return usageFail(ctx, 'context requires a subcommand: show | capsule-preview | events');
    }

    try {
      if (sub === 'show') {
        const threadId = rest[0] ?? str(args, 'thread-id');
        if (!threadId) return usageFail(ctx, 'context show requires <threadId>');
        const byteBudget = parseIntFlag(str(args, 'byte-budget'), 32_768, '--byte-budget', 1024);
        const res = await ctx.client.request<Record<string, unknown>>('context.get', { threadId, byteBudget });
        if (ctx.json) ctx.writeJson({ ok: true, ...res });
        else {
          ctx.writeHuman(`Thread context ${threadId}:`);
          const blocks = Array.isArray(res.blocks) ? (res.blocks as Array<Record<string, unknown>>) : [];
          const adrs = Array.isArray(res.adrs) ? (res.adrs as Array<Record<string, unknown>>) : [];
          const hyps = Array.isArray(res.hypotheses) ? (res.hypotheses as Array<Record<string, unknown>>) : [];
          ctx.writeHuman(`  blocks: ${blocks.length} (${blocks.map((b) => `${String(b.kind)} v${String(b.version)}`).join(', ')})`);
          ctx.writeHuman(`  adrs: ${adrs.length}  hypotheses: ${hyps.length}${res.truncated ? '  (truncated)' : ''}`);
        }
        return 0;
      }

      if (sub === 'capsule-preview') {
        const threadId = rest[0] ?? str(args, 'thread-id');
        const forDriver = str(args, 'for') ?? str(args, 'driver');
        if (!threadId) return usageFail(ctx, 'context capsule-preview requires <threadId>');
        if (!forDriver) return usageFail(ctx, 'context capsule-preview requires --for <driverKind>');
        const strategy = str(args, 'strategy') ?? 'auto';
        const rawBudget = str(args, 'token-budget');
        const tokenBudget = rawBudget !== undefined ? parseIntFlag(rawBudget, 0, '--token-budget', 1024) : undefined;

        // Read-only RPC: server runs SessionService.previewCapsule (compileCapsule without delivery/persistence).
        const params: Record<string, unknown> = { threadId, targetDriverKind: forDriver, strategy };
        if (tokenBudget !== undefined) params.tokenBudget = tokenBudget;
        const res = await ctx.client.request<Record<string, unknown>>('context.preview', params);

        const estimatedTokens = Number(res.estimatedTokens ?? 0);
        const omittedCount = Number(res.omittedCount ?? 0);
        if (ctx.json) {
          ctx.writeJson({
            ok: true,
            threadId: res.threadId ?? threadId,
            targetDriverKind: res.targetDriverKind ?? forDriver,
            strategy: res.strategy ?? strategy,
            estimatedTokens,
            tokenBudget: res.tokenBudget ?? tokenBudget ?? null,
            omittedCount,
            capsuleHash: res.capsuleHash ?? res.hash ?? null,
            ...res,
          });
        } else {
          ctx.writeHuman(`Capsule preview (offline, not sent): thread=${threadId} targetDriver=${forDriver}`);
          ctx.writeHuman(`  strategy: ${String(res.strategy ?? strategy)}  handoffKind: ${String(res.handoffKind ?? '')}`);
          ctx.writeHuman(`  estimatedTokens: ${estimatedTokens}  tokenBudget: ${String(res.tokenBudget ?? tokenBudget ?? 'default')}`);
          ctx.writeHuman(`  omitted: ${omittedCount} item(s)`);
          ctx.writeHuman(`  capsuleHash: ${String(res.capsuleHash ?? res.hash ?? '')}`);
        }
        return 0;
      }

      if (sub === 'events') {
        const threadId = rest[0] ?? str(args, 'thread-id');
        if (!threadId) return usageFail(ctx, 'context events requires <threadId>');
        const limit = parseIntFlag(str(args, 'limit'), 50, '--limit', 1);
        const afterSeq = parseIntFlag(str(args, 'after-seq'), 0, '--after-seq', 0);
        const res = await ctx.client.request<{ events: Array<Record<string, unknown>>; nextAfterSeq: number; hasMore: boolean }>(
          'context.events',
          { threadId, afterSeq, limit },
        );
        if (ctx.json) ctx.writeJson({ ok: true, threadId, ...res });
        else if (res.events.length === 0) ctx.writeHuman('(no events)');
        else {
          for (const ev of res.events) ctx.writeHuman(`[${String(ev.seq)}] ${String(ev.type)}`);
        }
        return 0;
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      if (message.startsWith('--')) return usageFail(ctx, message);
      throw err;
    }

    return usageFail(ctx, `unknown context subcommand '${sub}'`);
  },
};
