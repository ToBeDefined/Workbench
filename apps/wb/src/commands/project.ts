import fs from 'node:fs';
import path from 'node:path';
import { EXIT_CODES, asBooleanFlag, type FlagSpec, type ParsedArgs, type WbCommand, type CommandRunContext } from '../cli-kit.js';
import { generateProjectInitDraft, writeProjectInitDraft } from '@wb/project-profile/merge';
import type { ProjectProfile } from '@wb/project-profile/schema';

const flags: Record<string, FlagSpec> = {
  repo: { type: 'string', description: 'Repository root directory (defaults to cwd or positional arg)', placeholder: '<dir>' },
  refresh: { type: 'boolean', description: 'Force project profile refresh via project.detect' },
  force: { type: 'boolean', description: 'Allow project init to overwrite an existing .workbench.yml' },
  strict: { type: 'boolean', description: 'project doctor exits non-zero when warnings exist' },
};

const HELP = [
  'Usage: wb project <subcommand> [args] [flags]',
  '',
  'Subcommands:',
  '  wb project detect [--repo <dir>] [--refresh] [--json]',
  '  wb project init [--repo <dir>] [--force] [--json]',
  '  wb project doctor [--repo <dir>] [--strict] [--json]',
].join('\n');

function str(args: ParsedArgs, key: string): string | undefined {
  const v = args.flags[key];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function usageFail(ctx: CommandRunContext, message: string): number {
  if (ctx.json) ctx.writeJson({ ok: false, error: { message, exitCode: EXIT_CODES.USAGE }, help: HELP });
  else {
    ctx.writeHuman(`error: ${message}`);
    ctx.writeHuman(HELP);
  }
  return EXIT_CODES.USAGE;
}

function emit(ctx: CommandRunContext, data: Record<string, unknown>, humanLines?: string[]): void {
  if (ctx.json) {
    ctx.writeJson(data);
    return;
  }
  if (humanLines && humanLines.length > 0) {
    for (const line of humanLines) ctx.writeHuman(line);
  } else {
    ctx.writeHuman(JSON.stringify(data, null, 2));
  }
}

function resolveRepoRoot(args: ParsedArgs, ctx: CommandRunContext): string {
  const fromFlag = str(args, 'repo');
  const fromPos = args.positionals[1];
  return path.resolve(fromFlag ?? fromPos ?? ctx.cwd);
}

export const command: WbCommand = {
  name: 'project',
  summary: 'Project profile commands: detect, init (.workbench.yml), doctor (via Core RPC + local draft writer)',
  flags,
  examples: [
    'wb project detect --repo /path/to/repo --json',
    'wb project init --repo /path/to/repo --json',
    'wb project doctor --repo /path/to/repo',
  ],
  async run(args, ctx): Promise<number> {
    const sub = args.positionals[0];
    if (!sub || sub === 'help') return usageFail(ctx, 'project requires a subcommand: detect | init | doctor');

    const repoRoot = resolveRepoRoot(args, ctx);

    if (sub === 'detect') {
      const params: Record<string, unknown> = { repoRoot };
      if (asBooleanFlag(args.flags.refresh, false)) params.refresh = true;
      const res = (await ctx.client.request('project.detect', params)) as Record<string, unknown>;
      emit(ctx, res, [
        `project.detect: ${repoRoot} (cached=${String(res.cached ?? false)})`,
        `warnings: ${Array.isArray(res.warnings) ? res.warnings.length : 0}`,
      ]);
      return EXIT_CODES.OK;
    }

    if (sub === 'init') {
      if (!fs.existsSync(repoRoot) || !fs.statSync(repoRoot).isDirectory()) {
        return usageFail(ctx, `repo directory does not exist: ${repoRoot}`);
      }
      const res = (await ctx.client.request('project.detect', { repoRoot })) as { profile?: Record<string, unknown> };
      const force = asBooleanFlag(args.flags.force, false);
      const draft = generateProjectInitDraft({
        repoRoot,
        suggestedProfile: (res.profile ?? {}) as Partial<ProjectProfile>,
      });
      if (draft.existed && !force) {
        const out = {
          ok: true,
          written: false,
          existed: true,
          path: draft.targetPath,
          message: 'Existing .workbench.yml preserved; pass --force to overwrite.',
          diffPreview: draft.diffPreview,
        };
        emit(ctx, out, [`${draft.targetPath} already exists (unchanged). Pass --force to overwrite.`]);
        return EXIT_CODES.OK;
      }
      const w = writeProjectInitDraft(draft, { overwrite: force });
      const out = {
        ok: true,
        written: true,
        existed: draft.existed,
        path: w.path,
        diffPreview: draft.diffPreview,
      };
      emit(ctx, out, [`Wrote ${w.path}`]);
      return EXIT_CODES.OK;
    }

    if (sub === 'doctor') {
      const checks: Array<{ name: string; ok: boolean; detail?: string }> = [];
      let repoOk = false;
      try {
        repoOk = fs.existsSync(repoRoot) && fs.statSync(repoRoot).isDirectory();
      } catch {
        repoOk = false;
      }
      checks.push({ name: 'repo.exists', ok: repoOk, detail: repoRoot });

      let daemonOk = false;
      let daemonDetail = '';
      try {
        const health = (await ctx.client.request('system.health', {})) as Record<string, unknown>;
        daemonOk = true;
        daemonDetail = String(health.status ?? health.ok ?? 'ok');
      } catch (err) {
        daemonDetail = String((err as Error)?.message ?? err);
      }
      checks.push({ name: 'daemon.health', ok: daemonOk, detail: daemonDetail });

      let profileSummary: Record<string, unknown> | null = null;
      let warnings: string[] = [];
      if (repoOk) {
        try {
          const det = (await ctx.client.request('project.detect', { repoRoot })) as {
            profile?: Record<string, unknown>;
            warnings?: string[];
          };
          warnings = Array.isArray(det.warnings) ? det.warnings : [];
          const p = det.profile ?? {};
          profileSummary = {
            hasIos: Boolean(p.ios),
            hasAndroid: Boolean(p.android),
            keys: Object.keys(p),
          };
          checks.push({ name: 'project.detect', ok: true });
        } catch (err) {
          checks.push({ name: 'project.detect', ok: false, detail: String((err as Error)?.message ?? err) });
        }
      }

      const ok = checks.every((c) => c.ok);
      const out = { ok, repoRoot, checks, warnings, profile: profileSummary };
      emit(ctx, out, [
        `wb project doctor: ${ok ? 'OK' : 'ISSUES FOUND'} (${repoRoot})`,
        ...checks.map((c) => `  [${c.ok ? 'ok' : 'FAIL'}] ${c.name}${c.detail ? ` - ${c.detail}` : ''}`),
        ...warnings.map((w) => `  [warn] ${w}`),
      ]);
      if (!ok) return EXIT_CODES.BUSINESS;
      if (asBooleanFlag(args.flags.strict, false) && warnings.length > 0) return EXIT_CODES.BUSINESS;
      return EXIT_CODES.OK;
    }

    return usageFail(ctx, `unknown project subcommand '${sub}'`);
  },
};
