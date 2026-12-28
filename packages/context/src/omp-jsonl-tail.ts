import fs from 'node:fs';

export interface TailJsonlOptions {
  maxLineBytes?: number;
  maxBytesPerRead?: number;
  expectedIno?: number;
}

export interface TailJsonlEntry {
  line: string;
  value: Record<string, unknown> | null;
  byteOffset: number;
  byteLength: number;
}

export interface TailJsonlResult {
  path: string;
  lines: string[];
  entries: TailJsonlEntry[];
  previousOffset: number;
  startOffset: number;
  nextOffset: number;
  fileSize: number;
  ino: number;
  truncated: boolean;
  resetOccurred: boolean;
  hasMore: boolean;
  skippedOversizedLines: number;
  parseErrors: number;
}

/**
 * Reads complete newline-terminated lines from byte offset `fromOffset` of a JSONL file opened strictly
 * O_RDONLY|O_NOFOLLOW. Trailing half-line is NOT consumed (nextOffset points after last consumed newline),
 * unless the unterminated tail already exceeds maxLineBytes (runaway line skipped to avoid spinning).
 */
export function tailJsonlFile(filePath: string, fromOffset: number, options: TailJsonlOptions = {}): TailJsonlResult {
  const maxLineBytes = Math.max(1_024, options.maxLineBytes ?? 4 * 1024 * 1024);
  const maxBytesPerRead = Math.max(maxLineBytes, options.maxBytesPerRead ?? 8 * 1024 * 1024);
  const requestedOffset = Number.isFinite(fromOffset) && fromOffset > 0 ? Math.floor(fromOffset) : 0;

  const fd = fs.openSync(filePath, fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW ?? 0));
  try {
    const st = fs.fstatSync(fd);
    const fileSize = st.size;
    let resetOccurred = false;
    let startOffset = requestedOffset;

    if (options.expectedIno !== undefined && options.expectedIno !== st.ino) resetOccurred = true;
    if (startOffset > fileSize) resetOccurred = true;
    if (resetOccurred) startOffset = 0;

    const toRead = Math.min(Math.max(0, fileSize - startOffset), maxBytesPerRead);
    const buf = Buffer.allocUnsafe(toRead);
    let totalRead = 0;
    while (totalRead < toRead) {
      const n = fs.readSync(fd, buf, totalRead, toRead - totalRead, startOffset + totalRead);
      if (n <= 0) break;
      totalRead += n;
    }

    let lastNl = -1;
    for (let i = totalRead - 1; i >= 0; i--) {
      if (buf[i] === 0x0a) {
        lastNl = i;
        break;
      }
    }

    const completeBytes = lastNl >= 0 ? lastNl + 1 : 0;
    const unterminatedTailBytes = totalRead - completeBytes;
    const skipRunawayTail = unterminatedTailBytes > maxLineBytes;
    const nextOffset = startOffset + completeBytes + (skipRunawayTail ? unterminatedTailBytes : 0);

    const lines: string[] = [];
    const entries: TailJsonlEntry[] = [];
    let skippedOversizedLines = skipRunawayTail ? 1 : 0;
    let parseErrors = 0;
    let lineStart = 0;
    let cursorOffset = startOffset;

    for (let i = 0; i < completeBytes; i++) {
      if (buf[i] !== 0x0a) continue;
      const rawLineBuf = buf.subarray(lineStart, i);
      const lineBytesLen = rawLineBuf.length;
      const byteOffset = cursorOffset;
      cursorOffset += lineBytesLen + 1;
      lineStart = i + 1;

      if (lineBytesLen > maxLineBytes) {
        skippedOversizedLines += 1;
        continue;
      }
      const rawText = rawLineBuf.toString('utf8');
      const line = rawText.endsWith('\r') ? rawText.slice(0, -1) : rawText;
      lines.push(line);

      let value: Record<string, unknown> | null = null;
      try {
        const parsed: unknown = JSON.parse(line);
        value = parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? (parsed as Record<string, unknown>) : null;
        if (!value) parseErrors += 1;
      } catch {
        parseErrors += 1;
      }
      entries.push({ line, value, byteOffset, byteLength: lineBytesLen + 1 });
    }


    return {
      path: filePath,
      lines,
      entries,
      previousOffset: requestedOffset,
      startOffset,
      nextOffset,
      fileSize,
      ino: st.ino,
      truncated: resetOccurred,
      resetOccurred,
      hasMore: startOffset + toRead < fileSize && nextOffset > startOffset,
      skippedOversizedLines,
      parseErrors,
    };
  } finally {
    fs.closeSync(fd);
  }
}
