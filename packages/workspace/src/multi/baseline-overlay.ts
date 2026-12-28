import fs from 'node:fs';
import path from 'node:path';
import { isCanonicalRelPath } from '@wb/contracts/workspace';
import { runGit } from '../git.js';
import type { GitLimiter } from '../limiter.js';
import { makeWorkspaceError } from '../leases.js';

export const DEFAULT_MAX_UNTRACKED_FILE_BYTES = 50 * 1024 * 1024; // 50 MiB per file
export const DEFAULT_MAX_TOTAL_UNTRACKED_BYTES = 512 * 1024 * 1024; // 512 MiB total snapshot cap

export interface BaselineOverlayOptions {
  maxUntrackedFileBytes?: number;
  maxTotalUntrackedBytes?: number;
  limiter?: GitLimiter;
}

export interface SkippedBaselineFile {
  path: string;
  reason: string;
  sizeBytes?: number;
}

export interface CapturedBaselineOverlay {
  repoRoot: string;
  headSha: string | null;
  patchBuffer: Buffer;
  untrackedFiles: Array<{ relPath: string; data: Buffer; mode: number }>;
  skippedFiles: SkippedBaselineFile[];
  capturedAt: number;
}

export interface BaselineApplySummary {
  headSha: string | null;
  patchBytes: number;
  trackedPatchApplied: boolean;
  copiedUntrackedFiles: string[];
  skippedFiles: SkippedBaselineFile[];
  warnings: string[];
}

function isInsideDir(child: string, parent: string): boolean {
  const rel = path.relative(path.resolve(parent), path.resolve(child));
  return rel.length > 0 && rel !== '..' && !rel.startsWith('..' + path.sep) && !path.isAbsolute(rel);
}

/**
 * Captures a frozen snapshot of dirty tracked changes (staged + unstaged vs HEAD via binary diff)
 * and untracked non-ignored files into memory buffers, so subsequent user edits in original repo
 * never affect this task's baseline.
 */
export async function captureBaselineOverlay(originalRoot: string, options: BaselineOverlayOptions = {}): Promise<CapturedBaselineOverlay> {
  const repoRoot = path.resolve(originalRoot);
  const maxFileBytes = options.maxUntrackedFileBytes ?? DEFAULT_MAX_UNTRACKED_FILE_BYTES;
  const maxTotalBytes = options.maxTotalUntrackedBytes ?? DEFAULT_MAX_TOTAL_UNTRACKED_BYTES;
  const limiter = options.limiter;
  const gitOpts = limiter ? { limiter } : {};

  const headRes = await runGit(['rev-parse', '--verify', '--quiet', 'HEAD'], { cwd: repoRoot, allowNonZero: true, priority: 'normal', ...gitOpts });
  const headSha = headRes.exitCode === 0 && /^[0-9a-f]{40}$/.test(headRes.stdout.trim()) ? headRes.stdout.trim() : null;

  let patchBuffer = Buffer.alloc(0);
  if (headSha) {
    // `git diff HEAD` covers BOTH staged and unstaged tracked modifications/deletions relative to HEAD in one patch.
    const diff = await runGit(['diff', '--binary', '--full-index', 'HEAD', '--'], {
      cwd: repoRoot,
      maxOutputBytes: 256 * 1024 * 1024,
      timeoutMs: 120_000,
      priority: 'normal',
      ...gitOpts,
    });
    patchBuffer = Buffer.from(diff.stdoutBuffer);
  }

  const ls = await runGit(['ls-files', '--others', '--exclude-standard', '-z'], {
    cwd: repoRoot,
    maxOutputBytes: 32 * 1024 * 1024,
    priority: 'normal',
    ...gitOpts,
  });
  const relPaths = ls.stdout.split('\0').filter((s) => s.length > 0).sort();

  const untrackedFiles: CapturedBaselineOverlay['untrackedFiles'] = [];
  const skippedFiles: SkippedBaselineFile[] = [];
  let totalBytes = 0;

  for (const relRaw of relPaths) {
    const relPath = relRaw.replace(/\\/g, '/');
    if (!isCanonicalRelPath(relPath)) {
      skippedFiles.push({ path: relPath, reason: 'non_canonical_rel_path' });
      continue;
    }
    const srcAbs = path.resolve(repoRoot, relPath);
    if (!isInsideDir(srcAbs, repoRoot)) {
      skippedFiles.push({ path: relPath, reason: 'path_escapes_root' });
      continue;
    }
    let st;
    try {
      st = fs.lstatSync(srcAbs);
    } catch {
      skippedFiles.push({ path: relPath, reason: 'vanished_before_capture' });
      continue;
    }
    if (st.isSymbolicLink() || !st.isFile()) {
      skippedFiles.push({ path: relPath, reason: 'non_regular_or_symlink' });
      continue;
    }
    if (st.size > maxFileBytes) {
      skippedFiles.push({ path: relPath, reason: 'file_exceeds_size_limit', sizeBytes: st.size });
      continue;
    }
    if (totalBytes + st.size > maxTotalBytes) {
      skippedFiles.push({ path: relPath, reason: 'total_untracked_size_cap_exceeded', sizeBytes: st.size });
      continue;
    }
    const data = fs.readFileSync(srcAbs);
    totalBytes += data.length;
    untrackedFiles.push({ relPath, data, mode: st.mode & 0o777 });
  }

  return {
    repoRoot,
    headSha,
    patchBuffer,
    untrackedFiles,
    skippedFiles,
    capturedAt: Date.now(),
  };
}

/** Applies frozen tracked binary patch (`git apply --binary`) and writes frozen untracked file buffers into isolated worktree. */
export async function applyBaselineOverlay(isolatedDir: string, captured: CapturedBaselineOverlay, options: { limiter?: GitLimiter } = {}): Promise<BaselineApplySummary> {
  const isoRoot = path.resolve(isolatedDir);
  const isoRootReal = fs.realpathSync(isoRoot);
  const warnings: string[] = [];
  let trackedPatchApplied = false;

  if (captured.patchBuffer.length > 0) {
    const gitOpts = options.limiter ? { limiter: options.limiter } : {};
    const applyRes = await runGit(['apply', '--binary', '--whitespace=nowarn', '-'], {
      cwd: isoRoot,
      stdin: captured.patchBuffer,
      allowNonZero: true,
      timeoutMs: 120_000,
      priority: 'high',
      ...gitOpts,
    });
    if (applyRes.exitCode !== 0) {
      // Retry with 3-way merge using blob context when original base differed slightly
      const threeway = await runGit(['apply', '--3way', '--binary', '--whitespace=nowarn', '-'], {
        cwd: isoRoot,
        stdin: captured.patchBuffer,
        allowNonZero: true,
        timeoutMs: 120_000,
        priority: 'high',
        ...gitOpts,
      });
      if (threeway.exitCode !== 0) {
        // Clean up any partial 3-way index state in the TEMP isolated index? 3way touches worktree/index — abort 3way cleanly if supported
        await runGit(['apply', '--abort'], { cwd: isoRoot, allowNonZero: true, ...gitOpts });
        throw makeWorkspaceError('INFRA_ERROR', 'baseline_patch_apply_failed', `git apply failed in isolated worktree ${isoRoot}: ${applyRes.stderr.slice(-400)}`);
      }
      warnings.push('baseline patch applied via git apply --3way fallback');
      trackedPatchApplied = true;
    } else {
      trackedPatchApplied = true;
    }
  }

  const copiedUntrackedFiles: string[] = [];
  for (const f of captured.untrackedFiles) {
    const destPath = path.resolve(isoRoot, f.relPath);
    if (!isInsideDir(destPath, isoRoot)) {
      throw makeWorkspaceError('POLICY_DENIED', 'baseline_untracked_escape', `Untracked baseline path escapes isolated dir: ${f.relPath}`);
    }
    fs.mkdirSync(path.dirname(destPath), { recursive: true });
    const parentReal = fs.realpathSync(path.dirname(destPath));
    if (!isInsideDir(parentReal, isoRootReal) && parentReal !== isoRootReal) {
      throw makeWorkspaceError('POLICY_DENIED', 'baseline_symlink_escape', `Refusing to write through symlink directory outside isolated worktree: ${f.relPath}`);
    }
    fs.writeFileSync(destPath, f.data, { mode: f.mode });
    copiedUntrackedFiles.push(f.relPath);
  }

  return {
    headSha: captured.headSha,
    patchBytes: captured.patchBuffer.length,
    trackedPatchApplied,
    copiedUntrackedFiles,
    skippedFiles: [...captured.skippedFiles],
    warnings,
  };
}
