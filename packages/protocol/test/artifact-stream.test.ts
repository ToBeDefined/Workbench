import { afterEach, describe, expect, it } from 'vitest';
import fs from 'node:fs';
import fsp from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import {
  ArtifactReceiver,
  ArtifactTransferError,
  FileArtifactTransferPort,
  createMemoryArtifactLink,
  decodeBinaryChunkFrame,
  encodeBinaryChunkFrame,
  sendArtifact,
  sha256Hex,
  type ArtifactChunkHeader,
  type ArtifactDuplex,
} from '../src/artifact-stream.js';
import { ArtifactChunkStore, mergeIntervals, subtractIntervals } from '../src/chunk-store.js';

const TEMP_PREFIX = 'wb-art-stream-';
const tempDirs: string[] = [];

function makeTempDir(): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), TEMP_PREFIX));
  tempDirs.push(dir);
  return dir;
}

afterEach(() => {
  const tmpRoot = fs.realpathSync(os.tmpdir());
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()!;
    try {
      const real = fs.realpathSync(dir);
      if (path.dirname(real) === tmpRoot && path.basename(real).startsWith(TEMP_PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch { /* already removed */ }
  }
});

function makePayload(sizeBytes: number, seed = 17): Buffer {
  const buf = Buffer.alloc(sizeBytes);
  let s = seed >>> 0;
  for (let i = 0; i < sizeBytes; i += 1) {
    s = (s * 1664525 + 1013904223) >>> 0;
    buf[i] = s & 0xff;
  }
  return buf;
}

function bufferSource(content: Buffer, pieceSize = 4096): AsyncIterable<Buffer> {
  return (async function* () {
    for (let offset = 0; offset < content.byteLength; offset += pieceSize) {
      yield content.subarray(offset, Math.min(content.byteLength, offset + pieceSize));
    }
  })();
}

function wrapTrackingTransport(base: ArtifactDuplex, hooks?: {
  onSendBinary?: ((header: ArtifactChunkHeader, payload: Uint8Array, next: () => Promise<boolean | void>) => Promise<boolean | void> | boolean | void) | undefined;
  transformBinary?: ((header: ArtifactChunkHeader, payload: Buffer) => Buffer) | undefined;
}): { transport: ArtifactDuplex; binaryCalls: Array<{ offset: number; length: number; isBinaryObject: boolean; headerKeys: string[] }> } {
  const binaryCalls: Array<{ offset: number; length: number; isBinaryObject: boolean; headerKeys: string[] }> = [];
  const transport: ArtifactDuplex = {
    sendControl: (msg) => base.sendControl(msg),
    async sendBinary(header, payload) {
      const buf = Buffer.isBuffer(payload) ? payload : Buffer.from(payload.buffer, payload.byteOffset, payload.byteLength);
      binaryCalls.push({
        offset: header.offset,
        length: header.length,
        isBinaryObject: Buffer.isBuffer(payload) || payload instanceof Uint8Array,
        headerKeys: Object.keys(header),
      });
      const next = async () => {
        const out = hooks?.transformBinary ? hooks.transformBinary(header, buf) : buf;
        return base.sendBinary(header, out);
      };
      if (hooks?.onSendBinary) {
        return hooks.onSendBinary(header, buf, next);
      }
      return next();
    },
    onControl: (cb) => base.onControl(cb),
    onBinary: (cb) => base.onBinary(cb),
  };
  return { transport, binaryCalls };
}

describe('ArtifactChunkStore interval merging', () => {
  it('merges adjacent and overlapping intervals and computes ordered missing ranges', () => {
    expect(mergeIntervals([
      { start: 300, end: 400 },
      { start: 100, end: 200 },
      { start: 200, end: 300 },
      { start: 150, end: 260 },
      { start: 500, end: 600 },
      { start: 50, end: 50 },
      { start: -20, end: -5 },
    ])).toEqual([
      { start: 100, end: 400 },
      { start: 500, end: 600 },
    ]);

    expect(subtractIntervals([{ start: 100, end: 400 }], 600)).toEqual([
      { start: 0, end: 100 },
      { start: 400, end: 600 },
    ]);

    const store = new ArtifactChunkStore();
    store.add('sha-a', 0, 100);
    store.add('sha-a', 200, 100);
    store.addRange('sha-a', { offset: 100, length: 100 });
    expect(store.ranges('sha-a')).toEqual([{ start: 0, end: 300 }]);
    expect(store.missingRanges('sha-a', 500)).toEqual([
      { start: 300, end: 500 },
    ]);
    expect(store.ranges('sha-a')).toEqual([{ start: 0, end: 300 }]);
    store.add('sha-a', 300, 200);
    expect(store.isComplete('sha-a', 500)).toBe(true);
    expect(store.receivedBytes('sha-a')).toBe(500);
    store.clear('sha-a');
    expect(store.ranges('sha-a')).toEqual([]);
  });
});

describe('artifact binary chunk streaming, resume and CAS dedupe', () => {
  it('encodes chunk frames as binary buffers (no base64 inflation) and round-trips', () => {
    const payload = makePayload(4096, 99);
    const header: ArtifactChunkHeader = {
      artifactId: 'art-1',
      transferId: 'tr-1',
      offset: 8192,
      length: payload.byteLength,
      chunkSha256: sha256Hex(payload),
    };
    const frame = encodeBinaryChunkFrame(header, payload);
    expect(Buffer.isBuffer(frame)).toBe(true);
    expect(frame.byteLength).toBe(4 + Buffer.byteLength(JSON.stringify(header)) + payload.byteLength);
    expect(frame.subarray(frame.length - 16)).toEqual(payload.subarray(payload.length - 16));

    const decoded = decodeBinaryChunkFrame(frame);
    expect(decoded.header).toEqual(header);
    expect(decoded.payload.equals(payload)).toBe(true);
  });

  it('sends 0 binary chunk frames when CAS already has the sha256 (instant dedupe)', async () => {
    const root = makeTempDir();
    const port = new FileArtifactTransferPort({ casDir: path.join(root, 'cas') });
    const content = makePayload(700_000, 3);
    const sha256 = sha256Hex(content);
    await port.writeAt(sha256, 0, content);
    await port.commitPart(sha256, content.byteLength);
    expect(await port.hasArtifact(sha256)).toBe(true);

    const link = createMemoryArtifactLink();
    const receiver = new ArtifactReceiver({ port });
    const detach = receiver.attach(link.server);

    const { transport, binaryCalls } = wrapTrackingTransport(link.client);
    const res = await sendArtifact({
      source: bufferSource(content),
      sha256,
      sizeBytes: content.byteLength,
      transport,
    });

    expect(res.ok).toBe(true);
    expect(res.deduped).toBe(true);
    expect(res.alreadyExisted).toBe(true);
    expect(res.chunksSent).toBe(0);
    expect(binaryCalls).toHaveLength(0);
    detach();
  });

  it('resumes after forced disconnect at 35% without retransmitting confirmed offsets', async () => {
    const root = makeTempDir();
    const port = new FileArtifactTransferPort({ casDir: path.join(root, 'cas') });
    const chunkBytes = 1024;
    const totalChunks = 20;
    const content = makePayload(chunkBytes * totalChunks, 1234);
    const sha256 = sha256Hex(content);

    const link = createMemoryArtifactLink();
    const receiver = new ArtifactReceiver({ port });
    receiver.attach(link.server);

    // Fail once the sender reaches chunk index 7 (7/20 = 35%); allow earlier chunks to flush to .part first.
    const { transport: flakyTransport } = wrapTrackingTransport(link.client, {
      async onSendBinary(header, _payload, next) {
        if (header.offset >= 7 * chunkBytes) {
          await new Promise((resolve) => setTimeout(resolve, 50));
          link.disconnect();
          return false;
        }
        return next();
      },
    });

    await expect(sendArtifact({
      source: () => bufferSource(content, 3000),
      sha256,
      sizeBytes: content.byteLength,
      transport: flakyTransport,
      chunkBytes,
      sleepFn: async () => undefined,
    })).rejects.toThrow();

    await new Promise((resolve) => setTimeout(resolve, 20));

    const confirmed = receiver.chunkStore.ranges(sha256);
    const confirmedEnd = confirmed.reduce((m, r) => Math.max(m, r.end), 0);
    expect(confirmedEnd).toBeGreaterThan(0);
    expect(confirmedEnd).toBeLessThanOrEqual(7 * chunkBytes);
    expect(fs.existsSync(port.partPath(sha256))).toBe(true);
    expect(await port.hasArtifact(sha256)).toBe(false);

    // Reconnect and resume: receiver + chunkStore session survive on server side.
    link.reconnect();
    const { transport: resumeTransport, binaryCalls: resumeCalls } = wrapTrackingTransport(link.client);
    const statusQueries: string[] = [];
    const origSendControl = resumeTransport.sendControl.bind(resumeTransport);
    resumeTransport.sendControl = (msg) => {
      if (msg.kind === 'artifact_status') statusQueries.push(String(msg.kind));
      return origSendControl(msg);
    };

    const res = await sendArtifact({
      source: () => bufferSource(content, 5000),
      sha256,
      sizeBytes: content.byteLength,
      transport: resumeTransport,
      chunkBytes,
      isResume: true,
      sleepFn: async () => undefined,
    });

    const expectedRemainingBytes = content.byteLength - confirmedEnd;
    const expectedChunks = Math.ceil(expectedRemainingBytes / chunkBytes);
    expect(statusQueries).toEqual(['artifact_status']);
    expect(res.ok).toBe(true);
    expect(res.chunksSent).toBe(expectedChunks);
    expect(res.bytesSent).toBe(expectedRemainingBytes);
    expect(resumeCalls).toHaveLength(expectedChunks);
    for (const call of resumeCalls) {
      expect(call.offset).toBeGreaterThanOrEqual(confirmedEnd);
      expect(call.isBinaryObject).toBe(true);
      expect(call.headerKeys).toEqual(expect.arrayContaining(['artifactId', 'offset', 'length', 'chunkSha256']));
    }
    expect(Math.min(...resumeCalls.map((c) => c.offset))).toBe(confirmedEnd);

    const committed = await fsp.readFile(port.targetPath(sha256));
    expect(sha256Hex(committed)).toBe(sha256);
    expect(committed.equals(content)).toBe(true);
    expect(fs.existsSync(port.partPath(sha256))).toBe(false);
  });

  it('rejects commit on tampered chunk causing sha256 mismatch and leaves no partial artifact', async () => {
    const root = makeTempDir();
    const port = new FileArtifactTransferPort({ casDir: path.join(root, 'cas') });
    const chunkBytes = 1024;
    const content = makePayload(chunkBytes * 5, 77);
    const sha256 = sha256Hex(content);

    const link = createMemoryArtifactLink();
    const receiver = new ArtifactReceiver({ port });
    receiver.attach(link.server);

    const { transport } = wrapTrackingTransport(link.client, {
      transformBinary(header, payload) {
        if (header.offset === 2 * chunkBytes) {
          const tampered = Buffer.from(payload);
          tampered[10] = tampered[10] ^ 0xff;
          return tampered;
        }
        return payload;
      },
    });

    let caught: unknown;
    try {
      await sendArtifact({
        source: bufferSource(content, chunkBytes),
        sha256,
        sizeBytes: content.byteLength,
        transport,
        chunkBytes,
      });
    } catch (err) {
      caught = err;
    }

    expect(caught).toBeInstanceOf(ArtifactTransferError);
    expect((caught as ArtifactTransferError).code).toBe('HASH_MISMATCH');
    expect(fs.existsSync(port.targetPath(sha256))).toBe(false);
    expect(await port.hasArtifact(sha256)).toBe(false);
    expect(fs.existsSync(port.partPath(sha256))).toBe(false);
    expect(receiver.chunkStore.ranges(sha256)).toEqual([]);

    // After cleanup, an untampered retry succeeds cleanly.
    const clean = await sendArtifact({
      source: bufferSource(content, chunkBytes),
      sha256,
      sizeBytes: content.byteLength,
      transport: link.client,
      chunkBytes,
    });
    expect(clean.ok).toBe(true);
    expect(fs.existsSync(port.targetPath(sha256))).toBe(true);
  });

  it('isolates 4 concurrent transfers with different sha256 over a shared link', async () => {
    const root = makeTempDir();
    const port = new FileArtifactTransferPort({ casDir: path.join(root, 'cas') });
    const link = createMemoryArtifactLink();
    const receiver = new ArtifactReceiver({ port });
    receiver.attach(link.server);

    const chunkBytes = 4096;
    const specs = [1, 2, 3, 4].map((i) => {
      const sizeBytes = chunkBytes * (10 + i) + i * 137;
      const content = makePayload(sizeBytes, i * 1009);
      return { content, sha256: sha256Hex(content), sizeBytes, transferId: `transfer-${i}`, artifactId: `artifact-${i}` };
    });

    const results = await Promise.all(specs.map((s) => sendArtifact({
      source: () => bufferSource(s.content, 2500),
      sha256: s.sha256,
      sizeBytes: s.sizeBytes,
      transferId: s.transferId,
      artifactId: s.artifactId,
      transport: link.client,
      chunkBytes,
    })));

    expect(results.every((r) => r.ok && !r.deduped)).toBe(true);
    expect(new Set(results.map((r) => r.transferId)).size).toBe(4);
    for (const s of specs) {
      const onDisk = await fsp.readFile(port.targetPath(s.sha256));
      expect(onDisk.equals(s.content)).toBe(true);
    }
  });

  it('keeps .part on AbortSignal for resume and supports TTL cleanup of stale parts', async () => {
    const root = makeTempDir();
    const port = new FileArtifactTransferPort({ casDir: path.join(root, 'cas') });
    const link = createMemoryArtifactLink();
    const receiver = new ArtifactReceiver({ port });
    receiver.attach(link.server);

    const content = makePayload(64 * 1024, 555);
    const sha256 = sha256Hex(content);
    const controller = new AbortController();

    const { transport } = wrapTrackingTransport(link.client, {
      onSendBinary(header, _payload, next) {
        if (header.offset >= 4 * 4096) controller.abort();
        return next();
      },
    });

    await expect(sendArtifact({
      source: bufferSource(content, 4096),
      sha256,
      sizeBytes: content.byteLength,
      transport,
      chunkBytes: 4096,
      signal: controller.signal,
    })).rejects.toMatchObject({ name: 'AbortError' });

    // Allow in-flight server-side writes of pre-abort chunks to finish flushing to .part.
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(receiver.chunkStore.receivedBytes(sha256)).toBeGreaterThan(0);
    expect(fs.existsSync(port.partPath(sha256))).toBe(true);
    expect(fs.existsSync(port.targetPath(sha256))).toBe(false);

    // Fresh TTL window keeps it; expired TTL removes it.
    expect(await port.cleanupStaleParts(60_000)).toBe(0);
    const past = new Date(Date.now() - 120_000);
    await fsp.utimes(port.partPath(sha256), past, past);
    expect(await port.cleanupStaleParts(60_000)).toBe(1);
    expect(fs.existsSync(port.partPath(sha256))).toBe(false);
  });
});
