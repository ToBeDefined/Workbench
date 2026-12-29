import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { format } from 'node:util';
import type { FlagSpec, ParsedArgs, WbCommand } from '../cli-kit.js';

const EXIT_OK = 0;
const EXIT_ERROR = 1;

const flags: Record<string, FlagSpec> = {
  driver: {
    type: 'string',
    description: 'Harness driver profile (omp-rpc, claude-acp, etc.)',
    placeholder: '<driver>',
    default: 'omp-rpc',
  },
  'core-socket': {
    type: 'string',
    description: 'Explicit Core UDS socket path (defaults to ctx.socketPath / WORKBENCH_HOME socket)',
    placeholder: '<socketPath>',
  },
};

export interface FacadeCliRuntimeHandle {
  done: Promise<unknown>;
  close(): Promise<void>;
}

export type FacadeCliRuntime =
  | {
      runFacadeOnStdio(opts: {
        input: NodeJS.ReadableStream;
        output: NodeJS.WritableStream;
        socketPath: string;
        driver: string;
        env: NodeJS.ProcessEnv;
      }): Promise<FacadeCliRuntimeHandle> | FacadeCliRuntimeHandle;
    }
  | {
      startAcpFacadeStdioServer: (opts: Record<string, unknown>) => {
        start(): unknown;
        closed: Promise<void>;
        close(reason?: string): Promise<void>;
      };
      CoreUdsClient?: new (opts: Record<string, unknown>) => { connect(): Promise<void>; close(): Promise<void> };
    };

function stderrWrite(text: string): void {
  process.stderr.write(text.endsWith('\n') ? text : `${text}\n`);
}

export function redirectConsoleToStderr(): () => void {
  const origLog = console.log;
  const origInfo = console.info;
  const origDebug = console.debug;
  const origWarn = console.warn;
  const origError = console.error;

  const toErr = (...args: unknown[]) => {
    stderrWrite(format(...args));
  };

  console.log = toErr;
  console.info = toErr;
  console.debug = toErr;
  console.warn = toErr;
  console.error = toErr;

  return () => {
    console.log = origLog;
    console.info = origInfo;
    console.debug = origDebug;
    console.warn = origWarn;
    console.error = origError;
  };
}

async function resolveRuntime(ctx: Record<string, unknown>, env: NodeJS.ProcessEnv): Promise<FacadeCliRuntime> {
  const injected = ctx.acpFacadeRuntime;
  if (injected && typeof injected === 'object') {
    return injected as FacadeCliRuntime;
  }
  const moduleSpec = env.WB_ACP_FACADE_RUNTIME_MODULE;
  if (typeof moduleSpec === 'string' && moduleSpec.length > 0) {
    const url = moduleSpec.startsWith('file:') ? moduleSpec : pathToFileURL(path.resolve(moduleSpec)).href;
    const mod = (await import(url)) as Record<string, unknown>;
    return (mod.default && typeof mod.default === 'object' ? mod.default : mod) as FacadeCliRuntime;
  }
  const builtin = (await import('@wb/acp-facade/uds-runtime')) as Record<string, unknown>;
  return (builtin.default && typeof builtin.default === 'object' ? builtin.default : builtin) as FacadeCliRuntime;
}

function normalizeHandle(
  runtime: FacadeCliRuntime,
  opts: { input: NodeJS.ReadableStream; output: NodeJS.WritableStream; socketPath: string; driver: string; env: NodeJS.ProcessEnv }
): Promise<FacadeCliRuntimeHandle> {
  if ('runFacadeOnStdio' in runtime) {
    return Promise.resolve(runtime.runFacadeOnStdio(opts));
  }

  const startServer = runtime.startAcpFacadeStdioServer;
  return (async () => {
    let coreClient: { close(): Promise<void> } | null = null;
    if (runtime.CoreUdsClient) {
      const cc = new runtime.CoreUdsClient({ socketPath: opts.socketPath });
      await cc.connect();
      coreClient = cc;
    }
    const srv = startServer({ input: opts.input, output: opts.output });
    srv.start();
    return {
      done: srv.closed,
      close: async () => {
        await srv.close('cli_exit');
        await coreClient?.close();
      },
    };
  })();
}

export const command: WbCommand = {
  name: 'acp-facade',
  summary: 'Run Workbench ACP v1 stdio Facade for Tern custom agents (stdout is pure ACP JSON-RPC)',
  flags,
  examples: [
    'wb acp-facade --driver omp-rpc',
    'wb acp-facade --driver omp-rpc --core-socket /path/to/workbenchd.sock',
  ],
  async run(args: ParsedArgs, ctx): Promise<number> {
    const restoreConsole = redirectConsoleToStderr();
    const rawCtx = ctx as unknown as Record<string, unknown>;
    const env = (ctx.env ?? process.env) as NodeJS.ProcessEnv;
    let handle: FacadeCliRuntimeHandle | null = null;
    let onAbort: (() => void) | null = null;

    try {
      const flagDriver = typeof args.flags.driver === 'string' && args.flags.driver.length > 0 ? args.flags.driver : 'omp-rpc';
      const flagSocket = typeof args.flags['core-socket'] === 'string' ? args.flags['core-socket'] : undefined;
      const socketPath = flagSocket ?? ctx.socketPath ?? (env.WORKBENCH_SOCKET as string | undefined) ?? '';

      if (!ctx.noSpawn && typeof ctx.ensureDaemon === 'function' && !flagSocket) {
        try {
          await ctx.ensureDaemon();
        } catch (e) {
          ctx.writeLog(`acp-facade: ensureDaemon warning: ${e instanceof Error ? e.message : String(e)}`);
        }
      }

      const runtime = await resolveRuntime(rawCtx, env);
      handle = await normalizeHandle(runtime, {
        input: process.stdin,
        output: process.stdout,
        socketPath,
        driver: flagDriver,
        env,
      });

      if (ctx.signal) {
        onAbort = () => {
          void handle?.close();
        };
        if (ctx.signal.aborted) onAbort();
        else ctx.signal.addEventListener('abort', onAbort, { once: true });
      }

      await handle.done;
      return EXIT_OK;
    } catch (err) {
      stderrWrite(`acp-facade error: ${err instanceof Error ? err.message : String(err)}`);
      try {
        await handle?.close();
      } catch {
        // best effort close on error
      }
      return EXIT_ERROR;
    } finally {
      if (ctx.signal && onAbort) {
        ctx.signal.removeEventListener('abort', onAbort);
      }
      try {
        await handle?.close();
      } catch {
        // best effort close
      }
      restoreConsole();
    }
  },
};
