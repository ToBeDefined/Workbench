import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { RpcRemoteError } from '@wb/protocol/uds-client';
import {
  asBooleanFlag,
  CliError,
  EXIT_CODES,
  parseFlags,
  renderCommandHelp,
  renderGlobalHelp,
  type CommandRunContext,
  type ParsedArgs,
  type WbCommand,
  type WbRpcClientLike,
} from './cli-kit.js';
import { WbClient, resolveSocketPath, resolveWorkbenchHome } from './client.js';
import { connectOrLaunch } from './daemon-launch.js';

export interface DiscoverCommandsOptions {
  commandsDir?: string;
  importer?: (absPath: string) => Promise<Record<string, unknown>>;
}

export class DuplicateCommandError extends Error {
  constructor(public readonly commandName: string, public readonly filePath: string) {
    super(`Duplicate command name '${commandName}' found while loading ${filePath}`);
    this.name = 'DuplicateCommandError';
  }
}

export async function discoverCommands(opts: DiscoverCommandsOptions = {}): Promise<Map<string, WbCommand>> {
  const dir = path.resolve(opts.commandsDir ?? path.join(import.meta.dirname, 'commands'));
  const table = new Map<string, WbCommand>();
  if (!fs.existsSync(dir)) return table;

  const names = fs.readdirSync(dir).filter((name) => {
    if (name.endsWith('.d.ts')) return false;
    if (!/\.(?:ts|js)$/.test(name)) return false;
    if (name.includes('.test.') || name.includes('.spec.')) return false;
    try { return fs.statSync(path.join(dir, name)).isFile(); } catch { return false; }
  });
  names.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));

  for (const name of names) {
    const filePath = path.join(dir, name);
    const mod = opts.importer
      ? await opts.importer(filePath)
      : (await import(pathToFileURL(filePath).href)) as Record<string, unknown>;
    const candidate = (mod.command ?? (mod.default && typeof mod.default === 'object' ? (mod.default as Record<string, unknown>).command : undefined)) as
      | WbCommand
      | undefined;
    if (!candidate || typeof candidate.name !== 'string' || !candidate.name || typeof candidate.run !== 'function') {
      throw new Error(`Command module '${filePath}' must export 'command' with { name, summary, run(args, ctx) }`);
    }
    if (table.has(candidate.name)) {
      throw new DuplicateCommandError(candidate.name, filePath);
    }
    table.set(candidate.name, candidate);
  }

  return table;
}

export const loadCommands = discoverCommands;

export interface RunCliIo {
  env?: NodeJS.ProcessEnv;
  cwd?: string;
  stdout?: (chunk: string) => void;
  stderr?: (chunk: string) => void;
  commandsDir?: string;
  signal?: AbortSignal;
}

interface MappedError {
  exitCode: number;
  domainCode?: string;
  reasonCode?: string;
  message: string;
}

function mapError(err: unknown): MappedError {
  if (err instanceof CliError) {
    return {
      exitCode: err.exitCode,
      message: err.message,
      ...(err.domainCode !== undefined ? { domainCode: err.domainCode } : {}),
      ...(err.reasonCode !== undefined ? { reasonCode: err.reasonCode } : {}),
    };
  }
  if (err instanceof RpcRemoteError) {
    const exitCode = err.rpcCode === -32602 ? EXIT_CODES.USAGE : EXIT_CODES.BUSINESS;
    return {
      exitCode,
      message: err.message,
      domainCode: err.domainCode,
      ...(err.reasonCode !== undefined ? { reasonCode: err.reasonCode } : {}),
    };
  }
  if (err && typeof err === 'object') {
    const code = (err as { code?: unknown }).code;
    const msg = (err as { message?: unknown }).message;
    if (code === 'INFRA_ERROR' || code === 'ECONNREFUSED' || code === 'ENOENT' || code === 'EPIPE' || code === 'TIMEOUT') {
      return {
        exitCode: EXIT_CODES.UNREACHABLE,
        message: String(msg ?? code),
        ...(typeof code === 'string' ? { domainCode: code } : {}),
      };
    }
  }
  return {
    exitCode: 1,
    message: err instanceof Error ? err.message : String(err),
    domainCode: 'INTERNAL_ERROR',
  };
}

export async function runCli(argv: string[] = process.argv.slice(2), io: RunCliIo = {}): Promise<number> {
  const env = io.env ?? process.env;
  const cwd = io.cwd ?? process.cwd();
  const writeOut = io.stdout ?? ((chunk: string) => { process.stdout.write(chunk); });
  const writeErr = io.stderr ?? ((chunk: string) => { process.stderr.write(chunk); });

  const wantsJsonEarly = argv.includes('--json') || argv.includes('-j');
  const emitError = (mapped: MappedError) => {
    writeErr(`wb error: ${mapped.message}\n`);
    if (wantsJsonEarly) {
      writeOut(
        JSON.stringify({
          ok: false,
          error: {
            message: mapped.message,
            exitCode: mapped.exitCode,
            ...(mapped.domainCode !== undefined ? { domainCode: mapped.domainCode } : {}),
            ...(mapped.reasonCode !== undefined ? { reasonCode: mapped.reasonCode } : {}),
          },
        }) + '\n',
      );
    }
  };

  let commands: Map<string, WbCommand>;
  try {
    const dOpts: DiscoverCommandsOptions = {};
    if (io.commandsDir) dOpts.commandsDir = io.commandsDir;
    commands = await discoverCommands(dOpts);
  } catch (err) {
    const mapped = mapError(err);
    emitError({ ...mapped, exitCode: 1 });
    return 1;
  }

  const first = argv[0];
  if (!first || first === '--help' || first === '-h' || first === 'help') {
    const topic = first === 'help' ? argv[1] : undefined;
    let text: string;
    if (topic) {
      const target = commands.get(topic);
      if (!target) {
        emitError({ exitCode: EXIT_CODES.USAGE, message: `unknown command '${topic}'` });
        return EXIT_CODES.USAGE;
      }
      text = renderCommandHelp(target);
    } else {
      text = renderGlobalHelp(commands);
    }
    if (wantsJsonEarly) writeOut(JSON.stringify({ ok: true, help: text, commands: [...commands.keys()].sort() }) + '\n');
    else writeOut(text.endsWith('\n') ? text : `${text}\n`);
    return EXIT_CODES.OK;
  }

  const command = commands.get(first);
  if (!command) {
    emitError({ exitCode: EXIT_CODES.USAGE, message: `unknown command '${first}' (run 'wb --help')` });
    return EXIT_CODES.USAGE;
  }

  let parsed: ParsedArgs;
  try {
    parsed = parseFlags(argv.slice(1), command.flags ?? {});
  } catch (err) {
    emitError(mapError(err));
    return mapError(err).exitCode;
  }

  const isJson = asBooleanFlag(parsed.flags.json, false);
  const writeJson = (value: unknown) => {
    writeOut(JSON.stringify(value) + '\n');
  };

  if (asBooleanFlag(parsed.flags.help, false)) {
    const text = renderCommandHelp(command);
    if (isJson) writeJson({ ok: true, command: command.name, help: text });
    else writeOut(text.endsWith('\n') ? text : `${text}\n`);
    return EXIT_CODES.OK;
  }

  const pathOpts: { socketPath?: string; workbenchHome?: string; env: NodeJS.ProcessEnv } = { env };
  const homeFlag = typeof parsed.flags.home === 'string' ? parsed.flags.home : undefined;
  const socketFlag = typeof parsed.flags.socket === 'string' ? parsed.flags.socket : undefined;
  if (homeFlag) pathOpts.workbenchHome = homeFlag;
  if (socketFlag) pathOpts.socketPath = socketFlag;
  const workbenchHome = resolveWorkbenchHome(pathOpts);
  const socketPath = resolveSocketPath(pathOpts);
  const ompBinaryPath = (typeof parsed.flags.omp === 'string' ? parsed.flags.omp : undefined) ?? env.WB_OMP_BINARY;
  const noSpawn = asBooleanFlag(parsed.flags['no-spawn'], false);

  const controller = new AbortController();
  if (io.signal) {
    if (io.signal.aborted) controller.abort();
    else io.signal.addEventListener('abort', () => controller.abort(), { once: true });
  }
  const onSigInt = () => controller.abort();
  const onSigTerm = () => controller.abort();
  process.on('SIGINT', onSigInt);
  process.on('SIGTERM', onSigTerm);

  let activeClient: WbClient | null = null;
  let connectPromise: Promise<WbClient> | null = null;

  const getClient = async (): Promise<WbClient> => {
    if (activeClient && activeClient.isConnected) return activeClient;
    if (!connectPromise) {
      connectPromise = (async () => {
        if (activeClient) {
          await activeClient.close();
          activeClient = null;
        }
        if (command.name === 'doctor' && !asBooleanFlag(parsed.flags.spawn, false)) {
          return WbClient.connect({ socketPath, connectTimeoutMs: 800, requestTimeoutMs: 2_000 });
        }
        const res = await connectOrLaunch({
          socketPath,
          workbenchHome,
          noSpawn,
          env,
          healthTimeoutMs: 10_000,
          ...(ompBinaryPath !== undefined ? { ompBinaryPath } : {}),
        });
        activeClient = res.client;
        return res.client;
      })();
    }
    try {
      const c = await connectPromise;
      activeClient = c;
      return c;
    } finally {
      connectPromise = null;
    }
  };

  const clientFacade: WbRpcClientLike = {
    request: async <T = unknown>(method: string, params?: unknown, opts?: { timeoutMs?: number }) => {
      const c = await getClient();
      return c.request<T>(method, params, opts);
    },
    subscribe: async <T = unknown>(
      method: string,
      params: unknown,
      onEvent: (ev: T) => void,
      opts?: { timeoutMs?: number },
    ) => {
      const c = await getClient();
      return c.subscribe<T>(method, params, onEvent, opts);
    },
  };

  const closeClients = async () => {
    if (activeClient) {
      const c = activeClient;
      activeClient = null;
      await c.close();
    }
  };

  const ctx: CommandRunContext = {
    json: isJson,
    noSpawn,
    socketPath,
    workbenchHome,
    ...(ompBinaryPath !== undefined ? { ompBinaryPath } : {}),
    env,
    cwd,
    signal: controller.signal,
    client: clientFacade,
    ensureDaemon: async () => {
      const c = await getClient();
      return c.request<Record<string, unknown>>('system.health');
    },
    closeClients,
    writeJson,
    writeHuman: (text: string) => {
      if (isJson) writeErr(`${text}\n`);
      else writeOut(`${text}\n`);
    },
    writeLog: (text: string) => {
      writeErr(`${text}\n`);
    },
  };

  try {
    const code = await command.run(parsed, ctx);
    await closeClients();
    return code;
  } catch (err) {
    await closeClients();
    const mapped = mapError(err);
    if (controller.signal.aborted) {
      if (isJson) writeJson({ ok: false, interrupted: true });
      return EXIT_CODES.INTERRUPTED;
    }
    emitError(mapped);
    return mapped.exitCode;
  } finally {
    process.off('SIGINT', onSigInt);
    process.off('SIGTERM', onSigTerm);
  }
}

export async function main(): Promise<void> {
  const code = await runCli(process.argv.slice(2));
  process.exit(code);
}

function isExecutedDirectly(): boolean {
  try {
    const entry = process.argv[1];
    if (!entry) return false;
    return fs.realpathSync(entry) === fs.realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (isExecutedDirectly()) {
  main().catch((err) => {
    process.stderr.write(`wb fatal error: ${err instanceof Error ? err.message : String(err)}\n`);
    process.exit(1);
  });
}
