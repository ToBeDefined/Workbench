import { describe, it, expect, beforeAll, afterEach } from 'vitest';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  SidecarClient,
  FrameDecoder,
  encodeFrame,
  MAX_FRAME_BYTES,
  SidecarProtocolError,
  SidecarRpcError,
  SidecarCrashedError,
  SidecarCircuitOpenError,
} from '../src/sidecar-client.js';
import type { SpawnFn } from '../src/sidecar-client.js';

let workerBin = '';
const clients: SidecarClient[] = [];
const tmpDirs: string[] = [];

function track<T extends SidecarClient>(c: T): T {
  clients.push(c);
  return c;
}

afterEach(async () => {
  while (clients.length > 0) {
    const c = clients.pop()!;
    try { await c.close(); } catch { /* ignore */ }
  }
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
    expect(path.basename(real).startsWith('wb-sidecar-test-')).toBe(true);
    fs.rmSync(real, { recursive: true, force: true });
  }
});

function makeTmpDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-sidecar-test-'));
  const real = fs.realpathSync(d);
  tmpDirs.push(real);
  return real;
}

beforeAll(() => {
  const res = spawnSync(process.execPath, ['scripts/build-native.mjs', '--debug'], {
    encoding: 'utf8',
    env: { ...process.env, PATH: `${path.join(os.homedir(), '.cargo', 'bin')}${path.delimiter}${process.env.PATH ?? ''}` },
  });
  if (res.status !== 0) throw new Error(`build-native failed: ${res.stderr}\n${res.stdout}`);
  const line = res.stdout.trim().split('\n').filter(Boolean).pop()!;
  const parsed = JSON.parse(line) as { binaryPath: string };
  workerBin = parsed.binaryPath;
  expect(fs.existsSync(workerBin)).toBe(true);
}, 120_000);

describe('u32le length-prefixed JSON frame codec', () => {
  it('handles byte-by-byte partial frames and sticky/coalesced frames', () => {
    const f1 = encodeFrame({ id: '1', result: { ok: true, text: '中文测试' } });
    const f2 = encodeFrame({ id: '2', result: 42 });
    const f3 = encodeFrame({ id: '3', result: { list: [1, 2, 3] } });
    const all = Buffer.concat([f1, f2, f3]);

    const decByte = new FrameDecoder();
    const gotByte: unknown[] = [];
    for (let i = 0; i < all.length; i++) {
      gotByte.push(...decByte.push(all.subarray(i, i + 1)));
    }
    expect(gotByte).toHaveLength(3);
    expect(gotByte[0]).toMatchObject({ id: '1', result: { ok: true, text: '中文测试' } });
    expect(decByte.bufferedBytes).toBe(0);

    const decSticky = new FrameDecoder();
    const head = Buffer.concat([f1, f2, f3.subarray(0, 5)]);
    expect(decSticky.push(head)).toHaveLength(2);
    expect(decSticky.bufferedBytes).toBe(5);
    const rest = decSticky.push(f3.subarray(5));
    expect(rest).toEqual([{ id: '3', result: { list: [1, 2, 3] } }]);
    expect(decSticky.bufferedBytes).toBe(0);
  });

  it('enforces 16 MiB frame limit in both encoder and decoder', () => {
    const bigHeader = Buffer.alloc(4);
    bigHeader.writeUInt32LE(MAX_FRAME_BYTES + 1, 0);
    const dec = new FrameDecoder();
    expect(() => dec.push(bigHeader)).toThrow(SidecarProtocolError);

    expect(() => encodeFrame({ payload: 'x'.repeat(MAX_FRAME_BYTES + 16) })).toThrow(SidecarProtocolError);
  });
});

describe('SidecarClient with real wb-native-worker sidecar', () => {
  it('lazily spawns binary, pairs concurrent request ids, answers ping and version', async () => {
    const client = track(new SidecarClient({ binaryPath: workerBin, requestTimeoutMs: 5_000 }));
    expect(client.currentPid).toBeNull();
    expect(client.spawnCount).toBe(0);

    const [p1, v1, p2] = await Promise.all([
      client.request('ping', { a: 1 }),
      client.request('version', {}),
      client.request('ping', { a: 2 }),
    ]);
    expect(p1.result).toMatchObject({ pong: true, protocol: 'u32le-json' });
    expect(v1.result).toMatchObject({ name: 'wb-native-worker', version: '0.1.0' });
    expect(p2.result).toMatchObject({ pong: true });
    expect(client.spawnCount).toBe(1);
    expect(client.currentPid).toBeTypeOf('number');
    expect(client.circuitOpen).toBe(false);
  });

  it('catches intentional panic_test into error response without killing sidecar process (same pid continues serving)', async () => {
    const client = track(new SidecarClient({ binaryPath: workerBin, requestTimeoutMs: 5_000 }));
    const ping0 = await client.request('ping');
    const pidBefore = (ping0.result as { pid: number }).pid;

    let rpcErr: unknown;
    try {
      await client.request('panic_test', {});
    } catch (err) {
      rpcErr = err;
    }
    expect(rpcErr).toBeInstanceOf(SidecarRpcError);
    expect((rpcErr as SidecarRpcError).remoteCode).toBe('PANIC');

    // Same OS process still alive and answering subsequent requests on same pipe.
    const ping1 = await client.request('ping');
    expect((ping1.result as { pid: number }).pid).toBe(pidBefore);
    expect(client.currentPid).toBe(pidBefore);
    expect(process.kill(pidBefore, 0)).toBe(true);
    expect(client.consecutiveCrashes).toBe(0);
    expect(client.circuitOpen).toBe(false);

    // Also verify raw envelope shape { id, error } directly on child stdio with manual client.
    await new Promise<void>((resolve, reject) => {
      const child = spawn(workerBin, [], { stdio: ['pipe', 'pipe', 'pipe'], shell: false });
      let buf = Buffer.alloc(0);
      const frames: Array<Record<string, unknown>> = [];
      const guard = setTimeout(() => {
        child.kill('SIGKILL');
        reject(new Error('raw sidecar frames timed out'));
      }, 5_000);
      child.stdout.on('data', (d: Buffer) => {
        buf = Buffer.concat([buf, d]);
        while (buf.length >= 4) {
          const n = buf.readUInt32LE(0);
          if (buf.length < 4 + n) break;
          frames.push(JSON.parse(buf.subarray(4, 4 + n).toString('utf8')) as Record<string, unknown>);
          buf = buf.subarray(4 + n);
        }
        if (frames.length >= 2) {
          clearTimeout(guard);
          child.kill('SIGKILL');
          try {
            expect(frames[0].id).toBe('raw1');
            expect((frames[0].error as { code: string }).code).toBe('PANIC');
            expect(frames[1].id).toBe('raw2');
            expect((frames[1].result as { pong: boolean }).pong).toBe(true);
            resolve();
          } catch (err) {
            reject(err);
          }
        }
      });
      child.stdin.write(encodeFrame({ id: 'raw1', method: 'panic_test', params: {} }));
      child.stdin.write(encodeFrame({ id: 'raw2', method: 'ping', params: {} }));
    });
  });

  it('kills hung sidecar after 200ms timeout, restarts once, then falls back to injected TS fallback', async () => {
    const client = track(new SidecarClient({ binaryPath: workerBin, requestTimeoutMs: 200, crashThreshold: 5 }));
    const first = await client.request('ping');
    const firstPid = (first.result as { pid: number }).pid;

    const start = Date.now();
    const out = await client.call<{ handledBy: string; value: number }>(
      'hang',
      { sleepMs: 30_000 },
      {
        timeoutMs: 200,
        fallback: () => ({ handledBy: 'ts-fallback', value: 42 }),
      },
    );
    const elapsed = Date.now() - start;

    expect(out).toEqual({ handledBy: 'ts-fallback', value: 42 });
    // Original child killed and restarted once for retry (2 spawns total, not infinite loop).
    expect(client.spawnCount).toBe(2);
    expect(elapsed).toBeLessThan(10_000);
    // First process is really dead (SIGKILL'd).
    expect(() => process.kill(firstPid, 0)).toThrow();
    expect(client.circuitOpen).toBe(false);
    expect(client.getState().fallbackCount).toBeGreaterThanOrEqual(1);

    // Client still healthy afterwards on its live process.
    const pingAfter = await client.call<{ pong: boolean; pid: number }>('ping');
    expect(pingAfter.pong).toBe(true);
    expect(client.consecutiveCrashes).toBe(0);
  }, 20_000);

  it('opens circuit_open after 3 consecutive crashes and stops spawning, delegating to TS fallback', async () => {
    let spawnInvocations = 0;
    const countingSpawn: SpawnFn = (cmd, args, opts) => {
      spawnInvocations++;
      return spawn(cmd, [...args], opts);
    };

    const client = track(new SidecarClient({
      binaryPath: workerBin,
      spawnFn: countingSpawn,
      crashThreshold: 3,
      requestTimeoutMs: 5_000,
      fallbacks: {
        crash_test: (_params, reason) => ({ fellBack: true, reason }),
      },
    }));

    for (let i = 1; i <= 3; i++) {
      await expect(client.call('crash_test', {})).rejects.toBeInstanceOf(SidecarCrashedError);
      if (i < 3) {
        expect(client.circuitOpen).toBe(false);
        expect(client.consecutiveCrashes).toBe(i);
      }
    }

    expect(client.circuitOpen).toBe(true);
    expect(client.circuitState).toBe('circuit_open');
    expect(client.consecutiveCrashes).toBe(3);
    expect(spawnInvocations).toBe(3);
    expect(client.getState().circuit).toBe('circuit_open');

    // Subsequent calls delegate to fallback without spawning any new process.
    const r1 = await client.call<{ fellBack: boolean; reason?: string }>('crash_test', {});
    expect(r1).toMatchObject({ fellBack: true, reason: 'circuit_open' });
    const r2 = await client.call('ping', {}, { fallback: () => ({ pong: true, from: 'fallback' }) });
    expect(r2).toEqual({ pong: true, from: 'fallback' });
    expect(spawnInvocations).toBe(3);
    expect(client.spawnCount).toBe(3);

    await expect(client.request('ping')).rejects.toBeInstanceOf(SidecarCircuitOpenError);
    await expect(client.request('ping')).rejects.toMatchObject({ code: 'circuit_open' });
    expect(spawnInvocations).toBe(3);
  }, 20_000);

  it('kills sidecar immediately on oversized (>16MiB) incoming frame header from peer and routes fallback', async () => {
    const dir = makeTmpDir();
    const script = path.join(dir, 'bad-sidecar.mjs');
    fs.writeFileSync(script, `
process.stdin.on('data', () => {
  const h = Buffer.alloc(4);
  h.writeUInt32LE(0xffffffff, 0);
  process.stdout.write(h);
});
process.stdin.resume();
`, 'utf8');

    const client = track(new SidecarClient({ binaryPath: process.execPath, args: [script], requestTimeoutMs: 3_000 }));
    const out = await client.call('ping', {}, {
      timeoutMs: 2_000,
      maxTimeoutRestartsPerCall: 0,
      fallback: () => 'fallback-on-protocol-error',
    });
    expect(out).toBe('fallback-on-protocol-error');
    expect(client.consecutiveCrashes).toBe(1);
  }, 15_000);
});
