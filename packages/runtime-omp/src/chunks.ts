import { chunkSequenceError } from './errors.js';

export const OMP_MAX_FRAME_BYTES = 1024 * 1024; // 1 MiB
export const OMP_MAX_REASSEMBLED_BYTES = 64 * 1024 * 1024; // 64 MiB
export const OMP_CHUNK_BYTES = 256 * 1024; // 256 KiB
export const DEFAULT_CHUNK_TIMEOUT_MS = 60_000;

const CANONICAL_BASE64_RE = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;

export interface ChunkReassemblerOptions {
  maxFrameBytes?: number;
  maxReassembledFrameBytes?: number;
  chunkBytes?: number;
  chunkTimeoutMs?: number;
  now?: () => number;
  minChunkedByteLength?: number;
}

interface ActiveSequence {
  chunkId: string;
  count: number;
  byteLength: number;
  nextIndex: number;
  buffers: Buffer[];
  receivedBytes: number;
  startedAt: number;
  lastProgressAt: number;
}

/**
 * Strict protocol v2 `rpc_chunk` reassembler aligned with omp's RpcFrameDecoder (H4):
 * - contiguous index starting at 0, identical chunkId/count/byteLength;
 * - no interleaved non-chunk frames within a sequence;
 * - canonical base64 per chunk, each decoded slice <= 256 KiB;
 * - total received bytes == byteLength, UTF-8 fatal decode + JSON.parse -> object;
 * - resets pending sequence on ANY error so callers can resync on the next fresh sequence;
 * - expires unfinished sequences after chunkTimeoutMs (default 60s).
 */
export class ChunkReassembler {
  readonly maxFrameBytes: number;
  readonly maxReassembledFrameBytes: number;
  readonly chunkBytes: number;
  readonly chunkTimeoutMs: number;
  readonly minChunkedByteLength: number;
  private readonly nowFn: () => number;
  private active: ActiveSequence | undefined;

  constructor(options: ChunkReassemblerOptions = {}) {
    this.maxFrameBytes = options.maxFrameBytes ?? OMP_MAX_FRAME_BYTES;
    this.maxReassembledFrameBytes = options.maxReassembledFrameBytes ?? OMP_MAX_REASSEMBLED_BYTES;
    this.chunkBytes = options.chunkBytes ?? OMP_CHUNK_BYTES;
    this.chunkTimeoutMs = options.chunkTimeoutMs ?? DEFAULT_CHUNK_TIMEOUT_MS;
    this.minChunkedByteLength = options.minChunkedByteLength ?? this.maxFrameBytes;
    this.nowFn = options.now ?? (() => Date.now());
  }

  get hasPending(): boolean {
    return this.active !== undefined;
  }

  get pendingChunkId(): string | null {
    return this.active?.chunkId ?? null;
  }

  get receivedBytes(): number {
    return this.active?.receivedBytes ?? 0;
  }

  /**
   * Returns the complete frame object for non-chunk frames and for the final chunk of a sequence;
   * returns undefined while a sequence is still incomplete. Throws OmpRpcError (and resets state) on violation.
   */
  push(frame: Record<string, unknown>, nowMs?: number): Record<string, unknown> | undefined {
    const now = nowMs ?? this.nowFn();
    if (this.active && now - this.active.lastProgressAt > this.chunkTimeoutMs) {
      const chunkId = this.active.chunkId;
      this.active = undefined;
      throw chunkSequenceError('chunk_timeout', `rpc_chunk sequence ${chunkId} timed out after ${this.chunkTimeoutMs}ms without completing`, { chunkId });
    }

    if (frame.type !== 'rpc_chunk') {
      if (this.active) {
        const chunkId = this.active.chunkId;
        const nextIndex = this.active.nextIndex;
        this.active = undefined;
        throw chunkSequenceError(
          'chunk_interleaved_frame',
          `rpc_chunk sequence ${chunkId} interrupted by non-chunk frame ${String(frame.type)} at expected index ${nextIndex} (sequence reset)`,
          { chunkId, nextIndex, interleavedType: frame.type },
        );
      }
      return frame;
    }

    try {
      return this.pushChunk(frame, now);
    } catch (err) {
      this.active = undefined;
      throw err;
    }
  }

  private pushChunk(frame: Record<string, unknown>, now: number): Record<string, unknown> | undefined {
    const { chunkId, index, count, byteLength, data } = frame;
    if (typeof chunkId !== 'string' || chunkId.length === 0 || chunkId.length > 128) {
      throw chunkSequenceError('chunk_invalid_metadata', 'rpc_chunk has invalid chunkId', { chunkId });
    }
    if (!Number.isSafeInteger(index) || !Number.isSafeInteger(count) || !Number.isSafeInteger(byteLength)) {
      throw chunkSequenceError('chunk_invalid_metadata', 'rpc_chunk index/count/byteLength must be safe integers', { chunkId });
    }
    const idx = index as number;
    const cnt = count as number;
    const bl = byteLength as number;
    const maxCount = Math.ceil(this.maxReassembledFrameBytes / this.chunkBytes);
    if (cnt < 2 || cnt > maxCount || idx < 0 || idx >= cnt) {
      throw chunkSequenceError('chunk_invalid_count_or_index', `rpc_chunk invalid index/count: index=${idx}, count=${cnt} (allowed count 2..${maxCount})`, {
        chunkId,
        index: idx,
        count: cnt,
      });
    }
    if (bl < this.minChunkedByteLength || bl > this.maxReassembledFrameBytes) {
      throw chunkSequenceError(
        'chunk_byte_length_out_of_range',
        `rpc_chunk byteLength ${bl} outside [${this.minChunkedByteLength}, ${this.maxReassembledFrameBytes}]`,
        { chunkId, byteLength: bl },
      );
    }
    if (typeof data !== 'string' || data.length === 0 || !CANONICAL_BASE64_RE.test(data)) {
      throw chunkSequenceError('chunk_invalid_base64', 'rpc_chunk data is not canonical base64', { chunkId, index: idx });
    }
    const decoded = Buffer.from(data, 'base64');
    if (decoded.toString('base64') !== data) {
      throw chunkSequenceError('chunk_invalid_base64', 'rpc_chunk data base64 roundtrip mismatch', { chunkId, index: idx });
    }
    if (decoded.byteLength > this.chunkBytes) {
      throw chunkSequenceError('chunk_payload_too_large', `rpc_chunk decoded slice ${decoded.byteLength} exceeds ${this.chunkBytes}`, { chunkId, index: idx });
    }

    let seq = this.active;
    if (!seq) {
      if (idx !== 0) {
        throw chunkSequenceError('chunk_index_not_zero_start', `rpc_chunk sequence ${chunkId} must start at index 0 (got ${idx})`, { chunkId, index: idx });
      }
      seq = {
        chunkId,
        count: cnt,
        byteLength: bl,
        nextIndex: 0,
        buffers: [],
        receivedBytes: 0,
        startedAt: now,
        lastProgressAt: now,
      };
      this.active = seq;
    }

    if (seq.chunkId !== chunkId || seq.count !== cnt || seq.byteLength !== bl || seq.nextIndex !== idx) {
      throw chunkSequenceError(
        'chunk_sequence_mismatch',
        `rpc_chunk sequence mismatch at chunkId=${chunkId}, index=${idx} (expected nextIndex=${seq.nextIndex}, count=${seq.count}, chunkId=${seq.chunkId})`,
        { chunkId, expectedIndex: seq.nextIndex, receivedIndex: idx, expectedCount: seq.count, receivedCount: cnt },
      );
    }

    seq.buffers.push(decoded);
    seq.receivedBytes += decoded.byteLength;
    seq.nextIndex += 1;
    seq.lastProgressAt = now;

    if (seq.receivedBytes > seq.byteLength) {
      throw chunkSequenceError('chunk_bytes_exceed_declared', `rpc_chunk sequence ${chunkId} received bytes exceed declared byteLength`, {
        chunkId,
        receivedBytes: seq.receivedBytes,
        byteLength: seq.byteLength,
      });
    }
    if (seq.nextIndex < seq.count) return undefined;

    if (seq.receivedBytes !== seq.byteLength) {
      throw chunkSequenceError('chunk_bytes_length_mismatch', `rpc_chunk sequence ${chunkId} final byte count mismatch`, {
        chunkId,
        receivedBytes: seq.receivedBytes,
        byteLength: seq.byteLength,
      });
    }

    const text = new TextDecoder('utf-8', { fatal: true }).decode(Buffer.concat(seq.buffers, seq.byteLength));
    this.active = undefined;
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      throw chunkSequenceError('chunk_json_parse_failed', `rpc_chunk sequence ${chunkId} reassembled payload is not valid JSON`, { chunkId });
    }
    if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
      throw chunkSequenceError('chunk_json_not_object', `rpc_chunk sequence ${chunkId} reassembled JSON is not an object`, { chunkId });
    }
    return parsed as Record<string, unknown>;
  }

  /** Non-throwing timer tick helper: returns a timeout error once and resets state if expired. */
  expireIfStale(nowMs?: number): Error | undefined {
    if (!this.active) return undefined;
    const now = nowMs ?? this.nowFn();
    if (now - this.active.lastProgressAt <= this.chunkTimeoutMs) return undefined;
    const chunkId = this.active.chunkId;
    this.active = undefined;
    return chunkSequenceError('chunk_timeout', `rpc_chunk sequence ${chunkId} timed out after ${this.chunkTimeoutMs}ms`, { chunkId });
  }

  reset(): void {
    this.active = undefined;
  }
}
