import fs from 'node:fs';
import path from 'node:path';
import { EXIT_CODES, asBooleanFlag, type FlagSpec, type ParsedArgs, type WbCommand, type CommandRunContext } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  template: { type: 'string', description: 'Workflow template id (default: end-to-end)', default: 'end-to-end', placeholder: 'end-to-end' },
  task: { type: 'string', description: 'Task description text, or @path/to/file to read task from file', placeholder: '<text|@file>' },
  'task-id': { type: 'string', description: 'Associate workflow run with an existing taskId', placeholder: '<taskId>' },
  cwd: { type: 'string', description: 'Working directory for agent/job steps', placeholder: '<dir>' },
  driver: { type: 'string', description: 'Agent driverKind override (e.g. omp-rpc, acp-v1)', placeholder: 'omp-rpc' },
  'run-id': { type: 'string', description: 'Explicit workflow runId', placeholder: '<runId>' },
  'commands-json': { type: 'string', description: 'JSON map of commandRef -> argv string[] for verify jobs', placeholder: '{"verify:static":["pnpm","test"]}' },
  'inputs-json': { type: 'string', description: 'JSON object merged into workflow initial context (e.g. mobileVerifySpec)', placeholder: '{"mobileVerifySpec":{...}}' },
  watch: { type: 'boolean', description: 'For workflow run: subscribe until run reaches terminal state' },
  'timeout-ms': { type: 'string', description: 'Max watch duration in ms (default 30000)', placeholder: '30000' },
};

const HELP = [
  'Usage: wb workflow <subcommand> [args] [flags]',
  '',
  'Subcommands:',
  '  wb workflow run --template end-to-end --task <文本或@文件> [--watch] [--json]',
  '  wb workflow status <runId> [--json]',
  '  wb workflow pause <runId> [--json]',
  '  wb workflow resume <runId> [--json]',
  '  wb workflow cancel <runId> [--json]',
  '  wb workflow watch <runId> [--timeout-ms 30000] [--json]',
].join('\n');

const TERMINAL_WF = new Set(['succeeded', 'failed', 'cancelled']);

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

function resolveTask(raw: string | undefined): string | undefined {
  if (!raw) return undefined;
  if (raw.startsWith('@')) {
    const filePath = path.resolve(raw.slice(1));
    return fs.readFileSync(filePath, 'utf8');
  }
  return raw;
}

function parseJsonObjFlag(raw: string | undefined, label: string): Record<string, unknown> | undefined {
  if (!raw) return undefined;
  const parsed = JSON.parse(raw) as unknown;
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error(`${label} must be a JSON object`);
  return parsed as Record<string, unknown>;
}

function formatWatchLine(ev: Record<string, unknown>): string {
  return `workflow ${String(ev.runId)} status=${String(ev.status)} node=${String(ev.currentNodeId ?? '-')} completed=${String(ev.completedNodes ?? 0)}`;
}

async function watchRun(runId: string, ctx: CommandRunContext, timeoutMs: number): Promise<number> {
  return new Promise<number>((resolve, reject) => {
    let finished = false;
    let subHandle: { subscriptionId: string; unsubscribe(): Promise<void> } | null = null;
    let timer: NodeJS.Timeout | null = null;

    const finish = async (exitCode: number) => {
      if (finished) return;
      finished = true;
      if (timer) clearTimeout(timer);
      const h = subHandle;
      subHandle = null;
      if (h) {
        try { await h.unsubscribe(); } catch { /* ignore */ }
      }
      resolve(exitCode);
    };

    timer = setTimeout(() => {
      void finish(EXIT_CODES.BUSINESS);
    }, timeoutMs);
    timer.unref?.();

    ctx.client
      .subscribe<Record<string, unknown>>(
        'workflow.subscribe',
        { runId },
        (ev) => {
          if (finished || !ev || typeof ev !== 'object') return;
          if (ctx.json) ctx.writeJson(JSON.parse(JSON.stringify(ev)));
          else ctx.writeHuman(formatWatchLine(ev));
          if (TERMINAL_WF.has(String(ev.status))) {
            void finish(EXIT_CODES.OK);
          }
        },
        { timeoutMs: Math.min(10_000, Math.max(1_000, timeoutMs)) },
      )
      .then((handle) => {
        if (finished) {
          void handle.unsubscribe().catch(() => undefined);
          return;
        }
        subHandle = handle;
      })
      .catch((err) => {
        if (finished) return;
        if (timer) clearTimeout(timer);
        reject(err);
      });
  });
}

export const command: WbCommand = {
  name: 'workflow',
  summary: 'Run and control structured workflows (end-to-end) via Core workflow.* RPC',
  flags,
  examples: [
    'wb workflow run --template end-to-end --task "修复登录页崩溃" --json',
    'wb workflow status wfr_123',
    'wb workflow watch wfr_123',
    'wb workflow pause wfr_123 && wb workflow resume wfr_123',
  ],
  async run(args, ctx): Promise<number> {
    const sub = args.positionals[0];
    if (!sub || sub === 'help') return usageFail(ctx, 'workflow requires a subcommand: run | status | pause | resume | cancel | watch');

    const timeoutRaw = str(args, 'timeout-ms');
    const timeoutMs = timeoutRaw ? Math.max(200, Number(timeoutRaw) || 30_000) : 30_000;

    if (sub === 'run') {
      const task = resolveTask(str(args, 'task'));
      if (!task || !task.trim()) return usageFail(ctx, 'wb workflow run requires --task <text or @file>');
      let commands: Record<string, string[]> | undefined;
      let inputs: Record<string, unknown> | undefined;
      try {
        commands = parseJsonObjFlag(str(args, 'commands-json'), '--commands-json') as Record<string, string[]> | undefined;
        inputs = parseJsonObjFlag(str(args, 'inputs-json'), '--inputs-json');
      } catch (e) {
        return usageFail(ctx, String((e as Error).message));
      }

      const params: Record<string, unknown> = {
        template: str(args, 'template') ?? 'end-to-end',
        task: task.trim(),
      };
      const taskId = str(args, 'task-id');
      if (taskId) params.taskId = taskId;
      const cwd = str(args, 'cwd');
      if (cwd) params.cwd = path.resolve(cwd);
      const driver = str(args, 'driver');
      if (driver) params.driverKind = driver;
      const runIdFlag = str(args, 'run-id');
      if (runIdFlag) params.runId = runIdFlag;
      if (commands) params.commands = commands;
      if (inputs) params.inputs = inputs;

      const res = (await ctx.client.request('workflow.start', params, { timeoutMs: 30_000 })) as { runId: string; status: string };
      if (asBooleanFlag(args.flags.watch, false)) {
        return watchRun(res.runId, ctx, timeoutMs);
      }
      if (ctx.json) ctx.writeJson(JSON.parse(JSON.stringify({ ok: true, ...res })));
      else ctx.writeHuman(`started workflow runId=${res.runId} status=${res.status}`);
      return EXIT_CODES.OK;
    }

    if (sub === 'watch') {
      const runId = args.positionals[1] ?? str(args, 'run-id');
      if (!runId) return usageFail(ctx, 'wb workflow watch requires <runId>');
      return watchRun(runId, ctx, timeoutMs);
    }

    const runId = args.positionals[1] ?? str(args, 'run-id');
    if (!runId) return usageFail(ctx, `wb workflow ${sub} requires <runId>`);

    const methodMap: Record<string, string> = {
      status: 'workflow.status',
      pause: 'workflow.pause',
      resume: 'workflow.resume',
      cancel: 'workflow.cancel',
    };
    const method = methodMap[sub];
    if (!method) return usageFail(ctx, `unknown workflow subcommand '${sub}'`);

    const res = (await ctx.client.request(method, { runId })) as Record<string, unknown>;
    if (ctx.json) ctx.writeJson(JSON.parse(JSON.stringify(res)));
    else ctx.writeHuman(formatWatchLine({ runId: res.runId ?? runId, status: res.status ?? 'unknown', currentNodeId: res.currentNodeId, completedNodes: res.completedNodes }));
    return EXIT_CODES.OK;
  },
};
