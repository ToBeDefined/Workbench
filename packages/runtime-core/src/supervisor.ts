import { spawn, type ChildProcess } from 'node:child_process';
import { resolveSpawnCommand } from './instance-config.js';

export interface ExitInfo {
  code: number | null;
  signal: NodeJS.Signals | null;
  durationMs: number;
  error?: string;
  terminatedBySupervisor?: boolean;
}

export interface ManagedChildHandle {
  child: ChildProcess;
  pid: number;
  pgid: number;
  exited: Promise<ExitInfo>;
  terminate(graceMs?: number): Promise<ExitInfo>;
}

export interface SpawnRequest {
  program: string;
  args?: string[];
  cwd?: string;
  env: Record<string, string>;
  scopeId: string;
  timeoutMs?: number;
}

export type SpawnImpl = typeof spawn;

export interface ProcessSupervisorOptions {
  spawnImpl?: SpawnImpl;
  platform?: NodeJS.Platform;
  onProcessSpawned?: (info: { pid: number; pgid: number; scopeId: string; program: string }) => void;
  onProcessExited?: (info: { pid: number; scopeId: string; exit: ExitInfo }) => void;
}

const DEFAULT_SAFE_ENV_KEYS = [
  'PATH', 'HOME', 'USER', 'LOGNAME', 'SHELL', 'LANG', 'LC_ALL', 'TMPDIR', 'TEMP', 'TMP',
  'TERM', 'SystemRoot', 'ComSpec', 'PATHEXT', 'WINDIR',
];

const SECRET_ENV_PATTERN =
  /(?:_API_KEY|_API_SECRET|_API_TOKEN|_AUTH_TOKEN|_TOKEN|_SECRET|_PASSWORD|PASSWORD|PASSWD|CREDENTIALS?)$/i;
const EXTRA_STRIP_ENV = new Set([
  'SSH_AUTH_SOCK', 'SSH_AGENT_PID', 'AWS_ACCESS_KEY_ID', 'AWS_SECRET_ACCESS_KEY', 'AWS_SESSION_TOKEN',
  'NODE_OPTIONS', 'LD_PRELOAD', 'LD_LIBRARY_PATH', 'DYLD_INSERT_LIBRARIES', 'DYLD_LIBRARY_PATH',
  'ANTHROPIC_API_KEY', 'OPENAI_API_KEY', 'GEMINI_API_KEY', 'GOOGLE_API_KEY', 'MOONSHOT_API_KEY', 'OPENROUTER_API_KEY',
]);

export function buildChildEnv(input: {
  baseEnv?: Record<string, string | undefined>;
  allowKeys?: string[];
  explicitEnv?: Record<string, string>;
  stripAmbientSecrets?: boolean;
}): Record<string, string> {
  const baseEnv = input.baseEnv ?? process.env;
  const allowKeys = input.allowKeys ?? DEFAULT_SAFE_ENV_KEYS;
  const stripSecrets = input.stripAmbientSecrets ?? true;
  const out: Record<string, string> = {};

  for (const key of allowKeys) {
    const v = baseEnv[key];
    if (typeof v !== 'string') continue;
    if (stripSecrets && (SECRET_ENV_PATTERN.test(key) || EXTRA_STRIP_ENV.has(key))) continue;
    out[key] = v;
  }

  for (const [k, v] of Object.entries(input.explicitEnv ?? {})) {
    if (typeof v === 'string') out[k] = v;
  }
  return out;
}

export function isSecretEnvKey(key: string): boolean {
  return SECRET_ENV_PATTERN.test(key) || EXTRA_STRIP_ENV.has(key);
}

export class ProcessSupervisor {
  private readonly spawnImpl: SpawnImpl;
  private readonly platform: NodeJS.Platform;
  private readonly opts: ProcessSupervisorOptions;
  private readonly live = new Set<ManagedChildHandle>();

  constructor(opts: ProcessSupervisorOptions = {}) {
    this.spawnImpl = opts.spawnImpl ?? spawn;
    this.platform = opts.platform ?? process.platform;
    this.opts = opts;
  }

  get activeCount(): number {
    return this.live.size;
  }

  getActiveHandles(): readonly ManagedChildHandle[] {
    return [...this.live];
  }

  spawn(req: SpawnRequest): ManagedChildHandle {
    const resolved = resolveSpawnCommand({ program: req.program, args: req.args ?? [] }, this.platform);
    const detached = this.platform !== 'win32';
    const child = this.spawnImpl(resolved.program, resolved.args, {
      cwd: req.cwd,
      env: req.env,
      shell: false,
      detached,
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
    });

    // Drain stdio pipes so child never blocks on full OS pipe buffers (multicast: callers can still listen).
    child.stdout?.on('data', () => {});
    child.stderr?.on('data', () => {});

    const pid = child.pid ?? -1;
    const pgid = pid;
    const startedAt = Date.now();
    let terminatedBySupervisor = false;
    let settled = false;

    const exited: Promise<ExitInfo> = new Promise<ExitInfo>((resolve) => {
      const finish = (info: ExitInfo) => {
        if (settled) return;
        settled = true;
        resolve(info);
        this.live.delete(handle);
        this.opts.onProcessExited?.({ pid, scopeId: req.scopeId, exit: info });
      };

      // Listen on 'exit' (NOT 'close') so open stdio held by grandchildren cannot hang exit settlement.
      child.once('exit', (code, signal) => {
        finish({ code, signal, durationMs: Date.now() - startedAt, ...(terminatedBySupervisor ? { terminatedBySupervisor: true } : {}) });
      });
      child.once('error', (err) => {
        finish({ code: null, signal: null, durationMs: Date.now() - startedAt, error: err.message, ...(terminatedBySupervisor ? { terminatedBySupervisor: true } : {}) });
      });
    });

    const handle: ManagedChildHandle = {
      child,
      pid,
      pgid,
      exited,
      terminate: async (graceMs = 2000): Promise<ExitInfo> => {
        terminatedBySupervisor = true;
        if (settled) return exited;

        const signalGroup = (sig: NodeJS.Signals) => {
          try {
            if (this.platform !== 'win32' && pgid > 0) {
              process.kill(-pgid, sig);
            } else {
              child.kill(sig);
            }
          } catch {
            try {
              child.kill(sig);
            } catch {}
          }
        };

        signalGroup('SIGTERM');
        if (graceMs > 0) {
          await Promise.race([
            exited,
            new Promise<void>((resolve) => {
              const t = setTimeout(resolve, graceMs);
              t.unref?.();
            }),
          ]);
        }
        if (!settled) signalGroup('SIGKILL');
        return exited;
      },
    };

    this.live.add(handle);
    if (req.timeoutMs && req.timeoutMs > 0) {
      const t = setTimeout(() => {
        void handle.terminate(Math.min(2000, req.timeoutMs! / 5));
      }, req.timeoutMs);
      t.unref?.();
      void exited.finally(() => clearTimeout(t));
    }
    if (pid > 0) this.opts.onProcessSpawned?.({ pid, pgid, scopeId: req.scopeId, program: req.program });
    return handle;
  }

  async terminateAll(graceMs = 2000): Promise<void> {
    await Promise.all([...this.live].map((h) => h.terminate(graceMs)));
  }
}
