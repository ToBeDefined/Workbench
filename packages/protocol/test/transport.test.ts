import net from 'node:net';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { z } from 'zod';
import type { ControlMethodSpec } from '@wb/contracts/control/core';
import { ERROR_CODES } from '@wb/contracts/errors';
import { createNdjsonLineReader } from '../src/codec.js';
import { RpcRouter } from '../src/router.js';
import { UdsServer } from '../src/uds-server.js';
import { UdsClient, RpcRemoteError } from '../src/uds-client.js';

const tempDirs: string[] = [];
const servers: UdsServer[] = [];
const clients: UdsClient[] = [];
const rawSockets: net.Socket[] = [];

function tempSocketPath(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-uds-test-'));
  tempDirs.push(d);
  return path.join(d, 's.sock');
}

async function startServer(opts?: Partial<ConstructorParameters<typeof UdsServer>[0]>, routerBuilder?: (r: RpcRouter) => void) {
  const socketPath = opts?.socketPath ?? tempSocketPath();
  const router = new RpcRouter();
  routerBuilder?.(router);
  const server = new UdsServer({ router, socketPath, ...opts } as ConstructorParameters<typeof UdsServer>[0]);
  servers.push(server);
  await server.start();
  return { server, router, socketPath };
}

async function connectClient(socketPath: string, opts?: Partial<ConstructorParameters<typeof UdsClient>[0]>) {
  const client = new UdsClient({ socketPath, ...opts } as ConstructorParameters<typeof UdsClient>[0]);
  clients.push(client);
  await client.connect();
  return client;
}

afterEach(async () => {
  while (clients.length) await clients.pop()!.close().catch(() => {});
  for (const s of rawSockets.splice(0)) s.destroy();
  while (servers.length) await servers.pop()!.close().catch(() => {});
  while (tempDirs.length) fs.rmSync(tempDirs.pop()!, { recursive: true, force: true });
});

function methodSpec(name: string, kind: 'query' | 'command' | 'subscription' = 'command'): ControlMethodSpec {
  return {
    name,
    request: z.object({}).passthrough(),
    response: z.object({}).passthrough(),
    requiredScope: 'local:read',
    kind,
  };
}

describe('NDJSON UTF-8 line reader', () => {
  it('handles multi-byte emoji split across every byte boundary and EOF flush tail line', () => {
    const samples = ['你好😀🚀', '😀', 'a🚀b🍀c', '中文测试文本'];
    for (const s of samples) {
      const full = Buffer.from(s + '\n', 'utf8');
      for (let cut = 1; cut < full.length - 1; cut++) {
        const lines: string[] = [];
        const r = createNdjsonLineReader({ maxLineBytes: 1024, onLine: (l) => lines.push(l) });
        r.push(full.subarray(0, cut));
        r.push(full.subarray(cut));
        expect(lines, `cut at ${cut} for ${s}`).toEqual([s]);

        // Also 3-way split at every possible byte triple
        for (let cut2 = cut + 1; cut2 < full.length; cut2++) {
          const l2: string[] = [];
          const r2 = createNdjsonLineReader({ maxLineBytes: 1024, onLine: (l) => l2.push(l) });
          r2.push(full.subarray(0, cut));
          r2.push(full.subarray(cut, cut2));
          r2.push(full.subarray(cut2));
          expect(l2).toEqual([s]);
        }
      }
    }

    const tail: string[] = [];
    const reader = createNdjsonLineReader({ maxLineBytes: 1024, onLine: (l) => tail.push(l) });
    reader.push('{"a":1}\n{"b":2}');
    expect(tail).toEqual(['{"a":1}']);
    reader.flush();
    expect(tail).toEqual(['{"a":1}', '{"b":2}']);
  });

  it('triggers overflow once on line > limit and never OOMs on continued flood', () => {
    let overflowCalls = 0;
    const lines: string[] = [];
    const r = createNdjsonLineReader({ maxLineBytes: 1024, onLine: (l) => lines.push(l), onOverflow: () => overflowCalls++ });
    const flood = 'x'.repeat(64 * 1024);
    for (let i = 0; i < 100; i++) r.push(flood);
    expect(overflowCalls).toBe(1);
    expect(r.overflowed).toBe(true);
    expect(r.pendingBytes).toBe(0);
    r.flush();
    expect(lines).toHaveLength(0);
    r.reset();
    expect(r.overflowed).toBe(false);
    r.push('ok\n');
    expect(lines).toEqual(['ok']);
  });
});

describe('UdsServer / UdsClient transport behavior', () => {
  it('creates 0600 socket in 0700 dir, refuses to unlink a live socket, unlinks stale socket', async () => {
    const socketPath = tempSocketPath();
    const { server, router } = await startServer({ socketPath }, (r) => {
      r.register(methodSpec('echo'), (req: Record<string, unknown>) => req);
    });
    expect(fs.statSync(socketPath).mode & 0o777).toBe(0o600);
    expect(fs.statSync(path.dirname(socketPath)).mode & 0o777).toBe(0o700);

    // Second server on live socket must refuse (cannot steal/unlink active socket)
    const rival = new UdsServer({ socketPath, router });
    await expect(rival.start()).rejects.toThrow(/live listener/);
    expect(fs.existsSync(socketPath)).toBe(true);

    const c = await connectClient(socketPath);
    expect(await c.request('echo', { hi: 'there' })).toEqual({ hi: 'there' });

    // Stale non-socket leftover file is cleaned on start once server stopped
    await server.close();
    servers.splice(servers.indexOf(server), 1);
    expect(fs.existsSync(socketPath)).toBe(false);
    fs.writeFileSync(socketPath, 'stale leftover');
    const again = await startServer({ socketPath }, (r) => r.register(methodSpec('ping2'), () => ({ ok: 1 })));
    expect(fs.existsSync(socketPath)).toBe(true);
    expect(fs.statSync(socketPath).isSocket()).toBe(true);
    const c2 = await connectClient(socketPath);
    expect(await c2.request('ping2', {})).toEqual({ ok: 1 });
    await again.server.close();
  });

  it('closes overflowing (>8MB line) connection without OOM and keeps serving new clients', async () => {
    const maxLine = 8 * 1024 * 1024;
    const { server } = await startServer({ maxLine }, (r) => {
      r.register(methodSpec('ok.echo'), (req: Record<string, unknown>) => req);
    });

    // Raw socket sending >8MB single line without newline
    await new Promise<void>((resolve, reject) => {
      const raw = net.createConnection({ path: server.socketPath });
      rawSockets.push(raw);
      const timer = setTimeout(() => reject(new Error('server did not close oversized connection')), 8000);
      timer.unref?.();
      raw.once('connect', () => {
        const chunk = Buffer.from('x'.repeat(256 * 1024));
        let sent = 0;
        const total = maxLine + 512 * 1024;
        const writeMore = () => {
          while (sent < total) {
            const okW = raw.write(chunk);
            sent += chunk.length;
            if (!okW) {
              raw.once('drain', writeMore);
              return;
            }
          }
        };
        writeMore();
      });
      raw.once('close', () => {
        clearTimeout(timer);
        resolve();
      });
      raw.once('error', () => {
        // RST close is expected when server destroys socket with unread inbound bytes
      });
    });

    // Server still healthy for fresh client
    const c = await connectClient(server.socketPath);
    expect(await c.request('ok.echo', { fine: true })).toEqual({ fine: true });
  });

  it('slow consumer exceeding outbound high-water disconnects only that connection', async () => {
    const { server } = await startServer({ outboundHighWaterBytes: 32 * 1024 }, (r) => {
      r.register(methodSpec('tiny.echo'), (req: Record<string, unknown>) => ({ echoed: req }));
    });

    // Slow raw client that never reads from socket
    const slowSock = net.createConnection({ path: server.socketPath });
    rawSockets.push(slowSock);
    slowSock.pause();
    await new Promise<void>((r) => slowSock.once('connect', () => r()));

    // Healthy client connects & works
    const healthy = await connectClient(server.socketPath);

    // Pump big payloads from server to slow socket until high-water triggers
    const bigPayload = { blob: 'x'.repeat(128 * 1024) };
    for (let i = 0; i < 40 && server.clientCount === 2; i++) {
      server.broadcast({ type: 'push', data: bigPayload });
      await new Promise((r) => setTimeout(r, 5));
    }

    const deadline = Date.now() + 3000;
    while (server.clientCount > 1 && Date.now() < deadline) {
      server.broadcast({ type: 'push', data: bigPayload });
      await new Promise((r) => setTimeout(r, 20));
    }

    expect(server.clientCount).toBe(1);
    expect(await healthy.request('tiny.echo', { still: 'alive' })).toEqual({ echoed: { still: 'alive' } });
  });

  it('supports subscriptions with auto-dispose on abrupt close, reverse requests and ping/pong', async () => {
    let disposed = false;
    const { server } = await startServer({}, (r) => {
      r.register(methodSpec('sub.numbers', 'subscription'), async function* () {
        try {
          let n = 0;
          while (true) {
            yield { n: n++ };
            await new Promise((res) => setTimeout(res, 10));
          }
        } finally {
          disposed = true;
        }
      });
    });

    const events: Array<{ n: number }> = [];
    const client = await connectClient(server.socketPath, {
      onServerRequest: (method, params) => {
        if (method === 'client.reverse') return { doubled: (params as { value: number }).value * 2 };
        return null;
      },
    });
    expect(await client.ping()).toBe(true);

    const sub = await client.subscribe<{ n: number }>('sub.numbers', {}, (ev) => events.push(ev));
    const deadline = Date.now() + 2000;
    while (events.length < 3 && Date.now() < deadline) await new Promise((r) => setTimeout(r, 10));
    expect(events.length).toBeGreaterThanOrEqual(3);

    // Reverse request server -> client
    const connId = server.getConnections()[0].id;
    const rev = await server.sendRequestToConnection<{ doubled: number }>(connId, 'client.reverse', { value: 21 });
    expect(rev.doubled).toBe(42);

    // Force server to send unanswerable request on real conn (client has no handler for client.never_answer), then kill client transport
    const dangling = server.sendRequestToConnection(connId, 'client.never_answer', {}, 5000).catch((e: Error) => e.message);
    expect(server.pendingRequestCount).toBe(1);

    // Client socket hard destroy (simulate crash)
    (client as unknown as { socket: net.Socket }).socket.destroy();
    expect(await dangling).toMatch(/closed|connection/i);
    expect(server.pendingRequestCount).toBe(0);

    const deadline2 = Date.now() + 2000;
    while (!disposed && Date.now() < deadline2) await new Promise((r) => setTimeout(r, 20));
    expect(disposed).toBe(true);
    expect(sub.subscriptionId).toBeTruthy();
  });

  it('propagates structured DomainError codes to client and cleans pending on timeout', async () => {
    await startServer({}, (r) => {
      r.register(methodSpec('fail.domain'), () => {
        const err = Object.assign(new Error('lease held by another task'), { code: ERROR_CODES.WORKTREE_BUSY, reasonCode: 'lease_busy', retryable: true });
        throw err;
      });
    });
    const socketPath = servers[servers.length - 1].socketPath;
    const c = await connectClient(socketPath);

    let err: unknown;
    try {
      await c.request('fail.domain', {});
    } catch (e) {
      err = e;
    }
    expect(err).toBeInstanceOf(RpcRemoteError);
    expect((err as RpcRemoteError).domainCode).toBe(ERROR_CODES.WORKTREE_BUSY);
    expect((err as RpcRemoteError).retryable).toBe(true);
    expect(c.pendingCount).toBe(0);

    // Timeout test
    await expect(c.request('nonexistent.never', {}, { timeoutMs: 60 })).rejects.toBeDefined();
    expect(c.pendingCount).toBe(0);
  });

  it('handles 10,000 small UDS frames with zero loss or mismatched correlation', async () => {
    await startServer({}, (r) => {
      r.register(methodSpec('bench.echo'), (req: Record<string, unknown>) => ({ i: req.i, tag: 'ok' }));
    });
    const socketPath = servers[servers.length - 1].socketPath;
    const c = await connectClient(socketPath);

    const N = 10_000;
    let received = 0;
    const concurrency = 100;
    let nextIdx = 0;

    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`10k benchmark timed out at received=${received}`)), 45_000);
      const launchNext = () => {
        while (nextIdx < N) {
          const i = nextIdx++;
          c.request<{ i: number; tag: string }>('bench.echo', { i }, { timeoutMs: 30_000 })
            .then((res) => {
              expect(res.i).toBe(i);
              expect(res.tag).toBe('ok');
              received++;
              if (received === N) {
                clearTimeout(timer);
                resolve();
              } else {
                launchNext();
              }
            })
            .catch((e) => {
              clearTimeout(timer);
              reject(e);
            });
        }
      };
      launchNext();
    });

    expect(received).toBe(N);
    expect(c.pendingCount).toBe(0);
    expect(await c.ping()).toBe(true);
  }, 60_000);
});

describe('UdsClient early subscription delivery race', () => {
  for (const protocol of ['wire', 'jsonrpc'] as const) {
    it(`delivers replay events arriving in same burst as subscribe ack (${protocol})`, async () => {
      const TOTAL = 40;
      const { server } = await startServer({}, (r) => {
        r.register(methodSpec('sub.burst', 'subscription'), async function* () {
          for (let i = 0; i < TOTAL; i++) yield { n: i };
        });
      });

      const c = await connectClient(server.socketPath, { protocol });
      const received: number[] = [];
      const sub = await c.subscribe<{ n: number }>('sub.burst', {}, (ev) => { received.push(ev.n); });
      const deadline = Date.now() + 2000;
      while (received.length < TOTAL && Date.now() < deadline) {
        await new Promise((r) => setTimeout(r, 5));
      }

      expect(received).toEqual(Array.from({ length: TOTAL }, (_, i) => i));
      await sub.unsubscribe();
      expect(c.subscriptionCount).toBe(0);
    });
  }
});
