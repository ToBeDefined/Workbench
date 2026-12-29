import { EXIT_CODES, CliError, type FlagSpec, type ParsedArgs, type WbCommand, type CommandRunContext } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  'enabled-only': { type: 'boolean', description: 'Only list enabled capability packs (default lists all including disabled)', default: false },
};

const HELP = [
  'Usage: wb pack <subcommand> [packId] [flags]',
  '',
  'Subcommands:',
  '  wb pack list [--enabled-only] [--json]',
  '  wb pack enable <packId> [--json]',
  '  wb pack disable <packId> [--json]',
  '  wb pack reload [packId] [--json]',
  '',
  'All commands call daemon Control API only (capability.list / capability.enable / capability.disable / capability.reload).',
].join('\n');

export const command: WbCommand = {
  name: 'pack',
  summary: 'List, enable, disable or reload capability packs via daemon Control API',
  flags,
  examples: [
    'wb pack list --json',
    'wb pack enable client-scheme',
    'wb pack disable client-log --json',
  ],
  async run(args: ParsedArgs, ctx: CommandRunContext): Promise<number> {
    if (args.flags.help === true) {
      ctx.writeHuman(HELP);
      return EXIT_CODES.OK;
    }

    const sub = args.positionals[0] ?? 'list';
    const packId = args.positionals[1];

    if (sub === 'list') {
      const includeDisabled = args.flags['enabled-only'] !== true;
      const res = await ctx.client.request<{ capabilities: Array<Record<string, unknown>> }>('capability.list', { includeDisabled });
      if (ctx.json) {
        ctx.writeJson(res);
      } else {
        const caps = res.capabilities ?? [];
        if (caps.length === 0) ctx.writeHuman('No capability packs registered.');
        for (const c of caps) {
          const tools = Array.isArray(c.tools) ? c.tools.join(',') : '';
          ctx.writeHuman(`${String(c.id)} v${String(c.version)} enabled=${String(c.enabled)} tools=[${tools}]`);
        }
      }
      return EXIT_CODES.OK;
    }

    if (sub === 'enable' || sub === 'disable') {
      if (!packId || packId.trim() === '') {
        throw new CliError(`wb pack ${sub} requires <packId> positional argument`, EXIT_CODES.USAGE);
      }
      const method = sub === 'enable' ? 'capability.enable' : 'capability.disable';
      const res = await ctx.client.request<Record<string, unknown>>(method, { packId });
      if (ctx.json) {
        ctx.writeJson(res);
      } else {
        ctx.writeHuman(`${sub === 'enable' ? 'Enabled' : 'Disabled'} capability pack '${String(res.packId ?? packId)}' (enabled=${String(res.enabled ?? (sub === 'enable'))})`);
      }
      return EXIT_CODES.OK;
    }

    if (sub === 'reload') {
      const params = packId && packId.trim() !== '' ? { packId } : {};
      const res = await ctx.client.request<Record<string, unknown>>('capability.reload', params);
      if (ctx.json) ctx.writeJson(res);
      else ctx.writeHuman(`Reloaded packs: ${(Array.isArray(res.reloaded) ? res.reloaded : []).join(', ')}`);
      return EXIT_CODES.OK;
    }

    throw new CliError(`unknown pack subcommand '${sub}'\n${HELP}`, EXIT_CODES.USAGE);
  },
};

export default { command };
