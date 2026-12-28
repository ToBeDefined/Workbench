import type { FlagSpec, ParsedArgs, WbCommand, CommandRunContext } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  title: { type: 'string', description: 'Task title', placeholder: '<title>' },
  objective: { type: 'string', description: 'Task objective / prompt text', placeholder: '<text>' },
  'task-id': { type: 'string', description: 'Task id (for task get)', placeholder: '<taskId>' },
  repo: { type: 'string', description: 'Repository working directory (spec.cwd)', placeholder: '<path>' },
  cwd: { type: 'string', description: 'Working directory override for session', placeholder: '<path>' },
  autonomy: { type: 'string', description: 'Autonomy profile A0..A4 (default A2)', placeholder: 'A2' },
  status: { type: 'string', description: 'Filter task.list by status', placeholder: '<status>' },
  limit: { type: 'string', description: 'Max tasks to list (default 50)', placeholder: '50' },
  'no-wait': { type: 'boolean', description: 'For task run: submit prompt and return immediately without waiting' },
};

const TASK_STATUSES = new Set([
  'draft', 'planning', 'ready', 'running', 'verifying', 'waiting_human',
  'paused_human', 'stagnated', 'budget_exhausted', 'done', 'failed', 'cancelled',
]);
const TERMINAL_TASK_STATUSES = new Set(['done', 'failed', 'stagnated', 'budget_exhausted', 'cancelled']);
const AUTONOMY_PROFILES = new Set(['A0', 'A1', 'A2', 'A3', 'A4']);

function str(args: ParsedArgs, key: string): string | undefined {
  const v = args.flags[key];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function failOut(ctx: CommandRunContext, message: string, exitCode: number): number {
  if (ctx.json) ctx.writeJson({ ok: false, error: { message, exitCode } });
  else ctx.writeHuman(`error: ${message}`);
  return exitCode;
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

export const command: WbCommand = {
  name: 'task',
  summary: 'Create, list, inspect and run tasks (create/list/get/run)',
  flags,
  examples: [
    'wb task create --title "Fix bug" --objective "Fix calc.add" --repo /path/to/repo',
    'wb task run --repo /path/to/repo --objective "Fix calc.add" --json',
    'wb task list --json',
    'wb task get <taskId> --json',
  ],
  async run(args, ctx): Promise<number> {
    const sub = args.positionals[0];
    const rest = args.positionals.slice(1);

    if (!sub || sub === 'help') {
      return failOut(ctx, 'task requires a subcommand: create | list | get | run', 2);
    }

    if (sub === 'create') {
      const objective = str(args, 'objective') ?? (rest.length > 0 ? rest.join(' ') : undefined);
      const title = str(args, 'title') ?? (objective ? objective.slice(0, 60) : undefined);
      if (!objective || !title) return failOut(ctx, 'task create requires --objective <text> (and optionally --title)', 2);
      const autonomy = str(args, 'autonomy') ?? 'A2';
      if (!AUTONOMY_PROFILES.has(autonomy)) return failOut(ctx, `invalid --autonomy '${autonomy}' (expected A0..A4)`, 2);

      const spec: Record<string, unknown> = { title, objective, autonomyProfile: autonomy };
      const cwd = str(args, 'cwd') ?? str(args, 'repo');
      if (cwd) spec.cwd = cwd;

      const res = await ctx.client.request<{ taskId: string; status: string }>('task.create', { spec });
      if (ctx.json) ctx.writeJson({ ok: true, taskId: res.taskId, status: res.status });
      else ctx.writeHuman(`Created task ${res.taskId} (status: ${res.status})`);
      return 0;
    }

    if (sub === 'list') {
      const status = str(args, 'status');
      if (status && !TASK_STATUSES.has(status)) return failOut(ctx, `invalid --status '${status}'`, 2);
      let limit = 50;
      const rawLimit = str(args, 'limit');
      if (rawLimit !== undefined) {
        if (!/^\d+$/.test(rawLimit) || Number(rawLimit) <= 0) return failOut(ctx, `invalid --limit '${rawLimit}'`, 2);
        limit = Number(rawLimit);
      }
      const params: Record<string, unknown> = { limit };
      if (status) params.status = status;
      const res = await ctx.client.request<{ tasks: Array<Record<string, unknown>> }>('task.list', params);
      if (ctx.json) {
        ctx.writeJson({ ok: true, tasks: res.tasks });
      } else {
        if (res.tasks.length === 0) ctx.writeHuman('(no tasks)');
        for (const t of res.tasks) ctx.writeHuman(`${String(t.id)}  ${String(t.status).padEnd(16)} ${String(t.title)}`);
      }
      return 0;
    }

    if (sub === 'get') {
      const taskId = str(args, 'task-id') ?? rest[0];
      if (!taskId) return failOut(ctx, 'task get requires <taskId> or --task-id <id>', 2);
      const res = await ctx.client.request<{
        task: Record<string, unknown>;
        recentRuns: Array<Record<string, unknown>>;
        openGates: Array<Record<string, unknown>>;
      }>('task.get', { taskId });
      if (ctx.json) {
        ctx.writeJson({ ok: true, task: res.task, recentRuns: res.recentRuns, openGates: res.openGates });
      } else {
        ctx.writeHuman(`Task ${String(res.task.id)}: ${String(res.task.status)} - ${String(res.task.title)}`);
        ctx.writeHuman(`Objective: ${String(res.task.objective)}`);
        if (res.recentRuns.length > 0) {
          ctx.writeHuman('Recent runs:');
          for (const r of res.recentRuns.slice(0, 5)) {
            ctx.writeHuman(`  ${String(r.id ?? r.runId)}  ${String(r.status)}${r.worktreePath ? `  ${String(r.worktreePath)}` : ''}`);
          }
        }
        if (res.openGates.length > 0) ctx.writeHuman(`Open gates: ${res.openGates.length}`);
      }
      return 0;
    }

    if (sub === 'run') {
      const objective = str(args, 'objective') ?? (rest.length > 0 ? rest.join(' ') : undefined);
      if (!objective || !objective.trim()) return failOut(ctx, 'task run requires --objective <text>', 2);
      const title = str(args, 'title') ?? objective.trim().slice(0, 60);
      const autonomy = str(args, 'autonomy') ?? 'A2';
      if (!AUTONOMY_PROFILES.has(autonomy)) return failOut(ctx, `invalid --autonomy '${autonomy}'`, 2);

      const spec: Record<string, unknown> = { title, objective, autonomyProfile: autonomy };
      const cwd = str(args, 'cwd') ?? str(args, 'repo');
      if (cwd) spec.cwd = cwd;

      let timeoutMs = 120_000;
      const rawTimeout = str(args, 'timeout-ms');
      if (rawTimeout !== undefined) {
        if (!/^\d+$/.test(rawTimeout) || Number(rawTimeout) <= 0) return failOut(ctx, `invalid --timeout-ms '${rawTimeout}'`, 2);
        timeoutMs = Number(rawTimeout);
      }

      const created = await ctx.client.request<{ taskId: string; status: string }>('task.create', { spec });
      const taskId = created.taskId;
      const subRes = await ctx.client.request<{ runId?: string; logicalTurnKey?: string }>('prompt.submit', {
        taskId,
        text: objective,
      });
      const runId = subRes.runId;

      const noWait = args.flags['no-wait'] === true;
      if (noWait) {
        const payload = { ok: true, taskId, runId: runId ?? null, status: 'running', logicalTurnKey: subRes.logicalTurnKey ?? null };
        if (ctx.json) ctx.writeJson(payload);
        else ctx.writeHuman(`Started run ${String(runId)} for task ${taskId}`);
        return 0;
      }

      const deadline = Date.now() + timeoutMs;
      let lastDetail: {
        task: Record<string, unknown>;
        recentRuns: Array<Record<string, unknown>>;
      } | null = null;

      while (Date.now() < deadline) {
        if (ctx.signal.aborted) {
          if (ctx.json) ctx.writeJson({ ok: false, interrupted: true, taskId, runId });
          return 130;
        }
        lastDetail = await ctx.client.request<{
          task: Record<string, unknown>;
          recentRuns: Array<Record<string, unknown>>;
        }>('task.get', { taskId });
        const status = String(lastDetail.task.status);
        if (TERMINAL_TASK_STATUSES.has(status)) break;
        await sleep(150);
      }

      if (!lastDetail) {
        return failOut(ctx, `timed out waiting for task ${taskId}`, 3);
      }
      const status = String(lastDetail.task.status);
      if (!TERMINAL_TASK_STATUSES.has(status)) {
        return failOut(ctx, `timed out after ${timeoutMs}ms waiting for task ${taskId} (current status ${status})`, 3);
      }

      const runInfo = lastDetail.recentRuns.find((r) => String(r.id ?? r.runId) === String(runId))
        ?? lastDetail.recentRuns[0]
        ?? {};
      const diffStat = String(runInfo.diffStat ?? '');
      const sessionFile = (runInfo.sessionFilePath as string | undefined) ?? null;
      const worktreePath = (runInfo.worktreePath as string | undefined) ?? null;
      const checkpointTreeHash = (runInfo.checkpointTreeHash as string | undefined) ?? null;
      const ok = status === 'done';

      if (ctx.json) {
        ctx.writeJson({
          ok,
          taskId,
          runId: runId ?? runInfo.id ?? null,
          status,
          worktreePath,
          checkpointTreeHash,
          checkpointCommitOid: runInfo.checkpointCommitOid ?? null,
          diffStat,
          sessionFile,
          sessionFilePath: sessionFile,
          task: lastDetail.task,
          run: runInfo,
        });
      } else {
        ctx.writeHuman(`task ${taskId}: ${status} (run ${String(runInfo.id ?? runId ?? '')})`);
        if (worktreePath) ctx.writeHuman(`worktree: ${worktreePath}`);
        if (checkpointTreeHash) ctx.writeHuman(`checkpointTreeHash: ${checkpointTreeHash}`);
        ctx.writeHuman(`diffStat:\n${diffStat || '(no diff)'}`);
        ctx.writeHuman(`sessionFile: ${sessionFile ?? '(none)'}`);
      }
      return ok ? 0 : 3;
    }

    return failOut(ctx, `unknown task subcommand '${sub}' (expected create | list | get | run)`, 2);
  },
};
