import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';
import { spawn } from 'node:child_process';
import { PassThrough } from 'node:stream';
import { Readable, Writable } from 'node:stream';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { client, ndJsonStream } from '@agentclientprotocol/sdk';
import { buildInitializeResult, isFacadeForkEnabled } from '../src/caps.js';
import { AcpFacadeServer } from '../src/server.js';
import type { FacadeBackendPort } from '../src/server.js';
import { AcpFacadeStdioServer } from '../src/stdio-server.js';

const require = createRequire(import.meta.url);
const acpSchema = require('@agentclientprotocol/sdk/schema/v1/schema.json') as {
  $defs: Record<string, unknown>;
};

const here = path.dirname(fileURLToPath(import.meta.url));
const tsxBin = path.resolve(here, '../../../node_modules/.bin/tsx');
const serverEntry = path.resolve(here, '../src/stdio-server.ts');

function validateJsonSchema(node: unknown, schema: unknown): string[] {
  if (!schema || typeof schema !== 'object') return [];
  const s = schema as Record<string, unknown>;
  if (typeof s.$ref === 'string' && s.$ref.startsWith('#/$defs/')) {
    const def = acpSchema.$defs[s.$ref.slice(8)];
    return validateJsonSchema(node, def);
  }
  const errors: string[] = [];
  if (Array.isArray(s.allOf)) {
    for (const sub of s.allOf) errors.push(...validateJsonSchema(node, sub));
  }
  if (Array.isArray(s.anyOf)) {
    const anyOk = s.anyOf.some((sub) => validateJsonSchema(node, sub).length === 0);
    if (!anyOk) errors.push('anyOf failed');
  }
  if (s.const !== undefined && JSON.stringify(node) !== JSON.stringify(s.const)) {
    errors.push(`const mismatch expected ${JSON.stringify(s.const)}`);
  }
  if (s.type !== undefined) {
    const types = (Array.isArray(s.type) ? s.type : [s.type]) as string[];
    const okType = types.some((t) => {
      switch (t) {
        case 'object': return node !== null && typeof node === 'object' && !Array.isArray(node);
        case 'array': return Array.isArray(node);
        case 'string': return typeof node === 'string';
        case 'boolean': return typeof node === 'boolean';
        case 'integer': return typeof node === 'number' && Number.isInteger(node);
        case 'number': return typeof node === 'number';
        case 'null': return node === null;
        default: return false;
      }
    });
    if (!okType) {
      errors.push(`type mismatch: expected ${types.join('|')}, got ${node === null ? 'null' : typeof node}`);
      return errors;
    }
  }
  if (typeof node === 'number') {
    if (typeof s.minimum === 'number' && node < s.minimum) errors.push(`minimum ${s.minimum} violated`);
    if (typeof s.maximum === 'number' && node > s.maximum) errors.push(`maximum ${s.maximum} violated`);
  }
  if (node !== null && typeof node === 'object' && !Array.isArray(node)) {
    const obj = node as Record<string, unknown>;
    for (const r of (s.required as string[] | undefined) ?? []) {
      if (!(r in obj)) errors.push(`missing required '${r}'`);
    }
    if (s.properties && typeof s.properties === 'object') {
      for (const [k, sub] of Object.entries(s.properties as Record<string, unknown>)) {
        if (k in obj) errors.push(...validateJsonSchema(obj[k], sub).map((e) => `${k}.${e}`));
      }
    }
    if (s.additionalProperties && typeof s.additionalProperties === 'object' && s.properties && typeof s.properties === 'object') {
      for (const k of Object.keys(obj)) {
        if (!(k in (s.properties as Record<string, unknown>))) {
          errors.push(...validateJsonSchema(obj[k], s.additionalProperties).map((e) => `addProps.${k}.${e}`));
        }
      }
    }
  }
  if (Array.isArray(node) && s.items) {
    node.forEach((item, idx) => errors.push(...validateJsonSchema(item, s.items).map((e) => `[${idx}]${e}`)));
  }
  return errors;
}

const cleanups: Array<() => void | Promise<void>> = [];
afterEach(async () => {
  while (cleanups.length) {
    const fn = cleanups.pop()!;
    await fn();
  }
});

describe('M2-FAC-01 ACP stdio facade initialize & protocol discipline', () => {
  it('initialize result passes official ACP v1 schema.json and exposes steering at root _meta only', () => {
    const res = buildInitializeResult();
    const errs = validateJsonSchema(res, acpSchema.$defs.InitializeResponse);
    expect(errs).toEqual([]);
    expect(res.protocolVersion).toBe(1);
    const caps = res.agentCapabilities as Record<string, unknown>;
    expect(caps.loadSession).toBe(true);
    expect(caps.mcpCapabilities).toEqual({ http: true, sse: false });
    expect(caps.sessionCapabilities).toEqual({ list: {}, resume: {}, close: {} });
    expect('additionalDirectories' in (caps.sessionCapabilities as object)).toBe(false);
    expect('fork' in (caps.sessionCapabilities as object)).toBe(false);
    expect(res._meta).toEqual({ steering: { supported: true } });
    expect('steering' in res).toBe(false);
    expect('steering' in ((caps._meta as object | undefined) ?? {})).toBe(false);

    expect(isFacadeForkEnabled({ WB_FACADE_FORK: '1' })).toBe(true);
    expect(isFacadeForkEnabled({ WB_FACADE_FORK: '0' })).toBe(false);
    expect(isFacadeForkEnabled({ WB_FACADE_FORK: 'true' })).toBe(false);

    const serverDefault = new AcpFacadeServer({ env: { WB_FACADE_FORK: '0' } });
    return serverDefault.handleRawLine(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: 1 } })).then(async (line) => {
      const parsed = JSON.parse(line!) as { result: { agentCapabilities: { sessionCapabilities: Record<string, unknown> } } };
      expect('fork' in parsed.result.agentCapabilities.sessionCapabilities).toBe(false);

      const serverFork = new AcpFacadeServer({ env: { WB_FACADE_FORK: '1' } });
      const forkLine = await serverFork.handleRawLine(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: 1 } }));
      const forkParsed = JSON.parse(forkLine!) as { result: { agentCapabilities: { sessionCapabilities: Record<string, unknown> } } };
      expect('fork' in forkParsed.result.agentCapabilities.sessionCapabilities).toBe(true);
    });
  });

  it('official ACP client (ClientApp / ClientConnection in SDK 2.16.1) completes initialize over NDJSON streams and gets schema-validated result', async () => {
    const c2s = new PassThrough();
    const s2c = new PassThrough();
    cleanups.push(() => { c2s.destroy(); s2c.destroy(); });

    const stdio = new AcpFacadeStdioServer({ input: c2s, output: s2c });
    stdio.start();
    cleanups.push(() => stdio.close());

    const app = client();
    const stream = ndJsonStream(
      Writable.toWeb(c2s) as unknown as import('node:stream/web').WritableStream<Uint8Array>,
      Readable.toWeb(s2c) as unknown as import('node:stream/web').ReadableStream<Uint8Array>
    );
    const conn = app.connect(stream);
    cleanups.push(() => conn.close());

    const init = await conn.agent.request('initialize', {
      protocolVersion: 1,
      clientCapabilities: { fs: { readTextFile: true, writeTextFile: false }, terminal: false },
    });
    expect(init.protocolVersion).toBe(1);
    expect(init.agentCapabilities?.loadSession).toBe(true);
    expect(init.agentCapabilities?.sessionCapabilities?.list).toEqual({});
    expect(init.agentCapabilities?.sessionCapabilities?.resume).toEqual({});
    expect(init.agentCapabilities?.sessionCapabilities?.close).toEqual({});
    expect((init as unknown as Record<string, unknown>)._meta).toEqual({ steering: { supported: true } });

    await expect(conn.agent.request('totally/unknownMethod', {})).rejects.toMatchObject({ code: -32601 });
    conn.close();
    await stdio.close();
  });

  it('enforces -32601 unknown method, -32600 pre-initialize session method, -32600 duplicate initialize, and -32700 parse error', async () => {
    const srv = new AcpFacadeServer({ env: {} });
    const before = JSON.parse((await srv.handleRawLine(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'session/new', params: { cwd: '/tmp', mcpServers: [] } })))!) as { id: number; error: { code: number } };
    expect(before.id).toBe(1);
    expect(before.error.code).toBe(-32600);
    expect(srv.connection.state).toBe('new');

    const init1 = JSON.parse((await srv.handleRawLine(JSON.stringify({ jsonrpc: '2.0', id: 'i-1', method: 'initialize', params: { protocolVersion: 1 } })))!) as { id: string; result: { protocolVersion: number; _meta: { steering: { supported: boolean } } } };
    expect(init1.id).toBe('i-1');
    expect(init1.result.protocolVersion).toBe(1);
    expect(init1.result._meta.steering.supported).toBe(true);

    const dup = JSON.parse((await srv.handleRawLine(JSON.stringify({ jsonrpc: '2.0', id: 3, method: 'initialize', params: { protocolVersion: 1 } })))!) as { error: { code: number } };
    expect(dup.error.code).toBe(-32600);

    const unknown = JSON.parse((await srv.handleRawLine(JSON.stringify({ jsonrpc: '2.0', id: 4, method: 'no/suchMethod', params: {} })))!) as { error: { code: number } };
    expect(unknown.error.code).toBe(-32601);

    expect(await srv.handleRawLine(JSON.stringify({ jsonrpc: '2.0', method: 'session/cancel', params: { sessionId: 's' } }))).toBeNull();
    expect(await srv.handleRawLine('   ')).toBeNull();

    const parseErr = JSON.parse((await srv.handleRawLine('{not json'))!) as { id: null; error: { code: number } };
    expect(parseErr.id).toBeNull();
    expect(parseErr.error.code).toBe(-32700);

    const batchErr = JSON.parse((await srv.handleRawLine(JSON.stringify([{ jsonrpc: '2.0', id: 9, method: 'initialize', params: { protocolVersion: 1 } }])))!) as { id: null; error: { code: number } };
    expect(batchErr.error.code).toBe(-32600);
    expect(batchErr.id).toBeNull();

    const otherConn = new AcpFacadeServer({ env: {} });
    expect(otherConn.connection.state).toBe('new');
    const otherBefore = JSON.parse((await otherConn.handleRawLine(JSON.stringify({ jsonrpc: '2.0', id: 8, method: 'session/list', params: {} })))!) as { error: { code: number } };
    expect(otherBefore.error.code).toBe(-32600);
  });

  it('emits 100 consecutive pure JSON-RPC lines on stdout with zero non-protocol logs and zero console.log calls', async () => {
    const consoleSpy = vi.spyOn(console, 'log');
    const c2s = new PassThrough();
    const s2c = new PassThrough();
    const received: string[] = [];
    s2c.on('data', (chunk: Buffer) => received.push(chunk.toString('utf8')));
    cleanups.push(() => { c2s.destroy(); s2c.destroy(); });
    cleanups.push(() => consoleSpy.mockRestore());

    const stdio = new AcpFacadeStdioServer({ input: c2s, output: s2c });
    stdio.start();

    const payload = [
      JSON.stringify({ jsonrpc: '2.0', id: 0, method: 'initialize', params: { protocolVersion: 1 } }),
      ...Array.from({ length: 100 }, (_, i) => JSON.stringify({ jsonrpc: '2.0', id: i + 1, method: 'test/pingUnknown', params: { seq: i } })),
    ].join('\n') + '\n';
    c2s.write(payload);

    const deadline = Date.now() + 3000;
    while (received.join('').trim().split('\n').filter(Boolean).length < 101 && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 10));
    }

    const lines = received.join('').split('\n').filter((l) => l.length > 0);
    expect(lines).toHaveLength(101);
    const ids = new Set<number>();
    for (const line of lines) {
      expect(line.startsWith('{"jsonrpc":"2.0"')).toBe(true);
      const parsed = JSON.parse(line) as Record<string, unknown>;
      expect(parsed.jsonrpc).toBe('2.0');
      expect(typeof parsed.id).toBe('number');
      expect('result' in parsed || 'error' in parsed).toBe(true);
      ids.add(parsed.id as number);
    }
    expect(ids.size).toBe(101);
    expect(consoleSpy).not.toHaveBeenCalled();
    await stdio.close();
  });

  it('stdin EOF triggers detach/close hooks once without killing backend sessions', async () => {
    const calls: string[] = [];
    const backend: FacadeBackendPort = {
      onDetach(ctx) {
        calls.push(`detach:${ctx.state}:${ctx.connectionId}`);
      },
      onClose(ctx) {
        calls.push(`close:${ctx.state}`);
      },
    };
    const c2s = new PassThrough();
    const s2c = new PassThrough();
    cleanups.push(() => { c2s.destroy(); s2c.destroy(); });

    const stdio = new AcpFacadeStdioServer({ input: c2s, output: s2c, connectionId: 'conn-eof-1', backend });
    stdio.start();
    c2s.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: 1 } }) + '\n');
    c2s.end();
    await stdio.closed;
    await stdio.close('again');

    expect(calls).toHaveLength(2);
    expect(calls[0]).toMatch(/^detach:closed:conn-eof-1$/);
    expect(calls[1]).toBe('close:closed');
    expect(stdio.connection.subscriptions.size).toBe(0);
  });

  it('spawned stdio-server child process prints zero banner bytes, speaks valid ACP and exits cleanly on stdin EOF', async () => {
    const child = spawn(tsxBin, [serverEntry], {
      stdio: ['pipe', 'pipe', 'pipe'],
      env: { ...process.env, WB_FACADE_DEBUG: '1', WB_FACADE_FORK: '1' },
    });
    cleanups.push(async () => {
      if (child.exitCode === null && !child.killed) {
        child.kill('SIGKILL');
      }
    });

    let stdoutBuf = '';
    let stderrBuf = '';
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (d: string) => { stdoutBuf += d; });
    child.stderr.on('data', (d: string) => { stderrBuf += d; });

    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: 1 } }) + '\n');
    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'unknown/ext' }) + '\n');
    child.stdin.end();

    const exitCode: number = await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`child timeout; stderr=${stderrBuf}`)), 8000);
      child.once('exit', (code) => {
        clearTimeout(timer);
        resolve(code ?? -1);
      });
    });

    expect(exitCode).toBe(0);
    const lines = stdoutBuf.trim().split('\n').filter(Boolean);
    expect(lines).toHaveLength(2);
    const r1 = JSON.parse(lines[0]!) as { id: number; result: { protocolVersion: number } };
    const r2 = JSON.parse(lines[1]!) as { id: number; error: { code: number } };
    expect(r1.id).toBe(1);
    expect(r1.result.protocolVersion).toBe(1);
    expect(r2.id).toBe(2);
    expect(r2.error.code).toBe(-32601);
  });
});
