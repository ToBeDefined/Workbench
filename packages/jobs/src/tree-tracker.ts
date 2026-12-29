import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawnSync } from 'node:child_process';

export interface TreeSnapshotMeta {
  cwd: string;
  headSha: string | null;
  indexMtimeMs: number | null;
  indexSizeBytes: number | null;
  statusPorcelainSha256: string;
  statusEntryCount: number;
  statusTruncated: boolean;
  capturedAt: number;
}

export interface TreeTrackerOptions {
  maxStatusBytes?: number;
  timeoutMs?: number;
  now?: () => number;
}

function runGitReadOnly(cwd: string, args: string[], timeoutMs: number, maxBuffer: number): { stdout: Buffer; error: boolean } {
  const r = spawnSync('git', ['--no-optional-locks', ...args], {
    cwd,
    encoding: 'buffer',
    timeout: timeoutMs,
    maxBuffer,
    stdio: ['ignore', 'pipe', 'ignore'],
    env: { ...process.env, GIT_OPTIONAL_LOCKS: '0', LC_ALL: 'C' },
  });
  const stdout = Buffer.isBuffer(r.stdout) ? r.stdout : Buffer.alloc(0);
  return { stdout, error: Boolean(r.error || (r.status !== null && r.status !== 0)) };
}

export function captureTreeSnapshotMeta(cwd: string, opts: TreeTrackerOptions = {}): TreeSnapshotMeta {
  const timeoutMs = opts.timeoutMs ?? 5000;
  const maxStatusBytes = Math.max(4096, opts.maxStatusBytes ?? 256 * 1024);
  const nowFn = opts.now ?? Date.now;
  const absCwd = path.resolve(cwd);

  const head = runGitReadOnly(absCwd, ['rev-parse', '--verify', 'HEAD'], timeoutMs, 64 * 1024);
  const headSha = !head.error && head.stdout.length > 0 ? head.stdout.toString('utf8').trim() : null;

  const status = runGitReadOnly(absCwd, ['status', '--porcelain=v1', '-z', '--untracked-files=normal'], timeoutMs, maxStatusBytes);
  const statusPorcelainSha256 = crypto.createHash('sha256').update(status.stdout).digest('hex');
  let entryCount = 0;
  for (const b of status.stdout) if (b === 0) entryCount += 1;

  let indexMtimeMs: number | null = null;
  let indexSizeBytes: number | null = null;
  try {
    const dotGit = path.join(absCwd, '.git');
    let gitDir = dotGit;
    const stGit = fs.statSync(dotGit);
    if (stGit.isFile()) {
      const text = fs.readFileSync(dotGit, 'utf8');
      const m = /^gitdir:\s*(.+)$/m.exec(text);
      if (m) gitDir = path.resolve(absCwd, m[1].trim());
    }
    const idxStat = fs.statSync(path.join(gitDir, 'index'));
    indexMtimeMs = idxStat.mtimeMs;
    indexSizeBytes = idxStat.size;
  } catch {
    // non-git cwd or bare repo without index: metadata fields remain null
  }

  return {
    cwd: absCwd,
    headSha,
    indexMtimeMs,
    indexSizeBytes,
    statusPorcelainSha256,
    statusEntryCount: entryCount,
    statusTruncated: status.error || status.stdout.length >= maxStatusBytes,
    capturedAt: nowFn(),
  };
}

export function hasTreeSnapshotChanged(before: TreeSnapshotMeta, after: TreeSnapshotMeta): { changed: boolean; reasons: string[] } {
  const reasons: string[] = [];
  if (before.cwd !== after.cwd) reasons.push('cwd_changed');
  if (before.headSha !== after.headSha) reasons.push('head_changed');
  if (before.statusPorcelainSha256 !== after.statusPorcelainSha256) reasons.push('status_porcelain_changed');
  if (before.statusEntryCount !== after.statusEntryCount) reasons.push('status_entry_count_changed');
  if (before.indexSizeBytes !== after.indexSizeBytes) reasons.push('index_size_changed');
  if (before.statusTruncated || after.statusTruncated) reasons.push('status_truncated_uncertain');
  return { changed: reasons.length > 0, reasons };
}

export class TreeTracker {
  private readonly opts: TreeTrackerOptions;

  constructor(opts: TreeTrackerOptions = {}) {
    this.opts = opts;
  }

  capture(cwd: string): TreeSnapshotMeta {
    return captureTreeSnapshotMeta(cwd, this.opts);
  }

  before(cwd: string): TreeSnapshotMeta {
    return this.capture(cwd);
  }

  after(before: TreeSnapshotMeta, cwd = before.cwd): { before: TreeSnapshotMeta; after: TreeSnapshotMeta; changed: boolean; reasons: string[]; shouldRecomputeTreeHash: boolean } {
    const after = this.capture(cwd);
    const cmp = hasTreeSnapshotChanged(before, after);
    return { before, after, changed: cmp.changed, reasons: cmp.reasons, shouldRecomputeTreeHash: cmp.changed };
  }

  compare(before: TreeSnapshotMeta, after: TreeSnapshotMeta): { changed: boolean; reasons: string[] } {
    return hasTreeSnapshotChanged(before, after);
  }
}
