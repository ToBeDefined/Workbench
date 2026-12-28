import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawn, execFileSync } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import { inTransaction } from '@wb/storage/tx';
import { linkArtifactsInTx } from '@wb/artifacts/links';
import { BootstrapSpecSchema, POOL_REASON_CODES, type BootstrapSpec } from '@wb/contracts/pool';
import {
  backupSlotState,
  runGitText,
  scanSlotGitRepos,
  type BackupManifest,
  type PoolCasLike,
} from './slot-snapshot-backup.js';
import {
  probeFtcCapabilities,
  defaultFtcSpawnRunner,
  type FtcCapabilities,
  type FtcSpawnRunner,
} from './ftc-help-cache.js';

export { probeFtcCapabilities, clearFtcHelpCache, getFtcHelpCacheKey, helpHasOption, defaultFtcSpawnRunner } from './ftc-help-cache.js';
export type { FtcCapabilities, FtcSpawnRunner, FtcRunnerResult } from './ftc-help-cache.js';

const FORBIDDEN_FLAGS_EXACT = new Set([
  '-W',
  '--worktree',
  '--last-worktree',
  '-S',
  '--sandbox',
  '--lab',
  '-C',
]);

const FORBIDDEN_CLI_LATEST_FLAGS = new Set(['-L', '--cli-latest']);

export class FtcAdapterError extends Error {
  readonly code: string;
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly details?: Record<string, unknown>;

  constructor(code: string, reasonCode: string, message: string, details?: Record<string, unknown>) {
    super(message);
    this.name = 'FtcAdapterError';
    this.code = code;
    this.domainCode = code;
    this.reasonCode = reasonCode;
    if (details !== undefined) this.details = details;
  }
}

export interface BuildFtcEnvOptions {
  stateDir?: string;
  slotId?: string;
  extraEnv?: Record<string, string>;
  baseEnv?: Record<string, string>;
}

/**
 * Hard environment constraints for ftc child processes:
 * - FTC_WORKSPACE_ROOT = slotCanonicalPath (takes precedence over walking up from cwd)
 * - FTC_CLI_ROOT deleted; FTC_PLAIN=1; GIT_TERMINAL_PROMPT=0; CI never set; FTC_AGENT_SESSION_ROOT isolated
 */
export function buildFtcEnv(slotCanonicalPath: string, opts: BuildFtcEnvOptions = {}): Record<string, string> {
  const slotAbs = path.resolve(slotCanonicalPath);
  const base = opts.baseEnv ?? (process.env as Record<string, string>);
  const env: Record<string, string> = {};
  for (const k of ['PATH', 'HOME', 'USER', 'LANG', 'LC_ALL', 'TMPDIR', 'SSH_AUTH_SOCK']) {
    const v = base[k];
    if (v !== undefined) env[k] = v;
  }
  for (const [k, v] of Object.entries(opts.extraEnv ?? {})) {
    if (v !== undefined) env[k] = String(v);
  }
  delete env.FTC_CLI_ROOT;
  delete env.CI;

  const stateDir = opts.stateDir ?? path.join(os.tmpdir(), 'wb-ftc-adapter-state');
  const slotKey = opts.slotId ?? crypto.createHash('sha256').update(slotAbs).digest('hex').slice(0, 12);
  const sessionRoot = path.join(stateDir, 'ftc-sessions', slotKey);
  fs.mkdirSync(sessionRoot, { recursive: true, mode: 0o700 });

  env.FTC_WORKSPACE_ROOT = slotAbs;
  env.FTC_PLAIN = '1';
  env.GIT_TERMINAL_PROMPT = '0';
  env.FTC_AGENT_SESSION_ROOT = sessionRoot;
  return env;
}

export function assertNoForbiddenFtcFlags(argv: readonly string[], opts: { allowCliLatestWithLease?: boolean } = {}): void {
  for (const arg of argv) {
    if (typeof arg !== 'string') throw new FtcAdapterError('INVALID_INPUT', 'invalid_argv', 'ftc argv items must be strings');
    const key = arg.includes('=') ? arg.slice(0, arg.indexOf('=')) : arg;
    if (FORBIDDEN_FLAGS_EXACT.has(key) || key === '-A') {
      throw new FtcAdapterError('POLICY_DENIED', POOL_REASON_CODES.FORBIDDEN_FTC_FLAG, `forbidden ftc wrapper flag '${key}' in parallel pool context`, { flag: key });
    }
    if (FORBIDDEN_CLI_LATEST_FLAGS.has(key) && !opts.allowCliLatestWithLease) {
      throw new FtcAdapterError('POLICY_DENIED', POOL_REASON_CODES.FORBIDDEN_FTC_FLAG, `forbidden ftc flag '${key}' without global ftc-cli-latest mutex lease`, { flag: key });
    }
  }
}

function lstatRegularFileNotSymlink(p: string): boolean {
  try {
    const st = fs.lstatSync(p);
    return st.isFile() && !st.isSymbolicLink();
  } catch {
    return false;
  }
}

function hasPendingAutoStashRecords(slotDir: string): boolean {
  const p = path.join(slotDir, '.ftc', 'auto_stash');
  try {
    const st = fs.lstatSync(p);
    if (st.isSymbolicLink()) return false;
    if (st.isFile()) return st.size > 0;
    if (st.isDirectory()) return fs.readdirSync(p).length > 0;
    return false;
  } catch {
    return false;
  }
}

function readStartToken(pid: number): string {
  try {
    return execFileSync('ps', ['-o', 'lstart=', '-p', String(pid)], { encoding: 'utf8', timeout: 2_000, stdio: ['ignore', 'pipe', 'ignore'] }).trim();
  } catch {
    return '';
  }
}

export interface AssertSlotReadyOptions {
  cwd?: string;
  autoStashRecovery?: 'restore' | string;
  skipAutoStashCheck?: boolean;
}

export async function assertSlotReadyForFtc(slotDir: string, leaseHandle?: unknown, opts: AssertSlotReadyOptions = {}): Promise<{ ok: true; slotDir: string }> {
  const slotAbs = path.resolve(slotDir);
  let st: fs.Stats;
  try { st = fs.lstatSync(slotAbs); } catch {
    throw new FtcAdapterError('INVALID_INPUT', 'slot_missing', `slot directory does not exist: ${slotAbs}`);
  }
  if (!st.isDirectory() || st.isSymbolicLink()) {
    throw new FtcAdapterError('INVALID_INPUT', 'slot_not_dir', `slot is not a real directory: ${slotAbs}`);
  }
  const markerPath = path.join(slotAbs, '.futuclient-root');
  if (!lstatRegularFileNotSymlink(markerPath)) {
    throw new FtcAdapterError('INVALID_INPUT', 'futuclient_marker_invalid', '.futuclient-root must be a regular file and non-symlink inside slot', { slotDir: slotAbs });
  }

  if (leaseHandle && typeof (leaseHandle as { assertValid?: unknown }).assertValid === 'function') {
    await (leaseHandle as { assertValid: () => Promise<void> | void }).assertValid();
  }

  if (opts.cwd !== undefined) {
    const cwdAbs = path.resolve(opts.cwd);
    const rel = path.relative(slotAbs, cwdAbs);
    if (rel.startsWith('..' + path.sep) || rel === '..' || path.isAbsolute(rel)) {
      throw new FtcAdapterError('POLICY_DENIED', 'cwd_outside_slot', `cwd ${cwdAbs} is outside slot ${slotAbs}`);
    }
  }

  if (!opts.skipAutoStashCheck && hasPendingAutoStashRecords(slotAbs)) {
    if (opts.autoStashRecovery === 'restore') {
      // Explicit restore authorization still requires non-interactive help-confirmed recovery flag; checked by caller adapter.
      throw new FtcAdapterError('INFRA_ERROR', POOL_REASON_CODES.PENDING_AUTO_STASH, 'pending auto_stash requires explicit help-confirmed recovery workflow', { slotDir: slotAbs });
    }
    throw new FtcAdapterError('INFRA_ERROR', POOL_REASON_CODES.PENDING_AUTO_STASH, 'pending unrecovered .ftc/auto_stash records found; refusing ftc execution without explicit authorization', { slotDir: slotAbs });
  }

  return { ok: true, slotDir: slotAbs };
}

export interface FtcAuth {
  remoteWrites?: 'local-only' | 'task-authorized' | string;
  localOnly?: boolean;
  allowRemoteConfigPublish?: boolean;
  allowRemoteBranchCreate?: boolean;
  autoStashRecovery?: 'restore' | string;
  force?: boolean;
  forceAuthorized?: boolean;
  leaseHandle?: unknown;
}

type FtcCreateAuth = FtcAuth & { fullScopeModules?: string[]; modules?: string[] };

export interface CreateRequirementInput {
  branch: string;
  modules?: string[];
  fullScopeModules?: string[];
  fullScope?: boolean;
  purpose?: 'new-requirement' | 'add-modules' | string;
  moduleArgs?: string[];
  extraArgs?: string[];
}

export interface FtcAdapterDeps {
  db?: DatabaseSync;
  ftcBin: string;
  stateDir: string;
  runner?: FtcSpawnRunner;
  cas?: PoolCasLike;
  envExtra?: Record<string, string>;
}

function createStateDirFileCas(rootDir: string): PoolCasLike & { pathForSha: (sha: string) => string } {
  const blobDir = path.join(rootDir, 'blobs');
  fs.mkdirSync(blobDir, { recursive: true, mode: 0o700 });
  const pathForSha = (sha: string) => path.join(blobDir, sha.slice(0, 2), sha);
  return {
    async putStream(source: unknown, _opts?: { mimeType?: string }) {
      const chunks: Buffer[] = [];
      if (Buffer.isBuffer(source)) chunks.push(source);
      else if (typeof source === 'string') chunks.push(Buffer.from(source));
      else if (source instanceof Uint8Array) chunks.push(Buffer.from(source));
      else if (source && typeof (source as AsyncIterable<unknown>)[Symbol.asyncIterator] === 'function') {
        for await (const c of source as AsyncIterable<unknown>) chunks.push(Buffer.isBuffer(c) ? c : Buffer.from(c as Uint8Array));
      }
      const buf = Buffer.concat(chunks);
      const sha = crypto.createHash('sha256').update(buf).digest('hex');
      const target = pathForSha(sha);
      fs.mkdirSync(path.dirname(target), { recursive: true, mode: 0o700 });
      if (!fs.existsSync(target)) {
        const tmp = `${target}.${process.pid}.tmp`;
        fs.writeFileSync(tmp, buf, { mode: 0o600 });
        fs.renameSync(tmp, target);
      }
      return { sha256: sha, bytes: buf.length, relPath: target };
    },
    pathForSha,
  };
}

export interface RunFtcOptions {
  cwd?: string;
  slotDir?: string;
  timeoutMs?: number;
  extraEnv?: Record<string, string>;
  skipForbiddenFlagCheck?: boolean;
  userConfigLease?: unknown;
  autoStashRecovery?: 'restore' | string;
}


function ftcPrecheckOpts(auth: FtcAuth): AssertSlotReadyOptions {
  return auth.autoStashRecovery !== undefined ? { autoStashRecovery: auth.autoStashRecovery } : {};
}

export class FtcWorkspaceAdapter {
  readonly db: DatabaseSync | undefined;
  readonly ftcBin: string;
  readonly stateDir: string;
  readonly runner: FtcSpawnRunner;
  readonly cas: PoolCasLike;
  private readonly privateFileCas: ReturnType<typeof createStateDirFileCas>;

  constructor(deps: FtcAdapterDeps | DatabaseSync, maybeDeps?: Omit<FtcAdapterDeps, 'db'>) {
    const d: FtcAdapterDeps = typeof (deps as DatabaseSync).prepare === 'function'
      ? { ...(maybeDeps as Omit<FtcAdapterDeps, 'db'>), db: deps as DatabaseSync }
      : (deps as FtcAdapterDeps);
    this.db = d.db;
    this.ftcBin = d.ftcBin;
    this.stateDir = path.resolve(d.stateDir);
    fs.mkdirSync(this.stateDir, { recursive: true, mode: 0o700 });
    this.runner = d.runner ?? defaultFtcSpawnRunner;
    this.privateFileCas = createStateDirFileCas(path.join(this.stateDir, 'ftc-backup-blobs'));
    this.cas = d.cas ?? this.privateFileCas;
  }

  buildFtcEnv(slotCanonicalPath: string, opts?: BuildFtcEnvOptions): Record<string, string> {
    return buildFtcEnv(slotCanonicalPath, {
      stateDir: this.stateDir,
      ...opts,
    });
  }

  async probeCapabilities(workspaceRoot?: string): Promise<FtcCapabilities> {
    return probeFtcCapabilities({
      ftcBin: this.ftcBin,
      workspaceRoot: workspaceRoot ?? this.stateDir,
      runner: this.runner,
      ...(this.envExtra ? { env: this.envExtra } : {}),
    });
  }

  private findSlotRowByDir(slotDir: string): { id: string; canonical_path: string } | undefined {
    if (!this.db) return undefined;
    const slotAbs = path.resolve(slotDir);
    const rows = this.db.prepare('SELECT id, canonical_path FROM pool_slots').all() as Array<{ id: string; canonical_path: string }>;
    for (const r of rows) {
      if (r.canonical_path === slotAbs) return r;
      try { if (fs.realpathSync.native(r.canonical_path) === fs.realpathSync.native(slotAbs)) return r; } catch {}
    }
    return undefined;
  }

  quarantineSlotRow(slotDir: string, reasonCode: string, detail?: string): void {
    if (!this.db) return;
    const found = this.findSlotRowByDir(slotDir);
    if (!found) return;
    inTransaction(this.db, () => {
      const now = Date.now();
      this.db!.prepare("UPDATE pool_slots SET state = 'quarantined', enabled = 0, last_health_json = ?, updated_at = ? WHERE id = ?")
        .run(JSON.stringify({ ok: false, reasonCode, ...(detail !== undefined ? { detail } : {}), at: now }), now, found.id);
      this.db!.prepare("UPDATE resource_leases SET state = 'released', released_at = ?, heartbeat_at = ? WHERE pool_slot_id = ? AND released_at IS NULL")
        .run(now, now, found.id);
    });
  }

  async assertSlotReadyForFtc(slotDir: string, leaseHandle?: unknown, opts: AssertSlotReadyOptions = {}): Promise<{ ok: true; slotDir: string }> {
    try {
      if (!opts.skipAutoStashCheck && hasPendingAutoStashRecords(path.resolve(slotDir)) && opts.autoStashRecovery === 'restore') {
        // Only allow non-interactive recovery when help confirms an explicit non-interactive flag.
        const cap = await this.probeCapabilities(slotDir);
        const recoverFlag = ['--recover-auto-stash', '--restore-auto-stash', '--auto-stash-restore'].find((f) => cap.optionFlagsByCommand.switch.includes(f));
        if (!recoverFlag) {
          throw new FtcAdapterError('INFRA_ERROR', POOL_REASON_CODES.PENDING_AUTO_STASH, 'pending auto_stash present and ftc switch --help exposes no non-interactive recovery flag', { slotDir });
        }
      }
      return await assertSlotReadyForFtc(slotDir, leaseHandle, opts);
    } catch (err) {
      if (err instanceof FtcAdapterError && err.reasonCode === POOL_REASON_CODES.PENDING_AUTO_STASH) {
        this.quarantineSlotRow(slotDir, err.reasonCode, err.message);
      }
      throw err;
    }
  }

  async runFtc(args: readonly string[], opts: RunFtcOptions = {}): Promise<{ exitCode: number | null; signal: string | null; timedOut: boolean; stdout: string; stderr: string; argv: string[]; cwd: string }> {
    if (!Array.isArray(args) || args.length === 0) throw new FtcAdapterError('INVALID_INPUT', 'empty_argv', 'ftc argv must be a non-empty array');

    if (!opts.skipForbiddenFlagCheck) assertNoForbiddenFtcFlags(args);

    const firstSub = args.find((a) => !a.startsWith('-'));
    if (firstSub === 'push') {
      throw new FtcAdapterError('POLICY_DENIED', 'remote_publish_unauthorized', 'ftc push is never auto-executed by Workbench; deliver via ChangeSet wb/* or explicit user gate');
    }
    if (firstSub === 'config' && !opts.userConfigLease) {
      throw new FtcAdapterError('POLICY_DENIED', POOL_REASON_CODES.FTC_PERSONAL_CONFIG_WRITE_DENIED, 'modifying shared ~/.ftc personal config via ftc config is forbidden without global ftc-user-config lease');
    }
    if (firstSub === 'config' && opts.userConfigLease && typeof (opts.userConfigLease as { assertValid?: unknown }).assertValid === 'function') {
      await (opts.userConfigLease as { assertValid: () => Promise<void> | void }).assertValid();
    }

    const slotRoot = opts.slotDir ?? (this.findSlotRowByDir(opts.cwd ?? this.stateDir)?.canonical_path ?? undefined);
    let cwd = opts.cwd ? path.resolve(opts.cwd) : (slotRoot ? path.resolve(slotRoot) : this.stateDir);
    if (slotRoot) {
      const slotAbs = path.resolve(slotRoot);
      const rel = path.relative(slotAbs, cwd);
      if (rel.startsWith('..' + path.sep) || rel === '..' || path.isAbsolute(rel)) {
        throw new FtcAdapterError('POLICY_DENIED', 'cwd_outside_slot', `ftc cwd ${cwd} escapes slot ${slotAbs}`);
      }
    }

    const env = buildFtcEnv(slotRoot ?? cwd, {
      stateDir: this.stateDir,
      extraEnv: { ...this.envExtra, ...opts.extraEnv },
    });

    const result = await this.spawnCollect(this.ftcBin, [...args], cwd, env, opts.timeoutMs ?? 60_000);
    return { ...result, argv: [...args], cwd };
  }

  private envExtra?: Record<string, string>;

  private async spawnCollect(
    program: string,
    args: string[],
    cwd: string,
    env: Record<string, string>,
    timeoutMs: number,
  ): Promise<{ exitCode: number | null; signal: string | null; timedOut: boolean; stdout: string; stderr: string }> {
    const trySpawn = (prog: string, argv: string[]): Promise<{ exitCode: number | null; signal: string | null; timedOut: boolean; stdout: string; stderr: string; spawnErrCode?: string | undefined }> => {
      return new Promise((resolve) => {
        const child = spawn(prog, argv, { cwd, env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
        let stdout = '';
        let stderr = '';
        let timedOut = false;
        let settled = false;
        const maxBuf = 8 * 1024 * 1024;
        const startToken = readStartToken(child.pid ?? 0);

        const killGroup = () => {
          const pid = child.pid;
          if (!pid) return;
          const nowToken = readStartToken(pid);
          if (nowToken && startToken && nowToken !== startToken) return;
          try { process.kill(-pid, 'SIGKILL'); } catch { try { child.kill('SIGKILL'); } catch {} }
        };

        const timer = setTimeout(() => {
          timedOut = true;
          killGroup();
        }, Math.max(200, timeoutMs));
        timer.unref?.();

        child.stdout?.on('data', (d) => { if (stdout.length < maxBuf) stdout += String(d); });
        child.stderr?.on('data', (d) => { if (stderr.length < maxBuf) stderr += String(d); });

        child.on('error', (err) => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          resolve({ exitCode: 127, signal: null, timedOut: false, stdout, stderr: stderr + String(err.message ?? err), spawnErrCode: (err as NodeJS.ErrnoException).code });
        });
        child.on('close', (code, signal) => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          resolve({ exitCode: code, signal: signal ?? null, timedOut, stdout, stderr });
        });
      });
    };

    const first = await trySpawn(program, args);
    if ((first as { spawnErrCode?: string }).spawnErrCode === 'ENOENT' || (first as { spawnErrCode?: string }).spawnErrCode === 'EACCES') {
      if (/\.(?:mjs|cjs|js)$/.test(program) && fs.existsSync(program)) {
        return trySpawn(process.execPath, [program, ...args]);
      }
    }
    const { exitCode, signal, timedOut, stdout, stderr } = first;
    return { exitCode, signal, timedOut, stdout, stderr };
  }

  private async backupSlotForFtc(slotDir: string, taskId: string): Promise<{ manifest: BackupManifest; backupId?: string; manifestPath: string }> {
    const slotAbs = path.resolve(slotDir);
    const baselineUntracked: Record<string, string[]> = {};
    const manifest = await backupSlotState(slotAbs, taskId, this.cas, {
      baselineUntracked,
      backupKind: 'manual',
    });

    const found = this.db ? this.findSlotRowByDir(slotAbs) : undefined;
    let backupId: string | undefined;
    if (this.db && found) {
      const bId = `pbak_ftc_${crypto.randomUUID()}`;
      backupId = bId;
      const taskExists = this.db.prepare('SELECT 1 AS ok FROM tasks WHERE id = ?').get(taskId);
      const now = Date.now();
      const shas = new Set<string>([...manifest.bundleSha256s, ...manifest.diffSha256s]);
      for (const r of manifest.repos) for (const u of r.untracked) if (u.archived && u.sha256) shas.add(u.sha256);
      const db = this.db;
      inTransaction(db, () => {
        db.prepare(
          `INSERT INTO pool_backups (id, pool_slot_id, task_id, lease_id, backup_kind, tier, manifest_json, keep_until, cleaned_at, created_at)
           VALUES (?, ?, ?, NULL, 'manual', 'rolling', ?, ?, NULL, ?)`,
        ).run(bId, found.id, taskExists ? taskId : null, JSON.stringify(manifest), now + 7 * 24 * 60 * 60 * 1000, now);
        if (shas.size > 0) linkArtifactsInTx(db, [...shas], 'pool_backup', bId);
      });
    }

    const bDir = path.join(this.stateDir, 'ftc-backups');
    fs.mkdirSync(bDir, { recursive: true, mode: 0o700 });
    const manifestPath = path.join(bDir, `${backupId ?? 'bk'}_${Date.now()}.json`);
    fs.writeFileSync(manifestPath, JSON.stringify({ ...manifest, backupId, blobDir: this.privateFileCasPathForManifest() }, null, 2), { mode: 0o600 });
    return { manifest, ...(backupId !== undefined ? { backupId } : {}), manifestPath };
  }

  private privateFileCasPathForManifest(): string | undefined {
    return typeof this.privateFileCas.pathForSha === 'function' ? path.dirname(path.dirname(this.privateFileCas.pathForSha('00'.repeat(32)))) : undefined;
  }

  private assertOnlyHelpSupportedLongFlags(extraArgs: readonly string[], allowedFlags: readonly string[], sub: string): void {
    const allowed = new Set(allowedFlags);
    for (const a of extraArgs) {
      if (a.startsWith('--')) {
        const flag = a.includes('=') ? a.slice(0, a.indexOf('=')) : a;
        if (!allowed.has(flag)) {
          throw new FtcAdapterError('POLICY_DENIED', 'ftc_flag_unsupported', `flag '${flag}' is not advertised by ftc ${sub} --help; refusing to pass unverified flag`, { sub, flag });
        }
      }
    }
  }

  async prepareBaseline(slotDir: string, specInput: Partial<BootstrapSpec> & { kind: 'ftc' } | Record<string, unknown>, auth: FtcAuth = {}): Promise<Record<string, unknown>> {
    const specRaw: Record<string, unknown> = { ...specInput };
    specRaw.kind = 'ftc';
    if (specRaw.scope === undefined) specRaw.scope = 'registered';
    if (specRaw.scope === 'selector' && !Array.isArray(specRaw.moduleArgs)) specRaw.scope = 'registered';
    let spec: BootstrapSpec | undefined;
    try {
      spec = BootstrapSpecSchema.parse(specRaw) as Extract<BootstrapSpec, { kind: 'ftc' }>;
    } catch {
      spec = undefined; // partial spec without entryBranch is still valid for precheck-only
    }
    const earlyExtraArgs = Array.isArray(specRaw.moduleArgs) ? (specRaw.moduleArgs as string[]) : [];
    assertNoForbiddenFtcFlags(earlyExtraArgs);
    const entryBranch = spec && spec.kind === 'ftc' ? spec.entryBranch : (typeof specRaw.entryBranch === 'string' ? specRaw.entryBranch : undefined);
    const scope = (typeof specRaw.scope === 'string' ? specRaw.scope : 'registered') as 'registered' | 'selector';
    const taskId = (auth as FtcAuth & { taskId?: string }).taskId ?? 'ftc-prepare-baseline';

    await this.assertSlotReadyForFtc(slotDir, auth.leaseHandle, {
      ...(auth.autoStashRecovery !== undefined ? { autoStashRecovery: auth.autoStashRecovery } : {}),
      cwd: (specRaw.cwd as string | undefined) ?? path.resolve(slotDir),
    });

    const backup = await this.backupSlotForFtc(slotDir, taskId);
    const cap = await this.probeCapabilities(slotDir);
    const warnings: string[] = [];

    if (!entryBranch) {
      return {
        ok: true,
        switched: false,
        slotDir: path.resolve(slotDir),
        backupManifest: backup.manifest,
        backupManifestPath: backup.manifestPath,
        ...(backup.backupId !== undefined ? { backupId: backup.backupId } : {}),
        bundleSha256s: backup.manifest.bundleSha256s,
        warnings,
      };
    }

    const extraArgs = Array.isArray(specRaw.moduleArgs) ? (specRaw.moduleArgs as string[]) : [];
    assertNoForbiddenFtcFlags(extraArgs);
    this.assertOnlyHelpSupportedLongFlags(extraArgs, cap.optionFlagsByCommand.switch, 'switch');

    const switchArgs = ['switch', entryBranch];
    let downgradedAll = false;
    if (scope === 'registered' && (specRaw.all !== false)) {
      if (cap.supportsAll) {
        switchArgs.push('--all');
      } else {
        // Explicit documented downgrade: never pass unadvertised --all; record warning for caller
        downgradedAll = true;
        warnings.push('ftc switch --help does not advertise --all; ran switch without --all (module range may stay selector-scoped)');
      }
    }
    if (auth.localOnly && cap.switchSupportsNoPush) switchArgs.push('--no-push');
    switchArgs.push(...extraArgs);

    const r = await this.runFtc(switchArgs, { slotDir, cwd: path.resolve(slotDir), timeoutMs: 180_000 });
    if (r.exitCode !== 0) {
      this.quarantineSlotRow(slotDir, 'ftc_switch_failed', r.stderr.slice(0, 500));
      return { ok: false, switched: false, exitCode: r.exitCode, stdout: r.stdout, stderr: r.stderr, quarantined: true, argv: r.argv, backupManifestPath: backup.manifestPath, warnings };
    }

    // Post-switch verification: marker intact and repo branch inventory recorded (not just root branch)
    const markerOk = lstatRegularFileNotSymlink(path.join(path.resolve(slotDir), '.futuclient-root'));
    if (!markerOk) {
      this.quarantineSlotRow(slotDir, 'futuclient_marker_lost', '.futuclient-root missing or symlink after switch');
      return { ok: false, quarantined: true, reasonCode: 'futuclient_marker_lost', argv: r.argv };
    }

    const repos = await scanSlotGitRepos(slotDir);
    const repoStates = repos.map((rp) => ({
      repoId: rp.repoId,
      relDir: rp.relDir,
      branch: runGitText(rp.absDir, ['symbolic-ref', '--quiet', '--short', 'HEAD'], { allowNonZero: true }) || null,
      headSha: runGitText(rp.absDir, ['rev-parse', '--verify', 'HEAD'], { allowNonZero: true }),
    }));

    return {
      ok: true,
      switched: true,
      branch: entryBranch,
      scope,
      downgradedAll,
      argv: r.argv,
      repos: repoStates,
      slotDir: path.resolve(slotDir),
      ftcWorkspaceRoot: r.argv.length >= 0 ? path.resolve(slotDir) : null,
      backupManifest: backup.manifest,
      backupManifestPath: backup.manifestPath,
      ...(backup.backupId !== undefined ? { backupId: backup.backupId } : {}),
      bundleSha256s: backup.manifest.bundleSha256s,
      warnings,
      stdout: r.stdout,
    };
  }

  async switchBranch(slotDir: string, branch: string, opts: Record<string, unknown> = {}, auth: FtcAuth = {}): Promise<Record<string, unknown>> {
    return this.prepareBaseline(slotDir, { kind: 'ftc', entryBranch: branch, ...opts } as never, { ...opts, ...auth } as FtcAuth);
  }

  async switchToBranch(slotDir: string, branch: string, opts: Record<string, unknown> = {}, auth: FtcAuth = {}): Promise<Record<string, unknown>> {
    return this.switchBranch(slotDir, branch, opts, auth);
  }

  async addModules(slotDir: string, modulesInput: string | readonly string[], auth: FtcAuth = {}, opts: { extraArgs?: string[] } = {}): Promise<Record<string, unknown>> {
    const modules = (typeof modulesInput === 'string' ? [modulesInput] : [...modulesInput]).map((m) => String(m).trim()).filter(Boolean);
    if (modules.length === 0) throw new FtcAdapterError('INVALID_INPUT', 'modules_required', 'addModules requires a non-empty module list (use addModules, never create, to add modules)');

    await this.assertSlotReadyForFtc(slotDir, auth.leaseHandle, ftcPrecheckOpts(auth));
    const cap = await this.probeCapabilities(slotDir);
    const addFlags = cap.optionFlagsByCommand.add;
    const localOnly = Boolean(auth.localOnly || auth.remoteWrites === 'local-only');

    const addArgs = ['add', ...modules];
    if (localOnly) {
      // Only pass a local-only flag confirmed in `ftc add --help`; never hard-run remote publish.
      let localFlag: string | null = null;
      if (addFlags.includes('--local-only')) localFlag = '--local-only';
      else if (addFlags.includes('--no-push')) localFlag = '--no-push';
      if (!localFlag) {
        throw new FtcAdapterError('POLICY_DENIED', POOL_REASON_CODES.REMOTE_PUBLISH_UNAUTHORIZED, 'localOnly addModules requested but ftc add --help advertises no --local-only or --no-push option');
      }
      addArgs.push(localFlag);
    } else if (auth.allowRemoteConfigPublish !== true) {
      throw new FtcAdapterError('POLICY_DENIED', POOL_REASON_CODES.REMOTE_PUBLISH_UNAUTHORIZED, 'ftc add publishes config/branch; explicit auth.allowRemoteConfigPublish=true required (or authorized localOnly with help-supported flag)');
    }

    const extra = opts.extraArgs ?? [];
    assertNoForbiddenFtcFlags(extra);
    this.assertOnlyHelpSupportedLongFlags(extra, addFlags, 'add');
    addArgs.push(...extra);

    const r = await this.runFtc(addArgs, { slotDir, cwd: path.resolve(slotDir), timeoutMs: 180_000 });
    return {
      ok: r.exitCode === 0,
      command: 'add',
      argv: r.argv,
      exitCode: r.exitCode,
      stdout: r.stdout,
      stderr: r.stderr,
      localOnly,
    };
  }

  async createRequirement(
    slotDir: string,
    specOrBranch: CreateRequirementInput | string,
    authOrModules: FtcAuth | readonly string[] = {},
    modulesOrAuth?: readonly string[] | FtcAuth,
    maybeAuth?: FtcAuth,
  ): Promise<Record<string, unknown>> {
    // Normalize overloads:
    // (slotDir, specObj, auth)
    // (slotDir, branch, fullScopeModules[], auth)
    let spec: CreateRequirementInput;
    let auth: FtcAuth;
    let fullScopeExplicit = false;

    if (typeof specOrBranch === 'string') {
      const modsFromPositional = Array.isArray(authOrModules) ? [...(authOrModules as readonly string[])] : undefined;
      const authFromThird = (!Array.isArray(authOrModules) ? (authOrModules as FtcCreateAuth) : undefined);
      const modsFromFourth = Array.isArray(modulesOrAuth) ? [...modulesOrAuth] : undefined;
      const authFromFourth = (!Array.isArray(modulesOrAuth) && modulesOrAuth ? (modulesOrAuth as FtcAuth) : undefined);
      const mods = modsFromPositional ?? modsFromFourth ?? authFromThird?.fullScopeModules ?? authFromThird?.modules;
      auth = maybeAuth ?? authFromFourth ?? authFromThird ?? {};
      spec = { branch: specOrBranch, ...(mods !== undefined ? { fullScopeModules: mods, fullScope: true } : {}) };
      fullScopeExplicit = Array.isArray(mods) && mods.length > 0;
    } else {
      spec = specOrBranch ?? ({} as CreateRequirementInput);
      auth = (Array.isArray(authOrModules) ? {} : authOrModules) as FtcAuth;
      fullScopeExplicit = Boolean(spec.fullScope || (Array.isArray(spec.fullScopeModules) && spec.fullScopeModules.length > 0));
    }

    const mods = [...(spec.fullScopeModules ?? spec.modules ?? [])];
    if (spec.purpose === 'add-modules' || !fullScopeExplicit || mods.length === 0) {
      throw new FtcAdapterError(
        'POLICY_DENIED',
        'create_full_scope_required',
        'ftc create defines/redefines FULL module scope (omitted modules may be disabled). Use addModules() to add modules, and pass fullScopeModules/fullScope=true only for new requirement creation',
      );
    }

    await this.assertSlotReadyForFtc(slotDir, auth.leaseHandle, ftcPrecheckOpts(auth));
    const cap = await this.probeCapabilities(slotDir);
    const createFlags = cap.optionFlagsByCommand.create;

    const branch = String(spec.branch ?? '').trim();
    if (!branch) throw new FtcAdapterError('INVALID_INPUT', 'branch_required', 'createRequirement requires non-empty branch name');

    const localOnly = Boolean(auth.localOnly || auth.remoteWrites === 'local-only');
    const createArgs = ['create', branch, ...mods];

    if (localOnly) {
      // NEVER hard-run create without --no-push when local-only: requires help confirmation.
      if (!cap.createSupportsNoPush || !createFlags.includes('--no-push')) {
        throw new FtcAdapterError('POLICY_DENIED', POOL_REASON_CODES.REMOTE_PUBLISH_UNAUTHORIZED, "local-only createRequirement refused: ftc create --help does not confirm '--no-push' flag");
      }
      createArgs.push('--no-push');
    } else {
      if (!(auth.allowRemoteBranchCreate === true || auth.remoteWrites === 'task-authorized')) {
        throw new FtcAdapterError('POLICY_DENIED', POOL_REASON_CODES.REMOTE_PUBLISH_UNAUTHORIZED, 'createRequirement creates remote branch and publishes config/branch; explicit authorization required (or remoteWrites: "local-only" with help-confirmed --no-push)');
      }
    }

    const extra = [...(spec.extraArgs ?? []), ...(spec.moduleArgs ?? [])];
    assertNoForbiddenFtcFlags(extra);
    this.assertOnlyHelpSupportedLongFlags(extra, createFlags, 'create');
    createArgs.push(...extra);

    const r = await this.runFtc(createArgs, { slotDir, cwd: path.resolve(slotDir), timeoutMs: 180_000 });
    return {
      ok: r.exitCode === 0,
      command: 'create',
      argv: r.argv,
      exitCode: r.exitCode,
      localOnly,
      stdout: r.stdout,
      stderr: r.stderr,
    };
  }

  private detectMergeInProgress(slotDir: string): boolean {
    const candidates = [
      path.join(slotDir, '.git', 'MERGE_HEAD'),
      path.join(slotDir, 'config', 'branch', '.git', 'MERGE_HEAD'),
    ];
    return candidates.some((p) => {
      try { return fs.existsSync(p); } catch { return false; }
    });
  }

  async mergeUpstream(
    slotDir: string,
    optsOrAuth: { branch?: string; source?: string; extraArgs?: string[]; continueInProgress?: boolean; autoStashRecovery?: string } & FtcAuth = {},
    maybeAuth?: FtcAuth,
  ): Promise<Record<string, unknown>> {
    const opts = optsOrAuth ?? {};
    const auth: FtcAuth = maybeAuth ?? opts;
    const taskId = (auth as FtcAuth & { taskId?: string }).taskId ?? 'ftc-merge';

    await this.assertSlotReadyForFtc(slotDir, auth.leaseHandle, ftcPrecheckOpts(auth));
    // Full backup BEFORE merge (protects config/branch unpushed commits produced by or present before merge).
    const backup = await this.backupSlotForFtc(slotDir, taskId);
    const cap = await this.probeCapabilities(slotDir);
    const mergeFlags = cap.optionFlagsByCommand.merge;

    const continuing = Boolean(opts.continueInProgress) || this.detectMergeInProgress(slotDir);
    const mergeArgs = ['merge'];

    if (continuing) {
      // Continue existing merge scope; never re-supply source to avoid redefining range.
      if (cap.mergeSupportsContinue) mergeArgs.push('--continue');
      // When --continue unsupported, run `ftc merge` without source (do not restart with source)
    } else {
      const source = opts.source ?? opts.branch;
      if (source) mergeArgs.push(source);
    }

    const allowForce = (auth.force === true || auth.forceAuthorized === true);
    if (opts.extraArgs) {
      assertNoForbiddenFtcFlags(opts.extraArgs);
      if (opts.extraArgs.includes('--force') && !allowForce) {
        throw new FtcAdapterError('POLICY_DENIED', 'merge_force_forbidden', 'auto --force is forbidden (would discard config/branch unpushed commits); explicit user force auth required');
      }
      this.assertOnlyHelpSupportedLongFlags(opts.extraArgs.filter((a) => a !== '--force'), mergeFlags, 'merge');
      mergeArgs.push(...opts.extraArgs.filter((a) => a !== '--force'));
    }
    if (allowForce && mergeFlags.includes('--force')) {
      mergeArgs.push('--force');
    } else if (allowForce && !mergeFlags.includes('--force')) {
      throw new FtcAdapterError('POLICY_DENIED', 'ftc_flag_unsupported', 'explicit force requested but ftc merge --help does not advertise --force');
    }

    const r = await this.runFtc(mergeArgs, { slotDir, cwd: path.resolve(slotDir), timeoutMs: 300_000 });
    if (r.exitCode === 0) {
      return { ok: true, exitCode: 0, argv: r.argv, continuing, stdout: r.stdout, stderr: r.stderr, backupId: backup.backupId ?? null, bundleSha256s: backup.manifest.bundleSha256s, backupManifestPath: backup.manifestPath };
    }

    // Non-zero merge: preserve scene, collect structured conflict repo list, suggest human Gate (never --force discard).
    const repos = await scanSlotGitRepos(slotDir);
    const conflictRepos: Array<{ repoId: string; relPath: string; absDir: string; conflictFiles: string[] }> = [];
    const conflictOutputSignal = /CONFLICT|Merge conflict/i.test(r.stderr + '\n' + r.stdout);
    for (const rp of repos) {
      const unmergedRaw = runGitText(rp.absDir, ['diff', '--name-only', '-z', '--diff-filter=U'], { allowNonZero: true });
      const unmerged = unmergedRaw ? unmergedRaw.split('\n').map((s) => s.trim()).filter(Boolean) : [];
      const porcelain = runGitText(rp.absDir, ['status', '--porcelain=v1'], { allowNonZero: true });
      const hasUnmergedStatus = porcelain.split('\n').some((l) => /^(UU|AA|DD|AU|UA|DU|UD)\s/.test(l));
      if (unmerged.length > 0 || hasUnmergedStatus || (conflictOutputSignal && rp.relDir === '.')) {
        conflictRepos.push({ repoId: rp.repoId, relPath: rp.relDir, absDir: rp.absDir, conflictFiles: unmerged });
      }
    }

    return {
      ok: false,
      exitCode: r.exitCode,
      argv: r.argv,
      reasonCode: conflictRepos.length > 0 ? 'merge_conflict_needs_human' : 'merge_failed',
      conflictRepos,
      conflicts: conflictRepos,
      keepScene: true,
      gateSuggested: true,
      stdout: r.stdout,
      stderr: r.stderr,
      backupId: backup.backupId ?? null,
      bundleSha256s: backup.manifest.bundleSha256s,
      backupManifestPath: backup.manifestPath,
    };
  }

  async merge(slotDir: string, opts: Parameters<FtcWorkspaceAdapter['mergeUpstream']>[1] = {}, auth?: FtcAuth): Promise<Record<string, unknown>> {
    return this.mergeUpstream(slotDir, opts, auth);
  }

  async continueMerge(slotDir: string, auth: FtcAuth = {}): Promise<Record<string, unknown>> {
    await this.assertSlotReadyForFtc(slotDir, auth.leaseHandle);
    const cap = await this.probeCapabilities(slotDir);
    if (!cap.mergeSupportsContinue) {
      throw new FtcAdapterError('POLICY_DENIED', 'ftc_flag_unsupported', 'ftc merge --help does not advertise --continue; refusing to restart merge with source');
    }
    const r = await this.runFtc(['merge', '--continue'], { slotDir, cwd: path.resolve(slotDir), timeoutMs: 300_000 });
    return { ok: r.exitCode === 0, exitCode: r.exitCode, argv: r.argv, stdout: r.stdout, stderr: r.stderr };
  }

  /** Read-only query wrapper that enforces FTC_PLAIN / stdin ignore and --json when advertised (queries never touch auto_stash). */
  async query(slotDir: string, subcommand: string, extraArgs: readonly string[] = []): Promise<Record<string, unknown>> {
    await assertSlotReadyForFtc(slotDir, undefined, { skipAutoStashCheck: true });
    const cap = await this.probeCapabilities(slotDir);
    const flags = subcommand === 'switch' ? cap.optionFlagsByCommand.switch : subcommand === 'add' ? cap.optionFlagsByCommand.add : subcommand === 'create' ? cap.optionFlagsByCommand.create : cap.optionFlagsByCommand.wrapper;
    const argv = [subcommand, ...extraArgs];
    const useJson = cap.supportsJson && flags.includes('--json') && !extraArgs.includes('--json');
    if (useJson) argv.push('--json');
    assertNoForbiddenFtcFlags(argv);
    const r = await this.runFtc(argv, { slotDir, cwd: path.resolve(slotDir), timeoutMs: 10_000 });
    let parsed: unknown;
    if (r.exitCode === 0 && useJson) {
      try { parsed = JSON.parse(r.stdout); } catch { parsed = undefined; }
    }
    return { ok: r.exitCode === 0, exitCode: r.exitCode, timedOut: r.timedOut, argv: r.argv, stdout: r.stdout, stderr: r.stderr, ...(parsed !== undefined ? { json: parsed } : {}) };
  }

}
