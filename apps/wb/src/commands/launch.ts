import type { FlagSpec, WbCommand } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  objective: { type: 'string', description: 'Task objective / goal text', placeholder: '<text>' },
  title: { type: 'string', description: 'Task title (defaults to first 60 chars of objective)', placeholder: '<title>' },
  repo: { type: 'string', description: 'Repository working directory (alias for --cwd)', placeholder: '<path>' },
  cwd: { type: 'string', description: 'Working directory for the session / workflow', placeholder: '<path>' },
  mode: { type: 'string', description: 'Execution mode: autonomy (Super-agent loop, default) | workflow (DAG) | session (direct chat)', default: 'autonomy', placeholder: '<mode>' },
  driver: { type: 'string', description: 'Harness driver kind (default omp-rpc)', default: 'omp-rpc', placeholder: '<driverKind>' },
  isolation: { type: 'string', description: 'Isolation mode metadata: auto | worktree | pool | in-place (default auto)', default: 'auto', placeholder: '<mode>' },
  autonomy: { type: 'string', description: 'Autonomy profile A0..A4 (default A2)', default: 'A2', placeholder: '<profile>' },
  template: { type: 'string', description: 'Workflow template (default end-to-end)', placeholder: '<template>' },
  model: { type: 'string', description: 'Model override passed to session open', placeholder: '<model>' },
  'idempotency-key': { type: 'string', description: 'Idempotency key for safe retry without duplicate runs', placeholder: '<key>' },
  verify: { type: 'string', description: 'Acceptance command(s) separated by newline or ; (Core runs them independently)', placeholder: '<cmds>' },
  'protected-paths': { type: 'string', description: 'Protected file paths separated by comma or semicolon (anti-tamper baseline)', placeholder: '<paths>' },
  'no-start': { type: 'boolean', description: 'Only create the task record; do not start workflow or prompt session' },
};

const MODES = new Set(['autonomy', 'workflow', 'session']);
const ISOLATIONS = new Set(['auto', 'worktree', 'pool', 'in-place']);
const AUTONOMIES = new Set(['A0', 'A1', 'A2', 'A3', 'A4']);

function str(v: string | boolean | undefined): string | undefined {
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

export const command: WbCommand = {
  name: 'launch',
  summary: 'Launch a task into Core Super-agent autonomy loop, workflow DAG or direct session via workbench.launch',
  flags,
  examples: [
    'wb launch --objective "Fix login crash and run iOS tests" --cwd /path/to/repo',
    'wb launch "Refactor module X" --mode session --driver omp-rpc --json',
    'wb launch --objective "Draft only" --no-start --isolation pool',
  ],
  async run(args, ctx): Promise<number> {
    const fail = (msg: string, code: number) => {
      if (ctx.json) ctx.writeJson({ ok: false, error: { message: msg } });
      else ctx.writeLog(`wb launch: ${msg}`);
      return code;
    };

    const goal = (str(args.flags.objective) ?? args.positionals.join(' ')).trim();
    if (!goal) return fail('requires --objective <text> or positional goal text', 2);

    const mode = str(args.flags.mode) ?? 'workflow';
    if (!MODES.has(mode)) return fail(`invalid --mode '${mode}' (expected autonomy, workflow or session)`, 2);
    const isolation = str(args.flags.isolation) ?? 'auto';
    if (!ISOLATIONS.has(isolation)) return fail(`invalid --isolation '${isolation}' (expected auto|worktree|pool|in-place)`, 2);
    const autonomy = str(args.flags.autonomy) ?? 'A2';
    if (!AUTONOMIES.has(autonomy)) return fail(`invalid --autonomy '${autonomy}' (expected A0..A4)`, 2);

    const noStart = args.flags['no-start'] === true || args.flags['no-start'] === 'true';
    const params: Record<string, unknown> = {
      goal,
      mode,
      driverKind: str(args.flags.driver) ?? 'omp-rpc',
      isolationMode: isolation,
      autonomyProfile: autonomy,
      autoStart: !noStart,
    };
    const title = str(args.flags.title);
    const cwd = str(args.flags.cwd) ?? str(args.flags.repo);
    const template = str(args.flags.template);
    const model = str(args.flags.model);
    const idem = str(args.flags['idempotency-key']);
    if (title) params.title = title;
    if (cwd) params.cwd = cwd;
    if (template) params.template = template;
    if (model) params.model = model;
    if (idem) params.idempotencyKey = idem;
    const verifyRaw = str(args.flags.verify);
    if (verifyRaw) {
      params.verifyCommands = verifyRaw.split(/[\n;]+/).map((s) => s.trim()).filter(Boolean);
    }
    const protRaw = str(args.flags['protected-paths']);
    if (protRaw) {
      params.protectedPaths = protRaw.split(/[,;]+/).map((s) => s.trim()).filter(Boolean);
    }

    const res = await ctx.client.request<{
      taskId: string;
      mode: string;
      status: string;
      workflowRunId?: string;
      threadId?: string;
      bindingId?: string;
      reused: boolean;
    }>('workbench.launch', params);

    if (ctx.json) {
      ctx.writeJson({ ok: true, ...res });
      return 0;
    }

    ctx.writeHuman(`Launched task ${res.taskId} (mode=${res.mode}, status=${res.status}${res.reused ? ', reused' : ''})`);
    if (res.workflowRunId) ctx.writeHuman(`  workflowRunId: ${res.workflowRunId}`);
    if (res.threadId) ctx.writeHuman(`  threadId: ${res.threadId}`);
    ctx.writeHuman('Open Tern native chat for Core session via: wb-omp agent in Tern (resume with threadId above).');
    return 0;
  },
};
