import { asBooleanFlag, EXIT_CODES, type FlagSpec, type ParsedArgs, type WbCommand, type CommandRunContext } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  dir: { type: 'string', description: 'Pool slot parent directory or single slot git directory to import', placeholder: '<dir>' },
  ownership: { type: 'string', description: 'Slot ownership for import: dedicated | borrowed', placeholder: '<dedicated|borrowed>' },
  name: { type: 'string', description: 'Display name for imported pool', placeholder: '<name>' },
  pool: { type: 'string', description: 'Filter or target poolId', placeholder: '<poolId>' },
  all: { type: 'boolean', description: 'Include all slots (including admission_pending / disabled) in pool list' },
  'drain-after-release': { type: 'boolean', description: 'Keep slot draining after current task releases it' },
  'after-release': { type: 'boolean', description: 'Alias for --drain-after-release' },
};

const HELP = [
  'Usage: wb pool <subcommand> [args] [flags]',
  '',
  'Subcommands:',
  '  wb pool list [--pool ID] [--all] [--json]',
  '  wb pool import --dir <parentDirOrSlotDir> --ownership dedicated|borrowed --name <name> [--json]',
  '  wb pool admit <slotId> [--json]',
  '  wb pool drain <slotId> [--drain-after-release] [--json]',
  '  wb pool undrain <slotId> [--json]',
  '  wb pool disable <slotId> [--json]',
  '  wb pool quarantine <slotId> [--json]',
  '  wb pool reconcile <slotId> [--json]',
  '  wb pool inspect <slotId> [--json]',
].join('\n');

function strFlag(args: ParsedArgs, key: string): string | undefined {
  const v = args.flags[key];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function positionalsOf(args: ParsedArgs): string[] {
  if (Array.isArray(args.positionals)) return args.positionals;
  const legacy = (args as unknown as { _?: string[] })._;
  return Array.isArray(legacy) ? legacy : [];
}

function usageFail(ctx: CommandRunContext, message: string): number {
  if (ctx.json) {
    ctx.writeJson({ ok: false, error: { message, exitCode: EXIT_CODES.USAGE }, help: HELP });
  } else {
    ctx.writeHuman(`error: ${message}`);
    ctx.writeHuman(HELP);
  }
  return EXIT_CODES.USAGE;
}

function emitResult(ctx: CommandRunContext, res: unknown, humanHint?: string): void {
  if (ctx.json) {
    if (res !== null && typeof res === 'object' && !Array.isArray(res)) {
      ctx.writeJson(res);
    } else {
      ctx.writeJson({ ok: true, result: res ?? null });
    }
    return;
  }
  ctx.writeHuman(JSON.stringify(res, null, 2));
  if (humanHint) ctx.writeHuman(humanHint);
}

export const command: WbCommand = {
  name: 'pool',
  summary: 'Manage directory pools: list, import, admit, drain, undrain, disable, quarantine, reconcile, inspect (via UDS RPC)',
  flags,
  examples: [
    'wb pool list --json',
    'wb pool import --dir ~/pool-root --ownership dedicated --name futu-pool --json',
    'wb pool admit slot_123',
    'wb pool drain slot_123 --drain-after-release',
  ],
  async run(args, ctx): Promise<number> {
    const pos = positionalsOf(args);
    const sub = pos[0];
    const rest = pos.slice(1);

    const failRpc = (err: unknown): number => {
      const e = err as { message?: string; reasonCode?: string; code?: string; domainCode?: string };
      const message = e?.message ?? String(err);
      const code = e?.code ?? e?.domainCode;
      if (ctx.json) {
        ctx.writeJson({ ok: false, error: { message, reasonCode: e?.reasonCode ?? null, code: code ?? null } });
      } else {
        ctx.writeHuman(`wb pool error: ${message}`);
      }
      return code === 'UNREACHABLE' ? EXIT_CODES.UNREACHABLE : EXIT_CODES.BUSINESS;
    };

    try {
      if (sub === 'list') {
        const params: Record<string, unknown> = {};
        const poolId = strFlag(args, 'pool');
        if (poolId) params.poolId = poolId;
        if (asBooleanFlag(args.flags.all, false)) params.all = true;
        const res = await ctx.client.request('pool.list', params);
        emitResult(ctx, res);
        return EXIT_CODES.OK;
      }

      if (sub === 'import') {
        const dir = strFlag(args, 'dir') ?? rest[0];
        const ownership = strFlag(args, 'ownership');
        if (!dir || (ownership !== 'dedicated' && ownership !== 'borrowed')) {
          return usageFail(ctx, 'wb pool import requires --dir <dir> and --ownership dedicated|borrowed');
        }
        const params: Record<string, unknown> = { dir, ownership };
        const name = strFlag(args, 'name');
        const poolId = strFlag(args, 'pool');
        if (name) params.name = name;
        if (poolId) params.poolId = poolId;
        const res = await ctx.client.request('pool.import', params);
        emitResult(ctx, res, '提示：新导入目录默认处于 admission_pending（未准入，enabled=false），不会自动派发任务。请执行 wb pool admit <slotId> 准入。');
        return EXIT_CODES.OK;
      }

      const slotSubcommands = new Set(['admit', 'drain', 'undrain', 'disable', 'quarantine', 'reconcile', 'inspect']);
      if (sub && slotSubcommands.has(sub)) {
        const slotId = rest[0] ?? strFlag(args, 'slot');
        if (!slotId) return usageFail(ctx, `wb pool ${sub} requires <slotId>`);

        let res: unknown;
        switch (sub) {
          case 'admit':
            res = await ctx.client.request('pool.admit', { slotId });
            break;
          case 'drain': {
            const p: Record<string, unknown> = { slotId };
            const flagVal = args.flags['drain-after-release'] ?? args.flags['after-release'];
            if (flagVal !== undefined) p.drainAfterRelease = asBooleanFlag(flagVal, false);
            res = await ctx.client.request('pool.drain', p);
            break;
          }
          case 'undrain':
            res = await ctx.client.request('pool.drain', { slotId, undrain: true, drainAfterRelease: false });
            break;
          case 'disable':
            res = await ctx.client.request('pool.disable', { slotId });
            break;
          case 'quarantine':
            res = await ctx.client.request('pool.disable', { slotId, quarantine: true, reason: 'wb pool quarantine' });
            break;
          case 'reconcile':
            res = await ctx.client.request('pool.reconcile', { slotId });
            break;
          case 'inspect':
            res = await ctx.client.request('pool.inspect', { slotId });
            break;
          default:
            return usageFail(ctx, `unknown pool subcommand '${sub}'`);
        }
        emitResult(ctx, res);
        return EXIT_CODES.OK;
      }

      return usageFail(ctx, `unknown pool subcommand '${sub ?? ''}'`);
    } catch (err) {
      return failRpc(err);
    }
  },
};
