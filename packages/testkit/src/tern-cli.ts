import { execFile } from 'node:child_process';
import os from 'node:os';
import path from 'node:path';

export const TERN_CONFIG_DIR_ENV = 'TERN_CONFIG_DIR';
export const TERN_DAEMON_SOCKET_ENV = 'TERN_DAEMON_SOCKET';

export interface CliExecOptions {
  cwd: string;
  env: Record<string, string>;
  timeoutMs: number;
  maxBufferBytes: number;
}

export interface CliExecResult {
  code: number;
  stdout: string;
  stderr: string;
}

export type ExecFileRunner = (file: string, args: string[], options: CliExecOptions) => Promise<CliExecResult>;

export interface TernCliRunnerOptions {
  ternBin: string;
  configDir: string;
  socketPath: string;
  cwd: string;
  runner?: ExecFileRunner;
  timeoutMs?: number;
  envExtra?: Record<string, string | undefined>;
}

export function defaultTernConfigDir(homeDir: string = os.homedir()): string {
  if (process.platform === 'darwin') {
    return path.join(homeDir, 'Library', 'Application Support', 'Tern');
  }
  const xdg = process.env.XDG_CONFIG_HOME;
  return xdg ? path.join(xdg, 'Tern') : path.join(homeDir, '.config', 'tern');
}

export function isSameOrChildPath(candidate: string, parent: string): boolean {
  const rel = path.relative(path.resolve(parent), path.resolve(candidate));
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

export function assertIsolatedPaths(configDir: string, socketPath: string): void {
  if (typeof configDir !== 'string' || typeof socketPath !== 'string' || !configDir || !socketPath) {
    throw new Error('Isolated Tern requires non-empty configDir and socketPath');
  }
  if (!path.isAbsolute(configDir) || !path.isAbsolute(socketPath)) {
    throw new Error(`Isolated Tern paths must be absolute: configDir=${configDir} socket=${socketPath}`);
  }
  const resolvedCfg = path.resolve(configDir);
  const resolvedSock = path.resolve(socketPath);
  const defaultCfg = path.resolve(defaultTernConfigDir());
  if (isSameOrChildPath(resolvedCfg, defaultCfg)) {
    throw new Error(`Refusing to use real user Tern config directory for isolation: ${resolvedCfg}`);
  }
  const home = path.resolve(os.homedir());
  if (resolvedCfg === home || resolvedCfg === path.parse(resolvedCfg).root) {
    throw new Error(`Refusing overly broad Tern config directory: ${resolvedCfg}`);
  }
  if (isSameOrChildPath(resolvedSock, defaultCfg)) {
    throw new Error(`Refusing isolated socket path inside user Tern config directory: ${resolvedSock}`);
  }
  if (path.basename(resolvedSock).length === 0 || resolvedSock === path.parse(resolvedSock).root) {
    throw new Error(`Invalid isolated socket path: ${resolvedSock}`);
  }
}

export function buildIsolatedTernEnv(opts: {
  configDir: string;
  socketPath: string;
  cwd: string;
  xdgConfigHome?: string;
  xdgStateHome?: string;
  baseEnv?: NodeJS.ProcessEnv;
  extra?: Record<string, string | undefined>;
}): Record<string, string> {
  assertIsolatedPaths(opts.configDir, opts.socketPath);
  const env: Record<string, string | undefined> = {
    ...(opts.baseEnv ?? process.env),
    ...opts.extra,
    [TERN_CONFIG_DIR_ENV]: path.resolve(opts.configDir),
    [TERN_DAEMON_SOCKET_ENV]: path.resolve(opts.socketPath),
    PWD: path.resolve(opts.cwd),
  };
  for (const k of ['TERN_PANE', 'TERN_PANE_SOCKET', 'TERN_WINDOW_KEY', 'TMUX', 'TMUX_PANE', 'STY']) {
    delete env[k];
  }
  if (opts.xdgConfigHome) env.XDG_CONFIG_HOME = opts.xdgConfigHome;
  if (opts.xdgStateHome) env.XDG_STATE_HOME = opts.xdgStateHome;
  return env as Record<string, string>;
}

export const defaultExecFileRunner: ExecFileRunner = (file, args, options) => {
  return new Promise((resolve) => {
    execFile(
      file,
      args,
      {
        cwd: options.cwd,
        env: options.env,
        timeout: options.timeoutMs,
        maxBuffer: options.maxBufferBytes,
        encoding: 'utf8',
        shell: false,
        windowsHide: true,
      },
      (error, stdout, stderr) => {
        const err = error as (Error & { code?: number | string; signal?: string }) | null;
        const code = err ? (typeof err.code === 'number' ? err.code : 1) : 0;
        resolve({
          code,
          stdout: typeof stdout === 'string' ? stdout : String(stdout ?? ''),
          stderr: typeof stderr === 'string' ? stderr : String(stderr ?? ''),
        });
      }
    );
  });
};

export class TernIsolationError extends Error {
  readonly reasonCode: string;
  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'TernIsolationError';
    this.reasonCode = reasonCode;
  }
}

export class TernCliRunner {
  readonly ternBin: string;
  readonly configDir: string;
  readonly socketPath: string;
  readonly cwd: string;
  private readonly runner: ExecFileRunner;
  private readonly timeoutMs: number;
  private readonly envExtra: Record<string, string | undefined> | undefined;

  constructor(options: TernCliRunnerOptions) {
    assertIsolatedPaths(options.configDir, options.socketPath);
    if (!options.ternBin || typeof options.ternBin !== 'string') {
      throw new TernIsolationError('TERN_BIN_REQUIRED', 'ternBin must be a non-empty string');
    }
    this.ternBin = options.ternBin;
    this.configDir = path.resolve(options.configDir);
    this.socketPath = path.resolve(options.socketPath);
    this.cwd = path.resolve(options.cwd);
    this.runner = options.runner ?? defaultExecFileRunner;
    this.timeoutMs = options.timeoutMs ?? 15_000;
    this.envExtra = options.envExtra;
  }

  env(): Record<string, string> {
    return buildIsolatedTernEnv({
      configDir: this.configDir,
      socketPath: this.socketPath,
      cwd: this.cwd,
      ...(this.envExtra !== undefined ? { extra: this.envExtra } : {}),
    });
  }

  assertArgsAllowed(args: readonly string[]): void {
    if (!Array.isArray(args)) {
      throw new TernIsolationError('ARGV_ARRAY_REQUIRED', 'Tern CLI args must be an argv array, never a shell string');
    }
    for (const a of args) {
      if (typeof a !== 'string' || a.includes('\0')) {
        throw new TernIsolationError('ARGV_ELEMENT_INVALID', 'Every Tern argv element must be a string without NUL');
      }
    }
    const sub = args[0];
    if (sub === 'serve') {
      throw new TernIsolationError('TERN_SERVE_FORBIDDEN', 'Isolated harness never uses `tern serve` (forces synthetic procs source)');
    }
    if (sub === 'restart') {
      throw new TernIsolationError('TERN_RESTART_FORBIDDEN', 'Isolated harness never runs `tern restart`');
    }
    for (let i = 0; i < args.length; i++) {
      const a = args[i]!;
      if (a === '--socket') {
        if (args[i + 1] !== this.socketPath) {
          throw new TernIsolationError('SOCKET_OVERRIDE_FORBIDDEN', 'Explicit --socket must equal the harness isolated socketPath');
        }
      } else if (a.startsWith('--socket=') && a.slice('--socket='.length) !== this.socketPath) {
        throw new TernIsolationError('SOCKET_OVERRIDE_FORBIDDEN', 'Explicit --socket must equal the harness isolated socketPath');
      }
    }
    if (sub === 'daemon') {
      if (args[1] !== 'stop') {
        throw new TernIsolationError('DAEMON_SUBCOMMAND_FORBIDDEN', 'Inside cli(), only `daemon stop` is allowed; start daemon via startIsolatedTern');
      }
    }
  }

  async cli(args: string[]): Promise<CliExecResult> {
    this.assertArgsAllowed(args);
    const finalArgs = args[0] === 'daemon' ? [...args, '--socket', this.socketPath] : args;
    return this.runner(this.ternBin, finalArgs, {
      cwd: this.cwd,
      env: this.env(),
      timeoutMs: this.timeoutMs,
      maxBufferBytes: 16 * 1024 * 1024,
    });
  }

  async cliOk(args: string[]): Promise<CliExecResult> {
    const res = await this.cli(args);
    if (res.code !== 0) {
      throw new Error(`tern ${args[0] ?? ''} failed with code ${res.code}: ${res.stderr.trim() || res.stdout.trim()}`);
    }
    return res;
  }

  async lsJson(): Promise<unknown> {
    const res = await this.cliOk(['ls', '--json']);
    return JSON.parse(res.stdout);
  }

  async inspectJson(): Promise<unknown> {
    const res = await this.cliOk(['inspect', '--json']);
    return JSON.parse(res.stdout);
  }

  async newSessionWithCommand(opts: {
    name: string;
    cwd: string;
    argv?: string[];
    keepOpen?: boolean;
  }): Promise<{ session: number; tab: number; block: number; sessionId: number; tabId: number; blockId: number }> {
    if (!opts.name || !opts.cwd || !opts.argv || opts.argv.length === 0) {
      throw new Error('newSessionWithCommand requires name, cwd and non-empty argv');
    }
    const args = [
      'new',
      'session',
      opts.name,
      '--cwd',
      opts.cwd,
      ...(opts.keepOpen !== false ? ['--keep-open'] : []),
      '--json',
      '--',
      ...opts.argv,
    ];
    const res = await this.cliOk(args);
    const parsed = JSON.parse(res.stdout) as { session: number; tab: number; block: number };
    if (typeof parsed.block !== 'number' || typeof parsed.session !== 'number') {
      throw new Error(`Unexpected tern new --json output: ${res.stdout}`);
    }
    return {
      session: parsed.session,
      tab: parsed.tab,
      block: parsed.block,
      sessionId: parsed.session,
      tabId: parsed.tab,
      blockId: parsed.block,
    };
  }

  async run(blockId: string | number, argv: string[]): Promise<{ code: number; block?: number }> {
    if (!Array.isArray(argv) || argv.length === 0) throw new Error('run requires non-empty argv array');
    const res = await this.cli(['run', String(blockId), '--', ...argv]);
    if (res.code !== 0) {
      throw new Error(`tern run failed (${res.code}): ${res.stderr.trim() || res.stdout.trim()}`);
    }
    let block: number | undefined;
    try {
      const j = JSON.parse(res.stdout) as { block?: number };
      if (typeof j.block === 'number') block = j.block;
    } catch {
      // non-json stdout tolerated
    }
    return { code: res.code, ...(block !== undefined ? { block } : {}) };
  }

  async sendText(blockId: string | number, text: string): Promise<void> {
    await this.cliOk(['send', String(blockId), 'text', text]);
  }

  async sendKeys(blockId: string | number, keys: string[] | string): Promise<void> {
    const list = Array.isArray(keys) ? keys : [keys];
    if (list.length === 0) throw new Error('sendKeys requires at least one combo');
    await this.cliOk(['send', String(blockId), 'keys', ...list]);
  }

  async waitBlock(
    blockId: string | number,
    until: string,
    timeoutSec: number
  ): Promise<{ blockId: number; ok: boolean; timedOut: boolean; exitCode: number; status: number | null }> {
    const res = await this.cli(['wait', String(blockId), '--until', until, '--timeout', String(timeoutSec), '--json']);
    let status: number | null = null;
    try {
      const j = JSON.parse(res.stdout) as { status?: number | null };
      if (typeof j.status === 'number') status = j.status;
    } catch {
      // non-json output
    }
    return {
      blockId: Number(blockId),
      ok: res.code === 0,
      timedOut: res.code === 124,
      exitCode: res.code,
      status,
    };
  }

  async captureBlock(blockId: string | number): Promise<{ block: number; text: string }> {
    const res = await this.cliOk(['capture', String(blockId), '--json', '--surfaces']);
    const parsed = JSON.parse(res.stdout) as { block: number; text: string };
    return { block: parsed.block ?? Number(blockId), text: String(parsed.text ?? '') };
  }

  async captureSurfaces(blockId: string | number): Promise<string> {
    const r = await this.captureBlock(blockId);
    return r.text;
  }
}
