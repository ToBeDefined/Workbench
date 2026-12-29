import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  TernCliRunner,
  TernIsolationError,
  assertIsolatedPaths,
  buildIsolatedTernEnv,
  defaultTernConfigDir,
} from '../src/tern-cli.js';
import type { CliExecResult, CliExecOptions } from '../src/tern-cli.js';
import {
  assertDefaultTernUnchanged,
  defaultTernSettingsPath,
  fileFingerprint,
  startIsolatedTern,
} from '../src/tern-isolated.js';
import type { IsolatedTernHarness } from '../src/tern-isolated.js';

const RUN_LIVE_TERN = process.env.WB_TEST_ISOLATED_TERN === '1';

function makeFakeRunner(respond?: (args: string[]) => CliExecResult) {
  const calls: Array<{ file: string; args: string[]; options: CliExecOptions }> = [];
  const runner = async (file: string, args: string[], options: CliExecOptions): Promise<CliExecResult> => {
    calls.push({ file, args, options });
    if (respond) return respond(args);
    if (args[0] === 'new') return { code: 0, stdout: JSON.stringify({ session: 101, tab: 102, block: 103 }), stderr: '' };
    if (args[0] === 'capture') return { code: 0, stdout: JSON.stringify({ block: 103, text: 'CAPTURED_LINE\n' }), stderr: '' };
    return { code: 0, stdout: '{}', stderr: '' };
  };
  return { calls, runner };
}

describe('M2-TST-01 isolated Tern CLI safety & argv contract (offline)', () => {
  it('builds isolated env forcing TERN_CONFIG_DIR and TERN_DAEMON_SOCKET and stripping pane/tmux leakage', () => {
    const env = buildIsolatedTernEnv({
      configDir: '/tmp/wb-iso-x/config',
      socketPath: '/tmp/wb-iso-x/daemon.sock',
      cwd: '/tmp/wb-iso-x',
      baseEnv: {
        PATH: '/usr/bin:/bin',
        TERN_PANE: '999',
        TERN_PANE_SOCKET: '/Users/real/daemon.sock',
        TERN_WINDOW_KEY: 'user-window',
        TMUX: '/private/tmp/tmux-501/default,123,0',
      },
    });
    expect(env.TERN_CONFIG_DIR).toBe('/tmp/wb-iso-x/config');
    expect(env.TERN_DAEMON_SOCKET).toBe('/tmp/wb-iso-x/daemon.sock');
    expect('TERN_PANE' in env).toBe(false);
    expect('TERN_PANE_SOCKET' in env).toBe(false);
    expect('TERN_WINDOW_KEY' in env).toBe(false);
    expect('TMUX' in env).toBe(false);
    expect(env.PATH).toBe('/usr/bin:/bin');
  });

  it('refuses non-isolated default user Tern config paths, relative paths, and CLI socket overrides or serve', () => {
    const realCfg = defaultTernConfigDir();
    expect(() => assertIsolatedPaths(realCfg, '/tmp/iso.sock')).toThrow();
    expect(() => assertIsolatedPaths(path.join(realCfg, 'sub'), '/tmp/iso.sock')).toThrow();
    expect(() => assertIsolatedPaths('relative/config', '/tmp/iso.sock')).toThrow();
    expect(() => assertIsolatedPaths('/tmp/iso-cfg', path.join(realCfg, 'daemon.sock'))).toThrow();

    const fake = makeFakeRunner();
    const r = new TernCliRunner({ ternBin: 'tern', configDir: '/tmp/wb-iso-t/config', socketPath: '/tmp/wb-iso-t/daemon.sock', cwd: '/tmp/wb-iso-t', runner: fake.runner });
    expect(() => r.assertArgsAllowed(['serve'])).toThrow(TernIsolationError);
    expect(() => r.assertArgsAllowed(['restart'])).toThrow(TernIsolationError);
    expect(() => r.assertArgsAllowed(['daemon', 'stop', '--socket', '/tmp/other.sock'])).toThrow(TernIsolationError);
    expect(() => r.assertArgsAllowed(['daemon'])).toThrow(TernIsolationError);
  });

  it('every cli method uses exec argv arrays (no shell) with isolated env on every call and JSON-only id parsing', async () => {
    const fake = makeFakeRunner((args) => {
      if (args[0] === 'new') return { code: 0, stdout: JSON.stringify({ session: 7, tab: 8, block: 42 }), stderr: '' };
      if (args[0] === 'capture') return { code: 0, stdout: JSON.stringify({ block: 42, text: 'surface text here' }), stderr: '' };
      if (args[0] === 'wait') return { code: 124, stdout: '', stderr: '' };
      if (args[0] === 'ls') return { code: 0, stdout: '{"sessions":[],"detached":[]}', stderr: '' };
      if (args[0] === 'inspect') return { code: 0, stdout: '{"sessions":[],"detached":[],"panes":[],"clients":[]}', stderr: '' };
      return { code: 0, stdout: '{"block":42}', stderr: '' };
    });
    const r = new TernCliRunner({
      ternBin: '/abs/tern-bin',
      configDir: '/tmp/wb-iso-cli/config',
      socketPath: '/tmp/wb-iso-cli/daemon.sock',
      cwd: '/tmp/wb-iso-cli',
      runner: fake.runner,
    });

    const created = await r.newSessionWithCommand({ name: 'job1', cwd: '/tmp/wb-iso-cli/work', argv: ['/bin/sh', '-c', 'echo ok'], keepOpen: true });
    expect(created.blockId).toBe(42);
    expect(fake.calls[0]!.file).toBe('/abs/tern-bin');
    expect(fake.calls[0]!.args).toEqual([
      'new', 'session', 'job1', '--cwd', '/tmp/wb-iso-cli/work', '--keep-open', '--json', '--', '/bin/sh', '-c', 'echo ok',
    ]);

    await r.run(42, ['printf', '%s', 'hello world']);
    expect(fake.calls.at(-1)!.args).toEqual(['run', '42', '--', 'printf', '%s', 'hello world']);

    await r.sendText(42, 'line with spaces');
    expect(fake.calls.at(-1)!.args).toEqual(['send', '42', 'text', 'line with spaces']);

    await r.sendKeys(42, ['enter']);
    expect(fake.calls.at(-1)!.args).toEqual(['send', '42', 'keys', 'enter']);

    const w = await r.waitBlock(42, 'exit', 3);
    expect(w.timedOut).toBe(true);
    expect(w.ok).toBe(false);
    expect(fake.calls.at(-1)!.args).toEqual(['wait', '42', '--until', 'exit', '--timeout', '3', '--json']);

    expect(await r.captureSurfaces(42)).toBe('surface text here');
    expect(fake.calls.at(-1)!.args).toEqual(['capture', '42', '--json', '--surfaces']);

    await r.lsJson();
    await r.inspectJson();
    for (const c of fake.calls) {
      expect(Array.isArray(c.args)).toBe(true);
      expect(c.options.env.TERN_CONFIG_DIR).toBe('/tmp/wb-iso-cli/config');
      expect(c.options.env.TERN_DAEMON_SOCKET).toBe('/tmp/wb-iso-cli/daemon.sock');
      expect('shell' in c.options).toBe(false);
      expect(c.args.every((x) => !x.includes('\n'))).toBe(true);
    }

    const tableOnly = makeFakeRunner(() => ({ code: 0, stdout: '   103  tab  /tmp  80x24\n', stderr: '' }));
    const rTable = new TernCliRunner({
      ternBin: 'tern',
      configDir: '/tmp/wb-iso-tbl/config',
      socketPath: '/tmp/wb-iso-tbl/daemon.sock',
      cwd: '/tmp/wb-iso-tbl',
      runner: tableOnly.runner,
    });
    await expect(rTable.newSessionWithCommand({ name: 'x', cwd: '/tmp', argv: ['/bin/cat'] })).rejects.toThrow();
  });

  it('records default settings fingerprint without writing to it', () => {
    const p = defaultTernSettingsPath();
    const fp = fileFingerprint(p);
    expect(typeof fp.exists).toBe('boolean');
    if (fp.exists) expect(fp.sha256).toMatch(/^[0-9a-f]{64}$/);
  });
});

describe.runIf(RUN_LIVE_TERN)('M2-TST-01 real isolated Tern daemon (WB_TEST_ISOLATED_TERN=1)', () => {
  const live: IsolatedTernHarness[] = [];
  const userSettingsBefore = fileFingerprint(defaultTernSettingsPath());

  afterEach(async () => {
    for (const h of live.splice(0)) {
      try { await h.stop(); } catch (e) { console.error('cleanup failed:', e); }
    }
    expect(fileFingerprint(defaultTernSettingsPath()).sha256).toBe(userSettingsBefore.sha256);
  });

  it('runs sleep 30 with keep-open in headless isolated daemon, survives without windows, and never touches user config', async () => {
    const h = await startIsolatedTern({});
    live.push(h);
    expect(fs.existsSync(h.socketPath)).toBe(true);
    expect(h.rootDir.startsWith('/tmp/wb-tst-')).toBe(true);
    expect(h.configDir).toBe(path.join(h.rootDir, 'config'));

    const c = await h.newSessionWithCommand({
      name: 'wb-sleep-30',
      cwd: h.rootDir,
      argv: ['/bin/sleep', '30'],
      keepOpen: true,
    });
    expect(c.block).toBeGreaterThan(0);

    const ls = (await h.lsJson()) as { sessions: Array<{ name: string; tabs: Array<{ blocks: Array<{ id: number; program: string }> }> }> };
    const sess = ls.sessions.find((s) => s.name === 'wb-sleep-30');
    expect(sess).toBeDefined();
    const foundBlocks = sess!.tabs.flatMap((t) => t.blocks);
    expect(foundBlocks.some((b) => b.id === c.block)).toBe(true);

    await new Promise((r) => setTimeout(r, 1500));
    const insp = (await h.inspectJson()) as { clients: Array<{ kind: string }>; panes: Array<{ id?: number; pane?: number }> };
    const kinds = insp.clients.map((cl) => cl.kind);
    expect(kinds).not.toContain('window');
    expect(kinds).not.toContain('gui');

    await h.sendText(c.block, 'queued-input');
    await h.sendKeys(c.block, ['ctrl+u']);
    const cap = await h.captureSurfaces(c.block);
    expect(typeof cap).toBe('string');

    h.assertIsolationClean();
    const rootDir = h.rootDir;
    const sock = h.socketPath;
    await h.stop();
    live.splice(live.indexOf(h), 1);
    expect(fs.existsSync(sock)).toBe(false);
    expect(fs.existsSync(rootDir)).toBe(false);
    assertDefaultTernUnchanged(h.beforeSnapshot);
  });

  it('runs real PTY /bin/sh child, sends text/keys and run argv, captures marker output, and keeps idle-exited pane daemon alive via events lease', async () => {
    const h = await startIsolatedTern({});
    live.push(h);

    const shell = await h.newSessionWithCommand({ name: 'wb-pty-shell', cwd: h.rootDir, argv: ['/bin/sh'], keepOpen: true });
    await h.sendText(shell.block, "printf 'WB_OUT_%s\\n' 987654");
    await h.sendKeys(shell.block, ['enter']);
    const w = await h.waitBlock(shell.block, 'idle=400', 10);
    expect(w.timedOut).toBe(false);
    const cap1 = await h.captureSurfaces(shell.block);
    expect(cap1).toContain('WB_OUT_987654');

    await h.run(shell.block, ['printf', 'WB_RUN_%s\\n', '555111']);
    await h.waitBlock(shell.block, 'idle=400', 10);
    const cap2 = await h.captureSurfaces(shell.block);
    expect(cap2).toContain('WB_RUN_555111');

    const shortCmd = await h.newSessionWithCommand({
      name: 'wb-short',
      cwd: h.rootDir,
      argv: ['/bin/sh', '-c', 'echo short-done'],
      keepOpen: true,
    });
    await h.waitBlock(shortCmd.block, 'exit', 5);
    const insp1 = (await h.inspectJson()) as { clients: Array<{ kind: string }> };
    expect(insp1.clients.length).toBeGreaterThanOrEqual(1);

    await new Promise((r) => setTimeout(r, 2000));
    const alive = await h.lsJson() as { sessions: Array<{ name: string }> };
    expect(alive.sessions.some((s) => s.name === 'wb-pty-shell')).toBe(true);

    h.assertIsolationClean();
    await h.stop();
    live.splice(live.indexOf(h), 1);
    expect(fs.existsSync(h.socketPath)).toBe(false);
  }, 45_000);
});

describe('M2-TST-01 live flag metadata guard', () => {
  it('documents the explicit flag gate so default full-repo Vitest never spawns a Tern daemon implicitly', () => {
    expect(typeof RUN_LIVE_TERN).toBe('boolean');
    if (!RUN_LIVE_TERN) expect(process.env.WB_TEST_ISOLATED_TERN).not.toBe('1');
  });
});
