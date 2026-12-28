import fs from 'node:fs';
import path from 'node:path';
import { redactSecrets } from '@wb/policy/redact';

export interface WireLogger {
  record(dir: 'in' | 'out', frame: unknown): void;
  flush(): Promise<void>;
  close(): Promise<void>;
  stats(): WireLoggerStats;
}

export interface WireLoggerStats {
  writtenLines: number;
  droppedRecords: number;
  writeErrors: number;
  rotations: number;
  queuedCount: number;
}

export interface WireLoggerOptions {
  filePath: string;
  maxFileBytes?: number;
  maxQueueDepth?: number;
  maxRotatedFiles?: number;
  maxBatchLines?: number;
}

/**
 * Non-blocking async NDJSON wire recorder. Applies redactSecrets synchronously on a bounded queue,
 * writes asynchronously through an ordered promise chain, rotates at maxFileBytes, and swallows all
 * IO errors so logging can never stall or crash the protocol stream.
 */
export function createWireLogger(options: WireLoggerOptions): WireLogger {
  const filePath = path.resolve(options.filePath);
  const maxFileBytes = options.maxFileBytes ?? 16 * 1024 * 1024;
  const maxQueueDepth = options.maxQueueDepth ?? 1000;
  const maxRotatedFiles = options.maxRotatedFiles ?? 2;
  const maxBatchLines = options.maxBatchLines ?? 64;

  const queue: string[] = [];
  let accepting = true;
  let handle: fs.promises.FileHandle | null = null;
  let currentFileBytes: number | null = null;
  let draining = false;
  let drainChain: Promise<void> = Promise.resolve();
  let writtenLines = 0;
  let droppedRecords = 0;
  let writeErrors = 0;
  let rotations = 0;

  async function ensureHandle(): Promise<fs.promises.FileHandle> {
    if (handle) return handle;
    await fs.promises.mkdir(path.dirname(filePath), { recursive: true, mode: 0o700 });
    handle = await fs.promises.open(filePath, 'a', 0o600);
    try { await handle.chmod(0o600); } catch {}
    if (currentFileBytes === null) {
      try {
        const st = await handle.stat();
        currentFileBytes = st.size;
      } catch {
        currentFileBytes = 0;
      }
    }
    return handle;
  }

  async function closeHandle(): Promise<void> {
    if (!handle) return;
    const h = handle;
    handle = null;
    try { await h.close(); } catch {}
  }

  async function rotateIfNeeded(batchBytes: number): Promise<void> {
    if (currentFileBytes === null) await ensureHandle();
    const size = currentFileBytes ?? 0;
    if (size > 0 && size + batchBytes > maxFileBytes) {
      await closeHandle();
      for (let i = maxRotatedFiles - 1; i >= 1; i--) {
        try { await fs.promises.rename(`${filePath}.${i}`, `${filePath}.${i + 1}`); } catch {}
      }
      try {
        await fs.promises.rename(filePath, `${filePath}.1`);
      } catch {
        // If rename fails, keep appending to current file rather than dropping or crashing protocol.
      }
      currentFileBytes = 0;
      rotations += 1;
    }
  }

  async function drainAll(): Promise<void> {
    while (queue.length > 0) {
      const batch = queue.splice(0, Math.min(maxBatchLines, queue.length));
      const payload = batch.join('\n') + '\n';
      const batchBytes = Buffer.byteLength(payload, 'utf8');
      try {
        await rotateIfNeeded(batchBytes);
        const h = await ensureHandle();
        await h.write(payload, null, 'utf8');
        currentFileBytes = (currentFileBytes ?? 0) + batchBytes;
        writtenLines += batch.length;
      } catch {
        writeErrors += batch.length;
        currentFileBytes = null;
        await closeHandle();
      }
    }
  }

  function kick(): void {
    if (draining) return;
    draining = true;
    drainChain = drainChain
      .then(async () => {
        try { await drainAll(); } catch { writeErrors += 1; }
      })
      .finally(() => {
        draining = false;
      });
  }

  return {
    record(dir, frame) {
      if (!accepting) return;
      try {
        const redacted = redactSecrets(frame);
        const line = JSON.stringify({ dir, t: Date.now(), frame: redacted });
        if (typeof line !== 'string') return;
        if (queue.length >= maxQueueDepth) {
          droppedRecords += 1;
          return;
        }
        queue.push(line);
        kick();
      } catch {
        writeErrors += 1;
      }
    },
    async flush() {
      for (;;) {
        kick();
        await drainChain;
        if (queue.length === 0) break;
      }
    },
    async close() {
      if (!accepting) {
        await drainChain;
        await closeHandle();
        return;
      }
      accepting = false;
      for (;;) {
        kick();
        await drainChain;
        if (queue.length === 0) break;
      }
      await closeHandle();
    },
    stats() {
      return {
        writtenLines,
        droppedRecords,
        writeErrors,
        rotations,
        queuedCount: queue.length,
      };
    },
  };
}
