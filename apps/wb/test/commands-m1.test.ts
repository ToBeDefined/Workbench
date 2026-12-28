import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { discoverCommands, runCli } from '../src/bin.js';
import { parseFlags, type CommandRunContext } from '../src/cli-kit.js';
import { command as threadCommand } from '../src/commands/thread.js';
import { command as contextCommand } from '../src/commands/context.js';

const dirs: string[] = [];

afterEach(() => {
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

function tmpHome(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-cli-m1-'));
  dirs.push(d);
  return d;
}

function makeMockCtx(opts: {
  json?: boolean;
  responder?: (method: string, params: Record<string, unknown>) => unknown;
} = {}) {
  const jsonOut: unknown[] = [];
  const humanOut: string[] = [];
  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const ctx: CommandRunContext = {
    json: opts.json ?? false,
    noSpawn: true,
    socketPath: path.join(tmpHome(), 'wb.sock'),
    workbenchHome: tmpHome(),
    env: process.env,
    cwd: '/tmp/mock-cwd',
    signal: new AbortController().signal,
    client: {
      async request<T = unknown>(method: string, params?: unknown): Promise<T> {
        const p = (params ?? {}) as Record<string, unknown>;
        calls.push({ method, params: p });
        if (opts.responder) return opts.responder(method, p) as T;
        if (method === 'context.preview') {
          return {
            threadId: p.threadId,
            targetDriverKind: p.targetDriverKind,
            strategy: 'structured_capsule_delta',
            estimatedTokens: 842,
            tokenBudget: 16_000,
            omittedCount: 3,
            capsuleHash: 'abc123hash',
            renderedMarkdown: '# Capsule preview body',
          } as T;
        }
        if (method === 'context.events') {
          return { events: [{ seq: 1, type: 'prompt_sent', payload: { text: 'hi' } }], nextAfterSeq: 1, hasMore: false } as T;
        }
        if (method === 'thread.switchDriver') {
          return {
            threadId: p.threadId,
            oldBindingId: 'bind_old',
            newBindingId: 'bind_new',
            strategy: p.strategy,
            capsuleHash: 'cap_sha',
            estimatedTokens: 1200,
          } as T;
        }
        if (method === 'thread.open') {
          return { threadId: 'th_new', bindingId: 'bind_1', driverKind: p.driverKind, mode: p.mode, status: 'active' } as T;
        }
        if (method === 'thread.prompt') {
          return { status: 'sent', bindingId: 'bind_1', deliveryId: 'dlv_1', localPromptId: 'dlv_1' } as T;
        }
        if (method === 'thread.fork') {
          return { threadId: 'th_child', parentThreadId: p.threadId, bindingId: 'bind_child', strategy: 'fresh_from_capsule' } as T;
        }
        if (method === 'context.get') {
          return { threadId: p.threadId, blocks: [{ kind: 'goal', version: 1 }], adrs: [], hypotheses: [] } as T;
        }
        return {} as T;
      },
      async subscribe() {
        return { subscriptionId: 's1', async unsubscribe() {} };
      },
    },
    async ensureDaemon() { return { ok: true }; },
    async closeClients() {},
    writeJson(value: unknown) { jsonOut.push(value); },
    writeHuman(text: string) { humanOut.push(text); },
    writeLog() {},
  };
  return { ctx, jsonOut, humanOut, calls };
}

describe('M1 CLI commands auto-discovery and usage guards', () => {
  it('auto-discovers thread and context without modifying bin.ts', async () => {
    const cmds = await discoverCommands();
    expect(cmds.get('thread')).toBe(threadCommand);
    expect(cmds.get('context')).toBe(contextCommand);

    const binSrc = fs.readFileSync(path.resolve(import.meta.dirname, '../src/bin.ts'), 'utf8');
    expect(binSrc).not.toContain('commands/thread');
    expect(binSrc).not.toContain('commands/context');
  });

  it('missing required arguments exit with code 2 and print help via runCli', async () => {
    const home = tmpHome();
    const cases: string[][] = [
      ['thread'],
      ['thread', 'prompt'],
      ['thread', 'prompt', 'th1'],
      ['thread', 'switch-driver'],
      ['thread', 'switch-driver', 'th1'],
      ['thread', 'switch-driver', '--to', 'acp-v1'],
      ['thread', 'switch-driver', 'th1', '--to', 'acp-v1', '--strategy', 'bogus_strategy'],
      ['thread', 'fork'],
      ['thread', 'transcript'],
      ['context'],
      ['context', 'show'],
      ['context', 'capsule-preview'],
      ['context', 'capsule-preview', 'th1'],
      ['context', 'capsule-preview', '--for', 'acp-v1'],
      ['context', 'events'],
    ];
    for (const argv of cases) {
      let out = '';
      let err = '';
      const code = await runCli([...argv, '--no-spawn', '--home', home], {
        env: { ...process.env, WORKBENCH_HOME: home },
        stdout: (c) => { out += c; },
        stderr: (c) => { err += c; },
      });
      expect(code, argv.join(' ')).toBe(2);
      expect(out + err, argv.join(' ')).toContain('Usage: wb');
      expect(out + err, argv.join(' ')).toMatch(/Subcommands:/);
    }
  });
});

describe('M1 thread and context command RPC mapping', () => {
  it('thread open/prompt/switch-driver/fork/transcript map to expected RPC methods and support --json', async () => {
    const openMock = makeMockCtx({ json: true });
    const code1 = await threadCommand.run(parseFlags(['open', '--driver', 'acp-v1', '--cwd', '/work/x', '--task-id', 't1'], threadCommand.flags), openMock.ctx);
    expect(code1).toBe(0);
    expect(openMock.calls[0]).toMatchObject({ method: 'thread.open', params: { driverKind: 'acp-v1', cwd: '/work/x', taskId: 't1', mode: 'managed' } });
    expect(openMock.jsonOut[0]).toMatchObject({ ok: true, threadId: 'th_new', bindingId: 'bind_1' });

    const promptMock = makeMockCtx({ json: true });
    const code2 = await threadCommand.run(parseFlags(['prompt', 'th1', 'fix', 'the', 'test'], threadCommand.flags), promptMock.ctx);
    expect(code2).toBe(0);
    expect(promptMock.calls[0]).toEqual({ method: 'thread.prompt', params: { threadId: 'th1', text: 'fix the test' } });

    const swMock = makeMockCtx({ json: true });
    const code3 = await threadCommand.run(parseFlags(['switch-driver', 'th1', '--to', 'acp-v1', '--strategy', 'portable_capsule'], threadCommand.flags), swMock.ctx);
    expect(code3).toBe(0);
    expect(swMock.calls[0]).toEqual({
      method: 'thread.switchDriver',
      params: { threadId: 'th1', targetDriverKind: 'acp-v1', strategy: 'portable_capsule' },
    });
    const swJson = swMock.jsonOut[0] as { fromBinding: string; toBinding: string; strategy: string; capsuleBudget: { estimatedTokens: number } };
    expect(swJson.fromBinding).toBe('bind_old');
    expect(swJson.toBinding).toBe('bind_new');
    expect(swJson.strategy).toBe('portable_capsule');
    expect(swJson.capsuleBudget.estimatedTokens).toBe(1200);

    const forkMock = makeMockCtx({ json: true });
    expect(await threadCommand.run(parseFlags(['fork', 'th1', '--to', 'acp-v1'], threadCommand.flags), forkMock.ctx)).toBe(0);
    expect(forkMock.calls[0]!.method).toBe('thread.fork');

    const trMock = makeMockCtx({ json: true });
    expect(await threadCommand.run(parseFlags(['transcript', 'th1', '--limit', '10'], threadCommand.flags), trMock.ctx)).toBe(0);
    expect(trMock.calls[0]).toMatchObject({ method: 'context.events', params: { threadId: 'th1', afterSeq: 0, limit: 10 } });
  });

  it('context capsule-preview calls read-only context.preview and never creates bindings or prompt deliveries', async () => {
    // Stateful backend double tracking tables to prove preview does not write them.
    const sessionBindings: unknown[] = [];
    const promptDeliveries: unknown[] = [];
    let promptsSent = 0;

    const backendResponder = (method: string, params: Record<string, unknown>): unknown => {
      if (method === 'thread.open') {
        sessionBindings.push({ id: 'b1' });
        return { bindingId: 'b1' };
      }
      if (method === 'thread.prompt') {
        promptsSent += 1;
        promptDeliveries.push({ text: params.text });
        return { status: 'sent' };
      }
      if (method === 'context.preview') {
        return {
          threadId: params.threadId,
          targetDriverKind: params.targetDriverKind,
          strategy: 'structured_capsule_delta',
          estimatedTokens: 640,
          tokenBudget: 16_000,
          omittedCount: 2,
          capsuleHash: 'deadbeef',
          renderedMarkdown: 'preview only',
        };
      }
      throw new Error(`unexpected RPC in preview test: ${method}`);
    };

    const m = makeMockCtx({ json: true, responder: backendResponder });
    const code = await contextCommand.run(
      parseFlags(['capsule-preview', 'th_123', '--for', 'acp-v1', '--token-budget', '8000'], contextCommand.flags),
      m.ctx,
    );
    expect(code).toBe(0);
    expect(m.calls).toHaveLength(1);
    expect(m.calls[0]).toEqual({
      method: 'context.preview',
      params: { threadId: 'th_123', targetDriverKind: 'acp-v1', strategy: 'auto', tokenBudget: 8000 },
    });
    expect(sessionBindings).toHaveLength(0);
    expect(promptDeliveries).toHaveLength(0);
    expect(promptsSent).toBe(0);

    const out = m.jsonOut[0] as { estimatedTokens: number; omittedCount: number };
    expect(out.estimatedTokens).toBe(640);
    expect(out.omittedCount).toBe(2);

    // Human mode also prints token estimate and omitted stats
    const human = makeMockCtx({ json: false, responder: backendResponder });
    expect(await contextCommand.run(parseFlags(['capsule-preview', 'th_123', '--for', 'omp-rpc'], contextCommand.flags), human.ctx)).toBe(0);
    expect(human.humanOut.join('\n')).toContain('estimatedTokens: 640');
    expect(human.humanOut.join('\n')).toContain('omitted: 2');

    // context show and events work
    const s = makeMockCtx({ json: true });
    expect(await contextCommand.run(parseFlags(['show', 'th_123'], contextCommand.flags), s.ctx)).toBe(0);
    expect(s.calls[0]!.method).toBe('context.get');
    const e = makeMockCtx({ json: true });
    expect(await contextCommand.run(parseFlags(['events', 'th_123'], contextCommand.flags), e.ctx)).toBe(0);
    expect(e.calls[0]!.method).toBe('context.events');
  });
});
