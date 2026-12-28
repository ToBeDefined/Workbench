import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { createRequire } from 'node:module';
import { afterEach, describe, expect, it } from 'vitest';
import { UdsServer } from '@wb/protocol/uds-server';
import type { RpcRouter } from '@wb/protocol/router';
import {
  buildWrapperScript,
  escapeShellSingleQuote,
  writeWrapperScript,
} from '../src/wrapper.js';
import {
  CoreUdsClient,
  CoreReconnectError,
  computeReconnectDelays,
} from '../src/core-client.js';
import type { DomainEventLike } from '../src/session-map.js';

const require = createRequire(import.meta.url);
const tsxApiUrl = pathToFileURL(require.resolve('tsx/esm/api')).href;

const tempDirs: string[] = [];
const cleanups: Array<() => void | Promise<void>> = [];

afterEach(async () => {
  while (cleanups.length) await cleanups.pop()!();
  while (tempDirs.length) {
    const d = tempDirs.pop()!;
    if (d.startsWith(os.tmpdir()) && path.basename(d).startsWith('wb-wrap-')) {
      fs.rmSync(d, { recursive: true, force: true });
    }
  }
});

function makeTemp(prefix = 'wb-wrap-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tempDirs.push(d);
  return d;
}

interface LedgerCore {
  events: DomainEventLike[];
  listeners: Set<(ev: DomainEventLike) => void>;
  emit(type: string, threadId: string, text: string): DomainEventLike;
}

function makeLedgerCore(): LedgerCore {
  const events: DomainEventLike[] = [];
  const listeners = new Set<(ev: DomainEventLike) => void>();
  return {
    events,
    listeners,
    emit(type, threadId, text) {
      const ev: DomainEventLike = {
        eventId: `uds-ev-${events.length + 1}`,
        seq: events.length + 1,
        threadId,
        type,
        payload: { text },
        occurredAt: Date.now(),
      };
      events.push(ev);
      for (const fn of listeners) fn(ev);
      return ev;
    },
  };
}

function makeCoreRouter(ledger: LedgerCore): RpcRouter {
  return {
    async handleRequest(_id, method, params): Promise<unknown> {
      if (method === 'system.health' || method === 'ping') return { result: { ok: true } };
      if (method === 'thread.events') {
        const p = (params ?? {}) as { threadId: string; afterSeq?: number };
        const afterSeq = p.afterSeq ?? 0;
        return (async function* () {
          const queue: DomainEventLike[] = [];
          let wake: (() => void) | null = null;
          const listener = (ev: DomainEventLike) => {
            if (ev.threadId === p.threadId) {
              queue.push(ev);
              if (wake) { const w = wake; wake = null; w(); }
            }
          };
          ledger.listeners.add(listener);
          const initial = ledger.events.filter((e) => e.threadId === p.threadId && (e.seq ?? 0) > afterSeq);
          for (const ev of initial) queue.push(ev);
          try {
            while (true) {
              while (queue.length === 0) {
                await new Promise<void>((r) => { wake = r; });
              }
              yield queue.shift()!;
            }
          } finally {
            ledger.listeners.delete(listener);
          }
        })();
      }
      return { result: { ok: true } };
    },
  } as unknown as RpcRouter;
}

describe('M2-FAC-05 wrapper script, Core UDS reconnect and wb acp-facade stdio purity', () => {
  it('escapes single quotes and builds exact exec template', () => {
    expect(escapeShellSingleQuote("a'b")).toBe(`'a'\\''b'`);
    const s = buildWrapperScript({ nodePath: '/usr/local/bin/node', entryPath: "/opt/wb cli's/dist/cli.js" });
    expect(s).toBe(`#!/bin/sh\nexec '/usr/local/bin/node' '/opt/wb cli'\\''s/dist/cli.js' acp-facade "$@"\n`);
    expect(() => buildWrapperScript({ nodePath: 'node', entryPath: '/abs/x.js' })).toThrow(/absolute/);
  });

  it('generates 0700 wrapper in path containing spaces and single quotes and executes via absolute node with exact argv passthrough', () => {
    const base = makeTemp("wb-wrap-dir'with space-");
    const scriptDir = path.join(base, "entry dir's");
    fs.mkdirSync(scriptDir, { recursive: true });
    const entryPath = path.join(scriptDir, 'cli entry.mjs');
    fs.writeFileSync(entryPath, 'process.stdout.write(JSON.stringify(process.argv.slice(2)) + "\\n");\n', { mode: 0o600 });

    const wrapDir = path.join(base, "wrapper bin's dir");
    const w = writeWrapperScript({
      dir: wrapDir,
      fileName: "wb-acp-omp'profile",
      nodePath: process.execPath,
      entryPath,
    });
    expect(w.mode).toBe(0o700);
    expect(fs.statSync(w.wrapperPath).mode & 0o777).toBe(0o700);
    expect(w.content.startsWith('#!/bin/sh\nexec ')).toBe(true);
    expect(w.content).toContain(' acp-facade "$@"');

    const out = execFileSync(w.wrapperPath, ['arg one', "quote'arg", '$HOME literal'], {
      encoding: 'utf8',
      env: { PATH: '/nonexistent-path-for-test', ONLY: '1' },
    });
    const parsed = JSON.parse(out.trim()) as string[];
    expect(parsed).toEqual(['acp-facade', 'arg one', "quote'arg", '$HOME literal']);
  });

  it('computeReconnectDelays produces 5 exponential delays summing to 15s budget', () => {
    const d = computeReconnectDelays(5, 15_000);
    expect(d).toHaveLength(5);
    expect(d.reduce((a, b) => a + b, 0)).toBe(15_000);
    for (let i = 1; i < d.length; i++) {
      expect(d[i]!).toBeGreaterThanOrEqual(d[i - 1]!);
      expect(d[i]!).toBeLessThanOrEqual(d[i - 1]! * 3);
    }
  });

  it('real UdsServer restart after 3s: Facade CoreUdsClient auto-reconnects within 15s budget and catch-up resyncs cursor events without duplicates', async () => {
    const dir = makeTemp();
    const socketPath = path.join(dir, 'core.sock');
    const ledger = makeLedgerCore();

    let server: UdsServer | null = new UdsServer({ socketPath, router: makeCoreRouter(ledger), epoch: 'ep-1' });
    await server.start();
    cleanups.push(async () => {
      if (server) await server.close().catch(() => undefined);
    });

    let reconnectedCount = 0;
    const resyncInfos: Array<{ threadId: string; fromSeq: number }> = [];
    const coreClient = new CoreUdsClient({
      socketPath,
      autoReconnect: true,
      onReconnect: () => { reconnectedCount += 1; },
      onResyncEvents: (i) => resyncInfos.push(i),
    });
    cleanups.push(() => coreClient.close());
    await coreClient.connect();

    const receivedSeqs: number[] = [];
    const sub = await coreClient.subscribeEvents('t-uds', (ev) => {
      if (typeof ev.seq === 'number') receivedSeqs.push(ev.seq);
    }, { afterSeq: 0 });

    ledger.emit('message_completed', 't-uds', 'one');
    ledger.emit('message_completed', 't-uds', 'two');

    const waitUntil = async (cond: () => boolean, ms: number) => {
      const deadline = Date.now() + ms;
      while (!cond() && Date.now() < deadline) await new Promise((r) => setTimeout(r, 20));
    };
    await waitUntil(() => receivedSeqs.length >= 2, 3000);
    expect(receivedSeqs).toEqual([1, 2]);
    expect(sub.lastSeq).toBe(2);

    // Stop Core UDS server and restart on same socket after 3s; emit events 3 and 4 into shared ledger while down/restarting
    const oldServer = server;
    server = null;
    await oldServer.close();

    const emitAndRestartTimer = setTimeout(() => {
      ledger.emit('message_completed', 't-uds', 'three during restart');
      ledger.emit('message_completed', 't-uds', 'four during restart');
    }, 1500);
    cleanups.push(() => clearTimeout(emitAndRestartTimer));

    const restartServerTimer = setTimeout(async () => {
      server = new UdsServer({ socketPath, router: makeCoreRouter(ledger), epoch: 'ep-2' });
      await server.start();
    }, 3000);
    cleanups.push(() => clearTimeout(restartServerTimer));

    await waitUntil(() => reconnectedCount >= 1 && receivedSeqs.length >= 4, 12_000);
    expect(reconnectedCount).toBeGreaterThanOrEqual(1);
    expect(coreClient.isConnected).toBe(true);
    expect(sub.lastSeq).toBe(4);
    expect(receivedSeqs).toEqual([1, 2, 3, 4]);

    const health = await coreClient.request<{ ok: boolean }>('system.health');
    expect(health.ok).toBe(true);
    await sub.unsubscribe();
  }, 25_000);

  it('exhausted reconnect fails with structured CoreReconnectError', async () => {
    const dir = makeTemp();
    const socketPath = path.join(dir, 'never.sock');
    const client = new CoreUdsClient({
      socketPath,
      autoReconnect: false,
      reconnect: { maxAttempts: 3, totalBudgetMs: 300 },
    });
    cleanups.push(() => client.close());
    await expect(client.reconnect()).rejects.toMatchObject({
      code: 'INFRA_ERROR',
      reasonCode: 'core_reconnect_exhausted',
    });
    try {
      await client.reconnect();
    } catch (e) {
      expect(e).toBeInstanceOf(CoreReconnectError);
      const json = (e as CoreReconnectError).toJSON();
      expect(json.reasonCode).toBe('core_reconnect_exhausted');
    }
  });

  it('wb acp-facade command via generated wrapper child process: stdout lines all JSON-RPC, stray console.log redirected to stderr, clean exit on EOF', async () => {
    const tmp = makeTemp();
    const sockPath = path.join(tmp, 'dummy.sock');
    const here = path.dirname(new URL(import.meta.url).pathname);
    const stdioEntry = path.resolve(here, '../src/stdio-server.ts');
    const cmdPath = path.resolve(here, '../../../apps/wb/src/commands/acp-facade.ts');

    const fixturePath = path.join(tmp, "facade fixture's module.mjs");
    const stdioUrl = pathToFileURL(stdioEntry).href;
    fs.writeFileSync(
      fixturePath,
      [
        `import { AcpFacadeStdioServer } from ${JSON.stringify(stdioUrl)};`,
        'export default {',
        '  async runFacadeOnStdio(opts) {',
        "    console.log('stray banner that must go to stderr');",
        '    const s = new AcpFacadeStdioServer({ input: opts.input, output: opts.output });',
        '    s.start();',
        '    return { done: s.closed, close: () => s.close() };',
        '  },',
        '};',
      ].join('\n'),
      'utf8'
    );

    const runnerPath = path.join(tmp, 'run-wb-acp-facade.mjs');
    const cmdUrl = pathToFileURL(cmdPath).href;
    fs.writeFileSync(
      runnerPath,
      [
        `import { register } from ${JSON.stringify(tsxApiUrl)};`,
        'register();',
        'const dynImport = (u) => import(u);',
        'const mod = await dynImport(' + JSON.stringify(cmdUrl) + ');',
        'const cmd = mod.command;',
        'const runtime = (await dynImport(' + JSON.stringify(pathToFileURL(fixturePath).href) + ')).default;',
        'const code = await cmd.run({ flags: { driver: "omp-rpc" }, positionals: [], raw: [] }, {',
        '  json: false, noSpawn: true, socketPath: ' + JSON.stringify(sockPath) + ', workbenchHome: ' + JSON.stringify(tmp) + ',',
        '  cwd: ' + JSON.stringify(tmp) + ', env: process.env, signal: new AbortController().signal,',
        '  acpFacadeRuntime: runtime,',
        '  writeHuman() { throw new Error("writeHuman must never be called in acp-facade"); },',
        '  writeJson() { throw new Error("writeJson must never be called in acp-facade"); },',
        '  writeLog(s) { process.stderr.write(String(s) + String.fromCharCode(10)); },',
        '});',
        'process.exitCode = code;',
      ].join('\n'),
      'utf8'
    );

    const wrapperDir = path.join(tmp, "bin dir's");
    const w = writeWrapperScript({
      dir: wrapperDir,
      fileName: "wb-acp facade's wrapper",
      nodePath: process.execPath,
      entryPath: runnerPath,
    });

    const child = spawn(w.wrapperPath, ['--extra-arg', 'with space'], {
      stdio: ['pipe', 'pipe', 'pipe'],
      env: { ...process.env, PATH: '/usr/bin:/bin' },
    });
    cleanups.push(() => {
      if (child.exitCode === null && !child.killed) child.kill('SIGKILL');
    });

    let stdoutBuf = '';
    let stderrBuf = '';
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (d: string) => { stdoutBuf += d; });
    child.stderr.on('data', (d: string) => { stderrBuf += d; });

    const exitPromise = new Promise<number>((resolve) => {
      child.once('exit', (code) => resolve(code ?? -1));
    });

    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: 1 } }) + '\n');

    const deadline = Date.now() + 8000;
    while (!stdoutBuf.includes('\n') && child.exitCode === null && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 15));
    }
    child.stdin.end();

    const exitCode = await Promise.race([
      exitPromise,
      new Promise<number>((_, rej) => setTimeout(() => rej(new Error(`child did not exit; stderr=${stderrBuf}`)), 6000)),
    ]);

    expect(exitCode, `stderr=${stderrBuf}`).toBe(0);
    const lines = stdoutBuf.split('\n').map((l) => l.trim()).filter(Boolean);
    expect(lines.length).toBeGreaterThanOrEqual(1);
    for (const l of lines) {
      const p = JSON.parse(l) as Record<string, unknown>;
      expect(p.jsonrpc).toBe('2.0');
    }
    expect(stderrBuf).toContain('stray banner that must go to stderr');
  }, 20_000);
});
