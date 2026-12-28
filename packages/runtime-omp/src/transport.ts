import { OmpRpcError, frameTooLargeError } from './errors.js';
import { NdjsonByteSplitter, DEFAULT_NDJSON_MAX_LINE_BYTES, parseNdjsonObjectLine } from './ndjson.js';

export { NdjsonByteSplitter, parseNdjsonObjectLine };

export interface ReadableLike {
  on(event: string, listener: (...args: any[]) => void): unknown;
  off?(event: string, listener: (...args: any[]) => void): unknown;
  removeListener?(event: string, listener: (...args: any[]) => void): unknown;
}

export interface WritableLike {
  write(chunk: string | Buffer, encodingOrCb?: unknown, cb?: unknown): boolean;
  end?(): void;
  on?(event: string, listener: (...args: any[]) => void): unknown;
  off?(event: string, listener: (...args: any[]) => void): unknown;
  removeListener?(event: string, listener: (...args: any[]) => void): unknown;
}

export interface WireTransportOptions {
  stdout: ReadableLike;
  stdin: WritableLike;
  stderr?: ReadableLike;
  maxLineBytes?: number;
  maxFrameBytes?: number;
  onFrame: (frame: Record<string, unknown>) => void;
  onProtocolError?: (err: Error) => void;
  onStdoutEnd?: () => void;
  onStderrChunk?: (chunk: Buffer) => void;
}

function removeListener(target: ReadableLike | WritableLike, event: string, fn: (...args: any[]) => void): void {
  if (typeof target.off === 'function') target.off(event, fn);
  else if (typeof target.removeListener === 'function') target.removeListener(event, fn);
}

/**
 * Byte-stream NDJSON transport for omp stdio. Handles multi-MB line slicing, CRLF, partial UTF-8 splits,
 * oversized-line overflow skipping, stdin EPIPE guarding, and send-side maxFrameBytes hard check.
 */
export class WireTransport {
  readonly stdout: ReadableLike;
  readonly stdin: WritableLike;
  readonly stderr?: ReadableLike;
  readonly maxLineBytes: number;
  private maxFrameBytes: number;
  private readonly onFrame: (frame: Record<string, unknown>) => void;
  private readonly onProtocolError?: (err: Error) => void;
  private readonly onStdoutEnd?: () => void;
  private readonly onStderrChunk?: (chunk: Buffer) => void;
  private splitter: NdjsonByteSplitter;
  private started = false;
  private closed = false;
  private endNotified = false;
  readonly stats = { framesIn: 0, framesOut: 0, bytesIn: 0, linesOverflowed: 0, parseErrors: 0, stdinErrors: 0 };

  constructor(options: WireTransportOptions) {
    this.stdout = options.stdout;
    this.stdin = options.stdin;
    if (options.stderr !== undefined) this.stderr = options.stderr;
    this.maxLineBytes = options.maxLineBytes ?? DEFAULT_NDJSON_MAX_LINE_BYTES;
    this.maxFrameBytes = options.maxFrameBytes ?? DEFAULT_NDJSON_MAX_LINE_BYTES;
    this.onFrame = options.onFrame;
    if (options.onProtocolError !== undefined) this.onProtocolError = options.onProtocolError;
    if (options.onStdoutEnd !== undefined) this.onStdoutEnd = options.onStdoutEnd;
    if (options.onStderrChunk !== undefined) this.onStderrChunk = options.onStderrChunk;

    this.splitter = new NdjsonByteSplitter({
      maxLineBytes: this.maxLineBytes,
      onLine: (line) => this.handleLine(line),
      onOverflow: ({ byteLength }) => {
        this.stats.linesOverflowed += 1;
        this.onProtocolError?.(
          new OmpRpcError({
            domainCode: 'FRAME_TOO_LARGE',
            reasonCode: 'ndjson_line_overflow',
            retryable: false,
            message: `omp stdout NDJSON line exceeded maxLineBytes (${byteLength} > ${this.maxLineBytes}); skipped oversized line`,
            details: { byteLength, maxLineBytes: this.maxLineBytes },
          }),
        );
      },
    });
  }

  private handleLine(line: Buffer): void {
    if (line.length === 0) return;
    const text = line.toString('utf8');
    if (text.trim().length === 0) return;
    let parsed: Record<string, unknown>;
    try {
      parsed = parseNdjsonObjectLine(text);
    } catch (e) {
      this.stats.parseErrors += 1;
      this.onProtocolError?.(e instanceof Error ? e : new Error(String(e)));
      return;
    }
    this.stats.framesIn += 1;
    this.onFrame(parsed);
  }

  private readonly onStdoutData = (chunk: Buffer | string): void => {
    if (this.closed) return;
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk, 'utf8');
    this.stats.bytesIn += buf.length;
    this.splitter.push(buf);
  };

  private readonly onStdoutEndEvent = (): void => {
    if (this.closed || this.endNotified) return;
    this.endNotified = true;
    this.splitter.flush();
    this.onStdoutEnd?.();
  };

  private readonly onStderrData = (chunk: Buffer | string): void => {
    if (this.closed) return;
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk, 'utf8');
    this.onStderrChunk?.(buf);
  };

  private readonly onStderrError = (): void => {};

  private readonly onStdinError = (): void => {
    if (this.closed) return;
    this.stats.stdinErrors += 1;
    this.onProtocolError?.(
      new OmpRpcError({
        domainCode: 'INFRA_ERROR',
        reasonCode: 'stdin_write_error',
        retryable: false,
        message: 'omp stdin stream emitted an error (child may have exited)',
      }),
    );
  };

  start(): void {
    if (this.started || this.closed) return;
    this.started = true;
    this.stdout.on('data', this.onStdoutData);
    this.stdout.on('end', this.onStdoutEndEvent);
    this.stdout.on('close', this.onStdoutEndEvent);
    if (this.stderr) {
      this.stderr.on('data', this.onStderrData);
      this.stderr.on('error', this.onStderrError);
    }
    this.stdin.on?.('error', this.onStdinError);
  }

  setMaxFrameBytes(maxFrameBytes: number): void {
    if (Number.isFinite(maxFrameBytes) && maxFrameBytes > 0) this.maxFrameBytes = Math.floor(maxFrameBytes);
  }

  getSendLimitBytes(): number {
    return this.maxFrameBytes;
  }

  send(frame: Record<string, unknown>): number {
    if (this.closed) {
      throw new OmpRpcError({
        domainCode: 'CANCELLED',
        reasonCode: 'transport_closed',
        retryable: false,
        message: 'Cannot send frame on a closed omp transport',
      });
    }
    const json = JSON.stringify(frame);
    if (json === undefined) {
      throw new OmpRpcError({ domainCode: 'INVALID_INPUT', reasonCode: 'non_serializable_command', retryable: false, message: 'Command is not JSON-serializable' });
    }
    const byteLength = Buffer.byteLength(json, 'utf8');
    if (byteLength >= this.maxFrameBytes) {
      throw frameTooLargeError(byteLength, this.maxFrameBytes);
    }
    const line = json + '\n';
    this.stdin.write(line, 'utf8');
    this.stats.framesOut += 1;
    return byteLength;
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    removeListener(this.stdout, 'data', this.onStdoutData);
    removeListener(this.stdout, 'end', this.onStdoutEndEvent);
    removeListener(this.stdout, 'close', this.onStdoutEndEvent);
    if (this.stderr) {
      removeListener(this.stderr, 'data', this.onStderrData);
      removeListener(this.stderr, 'error', this.onStderrError);
    }
    removeListener(this.stdin, 'error', this.onStdinError);
    this.splitter.reset();
  }
}
