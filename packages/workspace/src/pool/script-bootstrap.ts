import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync, spawn } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import { inTransaction } from '@wb/storage/tx';
import { BootstrapSpecSchema, POOL_REASON_CODES, isShellCommandWrap, type BootstrapSpec } from '@wb/contracts/pool';
import { canonicalRealpath, isSameOrDescendant } from './path-guards.js';
import { assertGitCommonInsideSlot, runGitText, scanSlotGitRepos } from './slot-snapshot-backup.js';

type ScriptSpec = Extract<BootstrapSpec, { kind: 'script' }>;

export class ScriptBootstrapError extends Error {
  readonly code: string;
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly details?: Record<string, unknown>;

  constructor(code: string, reasonCode: string, message: string, details?: Record<string, unknown>) {
    super(message);
    this.name = 'ScriptBootstrapError';
    this.code = code;
    this.domainCode = code;
    this.reasonCode = reasonCode;
    if (details !== undefined) this.details = details;
  }
}

export interface ScriptBootstrapDeps {
  db: DatabaseSync;
  stateDir: string;
  allowedExternalScripts?: string[];
  now?: () => number;
  killGraceMs?: number;
  baseEnv?: Record<string, string>;
}

export interface BootstrapContext {
  taskId?: string;
  lease?: unknown;
  signal?: AbortSignal;
  expectedModules?: string[];
}

export interface BootstrapRepoSummary {
  repoId: string;
  relPath: string;
  headSha: string;
  branchName: string | null;
}

export interface BootstrapResult {
  ok: boolean;
  exitCode: number | null;
  signal: string | null;
  timedOut: boolean;
  cancelled: boolean;
  quarantined: boolean;
  reasonCode?: string;
  detail?: string;
  modules: string[];
  repos: BootstrapRepoSummary[];
  pid: number;
  pgid: number;
  processStartToken: string;
  stdout: string;
  stderr: string;
  stdoutTruncated: boolean;
  logFilePath: string;
  logSha256: string;
  durationMs: number;
}

function sha256OfFile(p: string): string {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

function isPidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try { process.kill(pid, 0); return true; } catch (e) { return Boolean(e && (e as NodeJS.ErrnoException).code === 'EPERM'); }
}

function isGroupAlive(pgid: number): boolean {
  if (!Number.isInteger(pgid) || pgid <= 0) return false;
  try { process.kill(-pgid, 0); return true; } catch (e) { return Boolean(e && (e as NodeJS.ErrnoException).code === 'EPERM'); }
}

function readProcessStartToken(pid: number): string {
  if (!Number.isInteger(pid) || pid <= 0) return '';
  try {
    return execFileSync('ps', ['-o', 'lstart=', '-p', String(pid)], {
      encoding: 'utf8',
      timeout: 2_000,
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
  } catch {
    return '';
  }
}

function tryRealpath(p: string): string | null {
  try { return fs.realpathSync.native(p); } catch { return null; }
}

function assertArgvNotShellWrap(argv: readonly string[]): void {
  if (!argv || argv.length === 0 || typeof argv[0] !== 'string' || !argv[0].trim()) {
    throw new ScriptBootstrapError('INVALID_INPUT', 'invalid_bootstrap_argv', 'bootstrap script argv must be non-empty with non-empty argv[0]');
  }
  if (isShellCommandWrap(argv)) {
    throw new ScriptBootstrapError('POLICY_DENIED', 'forbidden_shell_wrap', 'shell -c / bash -c string command wrapping is forbidden; pass a script file argv instead');
  }
  const base = path.basename(argv[0]).toLowerCase();
  if (['sh', 'bash', 'zsh', 'dash', 'ksh', 'fish'].includes(base) && argv.slice(1).some((a) => a === '-c' || a === '--command')) {
    throw new ScriptBootstrapError('POLICY_DENIED', 'forbidden_shell_wrap', 'shell interpreter with -c is forbidden for bootstrap scripts');
  }
}

export class ScriptBootstrapAdapter {
  readonly db: DatabaseSync;
  readonly stateDir: string;
  readonly opts: ScriptBootstrapDeps;
  private readonly nowFn: () => number;

  constructor(depsOrDb: ScriptBootstrapDeps | DatabaseSync, maybeOpts?: Omit<ScriptBootstrapDeps, 'db'>) {
    if (typeof (depsOrDb as DatabaseSync).prepare === 'function') {
      const o = maybeOpts as Omit<ScriptBootstrapDeps, 'db'>;
      this.db = depsOrDb as DatabaseSync;
      this.opts = { ...o, db: this.db };
    } else {
      const d = depsOrDb as ScriptBootstrapDeps;
      this.db = d.db;
      this.opts = { ...d };
    }
    this.stateDir = path.resolve(this.opts.stateDir);
    fs.mkdirSync(this.stateDir, { recursive: true, mode: 0o700 });
    this.nowFn = this.opts.now ?? Date.now;
  }

  private findSlotIdByPath(slotReal: string): string | undefined {
    const rows = this.db.prepare('SELECT id, canonical_path FROM pool_slots').all() as Array<{ id: string; canonical_path: string }>;
    for (const r of rows) {
      if (r.canonical_path === slotReal) return r.id;
      try { if (fs.realpathSync.native(r.canonical_path) === slotReal) return r.id; } catch {}
    }
    return undefined;
  }

  private quarantineSlot(slotReal: string, reasonCode: string, detail: string, extra: Record<string, unknown> = {}): boolean {
    const slotId = this.findSlotIdByPath(slotReal);
    if (!slotId) return false;
    inTransaction(this.db, () => {
      const now = this.nowFn();
      this.db
        .prepare("UPDATE pool_slots SET state = 'quarantined', enabled = 0, last_health_json = ?, updated_at = ? WHERE id = ?")
        .run(JSON.stringify({ ok: false, reasonCode, detail, bootstrap: extra, at: now }), now, slotId);
      this.db
        .prepare("UPDATE resource_leases SET state = 'released', released_at = ?, heartbeat_at = ? WHERE pool_slot_id = ? AND released_at IS NULL")
        .run(now, now, slotId);
    });
    return true;
  }

  private recordLeaseMetaProcess(lease: unknown, entry: { pid: number; pgid: number; process_start_token: string }): void {
    if (!lease || typeof lease !== 'object') return;
    const rec = lease as Record<string, unknown>;
    const leaseId = (typeof rec.leaseId === 'string' ? rec.leaseId : undefined) ?? (typeof rec.id === 'string' ? rec.id : undefined);

    const appendToMetaObj = (m: Record<string, unknown>) => {
      const arr = Array.isArray(m.processes) ? (m.processes as Array<Record<string, unknown>>) : [];
      if (!arr.some((x) => Number(x.pid) === entry.pid)) arr.push(entry);
      m.processes = arr;
    };

    if (rec.meta && typeof rec.meta === 'object' && !Array.isArray(rec.meta)) {
      appendToMetaObj(rec.meta as Record<string, unknown>);
    }

    if (leaseId) {
      const r = this.db.prepare('SELECT meta_json FROM resource_leases WHERE id = ?').get(leaseId) as { meta_json: string } | undefined;
      if (r) {
        let meta: Record<string, unknown> = {};
        try { meta = JSON.parse(r.meta_json) as Record<string, unknown>; } catch {}
        appendToMetaObj(meta);
        this.db.prepare('UPDATE resource_leases SET meta_json = ? WHERE id = ?').run(JSON.stringify(meta), leaseId);
      }
    }
  }

  async runBootstrapScript(slotCanonicalPath: string, scriptSpecInput: BootstrapSpec | Record<string, unknown>, ctx: BootstrapContext = {}): Promise<BootstrapResult> {
    const preArgv = Array.isArray((scriptSpecInput as { argv?: unknown })?.argv) ? ((scriptSpecInput as { argv: string[] }).argv) : [];
    assertArgvNotShellWrap(preArgv);
    const rawSpec = { ...scriptSpecInput } as Record<string, unknown>;
    if (rawSpec.kind === undefined) rawSpec.kind = 'script';
    let parsed: ScriptSpec;
    try {
      parsed = BootstrapSpecSchema.parse(rawSpec) as ScriptSpec;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      throw new ScriptBootstrapError('INVALID_INPUT', 'invalid_bootstrap_spec', `invalid bootstrap spec: ${msg.slice(0, 300)}`);
    }
    assertArgvNotShellWrap(parsed.argv);

    const slotReal = canonicalRealpath(slotCanonicalPath);
    if (!fs.statSync(slotReal).isDirectory()) {
      throw new ScriptBootstrapError('INVALID_INPUT', 'slot_not_dir', `slotCanonicalPath is not a directory: ${slotCanonicalPath}`);
    }

    // Fixed cwd inside slot
    const cwdCandidate = path.resolve(slotReal, parsed.cwdRelPath);
    const cwdRelCheck = path.relative(slotReal, cwdCandidate);
    if (cwdRelCheck.startsWith('..' + path.sep) || cwdRelCheck === '..' || path.isAbsolute(cwdRelCheck)) {
      throw new ScriptBootstrapError('POLICY_DENIED', 'cwd_outside_slot', `bootstrap cwdRelPath escapes slot: ${parsed.cwdRelPath}`);
    }
    const cwdReal = canonicalRealpath(cwdCandidate);
    if (!isSameOrDescendant(cwdReal, slotReal)) {
      throw new ScriptBootstrapError('POLICY_DENIED', 'cwd_outside_slot', `bootstrap cwd realpath escapes slot: ${cwdReal}`);
    }

    // Script path resolution: relative must stay in slot after realpath (no symlink escape); absolute must be in whitelist.
    const arg0 = parsed.argv[0];
    let scriptReal: string;
    try {
      scriptReal = path.isAbsolute(arg0)
        ? fs.realpathSync.native(arg0)
        : fs.realpathSync.native(path.resolve(cwdReal, arg0));
    } catch {
      throw new ScriptBootstrapError('INVALID_INPUT', 'script_path_invalid', `bootstrap script does not exist: ${arg0}`);
    }

    if (path.isAbsolute(arg0)) {
      const allowed = (this.opts.allowedExternalScripts ?? []).map((p) => tryRealpath(p)).filter((p): p is string => Boolean(p));
      if (!allowed.includes(scriptReal)) {
        throw new ScriptBootstrapError('POLICY_DENIED', 'script_path_not_allowed', `absolute bootstrap script ${scriptReal} is not in allowedExternalScripts whitelist`);
      }
    } else {
      if (!isSameOrDescendant(scriptReal, slotReal) || scriptReal === slotReal) {
        throw new ScriptBootstrapError('POLICY_DENIED', 'script_path_outside_slot', `relative bootstrap script resolves outside slot: ${scriptReal}`);
      }
      // Also refuse pointing into ANOTHER pool slot's directory
      const allSlots = this.db.prepare('SELECT canonical_path FROM pool_slots').all() as Array<{ canonical_path: string }>;
      for (const s of allSlots) {
        const otherReal = tryRealpath(s.canonical_path);
        if (!otherReal || otherReal === slotReal) continue;
        if (isSameOrDescendant(scriptReal, otherReal)) {
          throw new ScriptBootstrapError('POLICY_DENIED', 'script_path_outside_slot', `bootstrap script points into another pool slot ${otherReal}`);
        }
      }
    }

    const st = fs.statSync(scriptReal);
    if (!st.isFile()) throw new ScriptBootstrapError('INVALID_INPUT', 'script_not_file', `bootstrap script is not a regular file: ${scriptReal}`);

    if (parsed.sha256 !== undefined) {
      const actualSha = sha256OfFile(scriptReal);
      if (actualSha !== parsed.sha256) {
        throw new ScriptBootstrapError('POLICY_DENIED', POOL_REASON_CODES.SCRIPT_SHA256_MISMATCH, `bootstrap script sha256 mismatch (expected ${parsed.sha256}, actual ${actualSha}); refusing to execute`, { expectedSha256: parsed.sha256, actualSha256: actualSha });
      }
    }

    // Strict environment allowlist
    const baseEnv = this.opts.baseEnv ?? (process.env as Record<string, string>);
    const env: Record<string, string> = {};
    for (const k of ['PATH', 'HOME', 'USER', 'LANG', 'TMPDIR']) {
      const v = baseEnv[k];
      if (v !== undefined) env[k] = v;
    }
    if (!env.PATH) env.PATH = '/usr/bin:/bin';
    if (!env.HOME) env.HOME = cwdReal;
    if (!env.TMPDIR) env.TMPDIR = os.tmpdir();
    if (parsed.remoteWrites === 'task-authorized' && baseEnv.SSH_AUTH_SOCK !== undefined) {
      env.SSH_AUTH_SOCK = baseEnv.SSH_AUTH_SOCK;
    }
    for (const k of parsed.envAllowlist ?? []) {
      const v = baseEnv[k];
      if (v !== undefined) env[k] = v;
    }
    env.GIT_TERMINAL_PROMPT = '0';
    env.FTC_PLAIN = '1';

    const taskId = ctx.taskId ?? 'bootstrap-task';
    const restArgs = parsed.argv.slice(1);
    const logDir = path.join(this.stateDir, 'bootstrap-logs');
    fs.mkdirSync(logDir, { recursive: true, mode: 0o700 });
    const runId = `bs_${crypto.randomUUID().slice(0, 12)}`;
    const logFilePath = path.join(logDir, `${runId}.log`);
    const logFd = fs.openSync(logFilePath, 'w', 0o600);

    const startedAt = Date.now();
    const mpId = `mp_${crypto.randomUUID().slice(0, 16)}`;

    return await new Promise<BootstrapResult>((resolve) => {
      let child: ReturnType<typeof spawn>;
      try {
        child = spawn(scriptReal, restArgs, {
          cwd: cwdReal,
          detached: true,
          stdio: ['ignore', 'pipe', 'pipe'],
          env,
        });
      } catch (err) {
        try { fs.closeSync(logFd); } catch {}
        const reason = POOL_REASON_CODES.BOOTSTRAP_SCRIPT_FAILED;
        this.quarantineSlot(slotReal, reason, err instanceof Error ? err.message : String(err));
        throw new ScriptBootstrapError('INFRA_ERROR', reason, `failed to spawn bootstrap script: ${String(err)}`);
      }

      const pid = child.pid ?? 0;
      const pgid = pid;
      const processStartToken = readProcessStartToken(pid) || `spawn-${startedAt}`;

      try {
        this.db
          .prepare(
            `INSERT INTO managed_processes
               (id, pid, pgid, process_start_token, kind, cwd, argv_json, owner_task_id, owner_job_id, owner_binding_id, status, created_at, ended_at)
             VALUES (?, ?, ?, ?, 'script-bootstrap', ?, ?, ?, NULL, NULL, 'running', ?, NULL)`,
          )
          .run(mpId, pid, pgid, processStartToken, cwdReal, JSON.stringify([scriptReal, ...restArgs]), taskId, startedAt);
      } catch {}

      this.recordLeaseMetaProcess(ctx.lease, { pid, pgid, process_start_token: processStartToken });

      let stdout = '';
      let stderr = '';
      let logClosed = false;
      let settled = false;
      let timedOut = false;
      let cancelled = false;
      let stopInitiated = false;
      let killTimer: ReturnType<typeof setTimeout> | null = null;

      const appendLog = (label: string, d: Buffer | string) => {
        if (logClosed) return;
        try {
          const buf = Buffer.isBuffer(d) ? d : Buffer.from(String(d));
          fs.writeSync(logFd, `[${label} ${new Date().toISOString()}] `);
          fs.writeSync(logFd, buf);
          fs.writeSync(logFd, '\n');
        } catch {}
      };

      child.stdout?.on('data', (d) => {
        if (stdout.length < 4 * 1024 * 1024) stdout += String(d);
        appendLog('stdout', d);
      });
      child.stderr?.on('data', (d) => {
        if (stderr.length < 4 * 1024 * 1024) stderr += String(d);
        appendLog('stderr', d);
      });

      const closeLogOnce = (): string => {
        if (!logClosed) {
          logClosed = true;
          try { fs.fsyncSync(logFd); } catch {}
          try { fs.closeSync(logFd); } catch {}
        }
        return sha256OfFile(logFilePath);
      };

      const killGroupSafe = (signal: NodeJS.Signals): boolean => {
        if (!pgid || pgid <= 0) return false;
        // Leader token check whenever leader is still alive (prevents PID-reuse accidental kill).
        const leaderAlive = isPidAlive(pid);
        if (leaderAlive) {
          const curTok = readProcessStartToken(pid);
          if (processStartToken && !processStartToken.startsWith('spawn-') && curTok && curTok !== processStartToken) {
            return false; // PID reused -> never signal
          }
        } else if (!isGroupAlive(pgid)) {
          return false; // group already gone
        }
        // pgid cannot be recycled by the OS while the process group still has members.
        try {
          process.kill(-pgid, signal);
          return true;
        } catch {
          if (leaderAlive) {
            try { child.kill(signal); return true; } catch {}
          }
          return false;
        }
      };

      const initiateStop = (kind: 'timeout' | 'cancelled') => {
        if (settled || stopInitiated) return;
        stopInitiated = true;
        if (kind === 'timeout') timedOut = true;
        else cancelled = true;
        killGroupSafe('SIGTERM');
        const graceMs = this.opts.killGraceMs ?? 10_000;
        killTimer = setTimeout(() => {
          if (isGroupAlive(pgid) || isPidAlive(pid)) killGroupSafe('SIGKILL');
        }, Math.max(50, graceMs));
        killTimer.unref?.();
      };

      const timeoutTimer = setTimeout(() => initiateStop('timeout'), parsed.timeoutMs);
      timeoutTimer.unref?.();

      const onAbort = () => initiateStop('cancelled');
      if (ctx.signal) {
        if (ctx.signal.aborted) initiateStop('cancelled');
        else ctx.signal.addEventListener('abort', onAbort, { once: true });
      }

      const finalize = async (exitCode: number | null, signal: string | null): Promise<void> => {
        if (settled) return;
        settled = true;
        clearTimeout(timeoutTimer);
        if (killTimer) clearTimeout(killTimer);
        if (ctx.signal) ctx.signal.removeEventListener('abort', onAbort);

        // Ensure any remaining members in this bootstrap's own process group are not left running after timeout/failure.
        if (timedOut || cancelled) {
          killGroupSafe('SIGKILL');
        }

        const logSha256 = closeLogOnce();
        const durationMs = Date.now() - startedAt;
        const failed = timedOut || cancelled || exitCode !== 0 || signal !== null;

        const stdoutTruncated = stdout.length >= 4 * 1024 * 1024;
        const stderrTruncated = stderr.length >= 4 * 1024 * 1024;
        const inlineOut = stdoutTruncated ? stdout.slice(0, 1024 * 1024) + '\n...[truncated]...\n' + stdout.slice(-1024 * 1024) : stdout;
        const inlineErr = stderrTruncated ? stderr.slice(0, 1024 * 1024) + '\n...[truncated]...\n' + stderr.slice(-1024 * 1024) : stderr;

        if (failed) {
          const reasonCode = POOL_REASON_CODES.BOOTSTRAP_SCRIPT_FAILED;
          const mpStatus = timedOut ? 'timeout' : cancelled ? 'cancelled' : 'failed';
          const now = this.nowFn();
          try {
            this.db.prepare('UPDATE managed_processes SET status = ?, ended_at = ? WHERE id = ?').run(mpStatus, now, mpId);
          } catch {}
          const quarantined = this.quarantineSlot(slotReal, reasonCode, `bootstrap script ${mpStatus} (exitCode=${exitCode}, signal=${signal})`, { mpStatus, exitCode, signal, timedOut, cancelled, logSha256 });
          resolve({
            ok: false,
            exitCode,
            signal,
            timedOut,
            cancelled,
            quarantined,
            reasonCode,
            detail: `bootstrap script ${mpStatus} (exitCode=${exitCode})`,
            modules: [],
            repos: [],
            pid,
            pgid,
            processStartToken,
            stdout: inlineOut,
            stderr: inlineErr,
            stdoutTruncated: stdoutTruncated || stderrTruncated,
            logFilePath,
            logSha256,
            durationMs,
          });
          return;
        }

        // Exit code 0 -> verify root marker and declared sub-repos before publishing module inventory.
        try {
          const markerPath = path.join(slotReal, '.futuclient-root');
          const markerLstat = fs.lstatSync(markerPath);
          if (!markerLstat.isFile() || markerLstat.isSymbolicLink()) {
            throw new Error('.futuclient-root missing, non-file or symlink after successful bootstrap exit 0');
          }

          const expectedModules = ctx.expectedModules ?? (parsed as unknown as { expectedModules?: string[] }).expectedModules;
          const discovered = await scanSlotGitRepos(slotReal);
          if (discovered.length === 0) throw new Error('no git repositories discovered after bootstrap exit 0');

          if (Array.isArray(expectedModules) && expectedModules.length > 0) {
            for (const m of expectedModules) {
              const mDir = canonicalRealpath(path.resolve(slotReal, m));
              if (!isSameOrDescendant(mDir, slotReal)) throw new Error(`declared module ${m} outside slot`);
              assertGitCommonInsideSlot(mDir, slotReal);
              const isGit = runGitText(mDir, ['rev-parse', '--is-inside-work-tree'], { allowNonZero: true });
              if (isGit !== 'true') throw new Error(`declared module ${m} is not a git repository`);
            }
          }

          for (const r of discovered) assertGitCommonInsideSlot(r.absDir, slotReal);

          const repos: BootstrapRepoSummary[] = discovered.map((r) => ({
            repoId: r.repoId,
            relPath: r.relDir,
            headSha: runGitText(r.absDir, ['rev-parse', '--verify', 'HEAD'], { allowNonZero: true }) || 'unborn',
            branchName: r.branchName,
          }));
          const modules = discovered.map((r) => (r.relDir === '.' ? path.basename(slotReal) : r.relDir)).sort();

          const slotId = this.findSlotIdByPath(slotReal);
          if (slotId) {
            this.db.prepare('UPDATE pool_slots SET modules_json = ?, updated_at = ? WHERE id = ?').run(JSON.stringify(modules), this.nowFn(), slotId);
          }
          try { this.db.prepare("UPDATE managed_processes SET status = 'exited', ended_at = ? WHERE id = ?").run(this.nowFn(), mpId); } catch {}

          resolve({
            ok: true,
            exitCode: 0,
            signal: null,
            timedOut: false,
            cancelled: false,
            quarantined: false,
            modules,
            repos,
            pid,
            pgid,
            processStartToken,
            stdout: inlineOut,
            stderr: inlineErr,
            stdoutTruncated: stdoutTruncated || stderrTruncated,
            logFilePath,
            logSha256,
            durationMs,
          });
        } catch (err) {
          const reasonCode = POOL_REASON_CODES.BOOTSTRAP_SCRIPT_FAILED;
          const detail = err instanceof Error ? err.message : String(err);
          try { this.db.prepare("UPDATE managed_processes SET status = 'failed', ended_at = ? WHERE id = ?").run(this.nowFn(), mpId); } catch {}
          const quarantined = this.quarantineSlot(slotReal, reasonCode, detail, { verificationFailed: true, logSha256 });
          resolve({
            ok: false,
            exitCode: 0,
            signal: null,
            timedOut: false,
            cancelled: false,
            quarantined,
            reasonCode,
            detail,
            modules: [],
            repos: [],
            pid,
            pgid,
            processStartToken,
            stdout: inlineOut,
            stderr: inlineErr,
            stdoutTruncated: stdoutTruncated || stderrTruncated,
            logFilePath,
            logSha256,
            durationMs,
          });
        }
      };

      child.on('error', (err) => {
        appendLog('error', String(err.message ?? err));
        void finalize(127, null);
      });
      child.on('close', (code, sig) => {
        void finalize(code, sig);
      });
    });
  }
}
