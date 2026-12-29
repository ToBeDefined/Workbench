import { spawn } from 'node:child_process';
import path from 'node:path';
import { asBooleanFlag, type FlagSpec, type WbCommand } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  kind: {
    type: 'string',
    description: 'Pane kind: mission | cockpit | changeset | pool',
    default: 'mission',
    placeholder: '<kind>',
  },
  task: { type: 'string', description: 'Task id to pass to the pane', placeholder: '<id>' },
  thread: { type: 'string', description: 'Thread id to pass to the pane', placeholder: '<id>' },
  cwd: { type: 'string', description: 'Working directory for the TSP pane', placeholder: '<dir>' },
  placement: {
    type: 'string',
    description: 'Placement in Tern: tab | split-right | split-down',
    default: 'tab',
    placeholder: '<placement>',
  },
  'tern-exe': { type: 'string', description: 'Path to tern executable (or WB_TERN_BIN)', placeholder: '<path>' },
  'entry-script': { type: 'string', description: 'TSP pane entry script path (or WB_TSP_PANE_ENTRY)', placeholder: '<path>' },
  'entry-node': { type: 'string', description: 'Node executable for running the TSP entry script', placeholder: '<path>' },
  'print-argv': {
    type: 'boolean',
    description: 'Print resolved tern argv as a JSON array without spawning any process',
  },
};

const VALID_KINDS = new Set(['mission', 'cockpit', 'changeset', 'pool']);
const VALID_PLACEMENTS = new Set(['tab', 'split-right', 'split-down']);

interface LocalPaneArgvInput {
  ternExe: string;
  entryScript: string;
  entryNode: string;
  paneKind: string;
  cwd: string;
  placement: string;
  taskId?: string;
  threadId?: string;
}

/**
 * Pure local argv construction (kept dependency-free from @wb/tsp-panes per apps/wb/package.json ownership).
 * Tern `cli.rs` LAUNCH grammar: `new tab [--cwd DIR] [--keep-open] [-- COMMAND...]` and
 * `split BLOCK right|down [--cwd DIR] [--keep-open] [-- COMMAND...]` — LAUNCH flags before `--`.
 */
function buildLocalPaneArgv(input: LocalPaneArgvInput): string[] {
  const argv: string[] = [];
  if (input.placement === 'tab') {
    argv.push(input.ternExe, 'new', 'tab');
  } else {
    argv.push(input.ternExe, 'split', '@focused', input.placement === 'split-right' ? 'right' : 'down');
  }
  argv.push('--cwd', input.cwd, '--keep-open', '--', input.entryNode, input.entryScript, '--kind', input.paneKind);
  if (input.taskId !== undefined && input.taskId !== '') argv.push('--task', input.taskId);
  if (input.threadId !== undefined && input.threadId !== '') argv.push('--thread', input.threadId);
  return argv;
}

function strFlag(v: string | boolean | undefined): string | undefined {
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

export const command: WbCommand = {
  name: 'pane',
  summary: 'Open a TSP native pane (mission, cockpit, changeset or pool) in a Tern tab or split',
  flags,
  examples: [
    'wb pane open --kind mission --print-argv',
    'wb pane open --kind cockpit --task task_123 --placement split-right',
  ],
  async run(args, ctx): Promise<number> {
    const sub = args.positionals[0];
    if ((sub !== undefined && sub !== 'open') || args.positionals.length > 1) {
      ctx.writeLog(`wb pane: unknown subcommand '${sub ?? ''}' (expected: wb pane open --kind <kind>)`);
      return 2;
    }

    const fail = (msg: string, code: number) => {
      ctx.writeLog(`wb pane: ${msg}`);
      if (ctx.json) ctx.writeJson({ ok: false, error: { message: msg } });
      return code;
    };

    const kind = strFlag(args.flags.kind) ?? 'mission';
    if (!VALID_KINDS.has(kind)) return fail(`invalid --kind '${kind}' (expected mission, cockpit, changeset or pool)`, 2);

    const placement = strFlag(args.flags.placement) ?? 'tab';
    if (!VALID_PLACEMENTS.has(placement)) return fail(`invalid --placement '${placement}'`, 2);

    const ternExe = strFlag(args.flags['tern-exe']) ?? ctx.env.WB_TERN_BIN ?? '/Applications/Tern.app/Contents/MacOS/tern';
    const cwd = strFlag(args.flags.cwd) ?? ctx.cwd;
    const defaultEntryForKind = kind === 'pool' ? 'packages/tsp-panes/dist/pool-pane.js' : 'packages/tsp-panes/dist/runtime.js';
    const entryScript =
      strFlag(args.flags['entry-script']) ??
      ctx.env.WB_TSP_PANE_ENTRY ??
      path.resolve(ctx.cwd, defaultEntryForKind);
    const entryNode = strFlag(args.flags['entry-node']) ?? process.execPath;
    const taskId = strFlag(args.flags.task);
    const threadId = strFlag(args.flags.thread);

    const input: LocalPaneArgvInput = { ternExe, entryScript, entryNode, paneKind: kind, cwd, placement };
    if (taskId !== undefined) input.taskId = taskId;
    if (threadId !== undefined) input.threadId = threadId;
    const argv = buildLocalPaneArgv(input);

    if (asBooleanFlag(args.flags['print-argv'], false)) {
      ctx.writeJson(argv);
      return 0;
    }

    const env = { ...process.env, ...ctx.env };
    let exitCode = 0;
    let signal: string | null = null;

    try {
      exitCode = await new Promise<number>((resolve) => {
        let settled = false;
        const child = spawn(ternExe, argv.slice(1), { stdio: 'inherit', env });
        const done = (code: number) => {
          if (settled) return;
          settled = true;
          resolve(code);
        };
        child.once('error', (err) => {
          ctx.writeLog(`wb pane: failed to launch tern '${ternExe}': ${err.message}`);
          done(4);
        });
        child.once('close', (code, sig) => {
          signal = sig ?? null;
          done(typeof code === 'number' ? code : sig ? 1 : 0);
        });
      });
    } catch (err) {
      return fail(`spawn error: ${err instanceof Error ? err.message : String(err)}`, 4);
    }

    if (exitCode !== 0 && signal !== null) {
      ctx.writeLog(`wb pane: tern exited via signal ${signal}`);
    }

    if (ctx.json) {
      ctx.writeJson({ ok: exitCode === 0, spawned: true, argv, exitCode, signal });
    } else if (exitCode === 0) {
      ctx.writeHuman(`Opened ${kind} pane via ${ternExe}`);
    } else {
      ctx.writeLog(`wb pane: tern command failed with exit code ${exitCode}`);
    }
    return exitCode;
  },
};

export { buildLocalPaneArgv };
