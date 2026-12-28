import { describe, expect, it } from 'vitest';
import { EventEmitter } from 'node:events';
import type { ChildProcess } from 'node:child_process';
import { mergeConservativeCapabilities } from '../src/capabilities.js';
import { ProcessSupervisor, buildChildEnv, type ExitInfo, type SpawnImpl } from '../src/supervisor.js';
import { InstanceConfigSchema, resolveSpawnCommand } from '../src/instance-config.js';

describe('conservative capabilities & child env isolation', () => {
  it('missing capabilities all resolve to conservative unsupported defaults', () => {
    const c = mergeConservativeCapabilities({ modelSelection: true });
    expect(c.modelSelection).toBe(true);
    expect(c.activeSteering).toBe('none');
    expect(c.nativeFork).toBe('none');
    expect(c.hostTools).toBe(false);
    expect(c.costReporting).toBe('none');
    expect(mergeConservativeCapabilities({}).persistence).toBe('none');
  });

  it('buildChildEnv strips ambient provider API keys unless explicitly configured', () => {
    const baseEnv = {
      PATH: '/usr/bin:/bin',
      HOME: '/Users/test',
      OPENAI_API_KEY: 'sk-openai-should-not-leak',
      ANTHROPIC_API_KEY: 'sk-ant-should-not-leak',
      CUSTOM_PROVIDER_TOKEN: 'tok-secret',
      SOME_RANDOM_VAR: 'hello',
      SSH_AUTH_SOCK: '/tmp/ssh-agent.sock',
    };
    const env1 = buildChildEnv({ baseEnv, stripAmbientSecrets: true });
    expect(env1.PATH).toBe('/usr/bin:/bin');
    expect(env1).not.toHaveProperty('OPENAI_API_KEY');
    expect(env1).not.toHaveProperty('ANTHROPIC_API_KEY');
    expect(env1).not.toHaveProperty('CUSTOM_PROVIDER_TOKEN');
    expect(env1).not.toHaveProperty('SSH_AUTH_SOCK');
    expect(env1).not.toHaveProperty('SOME_RANDOM_VAR');

    // Explicitly allowed via allowKeys vs explicitEnv
    const env2 = buildChildEnv({ baseEnv, allowKeys: ['OPENAI_API_KEY'], stripAmbientSecrets: false });
    expect(env2.OPENAI_API_KEY).toBe('sk-openai-should-not-leak');

    const env3 = buildChildEnv({
      baseEnv,
      allowKeys: ['PATH'],
      explicitEnv: { OPENAI_API_KEY: 'sk-explicit-test-key' },
      stripAmbientSecrets: true,
    });
    expect(env3.OPENAI_API_KEY).toBe('sk-explicit-test-key');
    expect(env3).not.toHaveProperty('ANTHROPIC_API_KEY');
  });

  it('InstanceConfig schema and Windows .cmd wrapping vs POSIX direct exec', () => {
    const cfg = InstanceConfigSchema.parse({
      id: 'inst1',
      driverKind: 'omp-rpc',
      command: { program: 'omp', args: ['--mode', 'rpc'] },
      envAllowlist: ['PATH'],
    });
    expect(cfg.command.program).toBe('omp');
    expect(InstanceConfigSchema.safeParse({ id: 'x', driverKind: 'unknown-driver', command: { program: 'x' } }).success).toBe(false);

    const win = resolveSpawnCommand({ program: 'omp.cmd', args: ['a b', '--flag'] }, 'win32');
    expect(win.args[0]).toBe('/d');
    expect(win.args.join(' ')).toContain('omp.cmd');
    const mac = resolveSpawnCommand({ program: 'omp.cmd', args: ['x'] }, 'darwin');
    expect(mac).toEqual({ program: 'omp.cmd', args: ['x'] });
  });
});

describe('ProcessSupervisor', () => {
  it('settles exited Promise from exit event even when grandchild keeps stdout pipe open', async () => {
    const sup = new ProcessSupervisor();
    // Grandchild inherits stdout pipe and sleeps 3s; main child exits immediately via process.exit(0).
    const h = sup.spawn({
      program: process.execPath,
      args: ['-e', "require('child_process').spawn('sleep', ['3'], { stdio: 'inherit' }); process.exit(0);"],
      env: buildChildEnv({ allowKeys: ['PATH'] }),
      scopeId: 'test-stdout-open',
    });
    const t0 = Date.now();
    const exit = await h.exited;
    const elapsed = Date.now() - t0;
    expect(exit.code).toBe(0);
    expect(elapsed).toBeLessThan(1500);
    expect(sup.activeCount).toBe(0);
    // Kill process group to clean up lingering sleep grandchild
    try {
      process.kill(-h.pgid, 'SIGKILL');
    } catch {}
  });

  it('really spawns and terminates a child process group cleanly', async () => {
    const sup = new ProcessSupervisor();
    const h = sup.spawn({
      program: process.execPath,
      args: ['-e', 'setInterval(() => {}, 1000);'],
      env: buildChildEnv({ allowKeys: ['PATH'] }),
      scopeId: 'kill-test',
    });
    expect(h.pid).toBeGreaterThan(0);
    expect(h.pgid).toBe(h.pid);
    expect(sup.activeCount).toBe(1);

    const exit = await h.terminate(300);
    expect(exit.code === 0 || exit.signal !== null || exit.terminatedBySupervisor === true).toBe(true);
    expect(sup.activeCount).toBe(0);
    let alive = true;
    try {
      process.kill(h.pid, 0);
    } catch {
      alive = false;
    }
    expect(alive).toBe(false);
  });

  it('supports injected fake spawn without launching real processes and handles spawn error event', async () => {
    const calls: Array<{ signal?: string }> = [];
    const fakeSpawn = ((program: string, args: string[]) => {
      void program;
      void args;
      const ee = new EventEmitter() as unknown as ChildProcess & { emit: (...a: unknown[]) => boolean };
      (ee as unknown as { pid: number }).pid = 424242;
      (ee as unknown as { stdout: null }).stdout = null;
      (ee as unknown as { stderr: null }).stderr = null;
      (ee as unknown as { kill: (s: string) => boolean }).kill = (s: string) => {
        calls.push({ signal: s });
        queueMicrotask(() => (ee as unknown as EventEmitter).emit('exit', null, 'SIGTERM'));
        return true;
      };
      setTimeout(() => {
        (ee as unknown as EventEmitter).emit('error', new Error('spawn ENOENT fake'));
      }, 5);
      return ee;
    }) as unknown as SpawnImpl;

    const sup = new ProcessSupervisor({ spawnImpl: fakeSpawn, platform: 'darwin' });
    const h = sup.spawn({ program: 'does-not-exist', env: {}, scopeId: 'fake' });
    const exit: ExitInfo = await h.exited;
    expect(exit.error).toContain('ENOENT');
    expect(sup.activeCount).toBe(0);
    void calls;
  });
});
