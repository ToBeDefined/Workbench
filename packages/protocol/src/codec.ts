import { StringDecoder } from 'node:string_decoder';

export const DEFAULT_MAX_LINE_BYTES = 8 * 1024 * 1024;

export interface NdjsonLineReaderOptions {
  maxLineBytes?: number;
  onLine: (line: string) => void;
  onOverflow?: (info: { byteLength: number }) => void;
}

export interface NdjsonLineReader {
  push(chunk: Buffer | Uint8Array | string): void;
  write(chunk: Buffer | Uint8Array | string): void;
  end(): void;
  flush(): void;
  reset(): void;
  readonly overflowed: boolean;
  readonly pendingBytes: number;
}

export function createNdjsonLineReader(options: NdjsonLineReaderOptions): NdjsonLineReader {
  const maxLineBytes = options.maxLineBytes ?? DEFAULT_MAX_LINE_BYTES;
  if (!Number.isFinite(maxLineBytes) || maxLineBytes <= 0) throw new Error('maxLineBytes must be a positive number');
  const decoder = new StringDecoder('utf8');
  let pending = '';
  let pendingBytes = 0;
  let overflowed = false;
  let ended = false;

  const emitLine = (raw: string) => {
    const line = raw.endsWith('\r') ? raw.slice(0, -1) : raw;
    if (line.trim().length === 0) return;
    options.onLine(line);
  };

  const triggerOverflow = (bytes: number) => {
    overflowed = true;
    pending = '';
    pendingBytes = 0;
    options.onOverflow?.({ byteLength: bytes });
  };

  const feed = (chunk: Buffer | Uint8Array | string) => {
    if (overflowed || ended) return;
    const buf = typeof chunk === 'string' ? Buffer.from(chunk, 'utf8') : Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    pending += decoder.write(buf);
    pendingBytes += buf.byteLength;

    let start = 0;
    let consumedBytes = 0;
    while (true) {
      const nl = pending.indexOf('\n', start);
      if (nl === -1) break;
      const rawSegment = pending.slice(start, nl + 1);
      consumedBytes += Buffer.byteLength(rawSegment, 'utf8');
      const content = pending.slice(start, nl);
      start = nl + 1;

      const lineByteLen = Buffer.byteLength(content, 'utf8');
      if (lineByteLen > maxLineBytes) {
        triggerOverflow(lineByteLen);
        return;
      }
      emitLine(content);
    }

    if (start > 0) {
      pending = pending.slice(start);
      pendingBytes = Math.max(0, pendingBytes - consumedBytes);
    }

    if (!overflowed && pendingBytes > maxLineBytes) {
      triggerOverflow(pendingBytes);
    }
  };

  const finish = () => {
    if (ended || overflowed) return;
    ended = true;
    pending += decoder.end();
    pendingBytes = Buffer.byteLength(pending, 'utf8');
    if (pendingBytes > maxLineBytes) {
      triggerOverflow(pendingBytes);
      return;
    }
    if (pending.length > 0) emitLine(pending);
    pending = '';
    pendingBytes = 0;
  };

  return {
    push: feed,
    write: feed,
    end: finish,
    flush: finish,
    reset() {
      pending = '';
      pendingBytes = 0;
      overflowed = false;
      ended = false;
      (decoder as unknown as { end(): string }).end();
    },
    get overflowed() {
      return overflowed;
    },
    get pendingBytes() {
      return pendingBytes;
    },
  };
}

export function encodeNdjson(value: unknown): string {
  return JSON.stringify(value) + '\n';
}
