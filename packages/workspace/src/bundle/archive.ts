import fsp from 'node:fs/promises';
import path from 'node:path';

export const TAR_BLOCK_SIZE = 512;

export class BundleArchiveError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(`${code}: ${message}`);
    this.name = 'BundleArchiveError';
    this.code = code;
  }
}

export interface TarEntryMeta {
  path: string;
  mode: number;
  size: number;
  typeflag: string;
}

export interface WriteTarEntry {
  path: string;
  mode?: number | undefined;
  data: Uint8Array | AsyncIterable<Uint8Array> | Iterable<Uint8Array>;
}

function writeOctal(buf: Buffer, offset: number, width: number, value: number): void {
  const str = Math.floor(value).toString(8).padStart(width - 1, '0');
  if (str.length > width - 1 || !/^[0-7]+$/.test(str)) {
    throw new BundleArchiveError('TAR_NUMERIC_OVERFLOW', `value ${value} does not fit octal field width ${width}`);
  }
  buf.write(str, offset, width - 1, 'ascii');
  buf[offset + width - 1] = 0;
}

export function splitUstarPath(relPath: string): { name: Buffer; prefix: Buffer } {
  if (typeof relPath !== 'string' || relPath.length === 0) {
    throw new BundleArchiveError('INVALID_TAR_PATH', 'empty tar entry path');
  }
  if (relPath.includes('\0') || relPath.includes('\\') || relPath.startsWith('/') || /^[A-Za-z]:/.test(relPath)) {
    throw new BundleArchiveError('INVALID_TAR_PATH', `unsafe tar path: ${JSON.stringify(relPath)}`);
  }
  const segments = relPath.split('/');
  if (segments.some((s) => s === '' || s === '.' || s === '..')) {
    throw new BundleArchiveError('INVALID_TAR_PATH', `path traversal segment in tar path: ${relPath}`);
  }
  if (segments.some((s) => s === '.git')) {
    throw new BundleArchiveError('INVALID_TAR_PATH', `.git directory is forbidden inside bundle entries: ${relPath}`);
  }

  const full = Buffer.from(relPath, 'utf8');
  if (full.byteLength <= 100) return { name: full, prefix: Buffer.alloc(0) };
  if (full.byteLength > 255) {
    throw new BundleArchiveError('TAR_PATH_TOO_LONG', `path exceeds 255 UTF-8 bytes ustar limit (${full.byteLength}): ${relPath.slice(0, 80)}...`);
  }

  const slashPositions: number[] = [];
  for (let i = 0; i < full.byteLength; i += 1) {
    if (full[i] === 0x2f) slashPositions.push(i);
  }
  for (let i = slashPositions.length - 1; i >= 0; i -= 1) {
    const slash = slashPositions[i];
    const prefixLen = slash;
    const nameLen = full.byteLength - slash - 1;
    if (prefixLen > 0 && prefixLen <= 155 && nameLen > 0 && nameLen <= 100) {
      return {
        name: Buffer.from(full.subarray(slash + 1)),
        prefix: Buffer.from(full.subarray(0, slash)),
      };
    }
  }
  throw new BundleArchiveError('TAR_PATH_UNSPLITTABLE', `path cannot be split into ustar name<=100 and prefix<=155: ${relPath.slice(0, 80)}`);
}

export function encodeUstarHeader(meta: { path: string; size: number; mode?: number | undefined; typeflag?: string | undefined }): Buffer {
  const { name, prefix } = splitUstarPath(meta.path);
  const header = Buffer.alloc(TAR_BLOCK_SIZE, 0);
  name.copy(header, 0);
  const mode = meta.mode ?? 0o644;
  writeOctal(header, 100, 8, mode & 0o7777);
  writeOctal(header, 108, 8, 0);
  writeOctal(header, 116, 8, 0);
  writeOctal(header, 124, 12, meta.size);
  writeOctal(header, 136, 12, 0);

  header.fill(0x20, 148, 156);
  header[156] = meta.typeflag ? meta.typeflag.charCodeAt(0) : 0x30;

  Buffer.from('ustar\0', 'ascii').copy(header, 257);
  Buffer.from('00', 'ascii').copy(header, 263);
  writeOctal(header, 329, 8, 0);
  writeOctal(header, 337, 8, 0);
  prefix.copy(header, 345);

  let sum = 0;
  for (let i = 0; i < TAR_BLOCK_SIZE; i += 1) sum += header[i];
  const chksumStr = sum.toString(8).padStart(6, '0');
  header.write(chksumStr, 148, 6, 'ascii');
  header[154] = 0;
  header[155] = 0x20;
  return header;
}

function isAllZero(buf: Buffer): boolean {
  for (let i = 0; i < buf.byteLength; i += 1) if (buf[i] !== 0) return false;
  return true;
}

async function writeAll(fd: fsp.FileHandle, buf: Uint8Array): Promise<void> {
  let offset = 0;
  while (offset < buf.byteLength) {
    const res = await fd.write(buf, offset, buf.byteLength - offset, null);
    offset += res.bytesWritten;
  }
}

async function* toAsyncBytes(data: WriteTarEntry['data']): AsyncIterable<Uint8Array> {
  if (Buffer.isBuffer(data) || data instanceof Uint8Array) {
    yield data;
    return;
  }
  for await (const chunk of data) yield chunk;
}

export async function writeTarArchive(entries: ReadonlyArray<WriteTarEntry> | AsyncIterable<WriteTarEntry>, outPath: string): Promise<void> {
  await fsp.mkdir(path.dirname(outPath), { recursive: true });
  const fd = await fsp.open(outPath, 'w', 0o600);
  try {
    const iterable = Symbol.asyncIterator in (entries as object) ? (entries as AsyncIterable<WriteTarEntry>) : (async function* () {
      for (const e of entries as ReadonlyArray<WriteTarEntry>) yield e;
    })();

    for await (const entry of iterable) {
      const bytes = toAsyncBytes(entry.data);
      let size: number;
      if (Buffer.isBuffer(entry.data) || entry.data instanceof Uint8Array) {
        size = entry.data.byteLength;
      } else {
        // Pre-buffer per-entry only when size unknown to iterable: measure chunks once in bounded memory per entry.
        const parts: Buffer[] = [];
        let total = 0;
        for await (const chunk of bytes) {
          const b = Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
          parts.push(b);
          total += b.byteLength;
        }
        size = total;
        const header0 = encodeUstarHeader({ path: entry.path, size, mode: entry.mode ?? 0o644, typeflag: '0' });
        await writeAll(fd, header0);
        for (const part of parts) await writeAll(fd, part);
        const pad0 = (TAR_BLOCK_SIZE - (size % TAR_BLOCK_SIZE)) % TAR_BLOCK_SIZE;
        if (pad0 > 0) await writeAll(fd, Buffer.alloc(pad0, 0));
        continue;
      }

      const header = encodeUstarHeader({ path: entry.path, size, mode: entry.mode ?? 0o644, typeflag: '0' });
      await writeAll(fd, header);
      let written = 0;
      for await (const chunk of toAsyncBytes(entry.data)) {
        await writeAll(fd, chunk);
        written += chunk.byteLength;
      }
      if (written !== size) {
        throw new BundleArchiveError('TAR_SIZE_MISMATCH', `entry ${entry.path} wrote ${written} bytes, expected ${size}`);
      }
      const pad = (TAR_BLOCK_SIZE - (size % TAR_BLOCK_SIZE)) % TAR_BLOCK_SIZE;
      if (pad > 0) await writeAll(fd, Buffer.alloc(pad, 0));
    }
    await writeAll(fd, Buffer.alloc(TAR_BLOCK_SIZE * 2, 0));
  } finally {
    await fd.close();
  }
}

function readOctalField(header: Buffer, offset: number, width: number): number {
  const slice = header.subarray(offset, offset + width).toString('latin1').replace(/\0.*$/, '').trim();
  if (slice === '') return 0;
  if (!/^[0-7]+$/.test(slice)) throw new BundleArchiveError('TAR_INVALID_OCTAL', `invalid octal header field '${slice}'`);
  return parseInt(slice, 8);
}

function readStringField(header: Buffer, offset: number, width: number): string {
  const slice = header.subarray(offset, offset + width);
  const nulIdx = slice.indexOf(0);
  const raw = nulIdx >= 0 ? slice.subarray(0, nulIdx) : slice;
  return raw.toString('utf8');
}

export interface ParseTarOptions {
  signal?: AbortSignal | undefined;
}

/**
 * Streams tar entries one-by-one. Buffers at most partial 512-byte headers plus body chunks;
 * never loads the whole archive into memory. Non-regular entries other than directories are rejected.
 */
export async function parseTarStream(
  source: NodeJS.ReadableStream | AsyncIterable<Uint8Array> | Iterable<Uint8Array>,
  onEntry: (meta: TarEntryMeta, body: AsyncIterable<Buffer>) => Promise<void> | void,
  options: ParseTarOptions = {},
): Promise<{ fileCount: number; totalBytes: number }> {
  const input: AsyncIterator<Uint8Array> = (Symbol.asyncIterator in (source as object)
    ? (source as AsyncIterable<Uint8Array>)[Symbol.asyncIterator]()
    : (async function* () {
      if (Symbol.iterator in (source as object)) {
        for (const c of source as Iterable<Uint8Array>) yield c;
      } else {
        const readable = source as NodeJS.ReadableStream;
        const queue: Uint8Array[] = [];
        const waiters: Array<() => void> = [];
        let ended = false;
        readable.on('data', (c: Buffer | Uint8Array) => {
          queue.push(c);
          for (const w of waiters.splice(0)) w();
        });
        readable.on('end', () => { ended = true; for (const w of waiters.splice(0)) w(); });
        readable.on('error', () => { ended = true; for (const w of waiters.splice(0)) w(); });
        while (!ended || queue.length > 0) {
          if (queue.length === 0) await new Promise<void>((r) => waiters.push(r));
          while (queue.length > 0) yield queue.shift()!;
        }
      }
    })());

  let pending: Buffer = Buffer.alloc(0);
  let inputEnded = false;

  const readUpTo = async (maxBytes: number): Promise<Buffer> => {
    while (pending.byteLength < maxBytes && !inputEnded) {
      const next = await input.next();
      if (next.done) {
        inputEnded = true;
        break;
      }
      if (next.value && next.value.byteLength > 0) {
        const b = Buffer.from(next.value.buffer, next.value.byteOffset, next.value.byteLength);
        pending = pending.byteLength === 0 ? b : Buffer.concat([pending, b]);
      }
    }
    const take = Math.min(maxBytes, pending.byteLength);
    const out = Buffer.from(pending.subarray(0, take));
    pending = pending.subarray(take);
    return out;
  };

  const skipExact = async (count: number) => {
    let remaining = count;
    while (remaining > 0) {
      const chunk = await readUpTo(Math.min(remaining, 64 * 1024));
      if (chunk.byteLength === 0) throw new BundleArchiveError('TAR_TRUNCATED', 'unexpected end of tar stream during payload/padding');
      remaining -= chunk.byteLength;
    }
  };

  let fileCount = 0;
  let totalBytes = 0;
  let sawEndMarker = false;

  try {
    for (let guard = 0; guard < 10_000_000; guard += 1) {
      if (options.signal?.aborted) throw new BundleArchiveError('ABORTED', 'tar parsing aborted');
      const header = await readUpTo(TAR_BLOCK_SIZE);
      if (header.byteLength === 0) break;
      if (header.byteLength !== TAR_BLOCK_SIZE) throw new BundleArchiveError('TAR_TRUNCATED', 'partial 512-byte tar header at end of stream');

      if (isAllZero(header)) {
        sawEndMarker = true;
        break;
      }

      let sum = 0;
      for (let i = 0; i < TAR_BLOCK_SIZE; i += 1) sum += (i >= 148 && i < 156) ? 0x20 : header[i];
      const expectedChksum = readOctalField(header, 148, 8);
      if (sum !== expectedChksum) {
        throw new BundleArchiveError('TAR_CHECKSUM_MISMATCH', `tar header checksum mismatch (computed ${sum}, header ${expectedChksum})`);
      }

      const rawName = readStringField(header, 0, 100);
      const prefix = readStringField(header, 345, 155);
      const entryPath = prefix ? `${prefix}/${rawName}` : rawName;
      if (!entryPath || entryPath.includes('\0')) {
        throw new BundleArchiveError('INVALID_TAR_PATH', 'tar entry has empty or NUL-containing path');
      }

      const mode = readOctalField(header, 100, 8) & 0o7777;
      const size = readOctalField(header, 124, 12);
      const tfRaw = header[156];
      const typeflag = tfRaw === 0 ? '\0' : String.fromCharCode(tfRaw);

      const isRegular = typeflag === '0' || typeflag === '\0';
      const isDir = typeflag === '5';
      if (!isRegular && !isDir) {
        throw new BundleArchiveError('TAR_FORBIDDEN_ENTRY_TYPE', `forbidden tar typeflag '${typeflag === '\0' ? 'NUL' : typeflag}' for entry ${entryPath}`);
      }

      const sizeToConsume = size;
      let delivered = 0;
      const body: AsyncIterable<Buffer> = {
        async *[Symbol.asyncIterator]() {
          while (delivered < sizeToConsume) {
            if (options.signal?.aborted) throw new BundleArchiveError('ABORTED', 'tar parsing aborted');
            const want = Math.min(sizeToConsume - delivered, 256 * 1024);
            const chunk = await readUpTo(want);
            if (chunk.byteLength === 0) throw new BundleArchiveError('TAR_TRUNCATED', `unexpected EOF reading entry ${entryPath}`);
            delivered += chunk.byteLength;
            yield chunk;
          }
        },
      };

      if (isDir) {
        await skipExact(sizeToConsume);
      } else {
        await onEntry({ path: entryPath, mode: mode || 0o644, size: sizeToConsume, typeflag: '0' }, body);
      }

      // Drain unconsumed body bytes (bounded chunks) and skip 512 alignment padding.
      if (delivered < sizeToConsume) {
        await skipExact(sizeToConsume - delivered);
        delivered = sizeToConsume;
      }
      const padBytes = (TAR_BLOCK_SIZE - (sizeToConsume % TAR_BLOCK_SIZE)) % TAR_BLOCK_SIZE;
      if (padBytes > 0) await skipExact(padBytes);

      if (isRegular) {
        fileCount += 1;
        totalBytes += sizeToConsume;
      }
    }
  } finally {
    if (!sawEndMarker && typeof input.return === 'function') {
      await input.return().catch(() => undefined);
    }
  }

  return { fileCount, totalBytes };
}
