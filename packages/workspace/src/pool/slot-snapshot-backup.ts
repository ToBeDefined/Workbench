import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawnSync } from 'node:child_process';
import type { ArtifactStore, PutArtifactOptions } from '@wb/artifacts/cas';
import { POOL_REASON_CODES } from '@wb/contracts/pool';
import { isSameOrDescendant, canonicalRealpath } from './path-guards.js';
import { scanGitRepos } from '../multi/repo-inventory.js';
import { computeTreeHash } from '../tree.js';

export type PoolCasLike = Partial<Pick<ArtifactStore, 'putStream' | 'readSlice' | 'getArtifactAbsPath'>> & {
  put?: (...args: never[]) => unknown;
  get?: (...args: never[]) => unknown;
};

export const POOL_SCAN_EXCLUDE_DIRS = ['.ftc', '.repo_cache', '.repo', '.git'];
export const PROTECTED_CACHE_TOP_DIRS = new Set(['Pods', 'build', '.gradle', 'DerivedData', 'node_modules']);

export interface UntrackedBackupItem {
  relPath: string;
  sizeBytes: number;
  sha256?: string;
  archived: boolean;
}

export interface RepoBackupManifest {
  repoId: string;
  relPath: string;
  absDir: string;
  branchName: string | null;
  headSha: string;
  baseCommit: string | null;
  needsBundle: boolean;
  bundleSha256?: string;
  bundleVerified: boolean;
  prerequisiteShas: string[];
  diffSha256?: string;
  hasDiff: boolean;
  changedTrackedPaths: string[];
  untracked: UntrackedBackupItem[];
  skippedUnarchived: string[];
}

export interface BackupManifest {
  version: 1;
  taskId: string;
  slotDir: string;
  createdAt: number;
  backupKind: 'release' | 'acquire-pre' | 'quarantine' | 'manual';
  repos: RepoBackupManifest[];
  bundleSha256s: string[];
  diffSha256s: string[];
  baselineUntracked: Record<string, string[]>;
}

export interface BackupSlotOptions {
  cas?: PoolCasLike;
  now?: () => number;
  maxUntrackedFileBytes?: number;
  baselineUntracked?: Record<string, string[]>;
  backupKind?: BackupManifest['backupKind'];
}

export function sha256HexOf(buf: Buffer | string): string {
  return crypto.createHash('sha256').update(buf).digest('hex');
}

export function isSafeRepoRelPath(rel: string): boolean {
  if (!rel || rel.includes('\0') || rel.includes('\\') || rel.startsWith('/')) return false;
  const parts = rel.split('/');
  return parts.every((p) => p.length > 0 && p !== '.' && p !== '..' && p !== '.git');
}

function gitBaseEnv(): Record<string, string> {
  const env: Record<string, string> = {};
  for (const k of ['PATH', 'HOME', 'TMPDIR', 'USER', 'LANG', 'SSH_AUTH_SOCK']) {
    const v = process.env[k];
    if (v !== undefined) env[k] = v;
  }
  env.GIT_CONFIG_NOSYSTEM = '1';
  env.GIT_TERMINAL_PROMPT = '0';
  env.GIT_PAGER = 'cat';
  env.LC_ALL = 'C';
  return env;
}

export interface GitRunOpts {
  allowNonZero?: boolean;
  input?: Buffer | string;
  timeoutMs?: number;
  env?: Record<string, string>;
}

export interface GitBufferResult {
  exitCode: number;
  stdout: Buffer;
  stderr: string;
}

export function runGitBuffer(cwd: string, args: readonly string[], opts: GitRunOpts = {}): GitBufferResult {
  const r = spawnSync('git', ['-c', 'core.quotepath=false', '-c', 'core.hooksPath=/dev/null', ...args], {
    cwd,
    env: { ...gitBaseEnv(), ...opts.env },
    stdio: [opts.input !== undefined ? 'pipe' : 'ignore', 'pipe', 'pipe'],
    ...(opts.input !== undefined ? { input: opts.input } : {}),
    maxBuffer: 128 * 1024 * 1024,
    timeout: opts.timeoutMs ?? 60_000,
  });
  const exitCode = r.status ?? (r.error ? 1 : 0);
  if (exitCode !== 0 && !opts.allowNonZero) {
    const err = new Error(`git ${args.join(' ')} failed (${exitCode}) in ${cwd}: ${r.stderr ? String(r.stderr).slice(0, 600) : String(r.error?.message ?? '')}`);
    (err as Error & { exitCode?: number }).exitCode = exitCode;
    throw err;
  }
  return {
    exitCode,
    stdout: Buffer.isBuffer(r.stdout) ? r.stdout : Buffer.from(r.stdout ?? ''),
    stderr: r.stderr ? String(r.stderr) : '',
  };
}

export function runGitText(cwd: string, args: readonly string[], opts: GitRunOpts = {}): string {
  return runGitBuffer(cwd, args, opts).stdout.toString('utf8').trim();
}

export async function casPutBytes(cas: PoolCasLike, data: Buffer, mimeType = 'application/octet-stream'): Promise<{ sha256: string; bytes: number }> {
  if (typeof cas.putStream === 'function') {
    const putOpts: PutArtifactOptions = { mimeType };
    const r = await cas.putStream(data, putOpts);
    return { sha256: r.sha256, bytes: r.bytes ?? data.length };
  }
  if (typeof cas.put === 'function') {
    const putFn = cas.put as unknown as (data: Buffer, opts?: { mimeType?: string }) => unknown;
    const r = (await putFn(data, { mimeType })) as string | { sha256: string; bytes?: number };
    if (typeof r === 'string') return { sha256: r, bytes: data.length };
    return { sha256: r.sha256, bytes: r.bytes ?? data.length };
  }
  throw new Error('Pool CAS adapter lacks putStream and put');
}

export async function readCasBytes(cas: PoolCasLike, sha256: string): Promise<Buffer> {
  if (typeof cas.getArtifactAbsPath === 'function') {
    const abs = cas.getArtifactAbsPath(sha256);
    if (fs.existsSync(abs)) return fs.readFileSync(abs);
  }
  if (typeof cas.readSlice === 'function') {
    const chunks: Buffer[] = [];
    let offset = 0;
    for (let i = 0; i < 4096; i++) {
      const slice = cas.readSlice({ sha256, byteOffset: offset, byteLength: 1024 * 1024 });
      const buf = slice.base64 !== undefined
        ? Buffer.from(slice.base64, 'base64')
        : Buffer.from(slice.text ?? '', 'utf8');
      if (buf.length > 0) chunks.push(buf);
      offset += slice.bytesRead > 0 ? slice.bytesRead : buf.length;
      if (!slice.truncated || slice.bytesRead === 0) break;
    }
    return Buffer.concat(chunks);
  }
  if (typeof cas.get === 'function') {
    const getFn = cas.get as unknown as (sha: string) => unknown;
    const r = (await getFn(sha256)) as Buffer | string | Uint8Array;
    return Buffer.isBuffer(r) ? r : Buffer.from(r);
  }
  throw new Error('Pool CAS adapter lacks readSlice and get');
}

export interface SlotGitRepoInfo {
  repoId: string;
  relDir: string;
  absDir: string;
  branchName: string | null;
}

export async function scanSlotGitRepos(slotDir: string): Promise<SlotGitRepoInfo[]> {
  const slotReal = canonicalRealpath(slotDir);
  const entries = await scanGitRepos(slotReal, { exclude: [...POOL_SCAN_EXCLUDE_DIRS], maxDepth: 8, maxDirs: 20_000 });
  const out: SlotGitRepoInfo[] = [];
  for (const e of entries) {
    const absDir = canonicalRealpath(e.originalRoot);
    if (!isSameOrDescendant(absDir, slotReal)) continue;
    const relDirRaw = path.relative(slotReal, absDir).split(path.sep).join('/');
    const relDir = relDirRaw === '' ? '.' : relDirRaw;
    let branchName: string | null = null;
    try {
      const b = runGitText(absDir, ['symbolic-ref', '--quiet', '--short', 'HEAD'], { allowNonZero: true });
      branchName = b.length > 0 ? b : null;
    } catch {
      branchName = null;
    }
    out.push({
      repoId: relDir === '.' ? 'root' : relDir,
      relDir,
      absDir,
      branchName,
    });
  }
  out.sort((a, b) => a.relDir.localeCompare(b.relDir));
  return out;
}

export function resolveGitCommonDirReal(repoDir: string): string {
  const raw = runGitText(repoDir, ['rev-parse', '--git-common-dir']);
  const abs = path.isAbsolute(raw) ? raw : path.resolve(repoDir, raw);
  return canonicalRealpath(abs);
}

export function assertGitCommonInsideSlot(repoDir: string, slotDir: string): string {
  const slotReal = canonicalRealpath(slotDir);
  const gitCommonReal = resolveGitCommonDirReal(repoDir);
  if (gitCommonReal === slotReal || !isSameOrDescendant(gitCommonReal, slotReal)) {
    const err = new Error(`Repository ${repoDir} git common dir ${gitCommonReal} is outside slot ${slotReal}; refusing slot cleanup/restore`) as Error & { code: string; domainCode: string; reasonCode: string; details: Record<string, unknown> };
    err.code = 'INFRA_ERROR';
    err.domainCode = 'INFRA_ERROR';
    err.reasonCode = POOL_REASON_CODES.GITDIR_OUTSIDE_SLOT;
    err.details = { repoDir, gitCommonDir: gitCommonReal, slotDir: slotReal };
    throw err;
  }
  return gitCommonReal;
}

export function listUnpushedCommitShas(repoDir: string): string[] {
  const out = runGitText(repoDir, ['rev-list', 'HEAD', '--not', '--remotes'], { allowNonZero: true });
  return out ? out.split('\n').map((s) => s.trim()).filter((s) => /^[0-9a-f]{7,40}$/i.test(s)) : [];
}

export function hasRemoteTrackingRefs(repoDir: string): boolean {
  const out = runGitText(repoDir, ['for-each-ref', '--count=1', '--format=%(refname)', 'refs/remotes'], { allowNonZero: true });
  return out.length > 0;
}

export function listUntrackedNonIgnoredFiles(repoDir: string): string[] {
  const raw = runGitBuffer(repoDir, ['ls-files', '--others', '--exclude-standard', '-z']).stdout.toString('utf8');
  return raw
    .split('\0')
    .map((s) => s.trim())
    .filter((s) => {
      if (!s || !isSafeRepoRelPath(s)) return false;
      const top = s.split('/')[0]!;
      return !PROTECTED_CACHE_TOP_DIRS.has(top) && top !== '.ftc';
    });
}

function isWorkingTreeCleanForAdmit(repoDir: string): boolean {
  const out = runGitBuffer(repoDir, ['status', '--porcelain=v1', '--untracked-files=all']).stdout.toString('utf8').trim();
  return out.length === 0;
}

export { isWorkingTreeCleanForAdmit };

export function computeRepoTreeHash(repoDir: string): Promise<string> {
  return computeTreeHash(repoDir);
}

export function listChangedTrackedPaths(repoDir: string, baselineTreeHash: string): string[] {
  const a = runGitBuffer(repoDir, ['diff', '--name-only', '-z', baselineTreeHash], { allowNonZero: true }).stdout.toString('utf8');
  const b = runGitBuffer(repoDir, ['diff', '--cached', '--name-only', '-z', baselineTreeHash], { allowNonZero: true }).stdout.toString('utf8');
  const set = new Set<string>();
  for (const chunk of [a, b]) {
    for (const p of chunk.split('\0')) {
      if (p && isSafeRepoRelPath(p)) set.add(p);
    }
  }
  return [...set].sort();
}

export async function backupSlotState(
  slotDir: string,
  taskId: string,
  casArg: PoolCasLike,
  options: BackupSlotOptions = {},
): Promise<BackupManifest> {
  const slotReal = canonicalRealpath(slotDir);
  const now = options.now ? options.now() : Date.now();
  const maxUntrackedBytes = options.maxUntrackedFileBytes ?? 8 * 1024 * 1024;
  const reposInfo = await scanSlotGitRepos(slotReal);
  const repos: RepoBackupManifest[] = [];

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-pool-bak-'));
  try {
    fs.chmodSync(tmpDir, 0o700);
    for (const r of reposInfo) {
      // 1. gitCommonDir must strictly live inside slot (prevents shared-index corruption via external gitdir pointer)
      assertGitCommonInsideSlot(r.absDir, slotReal);

      const headSha = runGitText(r.absDir, ['rev-parse', '--verify', 'HEAD'], { allowNonZero: true }) || 'unborn';
      let baseCommit: string | null = null;
      if (r.branchName) {
        const remoteHead = runGitText(r.absDir, ['rev-parse', '--verify', `refs/remotes/origin/${r.branchName}`], { allowNonZero: true });
        if (remoteHead) baseCommit = remoteHead;
      }
      if (!baseCommit && headSha !== 'unborn') {
        const originHead = runGitText(r.absDir, ['rev-parse', '--verify', 'origin/HEAD'], { allowNonZero: true });
        if (originHead) baseCommit = originHead;
      }

      // 2. Incremental bundle ONLY when unpushed commits exist relative to --remotes.
      const unpushed = headSha !== 'unborn' ? listUnpushedCommitShas(r.absDir) : [];
      let needsBundle = unpushed.length > 0;
      let bundleSha256: string | undefined;
      let bundleVerified = false;
      let prerequisiteShas: string[] = [];

      if (needsBundle) {
        const bundleFile = path.join(tmpDir, `${r.repoId.replace(/[^A-Za-z0-9_.-]/g, '_')}-${Date.now()}.bundle`);
        runGitBuffer(r.absDir, ['bundle', 'create', bundleFile, 'HEAD', '--not', '--remotes'], { timeoutMs: 120_000 });
        const verify = runGitBuffer(r.absDir, ['bundle', 'verify', bundleFile], { allowNonZero: true });
        if (verify.exitCode !== 0) {
          throw new Error(`git bundle verify failed for ${r.repoId}: ${verify.stderr.slice(0, 300)}`);
        }
        bundleVerified = true;
        const boundary = runGitText(r.absDir, ['rev-list', '--boundary', 'HEAD', '--not', '--remotes'], { allowNonZero: true });
        prerequisiteShas = boundary
          .split('\n')
          .filter((l) => l.startsWith('-'))
          .map((l) => l.slice(1).trim())
          .filter((s) => /^[0-9a-f]{40}$/i.test(s));
        if (!baseCommit && prerequisiteShas.length > 0) baseCommit = prerequisiteShas[0]!;
        const bundleBytes = fs.readFileSync(bundleFile);
        const putBundle = await casPutBytes(casArg, bundleBytes, 'application/octet-stream');
        bundleSha256 = putBundle.sha256;
        try { fs.unlinkSync(bundleFile); } catch {}
      } else {
        needsBundle = false;
      }

      // 3. Binary diff HEAD -> CAS
      const diffBuf = runGitBuffer(r.absDir, ['diff', '--binary', 'HEAD'], { allowNonZero: true }).stdout;
      let diffSha256: string | undefined;
      if (diffBuf.length > 0) {
        const putDiff = await casPutBytes(casArg, diffBuf, 'application/octet-stream');
        diffSha256 = putDiff.sha256;
      }
      const changedTrackedPaths = runGitBuffer(r.absDir, ['diff', '--name-only', '-z', 'HEAD'], { allowNonZero: true })
        .stdout.toString('utf8').split('\0').map((s) => s.trim()).filter((s) => s && isSafeRepoRelPath(s));
      const stagedNames = runGitBuffer(r.absDir, ['diff', '--cached', '--name-only', '-z', 'HEAD'], { allowNonZero: true })
        .stdout.toString('utf8').split('\0').map((s) => s.trim()).filter((s) => s && isSafeRepoRelPath(s));
      for (const p of stagedNames) if (!changedTrackedPaths.includes(p)) changedTrackedPaths.push(p);
      changedTrackedPaths.sort();

      // 4. Untracked non-ignored file listing + small-file CAS archive (never follow symlinks/directories)
      const untracked: UntrackedBackupItem[] = [];
      const skippedUnarchived: string[] = [];
      for (const rel of listUntrackedNonIgnoredFiles(r.absDir)) {
        const full = path.join(r.absDir, rel);
        let lst: fs.Stats;
        try { lst = fs.lstatSync(full); } catch {
          skippedUnarchived.push(rel);
          continue;
        }
        if (!lst.isFile() || lst.isSymbolicLink()) {
          skippedUnarchived.push(rel);
          untracked.push({ relPath: rel, sizeBytes: lst.size, archived: false });
          continue;
        }
        if (lst.size > maxUntrackedBytes) {
          skippedUnarchived.push(rel);
          untracked.push({ relPath: rel, sizeBytes: lst.size, archived: false });
          continue;
        }
        try {
          const bytes = fs.readFileSync(full);
          const put = await casPutBytes(casArg, bytes, 'application/octet-stream');
          untracked.push({ relPath: rel, sizeBytes: bytes.length, sha256: put.sha256, archived: true });
        } catch {
          skippedUnarchived.push(rel);
          untracked.push({ relPath: rel, sizeBytes: lst.size, archived: false });
        }
      }

      const item: RepoBackupManifest = {
        repoId: r.repoId,
        relPath: r.relDir,
        absDir: r.absDir,
        branchName: r.branchName,
        headSha,
        baseCommit,
        needsBundle,
        ...(bundleSha256 !== undefined ? { bundleSha256 } : {}),
        bundleVerified,
        prerequisiteShas,
        ...(diffSha256 !== undefined ? { diffSha256 } : {}),
        hasDiff: diffBuf.length > 0,
        changedTrackedPaths,
        untracked,
        skippedUnarchived,
      };
      repos.push(item);
    }
  } finally {
    // Clean ONLY our own mkdtemp scratch dir in os.tmpdir(); never touch slot directories recursively.
    if (path.basename(tmpDir).startsWith('wb-pool-bak-') && path.dirname(tmpDir) === path.resolve(os.tmpdir())) {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  }

  const bundleSha256s = repos.map((r) => r.bundleSha256).filter((s): s is string => typeof s === 'string');
  const diffSha256s = repos.map((r) => r.diffSha256).filter((s): s is string => typeof s === 'string');
  return {
    version: 1,
    taskId,
    slotDir: slotReal,
    createdAt: now,
    backupKind: options.backupKind ?? 'manual',
    repos,
    bundleSha256s,
    diffSha256s,
    baselineUntracked: options.baselineUntracked ?? {},
  };
}
