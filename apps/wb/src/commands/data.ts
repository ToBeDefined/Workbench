import { asBooleanFlag, type FlagSpec, type ParsedArgs, type WbCommand, type CommandRunContext } from '../cli-kit.js';

const EXIT_USAGE = 2;

const flags: Record<string, FlagSpec> = {
  'dry-run': { type: 'boolean', description: 'Preview retention sweep counts without deleting or unlinking anything' },
  snapshot: { type: 'string', description: 'Snapshot directory for verify-restore', placeholder: '<dir>' },
  target: { type: 'string', description: 'New empty target directory for verify-restore (never overwrites live state)', placeholder: '<dir>' },
  'verify-artifact-hashes': { type: 'string', description: 'Artifact hash verification mode: all | size | sample (default all)', placeholder: 'all' },
  yes: { type: 'boolean', description: 'Required confirmation flag for purge' },
};

const HELP = [
  'Usage: wb data <subcommand> [args] [flags]',
  '',
  'Subcommands:',
  '  wb data status [--json]',
  '  wb data sweep [--dry-run] [--json]',
  '  wb data archive [--json]',
  '  wb data backup [--json]',
  '  wb data verify-restore --snapshot <dir> --target <emptyDir> [--verify-artifact-hashes all|size|sample] [--json]',
  '  wb data purge <taskId> --yes [--json]   (requires --yes; calls data.purge with confirm:true via UDS)',
].join('\n');

function str(args: ParsedArgs, key: string): string | undefined {
  const v = args.flags[key];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function usageFail(ctx: CommandRunContext, message: string): number {
  if (ctx.json) ctx.writeJson({ ok: false, error: { message, exitCode: EXIT_USAGE }, help: HELP });
  else {
    ctx.writeHuman(`error: ${message}`);
    ctx.writeHuman(HELP);
  }
  return EXIT_USAGE;
}

function emitResult(ctx: CommandRunContext, res: unknown): void {
  if (ctx.json) {
    if (res && typeof res === 'object' && !Array.isArray(res)) {
      ctx.writeJson({ ok: true, ...(res as Record<string, unknown>) });
    } else {
      ctx.writeJson({ ok: true, result: res ?? null });
    }
    return;
  }
  ctx.writeHuman(JSON.stringify(res, null, 2));
}

export const command: WbCommand = {
  name: 'data',
  summary: 'Data lifecycle governance: status, sweep, archive, backup, verify-restore, purge (via UDS RPC only)',
  flags,
  examples: [
    'wb data status --json',
    'wb data sweep --dry-run --json',
    'wb data verify-restore --snapshot /path/snap --target /tmp/restore-empty --json',
    'wb data purge <taskId> --yes --json',
  ],
  async run(args, ctx): Promise<number> {
    const sub = args.positionals[0];
    const rest = args.positionals.slice(1);

    if (!sub || sub === 'help') {
      return usageFail(ctx, 'data requires a subcommand: status | sweep | archive | backup | verify-restore | purge');
    }

    if (sub === 'status') {
      const res = await ctx.client.request('data.status', {});
      emitResult(ctx, res);
      return 0;
    }
    if (sub === 'sweep') {
      const res = await ctx.client.request('data.sweep', { dryRun: asBooleanFlag(args.flags['dry-run'], false) });
      emitResult(ctx, res);
      return 0;
    }
    if (sub === 'archive') {
      const res = await ctx.client.request('data.archive', {});
      emitResult(ctx, res);
      return 0;
    }
    if (sub === 'backup') {
      const res = await ctx.client.request('data.backup', {});
      emitResult(ctx, res);
      return 0;
    }
    if (sub === 'verify-restore') {
      const snapshotDir = str(args, 'snapshot');
      const targetDir = str(args, 'target');
      if (!snapshotDir || !targetDir) return usageFail(ctx, 'data verify-restore requires --snapshot <dir> and --target <dir>');
      const modeRaw = str(args, 'verify-artifact-hashes');
      if (modeRaw !== undefined && !['all', 'size', 'sample'].includes(modeRaw)) {
        return usageFail(ctx, `invalid --verify-artifact-hashes '${modeRaw}' (expected all|size|sample)`);
      }
      const params: Record<string, unknown> = { snapshotDir, targetDir };
      if (modeRaw) params.verifyArtifactHashes = modeRaw;
      const res = await ctx.client.request('data.verifyRestore', params);
      emitResult(ctx, res);
      return 0;
    }
    if (sub === 'purge') {
      const taskId = rest[0] ?? str(args, 'task-id');
      if (!taskId) return usageFail(ctx, 'data purge requires <taskId>');
      if (!asBooleanFlag(args.flags.yes, false)) {
        // Hard confirmation gate: purge without --yes must NOT issue RPC and exits non-zero.
        return usageFail(ctx, `data purge '${taskId}' refused: pass --yes to confirm purge`);
      }
      const res = await ctx.client.request('data.purge', { taskId, confirm: true });
      emitResult(ctx, res);
      return 0;
    }

    return usageFail(ctx, `unknown data subcommand '${sub}'`);
  },
};
