import { EXIT_CODES, CliError, type FlagSpec, type ParsedArgs, type WbCommand, type CommandRunContext } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  project: { type: 'string', description: 'GitLab project path or numeric project id', placeholder: '<group/project|id>' },
  'repo-root': { type: 'string', description: 'Local repo root used to resolve project remote', placeholder: '<dir>' },
  path: { type: 'string', description: 'Single file path filter for mr diff', placeholder: '<filePath>' },
  'old-path': { type: 'string', description: 'Old file path filter for mr diff', placeholder: '<oldPath>' },
  cursor: { type: 'string', description: 'Byte cursor for continuing a large file diff', placeholder: '<cursor>' },
  'max-inline-bytes': { type: 'string', description: 'Max inline patch bytes per file for mr listDiff', placeholder: '49152' },
  sha: { type: 'string', description: 'Exact commit SHA filter for mr checks', placeholder: '<sha>' },
  ref: { type: 'string', description: 'Git ref filter for mr checks', placeholder: '<branch>' },
};

const HELP = [
  'Usage: wb mr <subcommand> [iid] [flags]',
  '',
  'Subcommands:',
  '  wb mr view <iid> [--project <group/project>] [--json]',
  '  wb mr diff <iid> [--path <file>] [--max-inline-bytes 49152] [--json]',
  '  wb mr checks [<iid>] [--sha <commitSha>] [--project <group/project>] [--json]',
  '',
  'All commands call daemon Control API only (mr.get / mr.listDiff / mr.getFileDiff / mr.listPipelines).',
].join('\n');

function strFlag(args: ParsedArgs, key: string): string | undefined {
  const v = args.flags[key];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function parseIid(raw: string | undefined, required: boolean): number | undefined {
  if (raw === undefined || raw === '') {
    if (required) throw new CliError('mr iid is required as positional argument (or --iid)', EXIT_CODES.USAGE);
    return undefined;
  }
  const n = Number(raw);
  if (!Number.isInteger(n) || n <= 0) {
    throw new CliError(`invalid MR iid: ${raw}`, EXIT_CODES.USAGE);
  }
  return n;
}

export const command: WbCommand = {
  name: 'mr',
  summary: 'View MR, diff or CI checks via Workbench daemon Control API',
  flags,
  examples: [
    'wb mr view 123 --project group/repo',
    'wb mr diff 123 --json',
    'wb mr checks 123 --json',
  ],
  async run(args: ParsedArgs, ctx: CommandRunContext): Promise<number> {
    if (args.flags.help === true) {
      ctx.writeHuman(HELP);
      return EXIT_CODES.OK;
    }

    const sub = args.positionals[0] ?? 'view';
    const project = strFlag(args, 'project');
    const repoRoot = strFlag(args, 'repo-root');
    const projectFields = {
      ...(project !== undefined ? { project } : {}),
      ...(repoRoot !== undefined ? { repoRoot } : {}),
    };

    if (sub === 'view') {
      const iid = parseIid(args.positionals[1] ?? strFlag(args, 'iid'), true)!;
      const res = await ctx.client.request<Record<string, unknown>>('mr.get', { ...projectFields, iid });
      if (ctx.json) {
        ctx.writeJson(res);
      } else {
        const title = String(res.title ?? '');
        ctx.writeHuman(`MR !${iid}: ${title}`);
        ctx.writeHuman(`state=${String(res.state ?? '')} draft=${String(res.draft ?? false)} branches=${String(res.sourceBranch ?? '')} -> ${String(res.targetBranch ?? '')}`);
        ctx.writeHuman(`sha=${String(res.sha ?? '')}${res.url ? ` url=${String(res.url)}` : ''}`);
      }
      return EXIT_CODES.OK;
    }

    if (sub === 'diff') {
      const iid = parseIid(args.positionals[1] ?? strFlag(args, 'iid'), true)!;
      const pathFilter = strFlag(args, 'path');
      const maxInlineRaw = strFlag(args, 'max-inline-bytes');
      if (pathFilter !== undefined || strFlag(args, 'old-path') !== undefined || strFlag(args, 'cursor') !== undefined) {
        const res = await ctx.client.request<unknown>('mr.getFileDiff', {
          ...projectFields,
          iid,
          ...(pathFilter !== undefined ? { path: pathFilter } : {}),
          ...(strFlag(args, 'old-path') !== undefined ? { oldPath: strFlag(args, 'old-path') } : {}),
          ...(strFlag(args, 'cursor') !== undefined ? { cursor: strFlag(args, 'cursor') } : {}),
        });
        if (ctx.json) ctx.writeJson(res);
        else {
          const arr = Array.isArray(res) ? res : [res];
          for (const item of arr) {
            if (item && typeof item === 'object') {
              const rec = item as Record<string, unknown>;
              ctx.writeHuman(`--- ${String(rec.oldPath ?? '')} -> +++ ${String(rec.newPath ?? '')} [${String(rec.status ?? '')}]`);
              ctx.writeHuman(String(rec.patch ?? ''));
              if (rec.nextCursor) ctx.writeHuman(`(more bytes available, nextCursor=${String(rec.nextCursor)})`);
            }
          }
        }
      } else {
        const params: Record<string, unknown> = { ...projectFields, iid };
        if (maxInlineRaw !== undefined) {
          const n = Number(maxInlineRaw);
          if (!Number.isInteger(n) || n <= 0) throw new CliError(`invalid --max-inline-bytes: ${maxInlineRaw}`, EXIT_CODES.USAGE);
          params.maxInlineBytes = n;
        }
        const res = await ctx.client.request<Record<string, unknown>>('mr.listDiff', params);
        if (ctx.json) {
          ctx.writeJson(res);
        } else {
          ctx.writeHuman(`MR !${iid} diff (${String(res.kind ?? 'diff')})`);
          const files = Array.isArray(res.files) ? res.files : [];
          for (const f of files) {
            if (f && typeof f === 'object') {
              const rec = f as Record<string, unknown>;
              ctx.writeHuman(`file ${String(rec.newPath ?? '')} [${String(rec.status ?? '')}]`);
              ctx.writeHuman(String(rec.patch ?? ''));
            }
          }
        }
      }
      return EXIT_CODES.OK;
    }

    if (sub === 'checks') {
      const iid = parseIid(args.positionals[1] ?? strFlag(args, 'iid'), false);
      const sha = strFlag(args, 'sha');
      if (iid === undefined && sha === undefined) {
        throw new CliError('mr checks requires <iid> or --sha <commitSha>', EXIT_CODES.USAGE);
      }
      const params: Record<string, unknown> = {
        ...projectFields,
        ...(iid !== undefined ? { iid } : {}),
        ...(sha !== undefined ? { sha } : {}),
        ...(strFlag(args, 'ref') !== undefined ? { ref: strFlag(args, 'ref') } : {}),
      };
      const res = await ctx.client.request<Record<string, unknown>>('mr.listPipelines', params);
      if (ctx.json) {
        ctx.writeJson(res);
      } else {
        const pipelines = Array.isArray(res.pipelines) ? res.pipelines : [];
        if (pipelines.length === 0) ctx.writeHuman('No pipelines found for exact head SHA.');
        for (const p of pipelines) {
          if (p && typeof p === 'object') {
            const rec = p as Record<string, unknown>;
            ctx.writeHuman(`pipeline #${String(rec.id ?? '')} sha=${String(rec.sha ?? '')} status=${String(rec.status ?? '')} ref=${String(rec.ref ?? '')}`);
          }
        }
      }
      return EXIT_CODES.OK;
    }

    throw new CliError(`unknown mr subcommand '${sub}'\n${HELP}`, EXIT_CODES.USAGE);
  },
};

export default { command };
