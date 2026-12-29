import { createHash, randomUUID } from 'node:crypto';
import fs from 'node:fs';
import fsp from 'node:fs/promises';
import path from 'node:path';
import { ArtifactChunkStore, mergeIntervals, type ByteRange } from './chunk-store.js';

export const DEFAULT_CHUNK_BYTES = 256 * 1024;
export const DEFAULT_MAX_ARTIFACT_BYTES = 2 * 1024 * 1024 * 1024;
export const MAX_CHUNK_RETRIES = 3;

export interface ArtifactTransferPort {
  hasArtifact(sha256: string): Promise<boolean> | boolean;
  writeAt(sha256: string, offset: number, chunk: Buffer): Promise<void> | void;
  commitPart(sha256: string, totalBytes: number): Promise<void> | void;
  discardPart?(sha256: string): Promise<void> | void;
  cleanupStaleParts?(maxAgeMs: number, now?: number): Promise<number> | number;
}

export interface ArtifactChunkHeader {
  artifactId: string;
  transferId: string;
  offset: number;
  length: number;
  chunkSha256: string;
}

export interface ArtifactDuplex {
  sendControl(msg: Record<string, unknown>): void | boolean | Promise<void | boolean>;
  sendBinary(header: ArtifactChunkHeader, payload: Uint8Array): void | boolean | Promise<void | boolean>;
  onControl(cb: (msg: Record<string, unknown>) => void): () => void;
  onBinary(cb: (header: ArtifactChunkHeader, payload: Buffer) => void): () => void;
}

export interface ArtifactSendOptions {
  source: AsyncIterable<Uint8Array> | Iterable<Uint8Array> | (() => AsyncIterable<Uint8Array> | Iterable<Uint8Array>);
  sha256: string;
  sizeBytes: number;
  transport: ArtifactDuplex;
  chunkBytes?: number | undefined;
  maxSizeBytes?: number | undefined;
  signal?: AbortSignal | undefined;
  transferId?: string | undefined;
  artifactId?: string | undefined;
  maxChunkRetries?: number | undefined;
  retryBaseDelayMs?: number | undefined;
  sleepFn?: ((ms: number) => Promise<void>) | undefined;
  responseTimeoutMs?: number | undefined;
  isResume?: boolean | undefined;
  onProgress?: ((info: { offset: number; length: number; bytesSent: number }) => void) | undefined;
}

export interface ArtifactSendResult {
  ok: boolean;
  sha256: string;
  sizeBytes: number;
  chunksSent: number;
  bytesSent: number;
  deduped: boolean;
  alreadyExisted: boolean;
  transferId: string;
}

export class ArtifactTransferError extends Error {
  readonly code: string;
  readonly details?: unknown;

  constructor(code: string, message: string, details?: unknown) {
    super(message);
    this.name = 'ArtifactTransferError';
    this.code = code;
    if (details !== undefined) this.details = details;
  }
}

export function sha256Hex(data: Uint8Array): string {
  return createHash('sha256').update(data).digest('hex');
}

export function encodeBinaryChunkFrame(header: ArtifactChunkHeader, payload: Uint8Array): Buffer {
  const headerBytes = Buffer.from(JSON.stringify(header), 'utf8');
  const prefix = Buffer.allocUnsafe(4);
  prefix.writeUInt32BE(headerBytes.byteLength, 0);
  return Buffer.concat([prefix, headerBytes, Buffer.from(payload.buffer, payload.byteOffset, payload.byteLength)]);
}

export function decodeBinaryChunkFrame(frame: Uint8Array): { header: ArtifactChunkHeader; payload: Buffer; raw: Buffer } {
  const buf = Buffer.isBuffer(frame) ? frame : Buffer.from(frame.buffer, frame.byteOffset, frame.byteLength);
  if (buf.byteLength < 4) throw new ArtifactTransferError('INVALID_FRAME', 'binary frame shorter than length prefix');
  const headerLen = buf.readUInt32BE(0);
  if (headerLen <= 0 || 4 + headerLen > buf.byteLength) {
    throw new ArtifactTransferError('INVALID_FRAME', 'invalid binary frame header length');
  }
  let header: ArtifactChunkHeader;
  try {
    header = JSON.parse(buf.subarray(4, 4 + headerLen).toString('utf8')) as ArtifactChunkHeader;
  } catch {
    throw new ArtifactTransferError('INVALID_FRAME', 'binary frame header is not valid JSON');
  }
  const payload = Buffer.from(buf.subarray(4 + headerLen));
  if (typeof header.length !== 'number' || payload.byteLength !== header.length) {
    throw new ArtifactTransferError('FRAME_LENGTH_MISMATCH', 'binary frame payload length does not match header.length');
  }
  return { header, payload, raw: buf };
}

function isObjectRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v) && !Buffer.isBuffer(v) && !(v instanceof Uint8Array);
}

function makeAbortError(): Error {
  const err = new Error('artifact transfer aborted') as Error & { code?: string };
  err.name = 'AbortError';
  err.code = 'ABORTED';
  return err;
}

function throwIfAborted(signal?: AbortSignal): void {
  if (signal?.aborted) throw makeAbortError();
}

export interface FileArtifactTransferPortOptions {
  casDir: string;
  partDir?: string | undefined;
}

export class FileArtifactTransferPort implements ArtifactTransferPort {
  readonly casDir: string;
  readonly partDir: string;
  private readonly locks = new Map<string, Promise<unknown>>();

  constructor(options: FileArtifactTransferPortOptions) {
    this.casDir = options.casDir;
    this.partDir = options.partDir ?? path.join(options.casDir, '.parts');
  }

  targetPath(sha256: string): string {
    return path.join(this.casDir, sha256);
  }

  partPath(sha256: string): string {
    return path.join(this.partDir, `${sha256}.part`);
  }

  private serialize<T>(key: string, fn: () => Promise<T>): Promise<T> {
    const prev = this.locks.get(key) ?? Promise.resolve();
    const run = prev.then(fn, fn);
    this.locks.set(key, run.then(() => undefined, () => undefined));
    return run;
  }

  async hasArtifact(sha256: string): Promise<boolean> {
    try {
      const st = await fsp.stat(this.targetPath(sha256));
      return st.isFile();
    } catch {
      return false;
    }
  }

  writeAt(sha256: string, offset: number, chunk: Buffer): Promise<void> {
    if (!Number.isInteger(offset) || offset < 0) return Promise.reject(new ArtifactTransferError('INVALID_OFFSET', `invalid write offset ${offset}`));
    return this.serialize(sha256, async () => {
      await fsp.mkdir(this.partDir, { recursive: true });
      const partPath = this.partPath(sha256);
      const fh = await fsp.open(partPath, 'a+');
      try {
        let written = 0;
        while (written < chunk.byteLength) {
          const r = await fh.write(chunk, written, chunk.byteLength - written, offset + written);
          written += r.bytesWritten;
        }
      } finally {
        await fh.close();
      }
    });
  }

  async commitPart(sha256: string, totalBytes: number): Promise<void> {
    return this.serialize(sha256, async () => {
      const partPath = this.partPath(sha256);
      const cleanupAndThrow = async (code: string, msg: string): Promise<never> => {
        await fsp.rm(partPath, { force: true }).catch(() => undefined);
        throw new ArtifactTransferError(code, msg);
      };

      let st: fs.Stats;
      try {
        st = await fsp.stat(partPath);
      } catch {
        return cleanupAndThrow('PART_NOT_FOUND', `part file missing for ${sha256}`);
      }
      if (!st.isFile() || st.size !== totalBytes) {
        return cleanupAndThrow('SIZE_MISMATCH', `part size ${st.size} does not match expected ${totalBytes}`);
      }

      const hash = createHash('sha256');
      await new Promise<void>((resolve, reject) => {
        const stream = fs.createReadStream(partPath, { highWaterMark: 1024 * 1024 });
        stream.on('data', (chunk: Buffer | string) => hash.update(chunk));
        stream.on('error', reject);
        stream.on('end', () => resolve());
      }).catch(async (err: unknown) => {
        await fsp.rm(partPath, { force: true }).catch(() => undefined);
        throw err;
      });

      const actual = hash.digest('hex');
      if (actual !== sha256) {
        return cleanupAndThrow('HASH_MISMATCH', `artifact sha256 mismatch: expected ${sha256}, got ${actual}`);
      }

      await fsp.mkdir(this.casDir, { recursive: true });
      await fsp.rename(partPath, this.targetPath(sha256));
    });
  }

  async discardPart(sha256: string): Promise<void> {
    return this.serialize(sha256, async () => {
      await fsp.rm(this.partPath(sha256), { force: true });
    });
  }

  async cleanupStaleParts(maxAgeMs: number, now: number = Date.now()): Promise<number> {
    let removed = 0;
    let entries: string[] = [];
    try {
      entries = await fsp.readdir(this.partDir);
    } catch {
      return 0;
    }
    for (const name of entries) {
      if (!name.endsWith('.part')) continue;
      const full = path.join(this.partDir, name);
      try {
        const st = await fsp.stat(full);
        if (now - st.mtimeMs > maxAgeMs) {
          await fsp.rm(full, { force: true });
          removed += 1;
        }
      } catch { /* ignore races */ }
    }
    return removed;
  }
}

interface MemoryEndpointState {
  connected: boolean;
  queue: Array<() => void>;
  draining: boolean;
}

class MemoryEndpoint implements ArtifactDuplex {
  private readonly controlHandlers = new Set<(msg: Record<string, unknown>) => void>();
  private readonly binaryHandlers = new Set<(header: ArtifactChunkHeader, payload: Buffer) => void>();
  private readonly state: MemoryEndpointState;
  private peerState: MemoryEndpointState | undefined;
  private readonly dropPredicate?: ((frame: { kind: 'control'; msg: Record<string, unknown> } | { kind: 'binary'; header: ArtifactChunkHeader; payload: Buffer }) => boolean) | undefined;

  constructor(state: MemoryEndpointState, dropPredicate?: (frame: { kind: 'control'; msg: Record<string, unknown> } | { kind: 'binary'; header: ArtifactChunkHeader; payload: Buffer }) => boolean) {
    this.state = state;
    this.dropPredicate = dropPredicate;
  }

  _setPeerState(s: MemoryEndpointState): void {
    this.peerState = s;
  }

  _enqueueToPeer(deliver: () => void): boolean {
    if (!this.state.connected || !this.peerState || !this.peerState.connected) return false;
    const target = this.peerState;
    target.queue.push(deliver);
    if (!target.draining) {
      target.draining = true;
      queueMicrotask(() => {
        target.draining = false;
        const batch = target.queue.splice(0);
        if (!target.connected) return;
        for (const item of batch) item();
      });
    }
    return true;
  }

  sendControl(msg: Record<string, unknown>): boolean {
    if (this.dropPredicate?.({ kind: 'control', msg })) return true;
    const snapshot = { ...msg };
    return this._enqueueToPeer(() => {
      for (const cb of this.peerControlHandlers()) cb(snapshot);
    });
  }

  private peerHandlers?: { control: Set<(msg: Record<string, unknown>) => void>; binary: Set<(h: ArtifactChunkHeader, p: Buffer) => void> };

  _bindHandlers(handlers: { control: Set<(msg: Record<string, unknown>) => void>; binary: Set<(h: ArtifactChunkHeader, p: Buffer) => void> }): void {
    this.peerHandlers = handlers;
  }

  private peerControlHandlers(): Set<(msg: Record<string, unknown>) => void> {
    return this.peerHandlers?.control ?? new Set();
  }

  sendBinary(header: ArtifactChunkHeader, payload: Uint8Array): boolean {
    const copy = Buffer.from(payload.buffer, payload.byteOffset, payload.byteLength);
    if (this.dropPredicate?.({ kind: 'binary', header: { ...header }, payload: copy })) return true;
    const headerCopy = { ...header };
    return this._enqueueToPeer(() => {
      const handlers = this.peerHandlers?.binary;
      if (handlers) for (const cb of handlers) cb(headerCopy, copy);
    });
  }

  onControl(cb: (msg: Record<string, unknown>) => void): () => void {
    this.controlHandlers.add(cb);
    return () => this.controlHandlers.delete(cb);
  }

  onBinary(cb: (header: ArtifactChunkHeader, payload: Buffer) => void): () => void {
    this.binaryHandlers.add(cb);
    return () => this.binaryHandlers.delete(cb);
  }

  _handlers() {
    return { control: this.controlHandlers, binary: this.binaryHandlers };
  }
}

export interface MemoryArtifactLink {
  client: ArtifactDuplex;
  server: ArtifactDuplex;
  connected: boolean;
  disconnect(): void;
  reconnect(): void;
}

export function createMemoryArtifactLink(): MemoryArtifactLink {
  const clientState: MemoryEndpointState = { connected: true, queue: [], draining: false };
  const serverState: MemoryEndpointState = { connected: true, queue: [], draining: false };
  const clientEp = new MemoryEndpoint(clientState);
  const serverEp = new MemoryEndpoint(serverState);
  clientEp._setPeerState(serverState);
  serverEp._setPeerState(clientState);
  clientEp._bindHandlers(serverEp._handlers());
  serverEp._bindHandlers(clientEp._handlers());

  const link: MemoryArtifactLink = {
    client: clientEp,
    server: serverEp,
    connected: true,
    disconnect() {
      link.connected = false;
      clientState.connected = false;
      serverState.connected = false;
      clientState.queue.length = 0;
      serverState.queue.length = 0;
    },
    reconnect() {
      link.connected = true;
      clientState.connected = true;
      serverState.connected = true;
    },
  };
  return link;
}

export function createMemoryArtifactDuplexPair(): [ArtifactDuplex, ArtifactDuplex] {
  const link = createMemoryArtifactLink();
  return [link.client, link.server];
}

export interface WebSocketLikeForArtifact {
  send(data: string | Uint8Array, optsOrCb?: unknown, cb?: (err?: unknown) => void): void;
  on(event: string, listener: (...args: unknown[]) => void): unknown;
  off?(event: string, listener: (...args: unknown[]) => void): unknown;
  removeListener?(event: string, listener: (...args: unknown[]) => void): unknown;
  close?(code?: number, reason?: string): void;
}

export function wrapWebSocketArtifactDuplex(ws: WebSocketLikeForArtifact): ArtifactDuplex {
  return {
    sendControl(msg) {
      return new Promise<boolean>((resolve) => {
        try {
          ws.send(JSON.stringify(msg), { binary: false }, (err?: unknown) => resolve(!err));
        } catch {
          resolve(false);
        }
      });
    },
    sendBinary(header, payload) {
      const frame = encodeBinaryChunkFrame(header, payload);
      return new Promise<boolean>((resolve) => {
        try {
          ws.send(frame, { binary: true }, (err?: unknown) => resolve(!err));
        } catch {
          resolve(false);
        }
      });
    },
    onControl(cb) {
      const listener = (...args: unknown[]) => {
        const first = args[0];
        const isBinary = args[1] === true;
        if (isBinary) return;
        try {
          const text = typeof first === 'string' ? first : Buffer.isBuffer(first) ? first.toString('utf8') : String(first);
          const parsed = JSON.parse(text) as unknown;
          if (isObjectRecord(parsed)) cb(parsed);
        } catch { /* ignore malformed text frame */ }
      };
      ws.on('message', listener);
      return () => { if (ws.off) ws.off('message', listener); else ws.removeListener?.('message', listener); };
    },
    onBinary(cb) {
      const listener = (...args: unknown[]) => {
        const first = args[0];
        const isBinary = args[1] === true;
        if (!isBinary) return;
        try {
          const buf = Buffer.isBuffer(first) ? first : Buffer.from(first as Uint8Array);
          const decoded = decodeBinaryChunkFrame(buf);
          cb(decoded.header, decoded.payload);
        } catch { /* ignore malformed binary frame */ }
      };
      ws.on('message', listener);
      return () => { if (ws.off) ws.off('message', listener); else ws.removeListener?.('message', listener); };
    },
  };
}

export interface ArtifactReceiverOptions {
  port: ArtifactTransferPort;
  chunkStore?: ArtifactChunkStore | undefined;
  maxSizeBytes?: number | undefined;
  verifyChunkHash?: boolean | undefined;
  onEvent?: ((event: Record<string, unknown>) => void) | undefined;
}

export class ArtifactReceiver {
  readonly port: ArtifactTransferPort;
  readonly chunkStore: ArtifactChunkStore;
  readonly maxSizeBytes: number;
  private readonly verifyChunkHash: boolean;
  private readonly onEvent?: ((event: Record<string, unknown>) => void) | undefined;
  private readonly transfers = new Map<string, { transferId: string; artifactId: string; sha256: string; sizeBytes: number; chunkBytes: number }>();
  private writeTail: Promise<void> = Promise.resolve();

  constructor(options: ArtifactReceiverOptions) {
    this.port = options.port;
    this.chunkStore = options.chunkStore ?? new ArtifactChunkStore();
    this.maxSizeBytes = options.maxSizeBytes ?? DEFAULT_MAX_ARTIFACT_BYTES;
    this.verifyChunkHash = options.verifyChunkHash ?? false;
    this.onEvent = options.onEvent;
  }

  attach(duplex: ArtifactDuplex): () => void {
    const unControl = duplex.onControl((msg) => {
      void this.handleControl(msg, duplex).catch((err: unknown) => {
        this.onEvent?.({ type: 'artifact_error', message: err instanceof Error ? err.message : String(err) });
      });
    });
    const unBinary = duplex.onBinary((header, payload) => {
      void this.handleBinary(header, payload, duplex).catch((err: unknown) => {
        this.onEvent?.({ type: 'artifact_chunk_error', artifactId: header?.artifactId, message: err instanceof Error ? err.message : String(err) });
      });
    });
    return () => { unControl(); unBinary(); };
  }

  handleFrame(raw: Buffer | Uint8Array | string | Record<string, unknown>, duplex: ArtifactDuplex): void {
    if (typeof raw === 'string' || isObjectRecord(raw)) {
      const parsed = typeof raw === 'string' ? JSON.parse(raw) as Record<string, unknown> : raw;
      void this.handleControl(parsed, duplex);
      return;
    }
    const decoded = decodeBinaryChunkFrame(raw);
    void this.handleBinary(decoded.header, decoded.payload, duplex);
  }

  private trackWrite(task: () => Promise<void>): Promise<void> {
    const next = this.writeTail.then(task, task);
    this.writeTail = next.catch(() => undefined);
    return next;
  }

  handleBinary(header: ArtifactChunkHeader, payload: Buffer, duplex: ArtifactDuplex): Promise<void> {
    return this.trackWrite(async () => {
      if (!header || typeof header.transferId !== 'string' || typeof header.artifactId !== 'string') return;
      const session = this.transfers.get(header.transferId);
      const sha256 = session?.sha256 ?? header.artifactId;
      const sizeBytes = session?.sizeBytes;
      if (header.length !== payload.byteLength || header.offset < 0 || header.length <= 0) {
        this.onEvent?.({ type: 'artifact_chunk_rejected', reason: 'length_mismatch', header });
        return;
      }
      if (sizeBytes !== undefined && header.offset + header.length > sizeBytes) {
        this.onEvent?.({ type: 'artifact_chunk_rejected', reason: 'out_of_bounds', header });
        return;
      }
      if (this.verifyChunkHash && sha256Hex(payload) !== header.chunkSha256) {
        this.onEvent?.({ type: 'artifact_chunk_rejected', reason: 'chunk_hash_mismatch', header });
        return;
      }
      await this.port.writeAt(sha256, header.offset, Buffer.from(payload));
      this.chunkStore.add(sha256, header.offset, header.length);
      void duplex;
    });
  }

  async handleControl(msg: Record<string, unknown>, duplex?: ArtifactDuplex): Promise<void> {
    if (!isObjectRecord(msg)) return;
    const kind = String(msg.kind ?? msg.type ?? '');
    if (kind === 'artifact_begin' || kind === 'artifact_status') {
      const reply = await this.buildStatusResponse(msg);
      if (duplex) await duplex.sendControl(reply);
      return;
    }
    if (kind === 'artifact_commit') {
      await this.writeTail;
      const reply = await this.handleCommit(msg);
      if (duplex) await duplex.sendControl(reply);
    }
  }

  private async buildStatusResponse(msg: Record<string, unknown>): Promise<Record<string, unknown>> {
    await this.writeTail;
    const sha256 = String(msg.sha256 ?? '');
    const transferId = String(msg.transferId ?? '');
    const artifactId = String(msg.artifactId ?? sha256);
    const sizeBytes = Number(msg.sizeBytes ?? 0);
    const chunkBytes = Number(msg.chunkBytes ?? DEFAULT_CHUNK_BYTES);

    if (!sha256 || !Number.isFinite(sizeBytes) || sizeBytes < 0 || sizeBytes > this.maxSizeBytes) {
      return {
        kind: 'artifact_status_response',
        type: 'artifact_status_response',
        transferId,
        artifactId,
        sha256,
        ok: false,
        code: sizeBytes > this.maxSizeBytes ? 'ARTIFACT_TOO_LARGE' : 'INVALID_ARTIFACT',
        error: sizeBytes > this.maxSizeBytes ? `sizeBytes ${sizeBytes} exceeds limit ${this.maxSizeBytes}` : 'invalid sha256 or sizeBytes',
      };
    }

    if (await this.port.hasArtifact(sha256)) {
      return {
        kind: 'artifact_status_response',
        type: 'artifact_status_response',
        ok: true,
        transferId,
        artifactId,
        sha256,
        sizeBytes,
        chunkBytes,
        exists: true,
        alreadyExists: true,
        receivedRanges: sizeBytes > 0 ? [{ start: 0, end: sizeBytes }] : [],
        missingRanges: [],
      };
    }

    if (transferId) {
      this.transfers.set(transferId, { transferId, artifactId, sha256, sizeBytes, chunkBytes });
    }

    return {
      kind: 'artifact_status_response',
      type: 'artifact_status_response',
      ok: true,
      transferId,
      artifactId,
      sha256,
      sizeBytes,
      chunkBytes,
      exists: false,
      alreadyExists: false,
      receivedRanges: this.chunkStore.ranges(sha256),
      missingRanges: this.chunkStore.missingRanges(sha256, sizeBytes),
    };
  }

  private async handleCommit(msg: Record<string, unknown>): Promise<Record<string, unknown>> {
    const sha256 = String(msg.sha256 ?? '');
    const transferId = String(msg.transferId ?? '');
    const artifactId = String(msg.artifactId ?? sha256);
    const sizeBytes = Number(msg.sizeBytes ?? 0);

    if (!sha256 || !Number.isFinite(sizeBytes) || sizeBytes < 0 || sizeBytes > this.maxSizeBytes) {
      return { kind: 'artifact_commit_result', type: 'artifact_commit_result', transferId, artifactId, sha256, ok: false, code: 'INVALID_ARTIFACT' };
    }

    if (await this.port.hasArtifact(sha256)) {
      await this.port.discardPart?.(sha256);
      this.chunkStore.clear(sha256);
      this.transfers.delete(transferId);
      return { kind: 'artifact_commit_result', type: 'artifact_commit_result', transferId, artifactId, sha256, ok: true, deduped: true };
    }

    if (!this.chunkStore.isComplete(sha256, sizeBytes)) {
      return {
        kind: 'artifact_commit_result',
        type: 'artifact_commit_result',
        transferId,
        artifactId,
        sha256,
        ok: false,
        code: 'INCOMPLETE_RANGES',
        missingRanges: this.chunkStore.missingRanges(sha256, sizeBytes),
        error: 'received ranges do not cover artifact size',
      };
    }

    try {
      await this.port.commitPart(sha256, sizeBytes);
      this.chunkStore.clear(sha256);
      this.transfers.delete(transferId);
      this.onEvent?.({ type: 'artifact_committed', sha256, sizeBytes });
      return { kind: 'artifact_commit_result', type: 'artifact_commit_result', transferId, artifactId, sha256, ok: true, deduped: false };
    } catch (err) {
      await Promise.resolve(this.port.discardPart?.(sha256)).catch(() => undefined);
      this.chunkStore.clear(sha256);
      const code = err instanceof ArtifactTransferError ? err.code : 'COMMIT_FAILED';
      return {
        kind: 'artifact_commit_result',
        type: 'artifact_commit_result',
        transferId,
        artifactId,
        sha256,
        ok: false,
        code,
        error: err instanceof Error ? err.message : String(err),
      };
    }
  }
}

interface IntervalSegment {
  start: number;
  end: number;
}

function intersectRangesWithBlock(blockStart: number, blockEnd: number, missing: ByteRange[]): IntervalSegment[] {
  const out: IntervalSegment[] = [];
  for (const r of missing) {
    const s = Math.max(blockStart, r.start);
    const e = Math.min(blockEnd, r.end);
    if (e > s) out.push({ start: s, end: e });
  }
  return out;
}

function toIterable(source: ArtifactSendOptions['source']): AsyncIterable<Uint8Array> | Iterable<Uint8Array> {
  return typeof source === 'function' ? source() : source;
}

async function* iterateChunks(source: ArtifactSendOptions['source']): AsyncIterable<Uint8Array> {
  const iterable = toIterable(source);
  for await (const part of iterable as AsyncIterable<Uint8Array>) {
    if (part && part.byteLength > 0) yield part;
  }
}

function defaultSleep(ms: number): Promise<void> {
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    t.unref?.();
  });
}

export async function sendArtifact(options: ArtifactSendOptions): Promise<ArtifactSendResult> {
  const { sha256, sizeBytes, transport } = options;
  const maxSizeBytes = options.maxSizeBytes ?? DEFAULT_MAX_ARTIFACT_BYTES;
  const chunkBytes = options.chunkBytes ?? DEFAULT_CHUNK_BYTES;
  if (!Number.isInteger(sizeBytes) || sizeBytes < 0) {
    throw new ArtifactTransferError('INVALID_SIZE', `sizeBytes must be a non-negative integer, got ${sizeBytes}`);
  }
  if (sizeBytes > maxSizeBytes) {
    throw new ArtifactTransferError('ARTIFACT_TOO_LARGE', `sizeBytes ${sizeBytes} exceeds maxSizeBytes ${maxSizeBytes}`);
  }
  if (!Number.isInteger(chunkBytes) || chunkBytes <= 0) {
    throw new ArtifactTransferError('INVALID_CHUNK_SIZE', `chunkBytes must be positive, got ${chunkBytes}`);
  }
  throwIfAborted(options.signal);

  const transferId = options.transferId ?? randomUUID();
  const artifactId = options.artifactId ?? sha256;
  const responseTimeoutMs = options.responseTimeoutMs ?? 30_000;
  const maxRetries = options.maxChunkRetries ?? MAX_CHUNK_RETRIES;
  const retryBaseDelayMs = options.retryBaseDelayMs ?? 50;
  const sleepFn = options.sleepFn ?? defaultSleep;

  const inbox: Array<{ msg: Record<string, unknown> }> = [];
  const waiters: Array<{ pred: (m: Record<string, unknown>) => boolean; resolve: (m: Record<string, unknown>) => void }> = [];
  const unsub = transport.onControl((msg) => {
    for (let i = 0; i < waiters.length; i += 1) {
      if (waiters[i].pred(msg)) {
        const [w] = waiters.splice(i, 1);
        w.resolve(msg);
        return;
      }
    }
    inbox.push({ msg });
  });

  const requestControl = async (sendMsg: Record<string, unknown>, pred: (m: Record<string, unknown>) => boolean): Promise<Record<string, unknown>> => {
    throwIfAborted(options.signal);
    const existingIdx = inbox.findIndex((x) => pred(x.msg));
    if (existingIdx >= 0) return inbox.splice(existingIdx, 1)[0].msg;

    const promise = new Promise<Record<string, unknown>>((resolve, reject) => {
      const entry = {
        pred: (m: Record<string, unknown>) => {
          const matched = pred(m);
          if (matched) clearTimeout(timer);
          return matched;
        },
        resolve,
      };
      const timer = setTimeout(() => {
        const idx = waiters.indexOf(entry);
        if (idx >= 0) waiters.splice(idx, 1);
        reject(new ArtifactTransferError('RESPONSE_TIMEOUT', `timed out waiting for artifact response (${String(sendMsg.kind)})`));
      }, responseTimeoutMs);
      timer.unref?.();
      const onAbort = () => {
        clearTimeout(timer);
        const idx = waiters.indexOf(entry);
        if (idx >= 0) waiters.splice(idx, 1);
        reject(makeAbortError());
      };
      options.signal?.addEventListener('abort', onAbort, { once: true });
      waiters.push(entry);
    });

    const sent = await transport.sendControl(sendMsg);
    if (sent === false) throw new ArtifactTransferError('CONTROL_SEND_FAILED', `failed to send ${String(sendMsg.kind)} frame`);
    return promise;
  };

  let chunksSent = 0;
  let bytesSent = 0;

  try {
    const status = await requestControl(
      {
        kind: options.isResume ? 'artifact_status' : 'artifact_begin',
        type: options.isResume ? 'artifact_status' : 'artifact_begin',
        transferId,
        artifactId,
        sha256,
        sizeBytes,
        chunkBytes,
      },
      (m) => String(m.kind ?? m.type) === 'artifact_status_response' && String(m.transferId ?? '') === transferId,
    );

    if (status.ok === false) {
      throw new ArtifactTransferError(String(status.code ?? 'STATUS_FAILED'), String(status.error ?? 'artifact status failed'));
    }

    if (status.exists === true) {
      return { ok: true, sha256, sizeBytes, chunksSent: 0, bytesSent: 0, deduped: true, alreadyExisted: true, transferId };
    }

    const missing = mergeIntervals((Array.isArray(status.missingRanges) ? status.missingRanges : []) as ByteRange[])
      .filter((r) => r.start < sizeBytes && r.end > r.start);

    if (sizeBytes > 0 && missing.length > 0) {
      let streamOffset = 0;
      let carry: Buffer = Buffer.alloc(0);

      const sendSegment = async (offset: number, slice: Buffer) => {
        throwIfAborted(options.signal);
        const header: ArtifactChunkHeader = {
          artifactId,
          transferId,
          offset,
          length: slice.byteLength,
          chunkSha256: sha256Hex(slice),
        };
        let lastErr: unknown;
        for (let attempt = 0; attempt <= maxRetries; attempt += 1) {
          throwIfAborted(options.signal);
          try {
            const ok = await transport.sendBinary(header, slice);
            if (ok !== false) {
              chunksSent += 1;
              bytesSent += slice.byteLength;
              options.onProgress?.({ offset, length: slice.byteLength, bytesSent: slice.byteLength });
              return;
            }
            lastErr = new ArtifactTransferError('CHUNK_SEND_FAILED', 'transport reported closed link');
          } catch (err) {
            if (options.signal?.aborted) throw makeAbortError();
            lastErr = err;
          }
          if (attempt < maxRetries) {
            await sleepFn(retryBaseDelayMs * Math.pow(2, attempt));
          }
        }
        throw lastErr instanceof Error ? lastErr : new ArtifactTransferError('CHUNK_SEND_FAILED', 'chunk send failed after retries');
      };

      for await (const rawPart of iterateChunks(options.source)) {
        throwIfAborted(options.signal);
        carry = carry.byteLength > 0 ? Buffer.concat([carry, Buffer.from(rawPart.buffer, rawPart.byteOffset, rawPart.byteLength)]) : Buffer.from(rawPart.buffer, rawPart.byteOffset, rawPart.byteLength);
        while (carry.byteLength >= chunkBytes) {
          const block = carry.subarray(0, chunkBytes);
          const blockStart = streamOffset;
          const blockEnd = streamOffset + block.byteLength;
          streamOffset = blockEnd;
          carry = carry.subarray(chunkBytes);
          const segments = intersectRangesWithBlock(blockStart, blockEnd, missing);
          for (const seg of segments) {
            await sendSegment(seg.start, block.subarray(seg.start - blockStart, seg.end - blockStart));
          }
        }
      }
      if (carry.byteLength > 0) {
        const blockStart = streamOffset;
        const blockEnd = streamOffset + carry.byteLength;
        const segments = intersectRangesWithBlock(blockStart, blockEnd, missing);
        for (const seg of segments) {
          await sendSegment(seg.start, carry.subarray(seg.start - blockStart, seg.end - blockStart));
        }
      }
    }

    throwIfAborted(options.signal);
    // Allow server to finish processing queued binary frames before commit is evaluated (server also drains writeTail).
    const commitRes = await requestControl(
      { kind: 'artifact_commit', type: 'artifact_commit', transferId, artifactId, sha256, sizeBytes },
      (m) => String(m.kind ?? m.type) === 'artifact_commit_result' && String(m.transferId ?? '') === transferId,
    );

    if (commitRes.ok !== true) {
      throw new ArtifactTransferError(String(commitRes.code ?? 'COMMIT_FAILED'), String(commitRes.error ?? 'artifact commit rejected'), commitRes);
    }

    return {
      ok: true,
      sha256,
      sizeBytes,
      chunksSent,
      bytesSent,
      deduped: commitRes.deduped === true,
      alreadyExisted: false,
      transferId,
    };
  } finally {
    unsub();
  }
}

export function createArtifactReceiver(options: ArtifactReceiverOptions): ArtifactReceiver {
  return new ArtifactReceiver(options);
}

export function createFileArtifactTransferPort(options: FileArtifactTransferPortOptions): FileArtifactTransferPort {
  return new FileArtifactTransferPort(options);
}
