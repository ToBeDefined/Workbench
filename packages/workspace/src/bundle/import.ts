import fs from 'node:fs';
import fsp from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { runGit } from '../git.js';
import { computeTreeHash } from '../tree.js';
import { BundleArchiveError, parseTarStream } from './archive.js';
import { DEFAULT_BUNDLE_LIMITS, resolveBundleLimits, type BundleLimits, type WorkspaceBundleManifest } from './export.js';

export const HARD_BUNDLE_CAPS: BundleLimits = {
  maxFileBytes: 1024 * 1024 * 1024,
  maxTotalBytes: 4 * 1024 * 1024 * 1024,
  maxFiles: 200_000,
};

export interface ImportWorkspaceBundleOptions {
  archivePath: string;
  manifestPath: string;
  targetDir: string;
  limits?: Partial<BundleLimits> | undefined;
  verifyTreeHash?: boolean | undefined;
  allowedWorkspaceRoots?: ReadonlyArray<string> | undefined;
}

function clampLimits(input?: Partial<BundleLimits>): BundleLimits {
  const resolved = resolveBundleLimits(input ?? DEFAULT_BUNDLE_LIMITS);
  return {
    maxFileBytes: Math.min(resolved.maxFileBytes, HARD_BUNDLE_CAPS.maxFileBytes),
    maxTotalBytes: Math.min(resolved.maxTotalBytes, HARD_BUNDLE_CAPS.maxTotalBytes),
    maxFiles: Math.min(resolved.maxFiles, HARD_BUNDLE_CAPS.maxFiles),
  };
}

export function assertSafeArchiveRelativePath(relPath: string): string {
  if (typeof relPath !== 'string' || relPath.length === 0) {
    throw new BundleArchiveError('UNSAFE_PATH', 'empty archive entry path');
  }
  if (relPath.includes('\0')) throw new BundleArchiveError('UNSAFE_PATH', `NUL byte in archive path: ${JSON.stringify(relPath)}`);
  if (relPath.includes('\\')) throw new BundleArchiveError('UNSAFE_PATH', `backslash forbidden in archive path: ${relPath}`);
  if (relPath.startsWith('/')) throw new BundleArchiveError('UNSAFE_PATH', `absolute archive path forbidden: ${relPath}`);
  if (/^[A-Za-z]:/.test(relPath)) throw new BundleArchiveError('UNSAFE_PATH', `Windows drive letter path forbidden: ${relPath}`);
  if (relPath.startsWith('~')) throw new BundleArchiveError('UNSAFE_PATH', `home-relative archive path forbidden: ${relPath}`);

  const segments = relPath.split('/');
  for (const seg of segments) {
    if (seg === '' || seg === '.' || seg === '..') {
      throw new BundleArchiveError('UNSAFE_PATH', `forbidden path segment '${seg}' in archive path: ${relPath}`);
    }
    if (seg === '.git') {
      throw new BundleArchiveError('UNSAFE_PATH', `.git segment forbidden in archive path: ${relPath}`);
    }
  }
  return segments.join('/');
}

function isSubpathOrEqual(rootReal: string, candidateReal: string): boolean {
  return candidateReal === rootReal || candidateReal.startsWith(rootReal + path.sep);
}

async function validateManifest(manifestPath: string): Promise<WorkspaceBundleManifest> {
  const st = await fsp.stat(manifestPath);
  if (!st.isFile() || st.size > 64 * 1024 * 1024) {
    throw new BundleArchiveError('INVALID_MANIFEST', 'manifest file invalid or too large');
  }
  const parsed = JSON.parse(await fsp.readFile(manifestPath, 'utf8')) as Record<string, unknown>;
  if (!parsed || typeof parsed !== 'object' || parsed.schemaVersion !== 1 || !Array.isArray(parsed.files) || typeof parsed.treeHash !== 'string') {
    throw new BundleArchiveError('INVALID_MANIFEST', 'manifest schemaVersion/files/treeHash invalid');
  }
  const files = parsed.files as Array<Record<string, unknown>>;
  for (const f of files) {
    if (!f || typeof f !== 'object' || typeof f.path !== 'string' || f.kind !== 'file'
      || typeof f.sizeBytes !== 'number' || !Number.isInteger(f.sizeBytes) || f.sizeBytes < 0
      || typeof f.sha256 !== 'string' || f.sha256.length === 0) {
      throw new BundleArchiveError('INVALID_MANIFEST', 'manifest contains malformed file entry');
    }
  }
  return parsed as unknown as WorkspaceBundleManifest;
}

export async function importWorkspaceBundle(options: ImportWorkspaceBundleOptions): Promise<{
  targetDir: string;
  treeHash: string;
  fileCount: number;
  manifest: WorkspaceBundleManifest;
}> {
  const limits = clampLimits(options.limits);
  const manifest = await validateManifest(options.manifestPath);
  const verifyTreeHash = options.verifyTreeHash !== false;

  const manifestByPath = new Map<string, WorkspaceBundleManifest['files'][number]>();
  for (const f of manifest.files) {
    const safeRel = assertSafeArchiveRelativePath(f.path);
    if (manifestByPath.has(safeRel)) {
      throw new BundleArchiveError('INVALID_MANIFEST', `duplicate path in manifest: ${safeRel}`);
    }
    manifestByPath.set(safeRel, f);
  }
  if (manifest.files.length > limits.maxFiles) {
    throw new BundleArchiveError('MAX_FILES_EXCEEDED', `manifest declares ${manifest.files.length} files > maxFiles ${limits.maxFiles}`);
  }

  const absTarget = path.resolve(options.targetDir);
  const forbiddenRoots = new Set([
    '/',
    os.homedir(),
    path.join(os.homedir(), '.ssh'),
    path.join(os.homedir(), '.workbench'),
    '/etc', '/private/etc', '/usr', '/bin', '/sbin', '/var', '/System', '/Library', '/Applications', '/tmp', os.tmpdir(),
  ].map((p) => { try { return fs.realpathSync(p); } catch { return path.resolve(p); } }));

  // Validate parent realpath containment before creating targetDir.
  const parentAbs = path.dirname(absTarget);
  let parentReal: string;
  try {
    parentReal = fs.realpathSync(parentAbs);
  } catch {
    throw new BundleArchiveError('TARGET_PARENT_INVALID', `target parent directory does not exist: ${parentAbs}`);
  }
  const provisionalTargetReal = path.join(parentReal, path.basename(absTarget));

  if (options.allowedWorkspaceRoots && options.allowedWorkspaceRoots.length > 0) {
    const allowedReals = options.allowedWorkspaceRoots.map((r) => fs.realpathSync(r));
    if (!allowedReals.some((rootReal) => isSubpathOrEqual(rootReal, provisionalTargetReal) && provisionalTargetReal !== rootReal)) {
      throw new BundleArchiveError('TARGET_OUTSIDE_WORKSPACE_ROOTS', `targetDir ${provisionalTargetReal} is not inside registered allowedWorkspaceRoots`);
    }
  } else {
    if (forbiddenRoots.has(provisionalTargetReal)) {
      throw new BundleArchiveError('TARGET_FORBIDDEN_DIRECTORY', `refusing to import bundle into sensitive directory ${provisionalTargetReal}`);
    }
  }

  const targetExistedBefore = fs.existsSync(absTarget);
  if (targetExistedBefore) {
    const lst = fs.lstatSync(absTarget);
    if (lst.isSymbolicLink() || !lst.isDirectory()) {
      throw new BundleArchiveError('TARGET_INVALID', 'targetDir must be a real directory, not a symlink or file');
    }
    if (fs.readdirSync(absTarget).length > 0) {
      throw new BundleArchiveError('TARGET_NOT_EMPTY', 'targetDir must be empty or not exist before import');
    }
  } else {
    fs.mkdirSync(absTarget, { recursive: true, mode: 0o700 });
    fs.chmodSync(absTarget, 0o700);
  }

  const targetReal = fs.realpathSync(absTarget);
  if (options.allowedWorkspaceRoots && options.allowedWorkspaceRoots.length > 0) {
    const allowedReals = options.allowedWorkspaceRoots.map((r) => fs.realpathSync(r));
    if (!allowedReals.some((rootReal) => isSubpathOrEqual(rootReal, targetReal) && targetReal !== rootReal)) {
      throw new BundleArchiveError('TARGET_OUTSIDE_WORKSPACE_ROOTS', 'targetDir realpath escaped allowedWorkspaceRoots');
    }
  }

  let writtenTotalBytes = 0;
  let seenCount = 0;
  const seenPaths = new Set<string>();

  const cleanupTarget = () => {
    try {
      if (!targetExistedBefore) {
        fs.rmSync(targetReal, { recursive: true, force: true });
      } else {
        for (const entry of fs.readdirSync(targetReal)) {
          fs.rmSync(path.join(targetReal, entry), { recursive: true, force: true });
        }
      }
    } catch { /* best-effort cleanup */ }
  };

  try {
    await parseTarStream(fs.createReadStream(options.archivePath), async (meta, body) => {
      const safeRel = assertSafeArchiveRelativePath(meta.path);
      if (meta.size > limits.maxFileBytes) {
        throw new BundleArchiveError('MAX_FILE_BYTES_EXCEEDED', `entry ${safeRel} size ${meta.size} exceeds maxFileBytes ${limits.maxFileBytes}`);
      }
      if (writtenTotalBytes + meta.size > limits.maxTotalBytes) {
        throw new BundleArchiveError('MAX_TOTAL_BYTES_EXCEEDED', `cumulative extracted bytes exceed maxTotalBytes ${limits.maxTotalBytes}`);
      }
      if (seenPaths.size >= limits.maxFiles || seenCount >= limits.maxFiles) {
        throw new BundleArchiveError('MAX_FILES_EXCEEDED', `file count exceeds maxFiles ${limits.maxFiles}`);
      }
      const expected = manifestByPath.get(safeRel);
      if (!expected) {
        throw new BundleArchiveError('UNEXPECTED_ARCHIVE_ENTRY', `archive entry not declared in manifest: ${safeRel}`);
      }
      if (meta.size !== expected.sizeBytes) {
        throw new BundleArchiveError('ENTRY_SIZE_MISMATCH', `entry ${safeRel} header size ${meta.size} != manifest size ${expected.sizeBytes}`);
      }

      const destAbs = path.resolve(targetReal, safeRel);
      if (!isSubpathOrEqual(targetReal, destAbs) || destAbs === targetReal) {
        throw new BundleArchiveError('UNSAFE_PATH', `resolved destination escapes targetDir: ${safeRel}`);
      }

      const destParent = path.dirname(destAbs);
      fs.mkdirSync(destParent, { recursive: true, mode: 0o755 });
      const destParentReal = fs.realpathSync(destParent);
      if (!isSubpathOrEqual(targetReal, destParentReal)) {
        throw new BundleArchiveError('PATH_ESCAPE_VIA_PARENT', `parent directory realpath escapes targetDir for ${safeRel}`);
      }

      const fd = await fsp.open(destAbs, 'wx', 0o600);
      const hash = createHash('sha256');
      let entryWritten = 0;
      try {
        for await (const chunk of body) {
          entryWritten += chunk.byteLength;
          writtenTotalBytes += chunk.byteLength;
          if (entryWritten > expected.sizeBytes || entryWritten > limits.maxFileBytes) {
            throw new BundleArchiveError('MAX_FILE_BYTES_EXCEEDED', `entry ${safeRel} exceeded declared size during streaming`);
          }
          if (writtenTotalBytes > limits.maxTotalBytes) {
            throw new BundleArchiveError('MAX_TOTAL_BYTES_EXCEEDED', `streaming bytes exceeded maxTotalBytes ${limits.maxTotalBytes}`);
          }
          hash.update(chunk);
          let off = 0;
          while (off < chunk.byteLength) {
            const r = await fd.write(chunk, off, chunk.byteLength - off, null);
            off += r.bytesWritten;
          }
        }
      } finally {
        await fd.close();
      }

      if (entryWritten !== expected.sizeBytes) {
        throw new BundleArchiveError('ENTRY_SIZE_MISMATCH', `entry ${safeRel} wrote ${entryWritten} bytes, expected ${expected.sizeBytes}`);
      }
      const digest = hash.digest('hex');
      if (digest !== expected.sha256) {
        throw new BundleArchiveError('ENTRY_SHA256_MISMATCH', `sha256 mismatch for ${safeRel}: expected ${expected.sha256}, got ${digest}`);
      }

      fs.chmodSync(destAbs, expected.mode & 0o777);
      seenPaths.add(safeRel);
      seenCount += 1;
    });

    if (seenPaths.size !== manifest.files.length) {
      throw new BundleArchiveError('INCOMPLETE_ARCHIVE', `tar contains ${seenPaths.size} files but manifest declares ${manifest.files.length}`);
    }

    // Restore git HEAD metadata without overwriting extracted worktree files.
    const gitEnv = { GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' };
    await runGit(['init', '--quiet'], { cwd: targetReal, env: gitEnv, disableHooks: true });
    const bundleName = manifest.commitsBundleFile ? path.basename(manifest.commitsBundleFile) : 'commits.bundle';
    const bundlePath = path.join(path.dirname(path.resolve(options.archivePath)), bundleName);

    if (fs.existsSync(bundlePath)) {
      await runGit(['bundle', 'verify', bundlePath], { cwd: targetReal, env: gitEnv, disableHooks: true });
      await runGit(['fetch', '--quiet', bundlePath, 'HEAD'], { cwd: targetReal, env: gitEnv, disableHooks: true });
      if (manifest.headCommitSha && /^[0-9a-f]{40}$/i.test(manifest.headCommitSha)) {
        const branch = manifest.branchName && manifest.branchName !== 'HEAD'
          && /^[A-Za-z0-9][A-Za-z0-9._/-]*$/.test(manifest.branchName) && !manifest.branchName.includes('..')
          ? manifest.branchName : null;
        if (branch) {
          await runGit(['symbolic-ref', 'HEAD', `refs/heads/${branch}`], { cwd: targetReal, env: gitEnv, disableHooks: true });
        }
        await runGit(['update-ref', 'HEAD', manifest.headCommitSha], { cwd: targetReal, env: gitEnv, disableHooks: true });
      }
    }

    const treeHash = await computeTreeHash(targetReal);
    if (verifyTreeHash && treeHash !== manifest.treeHash) {
      throw new BundleArchiveError('TREE_HASH_MISMATCH', `imported treeHash ${treeHash} != manifest treeHash ${manifest.treeHash}`);
    }

    return { targetDir: targetReal, treeHash, fileCount: seenCount, manifest };
  } catch (err) {
    cleanupTarget();
    throw err;
  }
}
