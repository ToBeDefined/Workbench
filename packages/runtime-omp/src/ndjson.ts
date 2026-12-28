import { OmpRpcError } from './errors.js';

export const DEFAULT_NDJSON_MAX_LINE_BYTES = 1024 * 1024;

export interface NdjsonByteSplitterOptions {
  maxLineBytes?: number;
  onLine: (line: Buffer) => void;
  onOverflow?: (info: { byteLength: number }) => void;
}

/**
 * Binary-safe NDJSON line splitter. UTF-8 multi-byte sequences never contain 0x0a, so scanning raw
 * bytes for LF and decoding each complete line with utf8 never splits a code point across chunks.
 * Multi-chunk lines buffer pieces in an array (O(1) amortized concat per line, never O(n^2)).
 */
export class NdjsonByteSplitter {
  readonly maxLineBytes: number;
  private chunks: Buffer[] = [];
  private pendingLen = 0;
  private discarding = false;
  private discardedBytes = 0;
  private readonly onLine: (line: Buffer) => void;
  private readonly onOverflow?: (info: { byteLength: number }) => void;

  constructor(options: NdjsonByteSplitterOptions) {
    this.maxLineBytes = options.maxLineBytes ?? DEFAULT_NDJSON_MAX_LINE_BYTES;
    this.onLine = options.onLine;
    if (options.onOverflow !== undefined) this.onOverflow = options.onOverflow;
  }

  private clearLine(): void {
    this.chunks = [];
    this.pendingLen = 0;
  }

  push(chunk: Buffer | Uint8Array): void {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    if (buf.length === 0) return;
    let offset = 0;

    if (this.discarding) {
      const nl = buf.indexOf(0x0a, 0);
      if (nl === -1) {
        this.discardedBytes += buf.length;
        return;
      }
      const droppedTotal = this.discardedBytes + nl;
      this.discarding = false;
      this.discardedBytes = 0;
      this.onOverflow?.({ byteLength: droppedTotal });
      offset = nl + 1;
    }

    while (offset < buf.length) {
      const nl = buf.indexOf(0x0a, offset);
      if (nl === -1) {
        const tailLen = buf.length - offset;
        if (this.pendingLen + tailLen > this.maxLineBytes) {
          this.discarding = true;
          this.discardedBytes = this.pendingLen + tailLen;
          this.clearLine();
          return;
        }
        this.chunks.push(Buffer.from(buf.subarray(offset)));
        this.pendingLen += tailLen;
        return;
      }

      const pieceLen = nl - offset;
      const totalLineBytes = this.pendingLen + pieceLen;
      if (totalLineBytes > this.maxLineBytes) {
        this.clearLine();
        this.onOverflow?.({ byteLength: totalLineBytes });
        offset = nl + 1;
        continue;
      }

      let lineEnd = nl;
      if (lineEnd > offset && buf[lineEnd - 1] === 0x0d) lineEnd -= 1;

      if (this.chunks.length === 0) {
        if (lineEnd > offset) this.onLine(Buffer.from(buf.subarray(offset, lineEnd)));
      } else {
        this.chunks.push(Buffer.from(buf.subarray(offset, nl)));
        const joined = Buffer.concat(this.chunks, totalLineBytes);
        this.clearLine();
        const endPos = joined.length > 0 && joined[joined.length - 1] === 0x0d ? joined.length - 1 : joined.length;
        if (endPos > 0) this.onLine(joined.subarray(0, endPos));
      }
      offset = nl + 1;
    }
  }

  flush(): void {
    if (this.discarding) {
      const droppedTotal = this.discardedBytes;
      this.discarding = false;
      this.discardedBytes = 0;
      this.clearLine();
      this.onOverflow?.({ byteLength: droppedTotal });
      return;
    }
    if (this.chunks.length > 0) {
      const joined = Buffer.concat(this.chunks, this.pendingLen);
      this.clearLine();
      const endPos = joined.length > 0 && joined[joined.length - 1] === 0x0d ? joined.length - 1 : joined.length;
      if (endPos > 0) this.onLine(joined.subarray(0, endPos));
    }
  }

  get bufferedBytes(): number {
    return this.pendingLen;
  }

  get isDiscarding(): boolean {
    return this.discarding;
  }

  reset(): void {
    this.clearLine();
    this.discarding = false;
    this.discardedBytes = 0;
  }
}

export function parseNdjsonObjectLine(line: Buffer | string): Record<string, unknown> {
  const text = typeof line === 'string' ? line : line.toString('utf8');
  const parsed: unknown = JSON.parse(text);
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new OmpRpcError({
      domainCode: 'INVALID_INPUT',
      reasonCode: 'invalid_ndjson_frame',
      retryable: false,
      message: 'NDJSON line is not a JSON object',
    });
  }
  return parsed as Record<string, unknown>;
}

export function encodeNdjsonLine(value: unknown): string {
  return JSON.stringify(value) + '\n';
}

export function measureNdjsonLineBytes(lineWithNewline: string): number {
  return Buffer.byteLength(lineWithNewline, 'utf8');
}
