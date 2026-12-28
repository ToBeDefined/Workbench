import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { ERROR_CODES, makeDomainError } from '@wb/contracts/errors';
import { linkArtifactsInTx, unlinkOwnerInTx, inShortTransaction } from './links.js';
import { TempSweepRegistry, type SweepResult } from './spool.js';
import { collectGarbageWithContext, recoverGcTrashWithContext, type GarbageCollectOptions, type GarbageCollectResult, type RecoverTrashResult, type GcContext } from './gc.js';
import type { DatabaseSync } from 'node:sqlite';

export const DEFAULT_MAX_OBJECT_BYTES = 2 * 1024 * 1024 * 1024; // 2 GiB
export const MAX_READ_SLICE_BYTES = 1024 * 1024; // 1 MiB

export interface PutArtifactOptions {
  mimeType: string;
  maxBytes?: number;
  keepUntilMs?: number;
}

export interface PutArtifactResult {
  sha256: string;
  bytes: number;
  relPath: string;
}

export interface ReadSliceInput {
  sha256: string;
  byteOffset?: number;
  byteLength?: number;
  lineStart?: number;
  lineEnd?: number;
}

export interface ReadSliceResult {
  sha256: string;
  mimeType: string;
  binary: boolean;
  isBinary: boolean;
  bytesRead: number;
  byteOffset: number;
  text: string | null;
  base64?: string;
  lineStart?: number;
  lineEnd?: number;
  truncated: boolean;
}

export type ArtifactSource = ReadableStream<Uint8Array> | AsyncIterable<Uint8Array | string> | NodeJS.ReadableStream | Buffer | Uint8Array;

export interface ArtifactStoreHooks {
  /** Called AFTER rename into .gc-trash and BEFORE opening the DELETE transaction (outside any open DB tx). */
  beforeDeleteArtifact?: (candidate: { sha256: string; relPath: string; trashPath: string }) => void;
}

export interface OpenArtifactStoreOptions {
  casRoot: string;
  db: DatabaseSync;
  now?: () => number;
  maxObjectBytes?: number;
  hooks?: ArtifactStoreHooks;
}

export function artifactRelPath(sha256: string): string {
  return path.posix.join('artifacts', sha256.slice(0, 2), sha256.slice(2, 4), sha256);
}

function isAsyncIterable(v: unknown): v is AsyncIterable<Uint8Array | string> {
  return !!v && typeof v === 'object' && typeof (v as AsyncIterable<unknown>)[Symbol.asyncIterator] === 'function';
}

function* iterateChunksSync(source: unknown): Generator<Uint8Array | string> {
  if (Buffer.isBuffer(source)) {
    yield source;
    return;
  }
  if (source instanceof Uint8Array) {
    yield source;
    return;
  }
  if (typeof source === 'string') {
    yield Buffer.from(source, 'utf8');
    return;
  }
  throw new Error('unsupported non-async-iterable artifact source');
}

export class ArtifactStore {
  readonly casRoot: string;
  readonly db: DatabaseSync;
  private readonly nowFn: () => number;
  private readonly maxObjectBytes: number;
  private readonly hooks: ArtifactStoreHooks | undefined;
  private readonly activeTmpPaths = new Set<string>();
  private readonly realTmpDir: string;
  private readonly sweepRegistry = new TempSweepRegistry();
  private readonly gcRunner: {
    collectGarbage: (opts?: GarbageCollectOptions) => Promise<GarbageCollectResult>;
    recoverGcTrash: () => Promise<RecoverTrashResult>;
  };

  constructor(opts: OpenArtifactStoreOptions) {
    this.casRoot = path.resolve(opts.casRoot);
    this.db = opts.db;
    this.nowFn = opts.now ?? Date.now;
    this.maxObjectBytes = opts.maxObjectBytes ?? DEFAULT_MAX_OBJECT_BYTES;
    this.hooks = opts.hooks;

    for (const sub of ['tmp', 'artifacts', '.gc-trash', 'spool']) {
      const d = path.join(this.casRoot, sub);
      fs.mkdirSync(d, { recursive: true, mode: 0o700 });
      try {
        fs.chmodSync(d, 0o700);
      } catch {}
    }

    this.realTmpDir = fs.realpathSync.native(path.join(this.casRoot, 'tmp'));
    this.sweepRegistry.register({ dir: this.realTmpDir, extensions: ['.tmp'], label: 'cas-tmp' });

    const ctx: GcContext = {
      db: this.db,
      casRoot: this.casRoot,
      nowFn: this.nowFn,
      hooks: this.hooks,
    };
    this.gcRunner = {
      collectGarbage: (o) => collectGarbageWithContext(ctx, o),
      recoverGcTrash: () => recoverGcTrashWithContext(ctx),
    };
  }

  get activeTmpCount(): number {
    return this.activeTmpPaths.size;
  }

  get tempSweepRegistry(): TempSweepRegistry {
    return this.sweepRegistry;
  }

  linkArtifactsInTx(tx: DatabaseSync, sha256List: string[], ownerKind: string, ownerId: string): void {
    linkArtifactsInTx(tx, sha256List, ownerKind, ownerId);
  }

  unlinkOwnerInTx(tx: DatabaseSync, ownerKind: string, ownerId: string): number {
    return unlinkOwnerInTx(tx, ownerKind, ownerId);
  }

  private chunkIterator(source: unknown): AsyncIterable<Buffer> {
    return {
      async *[Symbol.asyncIterator]() {
        if (isAsyncIterable(source)) {
          for await (const chunk of source as AsyncIterable<Uint8Array | string>) {
            yield Buffer.isBuffer(chunk) ? chunk : typeof chunk === 'string' ? Buffer.from(chunk, 'utf8') : Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
          }
          return;
        }
        for (const chunk of iterateChunksSync(source)) {
          yield Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
        }
      },
    };
  }

  async putStream(source: ArtifactSource | string, opts: PutArtifactOptions): Promise<PutArtifactResult> {
    const mimeType = opts?.mimeType || 'application/octet-stream';
    const maxBytes = opts?.maxBytes ?? this.maxObjectBytes;
    const tmpDir = this.realTmpDir;
    const tmpPath = path.join(tmpDir, `${crypto.randomUUID()}.tmp`);

    const fd = fs.openSync(tmpPath, 'wx', 0o600);
    this.activeTmpPaths.add(tmpPath);
    const hash = crypto.createHash('sha256');
    let bytes = 0;

    try {
      for await (const buf of this.chunkIterator(source)) {
        bytes += buf.length;
        if (bytes > maxBytes) {
          throw makeDomainError(ERROR_CODES.FRAME_TOO_LARGE, `artifact exceeds maxBytes=${maxBytes}`, { reasonCode: 'artifact_too_large' });
        }
        hash.update(buf);
        fs.writeSync(fd, buf);
      }
    } catch (err) {
      try {
        fs.closeSync(fd);
      } catch {}
      this.activeTmpPaths.delete(tmpPath);
      try {
        fs.unlinkSync(tmpPath);
      } catch {}
      throw err;
    }

    const sha256 = hash.digest('hex');
    const relPath = artifactRelPath(sha256);
    const finalAbs = path.join(this.casRoot, relPath);
    fs.mkdirSync(path.dirname(finalAbs), { recursive: true, mode: 0o700 });

    try {
      fs.closeSync(fd);
    } catch {}
    this.activeTmpPaths.delete(tmpPath);

    if (fs.existsSync(finalAbs)) {
      // Identical content already present: remove duplicate tmp and reuse canonical file
      try {
        fs.unlinkSync(tmpPath);
      } catch {}
    } else {
      fs.renameSync(tmpPath, finalAbs);
      try {
        fs.chmodSync(finalAbs, 0o600);
      } catch {}
    }

    const createdAt = this.nowFn();
    const keepUntil = opts?.keepUntilMs ?? null;
    inShortTransaction(this.db, (tx) => {
      tx.prepare(
        `INSERT INTO artifacts (sha256, bytes, mime_type, rel_path, keep_until, created_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(sha256) DO UPDATE SET
           keep_until = CASE
             WHEN artifacts.keep_until IS NULL THEN excluded.keep_until
             WHEN excluded.keep_until IS NULL THEN artifacts.keep_until
             ELSE MAX(artifacts.keep_until, excluded.keep_until)
           END`
      ).run(sha256, bytes, mimeType, relPath, keepUntil, createdAt);
    });

    return { sha256, bytes, relPath };
  }

  getArtifactAbsPath(sha256: string): string {
    const row = this.db.prepare('SELECT rel_path FROM artifacts WHERE sha256 = ?').get(sha256) as { rel_path: string } | undefined;
    if (row) return path.resolve(this.casRoot, row.rel_path);
    return path.resolve(this.casRoot, artifactRelPath(sha256));
  }

  readSlice(input: ReadSliceInput): ReadSliceResult {
    const row = this.db.prepare('SELECT rel_path, mime_type, bytes FROM artifacts WHERE sha256 = ?').get(input.sha256) as
      | { rel_path: string; mime_type: string; bytes: number }
      | undefined;
    if (!row) throw makeDomainError(ERROR_CODES.NOT_FOUND, `artifact ${input.sha256} not found`);
    const absPath = path.resolve(this.casRoot, row.rel_path);
    const sizeBytes = row.bytes;

    if (input.lineStart !== undefined) {
      const lineStart = Math.max(1, Math.floor(input.lineStart));
      const lineEnd = Math.max(lineStart, Math.floor(input.lineEnd ?? lineStart + 99));
      const fd = fs.openSync(absPath, 'r');
      try {
        const collected: Buffer[] = [];
        let collectedBytes = 0;
        let curLine = 1;
        let carry = Buffer.alloc(0);
        let scanned = 0;
        const maxScanBytes = 32 * 1024 * 1024;
        const chunk = Buffer.allocUnsafe(64 * 1024);
        let done = false;
        while (!done && scanned < maxScanBytes) {
          const n = fs.readSync(fd, chunk, 0, chunk.length, scanned);
          if (n === 0) {
            if (carry.length > 0) {
              if (curLine >= lineStart && curLine <= lineEnd) {
                const b = carry.subarray(0, Math.min(carry.length, MAX_READ_SLICE_BYTES - collectedBytes));
                collected.push(b);
                collectedBytes += b.length;
              }
            }
            done = true;
            break;
          }
          scanned += n;
          const combined = Buffer.concat([carry, chunk.subarray(0, n)]);
          let start = 0;
          for (let i = 0; i < combined.length; i++) {
            if (combined[i] === 0x0a) {
              if (curLine >= lineStart && curLine <= lineEnd) {
                if (collected.length > 0) {
                  collected.push(Buffer.from('\n'));
                  collectedBytes += 1;
                }
                const seg = combined.subarray(start, i);
                const remaining = Math.max(0, MAX_READ_SLICE_BYTES - collectedBytes);
                if (seg.length > remaining) {
                  collected.push(seg.subarray(0, remaining));
                  collectedBytes += remaining;
                  done = true;
                  break;
                }
                collected.push(seg);
                collectedBytes += seg.length;
              }
              curLine++;
              start = i + 1;
              if (curLine > lineEnd) {
                done = true;
                break;
              }
            }
          }
          carry = done ? Buffer.alloc(0) : combined.subarray(start);
          if (collectedBytes >= MAX_READ_SLICE_BYTES) done = true;
        }
        const textBuf = Buffer.concat(collected);
        const binary = textBuf.includes(0);
        return {
          sha256: input.sha256,
          mimeType: row.mime_type,
          binary,
          isBinary: binary,
          bytesRead: textBuf.length,
          byteOffset: 0,
          text: binary ? null : textBuf.toString('utf8'),
          ...(binary ? { base64: textBuf.toString('base64') } : {}),
          lineStart,
          lineEnd,
          truncated: curLine <= lineEnd,
        };
      } finally {
        fs.closeSync(fd);
      }
    }

    const byteOffset = Math.max(0, Math.floor(input.byteOffset ?? 0));
    const want = Math.min(MAX_READ_SLICE_BYTES, Math.max(0, Math.floor(input.byteLength ?? 256 * 1024)));
    const available = Math.max(0, Math.min(want, sizeBytes - byteOffset));
    const buf = Buffer.alloc(Math.min(want, MAX_READ_SLICE_BYTES));
    let bytesRead = 0;
    if (available > 0) {
      const fd = fs.openSync(absPath, 'r');
      try {
        bytesRead = fs.readSync(fd, buf, 0, available, byteOffset);
      } finally {
        fs.closeSync(fd);
      }
    }
    const slice = buf.subarray(0, bytesRead);
    const binary = slice.includes(0);
    return {
      sha256: input.sha256,
      mimeType: row.mime_type,
      binary,
      isBinary: binary,
      bytesRead,
      byteOffset,
      text: binary ? null : slice.toString('utf8'),
      ...(binary ? { base64: slice.toString('base64') } : {}),
      truncated: byteOffset + bytesRead < sizeBytes,
    };
  }

  collectGarbage(opts?: GarbageCollectOptions): Promise<GarbageCollectResult> {
    return this.gcRunner.collectGarbage(opts);
  }

  recoverGcTrash(): Promise<RecoverTrashResult> {
    return this.gcRunner.recoverGcTrash();
  }

  sweepTempFiles(opts?: { olderThanMs?: number; now?: number }): SweepResult {
    return this.sweepRegistry.sweep({
      olderThanMs: opts?.olderThanMs ?? 86_400_000,
      ...(opts?.now !== undefined ? { now: opts.now } : {}),
      isActivePath: (p) => this.activeTmpPaths.has(p),
    });
  }

  registerTempSweepTarget(dir: string, extensions?: string[], olderThanMs?: number, label?: string): () => void {
    return this.sweepRegistry.register({ dir, ...(extensions ? { extensions } : {}), ...(olderThanMs !== undefined ? { olderThanMs } : {}), ...(label ? { label } : {}) });
  }
}

export async function openArtifactStore(opts: OpenArtifactStoreOptions): Promise<ArtifactStore> {
  const store = new ArtifactStore(opts);
  await store.recoverGcTrash();
  return store;
}
