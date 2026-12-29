import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';

export interface SpoolCasSink {
  putStream(
    source: NodeJS.ReadableStream | AsyncIterable<Uint8Array | string>,
    opts: { mimeType: string; maxBytes?: number },
  ): Promise<{ sha256: string; bytes: number }>;
}

export interface SpoolStreamSummary {
  path: string;
  bytes: number;
  sha256: string;
  headBytes: number;
  tailBytes: number;
  truncated: boolean;
  casSha256?: string;
  casBytes?: number;
}

export class CircularByteRing {
  private readonly buf: Buffer;
  private writePos = 0;
  private filled = 0;

  constructor(readonly capacity: number) {
    this.buf = Buffer.alloc(Math.max(1, Math.floor(capacity)));
  }

  get size(): number {
    return this.filled;
  }

  push(chunk: Buffer): void {
    const n = chunk.length;
    if (n === 0) return;
    const cap = this.buf.length;
    if (n >= cap) {
      chunk.copy(this.buf, 0, n - cap);
      this.writePos = 0;
      this.filled = cap;
      return;
    }
    const first = Math.min(n, cap - this.writePos);
    chunk.copy(this.buf, this.writePos, 0, first);
    if (n > first) chunk.copy(this.buf, 0, first, n);
    this.writePos = (this.writePos + n) % cap;
    this.filled = Math.min(cap, this.filled + n);
  }

  toBuffer(): Buffer {
    const cap = this.buf.length;
    if (this.filled < cap || this.writePos === 0) {
      return Buffer.from(this.buf.subarray(0, this.filled));
    }
    const out = Buffer.alloc(this.filled);
    this.buf.copy(out, 0, this.writePos, cap);
    this.buf.copy(out, cap - this.writePos, 0, this.writePos);
    return out;
  }
}

export interface SpoolStreamWriterOptions {
  headWindowBytes?: number;
  tailWindowBytes?: number;
}

export class SpoolStreamWriter {
  readonly fd: number;
  readonly filePath: string;
  bytes = 0;
  private readonly hash = crypto.createHash('sha256');
  private readonly headChunks: Buffer[] = [];
  private headBytes = 0;
  private readonly tailRing: CircularByteRing;
  private readonly headWindowBytes: number;
  private closed = false;
  private summary: SpoolStreamSummary | null = null;

  constructor(filePath: string, opts: SpoolStreamWriterOptions = {}) {
    this.filePath = path.resolve(filePath);
    this.headWindowBytes = Math.max(0, opts.headWindowBytes ?? 256 * 1024);
    this.tailRing = new CircularByteRing(Math.max(1, opts.tailWindowBytes ?? 256 * 1024));
    fs.mkdirSync(path.dirname(this.filePath), { recursive: true, mode: 0o700 });
    this.fd = fs.openSync(this.filePath, 'w', 0o600);
  }

  get isClosed(): boolean {
    return this.closed;
  }

  write(chunk: Buffer | string): void {
    if (this.closed) return;
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk, 'utf8');
    if (buf.length === 0) return;
    this.hash.update(buf);
    let offset = 0;
    while (offset < buf.length) {
      offset += fs.writeSync(this.fd, buf, offset, buf.length - offset);
    }
    if (this.headBytes < this.headWindowBytes) {
      const take = Math.min(buf.length, this.headWindowBytes - this.headBytes);
      const part = Buffer.from(buf.subarray(0, take));
      this.headChunks.push(part);
      this.headBytes += take;
    }
    this.tailRing.push(buf);
    this.bytes += buf.length;
  }

  headBuffer(): Buffer {
    return Buffer.concat(this.headChunks, this.headBytes);
  }

  tailBuffer(): Buffer {
    return this.tailRing.toBuffer();
  }

  close(): SpoolStreamSummary {
    if (this.summary) return this.summary;
    if (!this.closed) {
      this.closed = true;
      try { fs.closeSync(this.fd); } catch { /* already closed */ }
    }
    const sha256 = this.hash.digest('hex');
    const truncated = this.bytes > this.headWindowBytes + this.tailRing.capacity;
    this.summary = {
      path: this.filePath,
      bytes: this.bytes,
      sha256,
      headBytes: this.headBytes,
      tailBytes: this.tailRing.size,
      truncated,
    };
    return this.summary;
  }

  async uploadToCas(sink: SpoolCasSink, mimeType = 'text/plain; charset=utf-8'): Promise<SpoolStreamSummary> {
    const base = this.close();
    const stream = fs.createReadStream(this.filePath, { highWaterMark: 64 * 1024 });
    try {
      const res = await sink.putStream(stream, { mimeType });
      return { ...base, casSha256: res.sha256, casBytes: res.bytes };
    } finally {
      stream.destroy();
    }
  }

  static readHeadTailWindow(filePath: string, maxWindowBytes = 1024 * 1024): { head: Buffer; tail: Buffer; totalBytes: number; truncated: boolean } {
    const stat = fs.statSync(filePath);
    const totalBytes = stat.size;
    const maxW = Math.max(0, Math.floor(maxWindowBytes));
    const fd = fs.openSync(filePath, 'r');
    try {
      const headLen = Math.min(totalBytes, maxW);
      const head = Buffer.alloc(headLen);
      let hRead = 0;
      while (hRead < headLen) hRead += fs.readSync(fd, head, hRead, headLen - hRead, hRead);
      const tailLen = Math.min(totalBytes, maxW);
      const tail = Buffer.alloc(tailLen);
      let tRead = 0;
      const tailStart = totalBytes - tailLen;
      while (tRead < tailLen) tRead += fs.readSync(fd, tail, tRead, tailLen - tRead, tailStart + tRead);
      return { head, tail, totalBytes, truncated: totalBytes > headLen + tailLen };
    } finally {
      fs.closeSync(fd);
    }
  }
}

export interface DualSpoolResult {
  stdout: SpoolStreamSummary;
  stderr: SpoolStreamSummary;
}

export class SpoolWriter {
  readonly stdout: SpoolStreamWriter;
  readonly stderr: SpoolStreamWriter;
  private closedResult: DualSpoolResult | null = null;

  constructor(opts: { stdoutPath: string; stderrPath: string; headWindowBytes?: number; tailWindowBytes?: number }) {
    this.stdout = new SpoolStreamWriter(opts.stdoutPath, opts);
    this.stderr = new SpoolStreamWriter(opts.stderrPath, opts);
  }

  writeStdout(chunk: Buffer | string): void {
    this.stdout.write(chunk);
  }

  writeStderr(chunk: Buffer | string): void {
    this.stderr.write(chunk);
  }

  close(): DualSpoolResult {
    if (this.closedResult) return this.closedResult;
    this.closedResult = { stdout: this.stdout.close(), stderr: this.stderr.close() };
    return this.closedResult;
  }

  async uploadToCas(sink: SpoolCasSink): Promise<DualSpoolResult> {
    const closed = this.close();
    const [out, err] = await Promise.all([
      this.stdout.uploadToCas(sink),
      this.stderr.uploadToCas(sink),
    ]);
    void closed;
    return { stdout: out, stderr: err };
  }
}
