import type { Readable, Writable } from 'node:stream';
import { createNdjsonLineReader, encodeNdjson, DEFAULT_MAX_LINE_BYTES } from './codec.js';

export interface NdjsonStreamBindingOptions {
  stream: Readable & Writable;
  maxLineBytes?: number;
  onObject: (obj: unknown) => void;
  onOverflow?: (info: { byteLength: number }) => void;
  onError?: (err: Error) => void;
  onEnd?: () => void;
}

export interface NdjsonStreamBinding {
  send(obj: unknown): boolean;
  writeAndWaitDrain(obj: unknown): Promise<void>;
  writableLength(): number;
  dispose(): void;
}

export function attachNdjsonStream(opts: NdjsonStreamBindingOptions): NdjsonStreamBinding {
  const maxBytes = opts.maxLineBytes ?? DEFAULT_MAX_LINE_BYTES;
  const reader = createNdjsonLineReader({
    maxLineBytes: maxBytes,
    onLine(line) {
      let parsed: unknown;
      try {
        parsed = JSON.parse(line);
      } catch (err) {
        opts.onError?.(err instanceof Error ? new Error(`Invalid NDJSON JSON line: ${err.message}`) : new Error('Invalid JSON line'));
        return;
      }
      opts.onObject(parsed);
    },
    onOverflow(info) {
      opts.onOverflow?.(info);
    },
  });

  const onData = (chunk: Buffer) => {
    reader.push(chunk);
  };
  const onEnd = () => {
    reader.end();
    opts.onEnd?.();
  };

  opts.stream.on('data', onData);
  opts.stream.on('end', onEnd);

  const binding: NdjsonStreamBinding = {
    send(obj) {
      return opts.stream.write(encodeNdjson(obj));
    },
    writeAndWaitDrain(obj) {
      return new Promise<void>((resolve, reject) => {
        const ok = opts.stream.write(encodeNdjson(obj), (err) => {
          if (err) reject(err);
        });
        if (!ok) {
          const onDrain = () => {
            cleanup();
            resolve();
          };
          const onErr = (e: Error) => {
            cleanup();
            reject(e);
          };
          const cleanup = () => {
            opts.stream.off('drain', onDrain);
            opts.stream.off('error', onErr);
          };
          opts.stream.once('drain', onDrain);
          opts.stream.once('error', onErr);
        } else {
          resolve();
        }
      });
    },
    writableLength() {
      return opts.stream.writableLength;
    },
    dispose() {
      opts.stream.off('data', onData);
      opts.stream.off('end', onEnd);
      reader.end();
    },
  };
  return binding;
}

export async function* iterateNdjson<T = unknown>(stream: Readable, opts?: { maxLineBytes?: number }): AsyncIterable<T> {
  const queue: T[] = [];
  let wake: (() => void) | null = null;
  let finished = false;
  let failure: Error | null = null;

  const reader = createNdjsonLineReader({
    maxLineBytes: opts?.maxLineBytes ?? DEFAULT_MAX_LINE_BYTES,
    onLine(line) {
      queue.push(JSON.parse(line) as T);
      wake?.();
    },
    onOverflow(info) {
      failure = new Error(`NDJSON line exceeds maxLineBytes (${info.byteLength})`);
      wake?.();
    },
  });

  const onData = (c: Buffer) => reader.push(c);
  const onEnd = () => {
    reader.end();
    finished = true;
    wake?.();
  };
  const onError = (e: Error) => {
    failure = e;
    finished = true;
    wake?.();
  };

  stream.on('data', onData);
  stream.on('end', onEnd);
  stream.on('error', onError);
  try {
    while (true) {
      while (queue.length > 0) yield queue.shift()!;
      if (failure) throw failure;
      if (finished) return;
      await new Promise<void>((r) => {
        wake = r;
      });
    }
  } finally {
    stream.off('data', onData);
    stream.off('end', onEnd);
    stream.off('error', onError);
  }
}
