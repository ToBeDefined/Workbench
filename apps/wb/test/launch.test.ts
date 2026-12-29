import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { discoverCommands } from '../src/bin.js';
import { parseFlags, type CommandRunContext } from '../src/cli-kit.js';
import { command as launchCommand } from '../src/commands/launch.js';

const dirs: string[] = [];
afterEach(() => {
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

function tmpDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-cli-launch-'));
  dirs.push(d);
  return d;
}

function makeCtx(json = false) {
  const jsonOut: unknown[] = [];
  const humanOut: string[] = [];
  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const ctx: CommandRunContext = {
    json,
    noSpawn: true,
    socketPath: path.join(tmpDir(), 'wb.sock'),
    workbenchHome: tmpDir(),
    env: process.env,
    cwd: '/tmp',
    signal: new AbortController().signal,
    client: {
      async request<T = unknown>(method: string, params?: unknown): Promise<T> {
        calls.push({ method, params: (params ?? {}) as Record<string, unknown> });
        return {
          taskId: 'task_mock_launch_1',
          mode: (params as { mode?: string })?.mode ?? 'workflow',
          status: 'running',
          workflowRunId: (params as { mode?: string })?.mode === 'workflow' ? 'wfr_mock_1' : undefined,
          threadId: (params as { mode?: string })?.mode === 'session' ? 'thr_mock_1' : undefined,
          reused: false,
        } as T;
      },
    },
    writeJson: (v: unknown) => { jsonOut.push(v); },
    writeHuman: (s: string) => { humanOut.push(s); },
    writeLog: (s: string) => { humanOut.push(s); },
  } as unknown as CommandRunContext;
  return { ctx, jsonOut, humanOut, calls };
}

describe('wb launch CLI', () => {
  it('auto-discovers without bin.ts edits and forwards workflow params to workbench.launch', async () => {
    const table = await discoverCommands();
    expect(table.get('launch')).toBe(launchCommand);

    const { ctx, jsonOut, calls } = makeCtx(true);
    const parsed = parseFlags(
      ['--objective', '修复构建失败并验证', '--cwd', '/repo/a', '--mode', 'workflow', '--isolation', 'pool', '--idempotency-key', 'ik-1'],
      launchCommand.flags,
    );
    const code = await launchCommand.run(parsed, ctx);
    expect(code).toBe(0);
    expect(calls).toHaveLength(1);
    expect(calls[0]!.method).toBe('workbench.launch');
    expect(calls[0]!.params).toMatchObject({
      goal: '修复构建失败并验证',
      cwd: '/repo/a',
      mode: 'workflow',
      isolationMode: 'pool',
      autonomyProfile: 'A2',
      autoStart: true,
      idempotencyKey: 'ik-1',
    });
    expect((jsonOut[0] as { ok: boolean }).ok).toBe(true);
  });

  it('supports positional goal + session mode + --no-start, and validates enums with exit code 2', async () => {
    const a = makeCtx(false);
    const p1 = parseFlags(['重构登录模块', '--mode', 'session', '--no-start'], launchCommand.flags);
    expect(await launchCommand.run(p1, a.ctx)).toBe(0);
    expect(a.calls[0]!.params).toMatchObject({ goal: '重构登录模块', mode: 'session', autoStart: false });
    expect(a.humanOut.some((s) => s.includes('task_mock_launch_1'))).toBe(true);

    const b = makeCtx(true);
    const defMode = makeCtx(true);
    const pd = parseFlags(['--objective', '默认闭环'], launchCommand.flags);
    expect(await launchCommand.run(pd, defMode.ctx)).toBe(0);
    expect(defMode.calls[0]!.params.mode).toBe('autonomy');

    const bad = parseFlags(['--objective', 'x', '--mode', 'bogus'], launchCommand.flags);
    expect(await launchCommand.run(bad, b.ctx)).toBe(2);
    expect(b.calls).toHaveLength(0);

    const c = makeCtx(true);
    const empty = parseFlags([], launchCommand.flags);
    expect(await launchCommand.run(empty, c.ctx)).toBe(2);
  });
});
