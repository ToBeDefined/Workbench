export const EXIT_CODES = Object.freeze({
  OK: 0,
  USAGE: 2,
  BUSINESS: 3,
  UNREACHABLE: 4,
  INTERRUPTED: 130,
});

export class CliError extends Error {
  readonly exitCode: number;
  readonly domainCode?: string;
  readonly reasonCode?: string;

  constructor(message: string, exitCode: number, opts: { domainCode?: string; reasonCode?: string } = {}) {
    super(message);
    this.name = 'CliError';
    this.exitCode = exitCode;
    if (opts.domainCode !== undefined) this.domainCode = opts.domainCode;
    if (opts.reasonCode !== undefined) this.reasonCode = opts.reasonCode;
  }
}

export class CliUsageError extends CliError {
  constructor(message: string) {
    super(message, EXIT_CODES.USAGE);
    this.name = 'CliUsageError';
  }
}

export class DaemonUnreachableError extends CliError {
  constructor(message: string) {
    super(message, EXIT_CODES.UNREACHABLE);
    this.name = 'DaemonUnreachableError';
  }
}

export type FlagType = 'string' | 'boolean';

export interface FlagSpec {
  type: FlagType;
  description: string;
  alias?: string;
  default?: string | boolean;
  required?: boolean;
  placeholder?: string;
}

export interface ParsedArgs {
  flags: Record<string, string | boolean>;
  positionals: string[];
  raw: string[];
}

export interface WbRpcClientLike {
  request<T = unknown>(method: string, params?: unknown, opts?: { timeoutMs?: number }): Promise<T>;
  subscribe<T = unknown>(
    method: string,
    params: unknown,
    onEvent: (ev: T) => void,
    opts?: { timeoutMs?: number },
  ): Promise<{ subscriptionId: string; unsubscribe(): Promise<void> }>;
}

export interface CommandRunContext {
  json: boolean;
  noSpawn: boolean;
  socketPath: string;
  workbenchHome: string;
  ompBinaryPath?: string;
  env: NodeJS.ProcessEnv;
  cwd: string;
  signal: AbortSignal;
  client: WbRpcClientLike;
  ensureDaemon(): Promise<Record<string, unknown>>;
  closeClients(): Promise<void>;
  writeJson(value: unknown): void;
  writeHuman(text: string): void;
  writeLog(text: string): void;
}

export interface WbCommand {
  name: string;
  summary: string;
  flags?: Record<string, FlagSpec>;
  examples?: string[];
  run(args: ParsedArgs, ctx: CommandRunContext): Promise<number>;
}

export const GLOBAL_FLAGS: Record<string, FlagSpec> = {
  json: { type: 'boolean', description: 'Output newline-delimited JSON on stdout (human logs go to stderr)', alias: 'j' },
  help: { type: 'boolean', description: 'Show command help', alias: 'h' },
  socket: { type: 'string', description: 'UDS socket path of workbenchd', placeholder: '<path>' },
  home: { type: 'string', description: 'Workbench home directory (WORKBENCH_HOME)', placeholder: '<dir>' },
  omp: { type: 'string', description: 'omp binary path override', placeholder: '<path>' },
  'no-spawn': { type: 'boolean', description: 'Do not auto-start workbenchd when socket is unreachable' },
  'timeout-ms': { type: 'string', description: 'Timeout in milliseconds for wait/watch operations', placeholder: '<ms>' },
};

function parseBooleanValue(raw: string, flagName: string): boolean {
  if (['true', '1', 'yes'].includes(raw.toLowerCase())) return true;
  if (['false', '0', 'no'].includes(raw.toLowerCase())) return false;
  throw new CliUsageError(`invalid boolean value for --${flagName}: ${raw}`);
}

export function parseFlags(argv: string[], specs: Record<string, FlagSpec> = {}): ParsedArgs {
  const allSpecs: Record<string, FlagSpec> = { ...GLOBAL_FLAGS, ...specs };
  const aliasMap = new Map<string, string>();
  for (const [name, spec] of Object.entries(allSpecs)) {
    if (spec.alias) aliasMap.set(spec.alias.replace(/^-+/, ''), name);
  }

  const flags: Record<string, string | boolean> = {};
  for (const [name, spec] of Object.entries(allSpecs)) {
    if (spec.default !== undefined) flags[name] = spec.default;
  }
  const positionals: string[] = [];

  const applyToken = (token: string, isLong: boolean, indexRef: { i: number }): boolean => {
    if (!isLong && token.length === 2 && !token.includes('=')) {
      const shortKey = token.slice(1);
      const mapped = aliasMap.get(shortKey) ?? (allSpecs[shortKey] ? shortKey : undefined);
      if (!mapped) return false;
      const spec = allSpecs[mapped]!;
      if (spec.type === 'boolean') {
        flags[mapped] = true;
        return true;
      }
      const next = argv[indexRef.i + 1];
      if (next === undefined) throw new CliUsageError(`missing value for ${token}`);
      flags[mapped] = next;
      indexRef.i += 1;
      return true;
    }

    const body = isLong ? token.slice(2) : token.slice(1);
    const eq = body.indexOf('=');
    const rawKey = eq >= 0 ? body.slice(0, eq) : body;
    const inlineVal = eq >= 0 ? body.slice(eq + 1) : undefined;

    let name = allSpecs[rawKey] ? rawKey : aliasMap.get(rawKey);
    if (!name && isLong && rawKey.startsWith('no-')) {
      const positive = rawKey.slice(3);
      if (allSpecs[positive]?.type === 'boolean') name = positive;
    }
    if (!name) return false;

    const spec = allSpecs[name]!;
    if (spec.type === 'boolean') {
      if (rawKey.startsWith('no-') && !allSpecs[rawKey]) {
        flags[name] = false;
      } else {
        flags[name] = inlineVal !== undefined ? parseBooleanValue(inlineVal, name) : true;
      }
      return true;
    }

    if (inlineVal !== undefined) {
      flags[name] = inlineVal;
      return true;
    }
    const next = argv[indexRef.i + 1];
    if (next === undefined) throw new CliUsageError(`missing value for --${name}`);
    flags[name] = next;
    indexRef.i += 1;
    return true;
  };

  const idxRef = { i: 0 };
  for (; idxRef.i < argv.length; idxRef.i++) {
    const a = argv[idxRef.i]!;
    if (a === '--') {
      for (let j = idxRef.i + 1; j < argv.length; j++) positionals.push(argv[j]!);
      break;
    }
    if (a.startsWith('--')) {
      if (!applyToken(a, true, idxRef)) throw new CliUsageError(`unknown flag '${a}'`);
      continue;
    }
    if (a.startsWith('-') && a.length > 1) {
      if (!applyToken(a, false, idxRef)) throw new CliUsageError(`unknown short flag '${a}'`);
      continue;
    }
    positionals.push(a);
  }

  for (const [name, spec] of Object.entries(specs)) {
    if (spec.required && (flags[name] === undefined || flags[name] === '')) {
      throw new CliUsageError(`missing required flag --${name}`);
    }
  }

  return { flags, positionals, raw: [...argv] };
}

export function asStringFlag(v: string | boolean | undefined): string | undefined {
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

export function asBooleanFlag(v: string | boolean | undefined, fallback = false): boolean {
  return typeof v === 'boolean' ? v : fallback;
}

export function asPositiveIntFlag(v: string | boolean | undefined, fallback: number, flagLabel: string): number {
  if (v === undefined) return fallback;
  const s = String(v);
  if (!/^\d+$/.test(s)) throw new CliUsageError(`${flagLabel} must be a positive integer, got ${JSON.stringify(s)}`);
  const n = Number(s);
  if (!Number.isSafeInteger(n) || n <= 0) throw new CliUsageError(`${flagLabel} must be > 0, got ${s}`);
  return n;
}

export function renderCommandHelp(cmd: WbCommand, globalFlags: Record<string, FlagSpec> = GLOBAL_FLAGS): string {
  const lines: string[] = [`wb ${cmd.name} - ${cmd.summary}`, ''];
  const merged: Record<string, FlagSpec> = { ...cmd.flags, ...globalFlags };
  lines.push('Flags:');
  for (const [name, f] of Object.entries(merged)) {
    const ph = f.type === 'string' ? ` ${f.placeholder ?? `<${name}>`}` : '';
    const alias = f.alias ? `-${f.alias.replace(/^-+/, '')}, ` : '    ';
    lines.push(`  ${alias}--${name}${ph}  ${f.description}`);
  }
  if (cmd.examples && cmd.examples.length > 0) {
    lines.push('', 'Examples:');
    for (const ex of cmd.examples) lines.push(`  ${ex}`);
  }
  return lines.join('\n');
}

export function renderGlobalHelp(commands: Map<string, WbCommand>): string {
  const lines = [
    'wb - Workbench AI development workbench CLI',
    '',
    'Usage: wb <command> [subcommand] [flags]',
    '',
    'Commands:',
  ];
  for (const name of [...commands.keys()].sort()) {
    lines.push(`  ${name.padEnd(12)} ${commands.get(name)!.summary}`);
  }
  lines.push('', 'Global flags: --json (-j), --socket <path>, --home <dir>, --no-spawn, --timeout-ms <ms>, --help (-h)');
  return lines.join('\n');
}
