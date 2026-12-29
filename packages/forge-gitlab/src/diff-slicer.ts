export const DEFAULT_PATCH_PAGE_BYTES = 48 * 1024;

export type DiffFileStatus = 'added' | 'modified' | 'deleted' | 'renamed' | 'copied';

export interface HunkSummary {
  header: string;
  oldStart: number;
  oldLines: number;
  newStart: number;
  newLines: number;
  context: string;
  additions: number;
  deletions: number;
}

export interface SlicedDiffFile {
  path: string;
  oldPath: string;
  newPath: string;
  status: DiffFileStatus;
  binary: boolean;
  isBinary: boolean;
  additions: number;
  deletions: number;
  byteSize: number;
  hunks: HunkSummary[];
  hunkSummary: string[];
  headerLines: string[];
  patch: string;
}

export interface PatchFileLike {
  patch: string;
  path?: string | undefined;
  oldPath?: string | undefined;
  newPath?: string | undefined;
  binary?: boolean | undefined;
  isBinary?: boolean | undefined;
  status?: DiffFileStatus | undefined;
}

export interface FilePatchRequest {
  diff: { files: PatchFileLike[] } | PatchFileLike[];
  path: string;
  byteOffset?: number | undefined;
  byteLimit?: number | undefined;
  cursor?: string | undefined;
}

export interface FilePatchPage {
  path: string;
  oldPath: string;
  newPath: string;
  patch: string;
  byteOffset: number;
  byteLength: number;
  nextByteOffset: number;
  totalBytes: number;
  byteLimit: number;
  cursor: string | null;
  nextCursor: string | null;
  hasMore: boolean;
  done: boolean;
  complete: true;
  encoding: 'utf-8';
  binary: boolean;
  status?: DiffFileStatus | undefined;
}

export function splitUnifiedDiffByFile(rawPatch: string): string[] {
  if (!rawPatch) return [];
  const lines = rawPatch.split('\n');
  const chunks: string[] = [];
  let current: string[] | null = null;
  for (const line of lines) {
    if (line.startsWith('diff --git ')) {
      if (current && current.length > 0) {
        chunks.push(trimTrailingBlankLines(current).join('\n'));
      }
      current = [line];
    } else if (current) {
      current.push(line);
    }
  }
  if (current && current.length > 0) {
    chunks.push(trimTrailingBlankLines(current).join('\n'));
  }
  return chunks.filter((c) => c.length > 0).map((c) => (c.endsWith('\n') ? c : `${c}\n`));
}

function trimTrailingBlankLines(lines: string[]): string[] {
  let end = lines.length;
  while (end > 1 && lines[end - 1] === '') end -= 1;
  return lines.slice(0, end);
}

function unquoteGitPath(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.startsWith('"') && trimmed.endsWith('"') && trimmed.length >= 2) {
    const inner = trimmed.slice(1, -1);
    return inner.replace(/\\([0-7]{3}|.)/g, (_m, esc: string) => {
      if (/^[0-7]{3}$/.test(esc)) return String.fromCharCode(Number.parseInt(esc, 8));
      if (esc === 'n') return '\n';
      if (esc === 't') return '\t';
      if (esc === 'r') return '\r';
      return esc;
    });
  }
  return trimmed;
}

function stripDiffPrefix(p: string): string {
  if (p === '/dev/null') return p;
  if (p.startsWith('a/') || p.startsWith('b/')) return p.slice(2);
  return p;
}

function findClosingQuote(s: string, openIdx: number): number {
  for (let i = openIdx + 1; i < s.length; i += 1) {
    if (s[i] === '\\') {
      i += 1;
      continue;
    }
    if (s[i] === '"') return i;
  }
  return -1;
}

function parseDiffGitLine(line: string): { oldPath: string; newPath: string } | null {
  const rest = line.slice('diff --git '.length);
  if (rest.startsWith('"')) {
    const closeIdx = findClosingQuote(rest, 0);
    if (closeIdx > 0) {
      const oldRaw = rest.slice(0, closeIdx + 1);
      const after = rest.slice(closeIdx + 1).trimStart();
      const newPath = after.startsWith('"') ? unquoteGitPath(after) : stripDiffPrefix(after);
      return {
        oldPath: stripDiffPrefix(unquoteGitPath(oldRaw)),
        newPath,
      };
    }
  }
  const idx = rest.lastIndexOf(' b/');
  if (idx >= 0) {
    return {
      oldPath: stripDiffPrefix(unquoteGitPath(rest.slice(0, idx))),
      newPath: stripDiffPrefix(unquoteGitPath(rest.slice(idx + 1))),
    };
  }
  const parts = rest.split(/\s+/);
  if (parts.length >= 2) {
    return { oldPath: stripDiffPrefix(unquoteGitPath(parts[0])), newPath: stripDiffPrefix(unquoteGitPath(parts[parts.length - 1])) };
  }
  return null;
}

const HUNK_RE = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(?: (.*))?$/;

export function parseHunkHeader(line: string): HunkSummary | null {
  const m = HUNK_RE.exec(line);
  if (!m) return null;
  return {
    header: line,
    oldStart: Number(m[1]),
    oldLines: m[2] === undefined ? 1 : Number(m[2]),
    newStart: Number(m[3]),
    newLines: m[4] === undefined ? 1 : Number(m[4]),
    context: (m[5] ?? '').trim(),
    additions: 0,
    deletions: 0,
  };
}

export function sliceFilePatch(patch: string): SlicedDiffFile {
  const lines = patch.split('\n');
  let oldPath: string | undefined;
  let newPath: string | undefined;
  let isNew = false;
  let isDeleted = false;
  let isRename = false;
  let isCopy = false;
  let binary = false;
  let additions = 0;
  let deletions = 0;
  const hunks: HunkSummary[] = [];
  const headerLines: string[] = [];
  let currentHunk: HunkSummary | null = null;
  let inBody = false;

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (i === lines.length - 1 && line === '') continue;
    if (line.startsWith('diff --git ')) {
      inBody = false;
      currentHunk = null;
      const parsed = parseDiffGitLine(line);
      if (parsed) {
        oldPath = parsed.oldPath;
        newPath = parsed.newPath;
      }
      headerLines.push(line);
      continue;
    }
    const hunk = parseHunkHeader(line);
    if (hunk) {
      currentHunk = hunk;
      hunks.push(hunk);
      inBody = true;
      continue;
    }
    if (inBody && currentHunk) {
      if (line.startsWith('+') && !line.startsWith('+++')) {
        currentHunk.additions += 1;
        additions += 1;
        continue;
      }
      if (line.startsWith('-') && !line.startsWith('---')) {
        currentHunk.deletions += 1;
        deletions += 1;
        continue;
      }
      if (line.startsWith(' ') || line.startsWith('\\') || line === '') continue;
      if (line.startsWith('Binary files ') || line === 'GIT binary patch') {
        binary = true;
        continue;
      }
      inBody = false;
      currentHunk = null;
    }

    if (line.startsWith('--- ')) {
      const val = unquoteGitPath(line.slice(4).split('\t')[0]);
      if (val === '/dev/null') isNew = true;
      else oldPath = stripDiffPrefix(val);
      headerLines.push(line);
      continue;
    }
    if (line.startsWith('+++ ')) {
      const val = unquoteGitPath(line.slice(4).split('\t')[0]);
      if (val === '/dev/null') isDeleted = true;
      else newPath = stripDiffPrefix(val);
      headerLines.push(line);
      continue;
    }
    if (line.startsWith('new file mode')) isNew = true;
    else if (line.startsWith('deleted file mode')) isDeleted = true;
    else if (line.startsWith('rename from ')) {
      isRename = true;
      oldPath = unquoteGitPath(line.slice('rename from '.length));
    } else if (line.startsWith('rename to ')) {
      isRename = true;
      newPath = unquoteGitPath(line.slice('rename to '.length));
    } else if (line.startsWith('copy from ')) {
      isCopy = true;
      oldPath = unquoteGitPath(line.slice('copy from '.length));
    } else if (line.startsWith('copy to ')) {
      isCopy = true;
      newPath = unquoteGitPath(line.slice('copy to '.length));
    } else if (line.startsWith('Binary files ') || line === 'GIT binary patch') {
      binary = true;
    }
    if (headerLines.length < 16) headerLines.push(line);
  }

  let status: DiffFileStatus = 'modified';
  if (isNew) status = 'added';
  else if (isDeleted) status = 'deleted';
  else if (isRename) status = 'renamed';
  else if (isCopy) status = 'copied';

  const resolvedOld = oldPath ?? newPath ?? '';
  const resolvedNew = newPath ?? oldPath ?? '';
  return {
    path: resolvedNew || resolvedOld,
    oldPath: resolvedOld,
    newPath: resolvedNew,
    status,
    binary,
    isBinary: binary,
    additions,
    deletions,
    byteSize: Buffer.byteLength(patch, 'utf8'),
    hunks,
    hunkSummary: hunks.map((h) => {
      const firstAt = h.header.indexOf('@@', 2);
      return firstAt > 0 ? `${h.header.slice(0, firstAt + 2)} ${h.context}`.trim() : h.header;
    }),
    headerLines,
    patch,
  };
}

export const sliceDiffFile = sliceFilePatch;

export function getFilePatch(req: FilePatchRequest): FilePatchPage {
  const files = Array.isArray(req.diff) ? req.diff : req.diff?.files;
  if (!Array.isArray(files)) {
    const err = new Error('getFilePatch requires diff.files array or file array') as Error & { code?: string };
    err.code = 'MR_DIFF_INVALID_INPUT';
    throw err;
  }
  const file = files.find((f) => f.newPath === req.path || f.path === req.path || f.oldPath === req.path);
  if (!file) {
    const err = new Error(`MR diff file not found: ${req.path}`) as Error & { code?: string; availablePaths?: string[] };
    err.code = 'MR_DIFF_FILE_NOT_FOUND';
    err.availablePaths = files.map((f) => f.newPath ?? f.path ?? '');
    throw err;
  }

  const buf = Buffer.from(file.patch, 'utf8');
  const totalBytes = buf.length;
  const limitRaw = req.byteLimit ?? DEFAULT_PATCH_PAGE_BYTES;
  if (!Number.isFinite(limitRaw) || limitRaw <= 0) {
    const err = new Error(`byteLimit must be a positive number, got ${String(limitRaw)}`) as Error & { code?: string };
    err.code = 'MR_DIFF_INVALID_BYTE_LIMIT';
    throw err;
  }
  const limit = Math.min(Math.floor(limitRaw), DEFAULT_PATCH_PAGE_BYTES * 64);

  let requestedStart = req.byteOffset ?? 0;
  if (req.cursor !== undefined && req.cursor !== null && req.cursor !== '') {
    const parsed = Number(req.cursor);
    if (!Number.isInteger(parsed) || parsed < 0) {
      const err = new Error(`invalid patch cursor: ${String(req.cursor)}`) as Error & { code?: string };
      err.code = 'MR_DIFF_INVALID_CURSOR';
      throw err;
    }
    requestedStart = parsed;
  }
  if (!Number.isInteger(requestedStart) || requestedStart < 0) {
    const err = new Error(`invalid byteOffset: ${String(requestedStart)}`) as Error & { code?: string };
    err.code = 'MR_DIFF_INVALID_BYTE_OFFSET';
    throw err;
  }

  const sliceStart = alignStart(buf, Math.min(requestedStart, totalBytes));
  let end = Math.min(totalBytes, sliceStart + limit);
  while (end > sliceStart && end < totalBytes && isContinuationByte(buf[end])) end -= 1;

  const patch = buf.subarray(sliceStart, end).toString('utf8');
  const hasMore = end < totalBytes;
  return {
    path: file.newPath ?? file.path ?? req.path,
    oldPath: file.oldPath ?? file.newPath ?? req.path,
    newPath: file.newPath ?? file.path ?? req.path,
    patch,
    byteOffset: sliceStart,
    byteLength: end - sliceStart,
    nextByteOffset: end,
    totalBytes,
    byteLimit: limit,
    cursor: sliceStart === 0 ? null : String(sliceStart),
    nextCursor: hasMore ? String(end) : null,
    hasMore,
    done: !hasMore,
    complete: true,
    encoding: 'utf-8',
    binary: Boolean(file.binary ?? file.isBinary ?? false),
    ...(file.status !== undefined ? { status: file.status } : {}),
  };
}

function isContinuationByte(byte: number): boolean {
  return (byte & 0xc0) === 0x80;
}

function alignStart(buf: Buffer, start: number): number {
  if (start >= buf.length) return buf.length;
  let s = start;
  while (s < buf.length && isContinuationByte(buf[s])) s += 1;
  return s;
}
