import { createHash } from 'node:crypto';
import {
  DEFAULT_PATCH_PAGE_BYTES,
  getFilePatch,
  sliceFilePatch,
  splitUnifiedDiffByFile,
  type FilePatchPage,
  type FilePatchRequest,
  type SlicedDiffFile,
} from './diff-slicer.js';
import { runGit } from './secure-fetch.js';

export { getFilePatch, splitUnifiedDiffByFile, sliceFilePatch, DEFAULT_PATCH_PAGE_BYTES };
export type { FilePatchPage, FilePatchRequest, SlicedDiffFile };

export interface ApiDiffFileLike {
  old_path?: string | undefined;
  new_path?: string | undefined;
  oldPath?: string | undefined;
  newPath?: string | undefined;
  diff?: string | undefined;
  collapsed?: boolean | undefined;
  too_large?: boolean | undefined;
  tooLarge?: boolean | undefined;
  new_file?: boolean | undefined;
  newFile?: boolean | undefined;
  deleted_file?: boolean | undefined;
  deletedFile?: boolean | undefined;
  renamed_file?: boolean | undefined;
  renamedFile?: boolean | undefined;
  [key: string]: unknown;
}

export interface CompleteMrDiffFile extends SlicedDiffFile {
  complete: true;
  apiCollapsed: boolean;
  apiTooLarge: boolean;
  recoveredFromApiTruncation: boolean;
  apiPatchBytes: number;
  patchSha256: string;
}

export interface MrDiffCoverageReport {
  apiFileCount: number;
  localFileCount: number;
  completeFileCount: number;
  allFilesComplete: boolean;
  apiTruncated: boolean;
  collapsedCount: number;
  tooLargeCount: number;
  collapsedFiles: string[];
  tooLargeFiles: string[];
  recoveredCollapsedFiles: string[];
  recoveredTooLargeFiles: string[];
  recoveredFileCount: number;
  missingFromLocal: string[];
  extraInLocal: string[];
  matchedApiFiles: number;
}

export interface CompleteMrDiff {
  baseSha: string;
  headSha: string;
  mergeBaseSha: string;
  cacheKey: string;
  diffSha256: string;
  complete: true;
  coverageComplete: boolean;
  files: CompleteMrDiffFile[];
  fileCount: number;
  totalAdditions: number;
  totalDeletions: number;
  binaryFileCount: number;
  totalBytes: number;
  coverage: MrDiffCoverageReport;
  apiReport: MrDiffCoverageReport;
}

export interface ComputeCompleteMrDiffInput {
  repoRoot: string;
  baseSha: string;
  headSha: string;
  mergeBaseSha?: string | undefined;
  apiDiffFiles?: ApiDiffFileLike[] | undefined;
  cache?: MrDiffCache | Map<string, CompleteMrDiff> | undefined;
  gitBin?: string | undefined;
  timeoutMs?: number | undefined;
}

export interface MrDiffKeyInput {
  baseSha: string;
  headSha: string;
}

export function mrDiffCacheKey(key: MrDiffKeyInput | string, headSha?: string): string {
  if (typeof key === 'string') {
    if (!headSha) throw new Error('mrDiffCacheKey(baseSha, headSha) requires headSha');
    return `${key}:${headSha}`;
  }
  if (!key.baseSha || !key.headSha) throw new Error('mrDiffCacheKey requires non-empty baseSha and headSha');
  return `${key.baseSha}:${key.headSha}`;
}

export const buildMrDiffCacheKey = mrDiffCacheKey;
export const getMrDiffCacheKey = mrDiffCacheKey;

export class MrDiffCache {
  readonly #entries = new Map<string, CompleteMrDiff>();

  get size(): number {
    return this.#entries.size;
  }

  get(key: MrDiffKeyInput): CompleteMrDiff | undefined;
  get(baseSha: string, headSha: string): CompleteMrDiff | undefined;
  get(a: MrDiffKeyInput | string, b?: string): CompleteMrDiff | undefined {
    const k = typeof a === 'string' ? mrDiffCacheKey(a, b) : mrDiffCacheKey(a);
    return this.#entries.get(k);
  }

  has(key: MrDiffKeyInput | string, headSha?: string): boolean {
    const k = typeof key === 'string' ? mrDiffCacheKey(key, headSha) : mrDiffCacheKey(key);
    return this.#entries.has(k);
  }

  set(diff: CompleteMrDiff): void;
  set(baseSha: string, headSha: string, diff: CompleteMrDiff): void;
  set(a: CompleteMrDiff | string, b?: string | CompleteMrDiff, c?: CompleteMrDiff): void {
    if (typeof a === 'string') {
      if (typeof b !== 'string' || !c) throw new Error('MrDiffCache.set(baseSha, headSha, diff) invalid arguments');
      this.#entries.set(mrDiffCacheKey(a, b), c);
      return;
    }
    this.#entries.set(mrDiffCacheKey({ baseSha: a.baseSha, headSha: a.headSha }), a);
  }

  invalidate(baseSha?: string, headSha?: string): void {
    if (baseSha === undefined) {
      this.#entries.clear();
      return;
    }
    if (headSha !== undefined) {
      this.#entries.delete(mrDiffCacheKey(baseSha, headSha));
      return;
    }
    const prefix = `${baseSha}:`;
    for (const k of this.#entries.keys()) {
      if (k.startsWith(prefix)) this.#entries.delete(k);
    }
  }

  clear(): void {
    this.#entries.clear();
  }

  async getOrCompute(key: MrDiffKeyInput, compute: () => Promise<CompleteMrDiff>): Promise<CompleteMrDiff> {
    const cached = this.get(key);
    if (cached) return cached;
    const computed = await compute();
    if (computed.baseSha !== key.baseSha || computed.headSha !== key.headSha) {
      throw new Error(`Computed MR diff SHA tuple (${computed.baseSha}, ${computed.headSha}) does not match requested (${key.baseSha}, ${key.headSha})`);
    }
    this.set(computed);
    return computed;
  }
}

function cacheGet(cache: MrDiffCache | Map<string, CompleteMrDiff>, k: string, baseSha: string, headSha: string): CompleteMrDiff | undefined {
  if (cache instanceof MrDiffCache) return cache.get(baseSha, headSha);
  return cache.get(k);
}

function cacheSet(cache: MrDiffCache | Map<string, CompleteMrDiff>, diff: CompleteMrDiff): void {
  if (cache instanceof MrDiffCache) cache.set(diff);
  else cache.set(diff.cacheKey, diff);
}

export async function computeCompleteMrDiff(input: ComputeCompleteMrDiffInput): Promise<CompleteMrDiff> {
  const { repoRoot, baseSha, headSha } = input;
  if (!baseSha || !headSha) {
    const err = new Error('computeCompleteMrDiff requires non-empty baseSha and headSha') as Error & { code?: string };
    err.code = 'MR_DIFF_MISSING_SHAS';
    throw err;
  }

  const key = mrDiffCacheKey({ baseSha, headSha });
  if (input.cache) {
    const hit = cacheGet(input.cache, key, baseSha, headSha);
    if (hit) return hit;
  }

  const gitOpts = {
    gitBin: input.gitBin,
    timeoutMs: input.timeoutMs ?? 120_000,
    maxBuffer: 512 * 1024 * 1024,
  };

  for (const sha of [baseSha, headSha]) {
    await runGit(['cat-file', '-e', `${sha}^{commit}`], { cwd: repoRoot, ...gitOpts });
  }

  const mergeBaseSha = input.mergeBaseSha
    ?? (await runGit(['merge-base', baseSha, headSha], { cwd: repoRoot, ...gitOpts })).stdout.trim().split('\n')[0].trim();

  const raw = (await runGit(
    ['-c', 'core.quotePath=false', 'diff', '--find-renames', '--full-index', '--binary', mergeBaseSha, headSha],
    { cwd: repoRoot, ...gitOpts },
  )).stdout;

  const chunks = splitUnifiedDiffByFile(raw);
  const apiFiles = input.apiDiffFiles ?? [];
  const apiByPath = new Map<string, ApiDiffFileLike>();
  for (const item of apiFiles) {
    const np = item.new_path ?? item.newPath;
    const op = item.old_path ?? item.oldPath;
    if (np) apiByPath.set(np, item);
    if (op && !apiByPath.has(op)) apiByPath.set(op, item);
  }

  const files: CompleteMrDiffFile[] = [];
  const collapsedFiles: string[] = [];
  const tooLargeFiles: string[] = [];
  const recoveredCollapsedFiles: string[] = [];
  const recoveredTooLargeFiles: string[] = [];
  const localPaths = new Set<string>();
  let totalAdditions = 0;
  let totalDeletions = 0;
  let binaryFileCount = 0;
  let totalBytes = 0;
  let matchedApiFiles = 0;

  for (const chunk of chunks) {
    const sliced = sliceFilePatch(chunk);
    const api = apiByPath.get(sliced.newPath) ?? (sliced.oldPath !== sliced.newPath ? apiByPath.get(sliced.oldPath) : undefined);
    const apiCollapsed = Boolean(api?.collapsed);
    const apiTooLarge = Boolean(api?.too_large ?? api?.tooLarge);
    const apiPatchBytes = Buffer.byteLength(String(api?.diff ?? ''), 'utf8');
    const recovered = Boolean(api && (apiTooLarge || apiCollapsed || (apiPatchBytes === 0 && !sliced.binary && sliced.patch.length > 0)));

    if (apiCollapsed) collapsedFiles.push(sliced.newPath);
    if (apiTooLarge) tooLargeFiles.push(sliced.newPath);
    if (api && apiCollapsed) recoveredCollapsedFiles.push(sliced.newPath);
    if (api && apiTooLarge) recoveredTooLargeFiles.push(sliced.newPath);
    if (api) matchedApiFiles += 1;

    totalAdditions += sliced.additions;
    totalDeletions += sliced.deletions;
    if (sliced.binary) binaryFileCount += 1;
    totalBytes += sliced.byteSize;
    localPaths.add(sliced.newPath);

    files.push({
      ...sliced,
      complete: true,
      apiCollapsed,
      apiTooLarge,
      recoveredFromApiTruncation: recovered,
      apiPatchBytes,
      patchSha256: createHash('sha256').update(sliced.patch, 'utf8').digest('hex'),
    });
  }

  const apiPaths = new Set<string>();
  for (const item of apiFiles) {
    const np = item.new_path ?? item.newPath;
    const op = item.old_path ?? item.oldPath;
    if (np) apiPaths.add(np);
    else if (op) apiPaths.add(op);
  }

  const missingFromLocal = [...apiPaths].filter((p) => !localPaths.has(p));
  const extraInLocal = files.filter((f) => !apiPaths.has(f.newPath) && !(f.oldPath !== f.newPath && apiPaths.has(f.oldPath))).map((f) => f.newPath);
  const recoveredSet = new Set([...recoveredCollapsedFiles, ...recoveredTooLargeFiles, ...files.filter((f) => f.recoveredFromApiTruncation).map((f) => f.newPath)]);

  const report: MrDiffCoverageReport = {
    apiFileCount: apiFiles.length,
    localFileCount: files.length,
    completeFileCount: files.filter((f) => f.complete).length,
    allFilesComplete: files.every((f) => f.complete),
    apiTruncated: collapsedFiles.length > 0 || tooLargeFiles.length > 0,
    collapsedCount: collapsedFiles.length,
    tooLargeCount: tooLargeFiles.length,
    collapsedFiles,
    tooLargeFiles,
    recoveredCollapsedFiles,
    recoveredTooLargeFiles,
    recoveredFileCount: recoveredSet.size,
    missingFromLocal,
    extraInLocal,
    matchedApiFiles,
  };

  const diff = {
    baseSha,
    headSha,
    mergeBaseSha,
    cacheKey: key,
    diffSha256: createHash('sha256').update(raw, 'utf8').digest('hex'),
    complete: true,
    coverageComplete: missingFromLocal.length === 0,
    files,
    fileCount: files.length,
    totalAdditions,
    totalDeletions,
    binaryFileCount,
    totalBytes,
    coverage: report,
    apiReport: report,
  } satisfies CompleteMrDiff;

  if (input.cache) cacheSet(input.cache, diff);
  return diff;
}
