export type TspPaneKind = 'mission' | 'cockpit' | 'changeset';
export type TspPanePlacement = 'tab' | 'split-right' | 'split-down';

export interface BuildTernPaneCommandOptions {
  ternExe: string;
  entryScript: string;
  entryNode?: string;
  nodeArgs?: string[];
  paneKind: TspPaneKind;
  threadId?: string;
  taskId?: string;
  cwd: string;
  placement?: TspPanePlacement;
  splitTarget?: string;
}

const VALID_KINDS = new Set<string>(['mission', 'cockpit', 'changeset']);
const VALID_PLACEMENTS = new Set<string>(['tab', 'split-right', 'split-down']);

function requireToken(value: unknown, field: string): string {
  if (typeof value !== 'string' || value.length === 0 || value.includes('\0')) {
    throw new Error(`buildTernPaneCommand: ${field} must be a non-empty string without NUL bytes`);
  }
  return value;
}

/**
 * Pure argv builder for launching a TSP pane via Tern CLI (never shell-concatenated).
 * Verified against Tern `app/tern/src/daemon/cli.rs`:
 *   new tab [SESSION] [LAUNCH]       where LAUNCH = [--cwd DIR] [--keep-open] [--end-on-success] [-- COMMAND...]
 *   split BLOCK right|down [LAUNCH]
 * LAUNCH flags (--cwd / --keep-open) MUST precede `--`, and the program argv follows `--`.
 */
export function buildTernPaneCommand(opts: BuildTernPaneCommandOptions): string[] {
  const ternExe = requireToken(opts?.ternExe, 'ternExe');
  const entryScript = requireToken(opts?.entryScript, 'entryScript');
  const cwd = requireToken(opts?.cwd, 'cwd');
  const paneKind = opts.paneKind;
  if (!VALID_KINDS.has(paneKind)) {
    throw new Error(`buildTernPaneCommand: invalid paneKind '${String(paneKind)}' (expected mission, cockpit or changeset)`);
  }
  const placement: TspPanePlacement = opts.placement ?? 'tab';
  if (!VALID_PLACEMENTS.has(placement)) {
    throw new Error(`buildTernPaneCommand: invalid placement '${String(placement)}'`);
  }
  const entryNode = opts.entryNode !== undefined ? requireToken(opts.entryNode, 'entryNode') : process.execPath;

  const launchAndCommand: string[] = ['--cwd', cwd, '--keep-open', '--', entryNode];
  if (opts.nodeArgs && opts.nodeArgs.length > 0) {
    for (const a of opts.nodeArgs) launchAndCommand.push(requireToken(a, 'nodeArgs[]'));
  }
  launchAndCommand.push(entryScript, '--kind', paneKind);
  if (opts.taskId !== undefined && opts.taskId !== '') {
    launchAndCommand.push('--task', requireToken(opts.taskId, 'taskId'));
  }
  if (opts.threadId !== undefined && opts.threadId !== '') {
    launchAndCommand.push('--thread', requireToken(opts.threadId, 'threadId'));
  }

  if (placement === 'tab') {
    const out = [ternExe, 'new', 'tab'];
    for (const w of launchAndCommand) out.push(w);
    return out;
  }

  const target = opts.splitTarget !== undefined ? requireToken(opts.splitTarget, 'splitTarget') : '@focused';
  const dir = placement === 'split-right' ? 'right' : 'down';
  const out = [ternExe, 'split', target, dir];
  for (const w of launchAndCommand) out.push(w);
  return out;
}

export const buildPaneLaunchArgv = buildTernPaneCommand;
