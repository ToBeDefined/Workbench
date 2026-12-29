import { EXIT_CODES, asBooleanFlag, type FlagSpec, type ParsedArgs, type WbCommand, type CommandRunContext } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  scopes: { type: 'string', description: 'Comma-separated semantic scopes for the invite (e.g. gate:read,gate:resolve)', placeholder: '<s1,s2>' },
  ttl: { type: 'string', description: 'Invite TTL (e.g. 10m, 300s, 600000ms); capped at 10 minutes', placeholder: '10m' },
  'kind-for': { type: 'string', description: 'Invite kind: human | device (default human)', placeholder: 'human|device' },
  principal: { type: 'string', description: 'Principal ID to revoke', placeholder: '<id>' },
  runner: { type: 'string', description: 'Runner ID for quarantine/resume', placeholder: '<id>' },
  reason: { type: 'string', description: 'Reason for quarantine or revocation', placeholder: '<text>' },
  url: { type: 'string', description: 'Explicit remote public origin for web-url output', placeholder: '<url>' },
  json: { type: 'boolean', description: 'Emit JSON result on stdout' },
};

const HELP = [
  'Usage: wb remote <subcommand> [flags]',
  '',
  'Subcommands:',
  '  wb remote pair [--scopes gate:read,gate:resolve] [--ttl 10m] [--json]',
  '  wb remote devices [--json]',
  '  wb remote revoke --principal <id> [--json]',
  '  wb remote runners [--json]',
  '  wb remote quarantine --runner <id> [--json]',
  '  wb remote resume --runner <id> [--json]',
  '  wb remote web-url [--url <publicOrigin>] [--json]',
].join('\n');

function str(args: ParsedArgs, key: string): string | undefined {
  const v = args.flags[key];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function parseTtlMs(raw: string | undefined): number | undefined {
  if (!raw) return undefined;
  const m = raw.trim().toLowerCase().match(/^(\d+)(ms|s|m|h)?$/);
  if (!m) throw new Error(`invalid --ttl value: ${raw}`);
  const n = Number(m[1]);
  const unit = m[2] ?? 'ms';
  const factor = unit === 'h' ? 3_600_000 : unit === 'm' ? 60_000 : unit === 's' ? 1_000 : 1;
  return n * factor;
}

function emit(ctx: CommandRunContext, data: Record<string, unknown>, human?: string): number {
  if (ctx.json || asBooleanFlag(ctx.env.WB_JSON_OUTPUT)) {
    ctx.writeJson(data);
  } else {
    ctx.writeHuman(human ?? JSON.stringify(data, null, 2));
  }
  return EXIT_CODES.OK;
}

export const command: WbCommand = {
  name: 'remote',
  summary: 'Manage remote invites, devices, runners and web approval links via local daemon',
  flags,
  examples: [
    'wb remote pair --scopes gate:read,gate:resolve,task:read --ttl 10m --json',
    'wb remote devices --json',
    'wb remote runners --json',
    'wb remote quarantine --runner runner-1 --json',
  ],
  async run(args: ParsedArgs, ctx: CommandRunContext): Promise<number> {
    const sub = args.positionals[0] ?? 'help';
    if (sub === 'help' || sub === '--help') {
      if (ctx.json) ctx.writeJson({ ok: true, help: HELP });
      else ctx.writeHuman(HELP);
      return EXIT_CODES.OK;
    }

    if (sub === 'pair') {
      const scopesRaw = str(args, 'scopes');
      const scopes = scopesRaw ? scopesRaw.split(',').map((s) => s.trim()).filter(Boolean) : undefined;
      const ttlMs = parseTtlMs(str(args, 'ttl'));
      const kindFor = str(args, 'kind-for') ?? 'human';
      const reqBody: Record<string, unknown> = { kindFor };
      if (scopes && scopes.length > 0) reqBody.scopes = scopes;
      if (ttlMs !== undefined) reqBody.ttlMs = ttlMs;

      const res = await ctx.client.request<Record<string, unknown>>('remote.invite.create', reqBody);
      const inviteUrl = typeof res.inviteUrl === 'string' ? res.inviteUrl : '';
      const out = { ...res, url: inviteUrl };
      return emit(ctx, out, inviteUrl ? `Remote pairing link (one-time, expires soon):\n${inviteUrl}` : JSON.stringify(out, null, 2));
    }

    if (sub === 'devices') {
      const res = await ctx.client.request<Record<string, unknown>>('remote.device.list', {});
      return emit(ctx, res, `Devices: ${Array.isArray(res.devices) ? res.devices.length : 0}`);
    }

    if (sub === 'revoke') {
      const principalId = str(args, 'principal') ?? args.positionals[1];
      if (!principalId) {
        const err = { ok: false, error: { code: 'USAGE', message: 'revoke requires --principal <id>' } };
        if (ctx.json) ctx.writeJson(err);
        else ctx.writeHuman(`error: revoke requires --principal <id>`);
        return EXIT_CODES.USAGE;
      }
      const body: Record<string, unknown> = { principalId };
      const reason = str(args, 'reason');
      if (reason) body.reason = reason;
      const res = await ctx.client.request<Record<string, unknown>>('remote.device.revoke', body);
      return emit(ctx, res);
    }

    if (sub === 'runners') {
      const res = await ctx.client.request<Record<string, unknown>>('remote.runner.list', {});
      return emit(ctx, res, `Runners: ${Array.isArray(res.runners) ? res.runners.length : 0}`);
    }

    if (sub === 'quarantine' || sub === 'resume') {
      const runnerId = str(args, 'runner') ?? args.positionals[1];
      if (!runnerId) {
        const err = { ok: false, error: { code: 'USAGE', message: `${sub} requires --runner <id>` } };
        if (ctx.json) ctx.writeJson(err);
        else ctx.writeHuman(`error: ${sub} requires --runner <id>`);
        return EXIT_CODES.USAGE;
      }
      const body: Record<string, unknown> = { runnerId };
      const reason = str(args, 'reason');
      if (reason) body.reason = reason;
      const method = sub === 'quarantine' ? 'remote.runner.quarantine' : 'remote.runner.resume';
      const res = await ctx.client.request<Record<string, unknown>>(method, body);
      return emit(ctx, res);
    }

    if (sub === 'web-url') {
      const explicit = str(args, 'url') ?? ctx.env.WB_REMOTE_PUBLIC_ORIGIN ?? null;
      const data = {
        ok: true,
        url: explicit,
        note: explicit
          ? 'Share via one-time pair link: run `wb remote pair --scopes gate:read,gate:resolve`'
          : 'Use `wb remote pair` to get a full one-time link with #t= token',
      };
      return emit(ctx, data, explicit ? `${explicit}/` : String(data.note));
    }

    if (ctx.json) ctx.writeJson({ ok: false, error: { code: 'USAGE', message: `unknown subcommand: ${sub}` }, help: HELP });
    else ctx.writeHuman(`error: unknown subcommand '${sub}'\n${HELP}`);
    return EXIT_CODES.USAGE;
  },
};

export default command;
