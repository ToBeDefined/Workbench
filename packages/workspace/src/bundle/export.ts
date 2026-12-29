import fs from 'node:fs';
import fsp from 'node:fs/promises';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { runGit, resolveCommitSha } from '../git.js';
import { computeTreeHash } from '../tree.js';
import { BundleArchiveError, encodeUstarHeader, splitUstarPath } from './archive.js';

export interface BundleLimits {
  maxFileBytes: number;
  maxTotalBytes: number;
  maxFiles: number;
}

export const DEFAULT_BUNDLE_LIMITS: BundleLimits = {
  maxFileBytes: 256 * 1024 * 1024,
  maxTotalBytes: 2 * 1024 * 1024 * 1024,
  maxFiles: 50_000,
};

export interface BundleManifestFile {
  path: string;
  mode: number;
  sizeBytes: number;
  sha256: string;
  kind: 'file';
}

export interface WorkspaceBundleManifest {
  schemaVersion: 1;
  baseCommitSha: string;
  headCommitSha: string;
  branchName: string;
  files: BundleManifestFile[];
  treeHash: string;
  createdAt: number;
  commitsBundleFile?: string;
}

export interface ExportWorkspaceBundleOptions {
  worktreeRoot: string;
  baseRef: string;
  outDir: string;
  limits?: Partial<BundleLimits> | undefined;
  excludePatterns?: ReadonlyArray<string | RegExp> | undefined;
  limiter?: import('../limiter.js').GitLimiter | undefined;
}

const ALWAYS_EXCLUDED_SEGMENTS = new Set(['.git', 'node_modules', '.workbench', '.workbench-local']);

export function isExcludedBundlePath(relPath: string, excludePatterns?: ReadonlyArray<string | RegExp>): boolean {
  const segments = relPath.split('/');
  if (segments.some((s) => ALWAYS_EXCLUDED_SEGMENTS.has(s))) return true;
  for (const pattern of excludePatterns ?? []) {
    if (typeof pattern === 'string') {
      if (pattern.length > 0 && (relPath.includes(pattern) || segments.includes(pattern))) return true;
    } else if (pattern instanceof RegExp) {
      if (pattern.test(relPath)) return true;
    }
  }
  return false;
}

export function resolveBundleLimits(input?: Partial<BundleLimits>): BundleLimits {
  return {
    maxFileBytes: Math.max(1, Math.floor(input?.maxFileBytes ?? DEFAULT_BUNDLE_LIMITS.maxFileBytes)),
    maxTotalBytes: Math.max(1, Math.floor(input?.maxTotalBytes ?? DEFAULT_BUNDLE_LIMITS.maxTotalBytes)),
    maxFiles: Math.max(1, Math.floor(input?.maxFiles ?? DEFAULT_BUNDLE_LIMITS.maxFiles)),
  };
}

async function hashFileContents(absPath: string): Promise<{ sha256: string; sizeBytes: number }> {
  const hash = createHash('sha256');
  let sizeBytes = 0;
  await new Promise<void>((resolve, reject) => {
    const stream = fs.createReadStream(absPath, { highWaterMark: 256 * 1024 });
    stream.on('data', (chunk: Buffer | string) => {
      const buf = typeof chunk === 'string' ? Buffer.from(chunk) : chunk;
      sizeBytes += buf.byteLength;
      hash.update(buf);
    });
    stream.on('error', reject);
    stream.on('end', () => resolve());
  });
  return { sha256: hash.digest('hex'), sizeBytes };
}

export async function exportWorkspaceBundle(options: ExportWorkspaceBundleOptions): Promise<{
  archivePath: string;
  manifestPath: string;
  commitsBundlePath: string;
  treeHash: string;
  manifest: WorkspaceBundleManifest;
}> {
  const worktreeRoot = path.resolve(options.worktreeRoot);
  const outDir = path.resolve(options.outDir);
  const limits = resolveBundleLimits(options.limits);
  const limiter = options.limiter;

  await fsp.mkdir(outDir, { recursive: true, mode: 0o700 });
  const gitEnv = { GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' };

  const headRes = await runGit(['rev-parse', '--verify', 'HEAD'], { cwd: worktreeRoot, env: gitEnv, ...(limiter ? { limiter } : {}), allowNonZero: true });
  const hasCommits = headRes.exitCode === 0;
  const headCommitSha = hasCommits ? await resolveCommitSha(worktreeRoot, 'HEAD', limiter ? { limiter } : {}) : '';

  let baseCommitSha = headCommitSha;
  if (options.baseRef) {
    const baseRes = await runGit(['rev-parse', '--verify', options.baseRef], { cwd: worktreeRoot, env: gitEnv, ...(limiter ? { limiter } : {}), allowNonZero: true });
    if (baseRes.exitCode === 0) baseCommitSha = await resolveCommitSha(worktreeRoot, options.baseRef, limiter ? { limiter } : {});
  }

  const branchRes = await runGit(['symbolic-ref', '--short', '-q', 'HEAD'], { cwd: worktreeRoot, env: gitEnv, ...(limiter ? { limiter } : {}), allowNonZero: true });
  const branchName = branchRes.exitCode === 0 && branchRes.stdout.trim() ? branchRes.stdout.trim() : 'HEAD';

  const lsRes = await runGit(['ls-files', '--cached', '--others', '--exclude-standard', '-z'], {
    cwd: worktreeRoot,
    env: gitEnv,
    ...(limiter ? { limiter } : {}),
    maxOutputBytes: 64 * 1024 * 1024,
  });
  const rawPaths = lsRes.stdout.length === 0 ? [] : lsRes.stdout.split('\0').filter((p) => p.length > 0);

  const candidatePaths = Array.from(new Set(rawPaths))
    .filter((p) => !isExcludedBundlePath(p, options.excludePatterns))
    .sort((a, b) => Buffer.compare(Buffer.from(a, 'utf8'), Buffer.from(b, 'utf8')));

  if (candidatePaths.length > limits.maxFiles) {
    throw new BundleArchiveError('MAX_FILES_EXCEEDED', `workspace file count ${candidatePaths.length} exceeds maxFiles ${limits.maxFiles}`);
  }

  const files: BundleManifestFile[] = [];
  let totalBytes = 0;
  const rootReal = fs.realpathSync(worktreeRoot);

  for (const rel of candidatePaths) {
    splitUstarPath(rel); // validates path & length up-front, fails explicitly if unsplittable
    const abs = path.resolve(rootReal, rel);
    if (abs !== rootReal && !abs.startsWith(rootReal + path.sep)) {
      throw new BundleArchiveError('UNSAFE_WORKSPACE_PATH', `workspace path escapes root: ${rel}`);
    }
    let st: fs.Stats;
    try {
      st = fs.lstatSync(abs);
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === 'ENOENT') continue; // deleted tracked file
      throw err;
    }
    if (st.isSymbolicLink()) {
      throw new BundleArchiveError('UNSUPPORTED_SYMLINK', `workspace symlinks are not portable in WorkspaceBundle: ${rel}`);
    }
    if (!st.isFile()) continue;
    if (st.size > limits.maxFileBytes) {
      throw new BundleArchiveError('MAX_FILE_BYTES_EXCEEDED', `file ${rel} (${st.size} bytes) exceeds maxFileBytes ${limits.maxFileBytes}`);
    }
    totalBytes += st.size;
    if (totalBytes > limits.maxTotalBytes) {
      throw new BundleArchiveError('MAX_TOTAL_BYTES_EXCEEDED', `total bundle bytes exceed maxTotalBytes ${limits.maxTotalBytes}`);
    }
    const { sha256, sizeBytes } = await hashFileContents(abs);
    files.push({
      path: rel,
      mode: (st.mode & 0o111) !== 0 ? 0o755 : 0o644,
      sizeBytes,
      sha256,
      kind: 'file',
    });
  }

  // Deterministic tar stream written directly to disk file-by-file (no whole-archive buffering).
  const archivePath = path.join(outDir, 'files.tar');
  const outFd = await fsp.open(archivePath, 'w', 0o600);
  try {
    const writeBuf = async (buf: Uint8Array) => {
      let off = 0;
      while (off < buf.byteLength) {
        const r = await outFd.write(buf, off, buf.byteLength - off, null);
        off += r.bytesWritten;
      }
    };

    for (const entry of files) {
      const header = encodeUstarHeader({ path: entry.path, size: entry.sizeBytes, mode: entry.mode, typeflag: '0' });
      await writeBuf(header);
      const abs = path.join(rootReal, entry.path);
      for await (const chunk of fs.createReadStream(abs, { highWaterMark: 256 * 1024 })) {
        await writeBuf(chunk as Buffer);
      }
      const pad = (512 - (entry.sizeBytes % 512)) % 512;
      if (pad > 0) await writeBuf(Buffer.alloc(pad, 0));
    }
    await writeBuf(Buffer.alloc(1024, 0));
  } finally {
    await outFd.close();
  }

  const commitsBundlePath = path.join(outDir, 'commits.bundle');
  if (hasCommits) {
    await runGit(['bundle', 'create', commitsBundlePath, 'HEAD'], {
      cwd: worktreeRoot,
      env: gitEnv,
      ...(limiter ? { limiter } : {}),
      disableHooks: true,
      maxOutputBytes: 16 * 1024 * 1024,
    });
  }

  const treeHash = await computeTreeHash(worktreeRoot, limiter ? { limiter } : {});

  const manifest: WorkspaceBundleManifest = {
    schemaVersion: 1,
    baseCommitSha,
    headCommitSha,
    branchName,
    files,
    treeHash,
    createdAt: Date.now(),
    ...(hasCommits ? { commitsBundleFile: 'commits.bundle' } : {}),
  };

  const manifestPath = path.join(outDir, 'manifest.json');
  await fsp.writeFile(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, { mode: 0o600 });

  return { archivePath, manifestPath, commitsBundlePath, treeHash, manifest };
}
