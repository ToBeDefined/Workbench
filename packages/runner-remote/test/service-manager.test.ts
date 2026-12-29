import { afterEach, describe, expect, it } from 'vitest';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import {
  ServiceManager,
  renderLaunchAgentPlist,
  renderSystemdUserUnit,
} from '../src/service-manager.js';

const PREFIX = 'wb-svc-mgr-';
const dirs: string[] = [];

function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), PREFIX));
  dirs.push(d);
  return d;
}

afterEach(() => {
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length > 0) {
    const d = dirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (path.dirname(real) === tmpReal && path.basename(real).startsWith(PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch { /* ignore */ }
  }
});

describe('ServiceManager plist/systemd rendering and zero-side-effect install', () => {
  it('renders valid LaunchAgent plist with array ProgramArguments, passes plutil -lint and escapes XML', () => {
    const tmp = makeTmp();
    const xml = renderLaunchAgentPlist({
      label: 'so.workbench.runner',
      programArgs: ['/usr/local/bin/node', '/path/with spaces & "quotes"/runner.mjs', '--flag', 'a&b<c>'],
      workingDirectory: '/work/dir & one',
      stdoutPath: path.join(tmp, 'stdout.log'),
      stderrPath: path.join(tmp, 'stderr.log'),
      envAllowlist: {
        PATH: '/usr/bin:/bin',
        HOME: '/Users/test',
        WB_RUNNER_POOL: 'ios',
        WB_RUNNER_AUTH_TOKEN: 'super-secret-token-value',
        ANTHROPIC_API_KEY: 'sk-live-should-never-appear',
      },
      runAtLoad: true,
    });

    expect(xml).toContain('a&amp;b&lt;c&gt;');
    expect(xml).toContain('/path/with spaces &amp; &quot;quotes&quot;/runner.mjs');
    expect(xml).not.toContain('super-secret-token-value');
    expect(xml).not.toContain('sk-live-should-never-appear');
    expect(xml).toContain('<key>WB_RUNNER_POOL</key>');
    expect(xml).not.toContain('bash -c');
    expect(xml).not.toContain('sh -c');

    if (process.platform === 'darwin') {
      const plistPath = path.join(tmp, 'agent.plist');
      fs.writeFileSync(plistPath, xml, 'utf8');
      const lint = spawnSync('plutil', ['-lint', plistPath], { encoding: 'utf8' });
      expect(lint.status, lint.stderr || lint.stdout).toBe(0);
    }
  });

  it('renders systemd user unit with hardened stop/restart directives and paths with spaces', () => {
    const unit = renderSystemdUserUnit({
      description: 'Workbench Runner',
      execStart: ['/usr/bin/node', '/opt/work bench/runner.js', '--state-dir', '/tmp/wb state'],
      workingDirectory: '/opt/work bench',
      environmentFile: '/etc/workbench/runner.env',
      restartSec: 7,
    });
    expect(unit).toContain('[Unit]');
    expect(unit).toContain('[Service]');
    expect(unit).toContain('[Install]');
    expect(unit).toContain('Restart=on-failure');
    expect(unit).toContain('RestartSec=7');
    expect(unit).toContain('KillSignal=SIGTERM');
    expect(unit).toContain('TimeoutStopSec=45');
    expect(unit).toContain('"/opt/work bench/runner.js"');
  });

  it('ServiceManager.install and install-runner.mjs --dry-run write only targetDir and never spawn launchctl/systemctl', () => {
    const tmp = makeTmp();
    const fakeBinDir = path.join(tmp, 'fake-bin');
    const marker = path.join(tmp, 'SERVICE_MANAGER_CALLED');
    fs.mkdirSync(fakeBinDir, { recursive: true });
    for (const name of ['launchctl', 'systemctl']) {
      const p = path.join(fakeBinDir, name);
      fs.writeFileSync(p, `#!/bin/sh\necho "${name} $@" >> "${marker}"\n`, { mode: 0o755 });
      fs.chmodSync(p, 0o755);
    }
    const env = { ...process.env, PATH: `${fakeBinDir}${path.delimiter}${process.env.PATH ?? ''}` };

    const targetA = path.join(tmp, 'install-a');
    const mgr = new ServiceManager({
      platform: 'darwin',
      programArgs: ['/usr/local/bin/node', '/tmp/runner.js'],
    });
    const res = mgr.install({ targetDir: targetA });
    expect(res.ok).toBe(true);
    expect(res.applied).toBe(false);
    expect(res.commandsExecuted).toEqual([]);
    expect(fs.existsSync(path.join(targetA, 'so.workbench.runner.plist'))).toBe(true);
    expect(fs.readdirSync(targetA).sort()).toEqual(['so.workbench.runner.plist']);

    const targetB = path.join(tmp, 'install-b');
    const scriptPath = path.resolve(process.cwd(), 'scripts/install-runner.mjs');
    const run = spawnSync(process.execPath, [scriptPath, '--dry-run', '--platform', 'darwin', '--out', targetB], {
      encoding: 'utf8',
      env,
    });
    expect(run.status, run.stderr).toBe(0);
    expect(fs.existsSync(path.join(targetB, 'so.workbench.runner.plist'))).toBe(true);
    const parsed = JSON.parse(run.stdout) as { dryRun: boolean; applied: boolean; files: string[] };
    expect(parsed.dryRun).toBe(true);
    expect(parsed.applied).toBe(false);

    // Verify nothing outside targetA/targetB (other than fake-bin script itself) was created in tmp root.
    expect(fs.existsSync(marker)).toBe(false);
    expect(fs.readdirSync(tmp).sort()).toEqual(['fake-bin', 'install-a', 'install-b']);

    // Refuses system directories outright.
    expect(() => mgr.install({ targetDir: '/Library/LaunchDaemons' })).toThrow();
  });

  it('wb runner command module conforms to WbCommand contract, supports --json and runner subcommands without spawning services', async () => {
    const repoRoot = process.cwd();
    const runnerTs = path.join(repoRoot, 'apps/wb/src/commands/runner.ts');
    const outDir = makeTmp();
    const compile = spawnSync(path.join(repoRoot, 'node_modules/.bin/tsc'), [
      runnerTs,
      '--outDir', path.join(outDir, 'compiled'),
      '--module', 'NodeNext',
      '--moduleResolution', 'NodeNext',
      '--target', 'ES2023',
      '--skipLibCheck',
      '--esModuleInterop',
      '--strict',
    ], { encoding: 'utf8' });
    expect(compile.status, compile.stderr || compile.stdout).toBe(0);

    const compiledDir = path.join(outDir, 'compiled');
    const findRunnerJs = (dir: string): string | null => {
      for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) {
          const nested = findRunnerJs(full);
          if (nested) return nested;
        } else if (entry.name === 'runner.js') return full;
      }
      return null;
    };
    const runnerJs = findRunnerJs(compiledDir)!;
    expect(runnerJs).toBeTruthy();

    const mod = await import(pathToFileURL(runnerJs).href) as { command: { name: string; summary: string; flags: Record<string, { type: string }>; run: (args: unknown, ctx: unknown) => Promise<number> } };
    const { command } = mod;
    expect(command.name).toBe('runner');
    expect(typeof command.summary).toBe('string');
    expect(command.flags.json?.type).toBe('boolean');
    expect(typeof command.run).toBe('function');

    const jsonOutputs: unknown[] = [];
    const makeCtx = (cwd: string) => ({
      json: true,
      noSpawn: true,
      socketPath: path.join(cwd, 'nonexistent.sock'),
      workbenchHome: cwd,
      env: { ...process.env },
      cwd,
      signal: new AbortController().signal,
      client: { request: async () => { throw new Error('unreachable'); } },
      ensureDaemon: async () => ({}),
      closeClients: async () => undefined,
      writeJson: (v: unknown) => { jsonOutputs.push(v); },
      writeHuman: (t: string) => { throw new Error(`unexpected human output in json mode: ${t}`); },
      writeLog: () => undefined,
    });

    // render-service
    const outServiceDir = path.join(outDir, 'rendered-service');
    const code1 = await command.run({ positionals: ['render-service', '--out', outServiceDir], flags: { out: outServiceDir, platform: 'darwin' }, raw: [] }, makeCtx(outDir));
    expect(code1).toBe(0);
    const svcOut = jsonOutputs.pop() as { ok: boolean; files: string[]; applied: boolean };
    expect(svcOut.ok).toBe(true);
    expect(svcOut.applied).toBe(false);
    expect(fs.existsSync(svcOut.files[0])).toBe(true);

    // status (isolated local state dir)
    const localState = path.join(outDir, 'runner-state');
    fs.mkdirSync(localState);
    const code2 = await command.run({ positionals: ['status'], flags: { dir: localState }, raw: [] }, makeCtx(outDir));
    expect(code2).toBe(0);
    expect((jsonOutputs.pop() as { ok: boolean; exists: boolean }).exists).toBe(true);

    // enroll (generates ed25519 key 0600, consumes invite file, never prints private key)
    const inviteFile = path.join(outDir, 'invite.token');
    fs.writeFileSync(inviteFile, 'one-time-invite-secret-abc', 'utf8');
    const code3 = await command.run({
      positionals: ['enroll'],
      flags: { control: 'wss://127.0.0.1:9/runner', 'invite-file': inviteFile, 'state-dir': localState, 'device-name': 'cli-runner' },
      raw: [],
    }, makeCtx(outDir));
    expect(code3).toBe(0);
    const enrollOut = jsonOutputs.pop() as Record<string, unknown>;
    const serialized = JSON.stringify(enrollOut);
    expect(serialized).not.toContain('PRIVATE KEY');
    expect(serialized).not.toContain('one-time-invite-secret-abc');
    expect(enrollOut.inviteConsumed).toBe(true);
    expect(fs.existsSync(inviteFile)).toBe(false);
    const privPath = enrollOut.privateKeyPath as string;
    expect(fs.statSync(privPath).mode & 0o777).toBe(0o600);
  }, 60_000);
});
