import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { startDaemon, type DaemonRuntime, type StartDaemonOptions } from './composition.js';

export function parseDaemonArgv(argv: string[]): {
  workbenchHome?: string;
  socketPath?: string;
  ompBinaryPath?: string;
  ompMaxCostUsd?: number;
} {
  const out: { workbenchHome?: string; socketPath?: string; ompBinaryPath?: string; ompMaxCostUsd?: number } = {};
  const takeValue = (i: number, flag: string): { value: string; consumed: number } => {
    const arg = argv[i]!;
    const eq = `${flag}=`;
    if (arg.startsWith(eq)) return { value: arg.slice(eq.length), consumed: 0 };
    const next = argv[i + 1];
    if (next === undefined) throw new Error(`missing value for ${flag}`);
    return { value: next, consumed: 1 };
  };

  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]!;
    if (a === '--home' || a === '--workbench-home' || a.startsWith('--home=') || a.startsWith('--workbench-home=')) {
      const { value, consumed } = takeValue(i, a.split('=')[0]!);
      out.workbenchHome = path.resolve(value);
      i += consumed;
    } else if (a === '--socket' || a.startsWith('--socket=')) {
      const { value, consumed } = takeValue(i, '--socket');
      out.socketPath = path.resolve(value);
      i += consumed;
    } else if (a === '--omp' || a.startsWith('--omp=')) {
      const { value, consumed } = takeValue(i, '--omp');
      out.ompBinaryPath = value;
      i += consumed;
    } else if (a === '--max-cost' || a.startsWith('--max-cost=')) {
      const { value, consumed } = takeValue(i, '--max-cost');
      const n = Number(value);
      if (!Number.isFinite(n) || n <= 0) throw new Error('--max-cost must be a positive number');
      out.ompMaxCostUsd = n;
      i += consumed;
    }
  }
  return out;
}

export async function runMain(
  env: NodeJS.ProcessEnv = process.env,
  argv: string[] = process.argv.slice(2),
): Promise<DaemonRuntime> {
  const parsed = parseDaemonArgv(argv);
  const opts: StartDaemonOptions = {
    ...(env.WORKBENCH_HOME !== undefined || parsed.workbenchHome !== undefined
      ? { workbenchHome: parsed.workbenchHome ?? path.resolve(env.WORKBENCH_HOME!) }
      : {}),
    ...(parsed.socketPath !== undefined ? { socketPath: parsed.socketPath } : {}),
    ...(parsed.ompBinaryPath !== undefined ? { ompBinaryPath: parsed.ompBinaryPath } : {}),
    ...(parsed.ompMaxCostUsd !== undefined ? { ompMaxCostUsd: parsed.ompMaxCostUsd } : {}),
  };
  const runtime = await startDaemon(opts);

  let shuttingDown = false;
  let safetyTimer: ReturnType<typeof setTimeout> | null = null;

  const doShutdown = (code = 0) => {
    if (shuttingDown) {
      process.exit(code);
      return;
    }
    shuttingDown = true;
    safetyTimer = setTimeout(() => {
      process.exit(code);
    }, 8_000);
    void runtime
      .stop({ graceMs: 5_000 })
      .catch((err) => {
        process.stderr.write(`[workbenchd] shutdown error: ${(err as Error).message}\n`);
      })
      .finally(() => {
        if (safetyTimer) clearTimeout(safetyTimer);
        process.exit(code);
      });
  };

  process.on('SIGTERM', () => doShutdown(0));
  process.on('SIGINT', () => doShutdown(0));

  process.stderr.write(`[workbenchd] listening on ${runtime.socketPath} (pid ${process.pid}, epoch ${runtime.epoch})\n`);
  return runtime;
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
  runMain().catch((err) => {
    process.stderr.write(`[workbenchd] fatal startup error: ${err instanceof Error ? err.stack ?? err.message : String(err)}\n`);
    process.exit(1);
  });
}
