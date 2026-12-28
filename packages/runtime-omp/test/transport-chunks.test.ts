import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';
import { describe, expect, it } from 'vitest';
import {
  ChunkReassembler,
  OMP_CHUNK_BYTES,
  OMP_MAX_FRAME_BYTES,
} from '@wb/runtime-omp/chunks';
import { NdjsonByteSplitter } from '@wb/runtime-omp/ndjson';
import { WireTransport } from '@wb/runtime-omp/transport';
import { OmpRpcClient } from '@wb/runtime-omp/client';
import { OmpRpcError } from '@wb/runtime-omp/errors';
import { createWireLogger } from '@wb/runtime-omp/wire-log';

const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..', '..');
const FIXTURE_08 = path.join(REPO_ROOT, 'packages', 'testkit', 'fixtures', 'omp-19.8.15', '08-large-frame-chunk.jsonl');

function loadEntries(file: string): Array<{ dir: string; frame: Record<string, unknown> }> {
  return fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l) as { dir: string; frame: Record<string, unknown> });
}

function makeBigChunkGroup(chunkId: string): { group: Record<string, unknown>[]; original: Record<string, unknown> } {
  const text = 'w-alpha-beta-🚀'.repeat(70_000);
  const original = { type: 'message_end', id: chunkId, message: { role: 'assistant', content: [{ type: 'text', text }] } };
  const buf = Buffer.from(JSON.stringify(original), 'utf8');
  expect(buf.length).toBeGreaterThan(OMP_MAX_FRAME_BYTES);
  const slices: Buffer[] = [];
  for (let off = 0; off < buf.length; off += OMP_CHUNK_BYTES) slices.push(buf.subarray(off, off + OMP_CHUNK_BYTES));
  const group = slices.map((b, idx) => ({
    type: 'rpc_chunk',
    chunkId,
    index: idx,
    count: slices.length,
    byteLength: buf.length,
    data: b.toString('base64'),
  }));
  return { group, original };
}

describe('NdjsonByteSplitter & WireTransport byte-level framing', () => {
  it('reassembles UTF-8 multibyte characters and CRLF across 1-byte chunk boundaries', () => {
    const lines: string[] = [];
    const payload = '{"type":"notice","text":"中文🚀✨é"}\r\n\n{"type":"session_settled"}\n';
    const buf = Buffer.from(payload, 'utf8');
    const splitter = new NdjsonByteSplitter({
      maxLineBytes: 4096,
      onLine: (line) => lines.push(line.toString('utf8')),
    });
    for (let i = 0; i < buf.length; i++) splitter.push(buf.subarray(i, i + 1));
    splitter.flush();
    expect(lines).toEqual(['{"type":"notice","text":"中文🚀✨é"}', '{"type":"session_settled"}']);
  });

  it('skips an oversized line without corrupting the following valid line', () => {
    const lines: string[] = [];
    const overflows: number[] = [];
    const splitter = new NdjsonByteSplitter({
      maxLineBytes: 64,
      onLine: (line) => lines.push(line.toString('utf8')),
      onOverflow: ({ byteLength }) => overflows.push(byteLength),
    });
    const giant = 'a'.repeat(500);
    const input = Buffer.from(`${giant}\n{"ok":1}\n${giant}`, 'utf8');
    for (let off = 0; off < input.length; off += 17) splitter.push(input.subarray(off, off + 17));
    splitter.flush();
    expect(lines).toEqual(['{"ok":1}']);
    expect(overflows).toEqual([500, 500]);
  });

  it('handles back-to-back multi-MB lines split into random byte chunks via WireTransport', () => {
    const rxFrames: Record<string, unknown>[] = [];
    const stdout = new PassThrough();
    const stdin = new PassThrough();
    stdin.resume();
    const transport = new WireTransport({
      stdout,
      stdin,
      onFrame: (f) => { rxFrames.push(f); },
      maxLineBytes: 4 * 1024 * 1024,
    });
    transport.start();
    const big1 = JSON.stringify({ type: 'message_update', idx: 1, blob: 'α'.repeat(300_000) }) + '\n';
    const big2 = JSON.stringify({ type: 'message_end', idx: 2, blob: 'β'.repeat(400_000) }) + '\n';
    const all = Buffer.from(big1 + big2, 'utf8');
    let seed = 42;
    let off = 0;
    while (off < all.length) {
      seed = (seed * 1103515245 + 12345) >>> 0;
      const step = 1 + (seed % 97_000);
      stdout.write(all.subarray(off, Math.min(all.length, off + step)));
      off += step;
    }
    transport.close();
    expect(rxFrames.length).toBe(2);
    expect(rxFrames[0]?.idx).toBe(1);
    expect(rxFrames[1]?.idx).toBe(2);
    expect((rxFrames[1]?.blob as string).length).toBe(400_000);
  });
});

describe('ChunkReassembler strict state machine', () => {
  it('feeds the real Spike rpc_chunk sequence via WireTransport with 1-byte and random slices and reassembles identically', () => {
    const entries = loadEntries(FIXTURE_08);
    const inFrames = entries.filter((e) => e.dir === 'in').map((e) => e.frame);

    const pure = new ChunkReassembler();
    const expected: Record<string, unknown>[] = [];
    for (const f of inFrames) {
      const out = pure.push(f);
      if (out) expected.push(out);
    }
    expect(pure.hasPending).toBe(false);

    const allStreamBytes = Buffer.from(inFrames.map((f) => JSON.stringify(f) + '\n').join(''), 'utf8');
    expect(allStreamBytes.length).toBeGreaterThan(1_000_000);

    const reassembler = new ChunkReassembler();
    const outFrames: Record<string, unknown>[] = [];
    const stdout = new PassThrough();
    const stdin = new PassThrough();
    stdin.resume();
    const transport = new WireTransport({
      stdout,
      stdin,
      maxLineBytes: 2 * OMP_MAX_FRAME_BYTES,
      onFrame: (f) => {
        const done = reassembler.push(f);
        if (done) outFrames.push(done);
      },
    });
    transport.start();

    let off = 0;
    let seed = 12345;
    while (off < allStreamBytes.length) {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      const step = seed % 2 === 0 ? 1 : 1 + (seed % 4096);
      stdout.write(allStreamBytes.subarray(off, Math.min(allStreamBytes.length, off + step)));
      off += step;
    }
    transport.close();

    expect(outFrames.length).toBe(expected.length);
    expect(outFrames).toEqual(expected);
    expect(outFrames.some((f) => f.type === 'message_end' && ((f.message as { content?: Array<{ text?: string }> })?.content?.[0]?.text || '').length > 1_000_000)).toBe(true);
  });

  it('reassembles a complete chunk sequence fed strictly 1 byte at a time', () => {
    const { group, original } = makeBigChunkGroup('one-byte-slices');
    const streamBuf = Buffer.from(group.map((g) => JSON.stringify(g) + '\n').join(''), 'utf8');
    const reassembler = new ChunkReassembler();
    const outs: Record<string, unknown>[] = [];
    const splitter = new NdjsonByteSplitter({
      maxLineBytes: 2 * OMP_MAX_FRAME_BYTES,
      onLine: (line) => {
        const res = reassembler.push(JSON.parse(line.toString('utf8')) as Record<string, unknown>);
        if (res) outs.push(res);
      },
    });
    for (let i = 0; i < streamBuf.length; i++) splitter.push(streamBuf.subarray(i, i + 1));
    splitter.flush();
    expect(outs).toEqual([original]);
  });

  it('rejects skipped index immediately and resets chunk state so next sequence succeeds', () => {
    const r = new ChunkReassembler();
    const { group } = makeBigChunkGroup('skip-test');
    expect(r.push(group[0]!)).toBeUndefined();
    expect(r.hasPending).toBe(true);
    let err: unknown;
    try { r.push(group[2]!); } catch (e) { err = e; }
    expect(err).toBeInstanceOf(OmpRpcError);
    expect((err as OmpRpcError).reasonCode).toBe('chunk_sequence_mismatch');
    expect(r.hasPending).toBe(false);

    let done: Record<string, unknown> | undefined;
    for (const f of group) {
      const res = r.push(f);
      if (res) done = res;
    }
    expect(done).toBeDefined();
    expect(r.hasPending).toBe(false);
  });

  it('rejects interleaved non-chunk frames inside a sequence and resets', () => {
    const r = new ChunkReassembler();
    const { group } = makeBigChunkGroup('interleave-test');
    r.push(group[0]!);
    let err: unknown;
    try { r.push({ type: 'notice', level: 'info', message: 'interleaved' }); } catch (e) { err = e; }
    expect(err).toBeInstanceOf(OmpRpcError);
    expect((err as OmpRpcError).reasonCode).toBe('chunk_interleaved_frame');
    expect(r.hasPending).toBe(false);
  });

  it('rejects non-canonical base64, oversized decoded slice, and byteLength below 1 MiB', () => {
    const r = new ChunkReassembler();
    const base = { type: 'rpc_chunk', chunkId: 'x', index: 0, count: 2, byteLength: OMP_MAX_FRAME_BYTES + 10, data: 'AAAA' };
    expect(() => r.push({ ...base, data: 'not base64!!' })).toThrowError(OmpRpcError);
    expect(() => r.push({ ...base, data: 'AB==' })).toThrowError(OmpRpcError);
    expect(() => r.push({ ...base, data: Buffer.alloc(OMP_CHUNK_BYTES + 1).toString('base64') })).toThrowError(OmpRpcError);
    expect(() => r.push({ ...base, byteLength: 1024 })).toThrowError(OmpRpcError);
    expect(r.hasPending).toBe(false);
  });

  it('expires unfinished chunk sequences via expireIfStale after timeout', () => {
    let now = 1000;
    const r = new ChunkReassembler({ chunkTimeoutMs: 60_000, now: () => now });
    const { group } = makeBigChunkGroup('timeout-test');
    r.push(group[0]!);
    expect(r.expireIfStale(now + 30_000)).toBeUndefined();
    expect(r.hasPending).toBe(true);
    const err = r.expireIfStale(now + 61_000);
    expect(err).toBeInstanceOf(OmpRpcError);
    expect((err as OmpRpcError).reasonCode).toBe('chunk_timeout');
    expect(r.hasPending).toBe(false);
  });
});

describe('OmpRpcClient frame size and wire-log integration', () => {
  it('blocks a 2 MiB prompt locally with FRAME_TOO_LARGE without writing any bytes for it to stdin', async () => {
    const stdout = new PassThrough();
    const stdin = new PassThrough();
    const writtenChunks: string[] = [];
    stdin.on('data', (d) => writtenChunks.push(d.toString('utf8')));

    const clientPromise = OmpRpcClient.connect({ stdout, stdin }, { handshakeTimeoutMs: 2000 });
    await new Promise((r) => setTimeout(r, 10));
    stdout.write(JSON.stringify({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1, 2], maxFrameBytes: OMP_MAX_FRAME_BYTES, maxReassembledFrameBytes: 64 * 1024 * 1024 }) + '\n');
    await new Promise((r) => setTimeout(r, 20));
    const sentLines = writtenChunks.join('').split('\n').filter(Boolean).map((l) => JSON.parse(l) as Record<string, unknown>);
    const negLine = sentLines.find((f) => f.type === 'negotiate_protocol')!;
    stdout.write(JSON.stringify({ id: negLine.id, type: 'response', command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } }) + '\n');
    const client = await clientPromise;
    expect(client.isReady).toBe(true);

    const bytesBefore = Buffer.byteLength(writtenChunks.join(''), 'utf8');
    let err: unknown;
    try {
      await client.request({ type: 'prompt', message: 'x'.repeat(2 * 1024 * 1024) });
    } catch (e) { err = e; }
    expect(err).toBeInstanceOf(OmpRpcError);
    expect((err as OmpRpcError).domainCode).toBe('FRAME_TOO_LARGE');
    expect((err as OmpRpcError).code).toBe('FRAME_TOO_LARGE');
    expect((err as OmpRpcError).message).toMatch(/artifact|URI/i);
    expect(Buffer.byteLength(writtenChunks.join(''), 'utf8')).toBe(bytesBefore);
    expect(client.pendingRequestCount).toBe(0);

    await client.close();
    expect(client.activeTimerCount).toBe(0);
  });

  it('wire logger redacts secrets, rotates files, never mutates input frames, and tolerates a throwing custom logger', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-wirelog-test-'));
    try {
      const filePath = path.join(dir, 'wire.ndjson');
      const logger = createWireLogger({ filePath, maxFileBytes: 3000, maxRotatedFiles: 2, maxQueueDepth: 500 });
      const secretObj = { type: 'prompt', message: 'my key is sk-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456', env: { API_TOKEN: 'super-secret-token-value-123456' } };
      const frozenSnapshot = JSON.stringify(secretObj);
      for (let i = 0; i < 120; i++) {
        logger.record(i % 2 === 0 ? 'out' : 'in', { ...secretObj, i, pad: 'x'.repeat(300) });
      }
      await logger.flush();
      await logger.close();

      expect(JSON.stringify(secretObj)).toBe(frozenSnapshot);
      const st = logger.stats();
      expect(st.writtenLines).toBe(120);
      expect(st.writeErrors).toBe(0);
      expect(st.rotations).toBeGreaterThanOrEqual(1);
      const files = fs.readdirSync(dir).sort();
      expect(files).toContain('wire.ndjson');
      expect(files).toContain('wire.ndjson.1');
      expect(fs.statSync(filePath).mode & 0o777).toBe(0o600);
      for (const f of files) {
        const content = fs.readFileSync(path.join(dir, f), 'utf8');
        for (const line of content.split('\n').filter(Boolean)) {
          JSON.parse(line);
        }
        expect(content).not.toContain('sk-ABCDEFGHIJKLMNOPQRSTUVWXYZ');
        expect(content).not.toContain('super-secret-token-value-123456');
        expect(content).toContain('<redacted>');
      }

      const stdout = new PassThrough();
      const stdin = new PassThrough();
      let lastSent: Record<string, unknown> | null = null;
      let inBuf = '';
      stdin.on('data', (d) => {
        inBuf += d.toString('utf8');
        let idx;
        while ((idx = inBuf.indexOf('\n')) >= 0) {
          const line = inBuf.slice(0, idx);
          inBuf = inBuf.slice(idx + 1);
          if (line.trim()) lastSent = JSON.parse(line) as Record<string, unknown>;
        }
      });
      const cp = OmpRpcClient.connect({ stdout, stdin }, {
        handshakeTimeoutMs: 1000,
        wireLogger: {
          record() { throw new Error('disk full'); },
          async flush() {},
          async close() {},
          stats() { return { writtenLines: 0, droppedRecords: 0, writeErrors: 1, rotations: 0, queuedCount: 0 }; },
        },
      });
      stdout.write(JSON.stringify({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1, 2] }) + '\n');
      await new Promise((r) => setTimeout(r, 20));
      stdout.write(JSON.stringify({ type: 'response', id: lastSent!.id, command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } }) + '\n');
      const c = await cp;
      expect(c.isReady).toBe(true);
      await c.close();
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
