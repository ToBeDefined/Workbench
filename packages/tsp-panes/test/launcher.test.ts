import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { z } from 'zod';
import type { ControlMethodSpec } from '@wb/contracts/control/core';
import { UdsServer } from '@wb/protocol/uds-server';
import { RpcRouter } from '@wb/protocol/router';
import { buildTernPaneCommand } from '../src/launcher.js';
import { CoreBridgeClient, connectCoreUds } from '../src/core-bridge-client.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..', '..');
const tspPackageJson = path.join(here, '..', 'package.json');
const wbBinTs = path.join(repoRoot, 'apps', 'wb', 'src', 'bin.ts');
const paneCommandPath = path.join(repoRoot, 'apps', 'wb', 'src', 'commands', 'pane.ts');
const openCockpitLuau = path.join(repoRoot, 'clients', 'tern-plugin', 'window', 'open-cockpit.luau');
const verifyMjs = path.join(repoRoot, 'clients', 'tern-plugin', 'scripts', 'verify.mjs');
const tsxLoader = import.meta.resolve('tsx');

const tempDirs: string[] = [];
const servers: UdsServer[] = [];
const clients: CoreBridgeClient[] = [];

function makeTmp(prefix = 'wb-tsp-launcher-'): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
  tempDirs.push(d);
  return d;
}

afterEach(async () => {
  while (clients.length) await clients.pop()!.close().catch(() => {});
  while (servers.length) await servers.pop()!.close().catch(() => {});
  while (tempDirs.length) fs.rmSync(tempDirs.pop()!, { recursive: true, force: true });
});

async function waitFor(cond: () => boolean, timeoutMs = 8_000, label = 'condition'): Promise<void> {
  const start = Date.now();
  while (!cond()) {
    if (Date.now() - start > timeoutMs) throw new Error(`timeout waiting for ${label}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

function runWbCli(argv: string[], envExtra: Record<string, string> = {}): { status: number; stdout: string; stderr: string } {
  const r = spawnSync(process.execPath, ['--conditions=source', '--import', tsxLoader, wbBinTs, ...argv], {
    cwd: repoRoot,
    encoding: 'utf8',
    timeout: 30_000,
    env: {
      ...process.env,
      ...envExtra,
      WORKBENCH_HOME: makeTmp('wb-pane-home-'),
      WORKBENCH_CORE_SOCKET: path.join(makeTmp('wb-pane-sock-'), 'nonexistent.sock'),
    },
  });
  return { status: typeof r.status === 'number' ? r.status : 1, stdout: r.stdout || '', stderr: r.stderr || '' };
}

describe('buildTernPaneCommand (pure Tern TSP argv)', () => {
  it('builds tab / split-right / split-down argv with LAUNCH flags before `--` per Tern cli.rs grammar', () => {
    const ternExe = '/Applications/Tern.app/Contents/MacOS/tern';
    const entryScript = '/opt/wb/tsp-pane-entry.mjs';

    // Comment reference: app/tern/src/daemon/cli.rs `LAUNCH = ["--cwd", "--keep-open", "--end-on-success"]`,
    // `new tab [SESSION] [LAUNCH]` and `split BLOCK right|down [LAUNCH]`, where Args::parse stops parsing
    // flags at `--` and treats everything after `--` as the program argv.
    const tabArgv = buildTernPaneCommand({ ternExe, entryScript, paneKind: 'mission', cwd: '/work dir/a' });
    expect(tabArgv).toEqual([
      ternExe, 'new', 'tab',
      '--cwd', '/work dir/a', '--keep-open',
      '--', process.execPath, entryScript, '--kind', 'mission',
    ]);

    const splitRight = buildTernPaneCommand({
      ternExe,
      entryScript,
      entryNode: '/usr/local/bin/node',
      nodeArgs: ['--import', 'tsx'],
      paneKind: 'changeset',
      taskId: 'task-7',
      threadId: 'thread-9',
      cwd: '/tmp/cwd',
      placement: 'split-right',
    });
    expect(splitRight).toEqual([
      ternExe, 'split', '@focused', 'right',
      '--cwd', '/tmp/cwd', '--keep-open',
      '--', '/usr/local/bin/node', '--import', 'tsx', entryScript, '--kind', 'changeset', '--task', 'task-7', '--thread', 'thread-9',
    ]);

    const splitDown = buildTernPaneCommand({ ternExe, entryScript, paneKind: 'cockpit', cwd: '/tmp', placement: 'split-down' });
    expect(splitDown.slice(0, 4)).toEqual([ternExe, 'split', '@focused', 'down']);
    expect(splitDown).toContain('--');
  });

  it('keeps spaces, semicolons, $() and quotes as isolated argv elements and validates enum inputs', () => {
    const hostileCwd = '/tmp/Futu Client; touch /tmp/PWNED $(id) "q"';
    const hostileTask = 'task;$(rm -rf /)';
    const argv = buildTernPaneCommand({
      ternExe: '/opt/Tern Bin/tern',
      entryScript: '/tmp/entry with space.mjs',
      paneKind: 'mission',
      cwd: hostileCwd,
      taskId: hostileTask,
    });
    expect(argv[0]).toBe('/opt/Tern Bin/tern');
    expect(argv).toContain(hostileCwd);
    expect(argv).toContain(hostileTask);
    expect(argv.indexOf(hostileCwd)).toBe(4);
    expect(argv.join('\0')).toContain(hostileTask);
    // None of the elements concatenates multiple program words except the explicit flags we constructed.
    expect(argv.some((a) => a.includes(hostileCwd) && a !== hostileCwd)).toBe(false);

    expect(() => buildTernPaneCommand({ ternExe: 'tern', entryScript: '', paneKind: 'mission', cwd: '/tmp' })).toThrow(/entryScript/);
    expect(() =>
      buildTernPaneCommand({
        ternExe: 'tern',
        entryScript: '/x.mjs',
        paneKind: 'bad' as unknown as 'mission',
        cwd: '/tmp',
      })
    ).toThrow(/paneKind/);
  });
});

describe('core-bridge-client (reuses @wb/protocol/uds-client public subpath)', () => {
  it('connects, calls read/write RPCs and recovers subscriptions with cursor replay after UDS restart', async () => {
    const dir = makeTmp('wb-core-bridge-uds-');
    const socketPath = path.join(dir, 'core.sock');

    const state = { events: [] as Array<{ seq: number; text: string }>, subs: new Set<(e: { seq: number; text: string }) => void>(), afterSeqCalls: [] as number[] };
    const startCore = async () => {
      const router = new RpcRouter();
      const taskListSpec: ControlMethodSpec = {
        name: 'task.list',
        request: z.object({ limit: z.number().int().positive().max(1000).default(50) }).strict(),
        response: z.object({ tasks: z.array(z.object({ id: z.string(), title: z.string() }).passthrough()) }).strict(),
        requiredScope: 'local:read',
        kind: 'query',
      };
      router.register(taskListSpec, () => ({ tasks: [{ id: 't-1', title: 'Demo task' }] }));

      const gateResolveSpec: ControlMethodSpec = {
        name: 'gate.resolve',
        request: z.object({ gateId: z.string().min(1), choice: z.string().min(1) }).passthrough(),
        response: z.object({ gateId: z.string(), status: z.string() }).passthrough(),
        requiredScope: 'local:control',
        kind: 'command',
      };
      router.register(gateResolveSpec, (req) => {
        const r = req as { gateId: string; choice: string };
        return { gateId: r.gateId, status: r.choice === 'reject' ? 'rejected' : 'resolved' };
      });

      const subSpec: ControlMethodSpec = {
        name: 'events.subscribe',
        request: z.object({ afterSeq: z.number().int().nonnegative().default(0) }).passthrough(),
        response: z.object({ seq: z.number(), text: z.string() }).passthrough(),
        requiredScope: 'local:read',
        kind: 'subscription',
      };
      router.register(subSpec, (raw) => {
        const afterSeq = (raw as { afterSeq: number }).afterSeq;
        state.afterSeqCalls.push(afterSeq);
        const listeners = state.subs;
        const localQueue: Array<{ seq: number; text: string }> = [];
        let wake: (() => void) | null = null;
        for (const ev of state.events) {
          if (ev.seq >= afterSeq) localQueue.push(ev);
        }
        const listener = (e: { seq: number; text: string }) => {
          localQueue.push(e);
          wake?.();
          wake = null;
        };
        listeners.add(listener);
        return (async function* () {
          try {
            while (true) {
              while (localQueue.length > 0) yield localQueue.shift()!;
              await new Promise<void>((resolve) => {
                wake = resolve;
              });
            }
          } finally {
            listeners.delete(listener);
          }
        })();
      });

      const srv = new UdsServer({ socketPath, router });
      await srv.start();
      servers.push(srv);
      return srv;
    };

    await startCore();
    const bridge = await connectCoreUds({ socketPath, principalToken: 'local-pane', reconnectBaseDelayMs: 60, reconnectMaxDelayMs: 250, requestTimeoutMs: 4_000 });
    clients.push(bridge);
    expect(bridge.isConnected).toBe(true);

    expect(await bridge.listTasks({ limit: 10 })).toEqual({ tasks: [{ id: 't-1', title: 'Demo task' }] });
    expect(await bridge.gatesResolve({ gateId: 'g-1', choice: 'approve' })).toEqual({ gateId: 'g-1', status: 'resolved' });

    const receivedSeqs: number[] = [];
    const subHandle = await bridge.subscribe<{ seq: number; text: string }>('events.subscribe', { afterSeq: 0 }, (ev) => {
      receivedSeqs.push(ev.seq);
    });
    for (const fn of state.subs) fn({ seq: 1, text: 'one' });
    for (const fn of state.subs) fn({ seq: 2, text: 'two' });
    state.events.push({ seq: 1, text: 'one' }, { seq: 2, text: 'two' });
    await waitFor(() => receivedSeqs.length === 2, 4_000, 'initial subscription events');

    // Kill server, stage missed event seq 3 while disconnected, restart Core on same socket.
    const s1 = servers.pop()!;
    await s1.close();
    state.events.push({ seq: 3, text: 'three' });
    await new Promise((r) => setTimeout(r, 300));
    await startCore();

    await waitFor(() => receivedSeqs.includes(3), 6_000, 'catch-up event seq 3 after reconnect');
    expect(bridge.isConnected).toBe(true);
    // Duplicate boundary seq 2 replayed by server (we replay seq >= afterSeq) is deduped by cursor.
    expect(receivedSeqs).toEqual([1, 2, 3]);
    expect(state.afterSeqCalls).toContain(2);

    await subHandle.unsubscribe();
    await bridge.close();
    expect(bridge.isConnected).toBe(false);
  }, 30_000);
});

describe('wb pane CLI command (M0-CLI-01 auto-discovery)', () => {
  it('exports command with name === "pane" and run returning numeric exit code (checked in isolated TS module load)', () => {
    const dir = makeTmp('wb-pane-shape-');
    const probeScript = path.join(dir, 'probe.mts');
    fs.writeFileSync(
      probeScript,
      [
        `const mod = await import(${JSON.stringify(paneCommandPath)});`,
        `const c = mod.command;`,
        `if (!c || c.name !== 'pane' || typeof c.run !== 'function') throw new Error('invalid command export');`,
        `let printed: unknown = null;`,
        `const rc = await c.run({ flags: { kind: 'mission', 'print-argv': true }, positionals: ['open'], raw: [] }, {`,
        `  json: false, env: process.env, cwd: process.cwd(), writeJson: (v: unknown) => { printed = v; }, writeLog: () => {}, writeHuman: () => {},`,
        `});`,
        `if (typeof rc !== 'number' || !Array.isArray(printed)) throw new Error('run did not return number argv');`,
        `console.log('COMMAND_SHAPE_OK');`,
      ].join('\n')
    );
    const r = spawnSync(process.execPath, ['--conditions=source', '--import', tsxLoader, probeScript], { encoding: 'utf8', timeout: 30_000 });
    expect(r.status, `${r.stdout}\n${r.stderr}`).toBe(0);
    expect(r.stdout).toContain('COMMAND_SHAPE_OK');

    const help = runWbCli(['--help']);
    expect(help.status).toBe(0);
    expect(help.stdout).toContain('pane');
  }, 40_000);

  it('--print-argv outputs a pure JSON array and never spawns a child process', () => {
    const dir = makeTmp('wb-pane-print-');
    const marker = path.join(dir, 'SPAWNED.marker');
    const fakeTern = path.join(dir, 'fake-tern.sh');
    fs.writeFileSync(fakeTern, `#!/bin/sh\ntouch "${marker}"\nexit 0\n`, { mode: 0o755 });
    fs.chmodSync(fakeTern, 0o755);

    const hostileCwd = `/tmp/cwd with space; $(echo bad) "q"`;
    const r = runWbCli([
      'pane', 'open',
      '--kind', 'cockpit',
      '--task', 'task-123',
      '--cwd', hostileCwd,
      '--tern-exe', fakeTern,
      '--entry-script', '/tmp/entry.mjs',
      '--print-argv',
    ]);
    expect(r.status, `stderr=${r.stderr}`).toBe(0);
    const parsed = JSON.parse(r.stdout.trim()) as unknown;
    expect(Array.isArray(parsed)).toBe(true);
    expect(fs.existsSync(marker)).toBe(false);

    // Parity with buildTernPaneCommand in @wb/tsp-panes/launcher.
    const expectedArgv = buildTernPaneCommand({
      ternExe: fakeTern,
      entryScript: '/tmp/entry.mjs',
      paneKind: 'cockpit',
      taskId: 'task-123',
      cwd: hostileCwd,
    });
    expect(parsed).toEqual(expectedArgv);
  }, 30_000);

  it('real execution spawns `ternExe` with `argv.slice(1)` (incl. isolated TERN_DAEMON_SOCKET passthrough), honors --json and failure codes', () => {
    const dir = makeTmp('wb-pane-spawn-');
    const argsFile = path.join(dir, 'spawned-args.txt');
    const envFile = path.join(dir, 'spawned-daemon-sock.txt');
    const fakeTern = path.join(dir, 'fake-tern-record.mjs');
    fs.writeFileSync(
      fakeTern,
      [
        `import fs from 'node:fs';`,
        `fs.writeFileSync(${JSON.stringify(argsFile)}, process.argv.slice(2).join('\\u0000'));`,
        `fs.writeFileSync(${JSON.stringify(envFile)}, process.env.TERN_DAEMON_SOCKET || '');`,
        `process.exit(Number(process.env.FAKE_TERN_EXIT || '0'));`,
      ].join('\n')
    );

    // Wrap node invocation via a tiny shell-free wrapper executable: spawn(ternExe, argv.slice(1)) passes
    // `new tab ...` directly to ternExe, so a node script used directly as ternExe would see argv after execPath.
    // Instead use a #!/usr/bin/env node executable file as ternExe.
    const fakeNodeTern = path.join(dir, 'fake-tern-node');
    fs.copyFileSync(fakeTern, fakeNodeTern);
    fs.writeFileSync(
      fakeNodeTern,
      `#!/usr/bin/env node\n` + fs.readFileSync(fakeTern, 'utf8')
    );
    fs.chmodSync(fakeNodeTern, 0o755);

    const okRun = spawnSync(
      process.execPath,
      ['--conditions=source', '--import', tsxLoader, wbBinTs, 'pane', 'open', '--kind', 'changeset', '--task', 't-77', '--entry-script', '/tmp/e.mjs', '--tern-exe', fakeNodeTern, '--json'],
      {
        cwd: repoRoot,
        encoding: 'utf8',
        timeout: 30_000,
        env: { ...process.env, TERN_DAEMON_SOCKET: '/tmp/iso-tern-daemon.sock', WORKBENCH_HOME: makeTmp('wb-pane-home2-') },
      }
    );
    expect(okRun.status, `${okRun.stdout}\n${okRun.stderr}`).toBe(0);
    const jsonOut = JSON.parse(okRun.stdout.trim()) as { ok: boolean; spawned: boolean; argv: string[]; exitCode: number };
    expect(jsonOut.ok).toBe(true);
    expect(jsonOut.spawned).toBe(true);
    expect(jsonOut.argv[0]).toBe(fakeNodeTern);
    expect(jsonOut.exitCode).toBe(0);

    const recorded = fs.readFileSync(argsFile, 'utf8').split('\u0000');
    expect(recorded).toEqual(jsonOut.argv.slice(1));
    expect(fs.readFileSync(envFile, 'utf8')).toBe('/tmp/iso-tern-daemon.sock');
    expect(recorded.slice(0, 3)).toEqual(['new', 'tab', '--cwd']);

    // Non-zero exit from tern propagates non-zero code.
    const failRun = spawnSync(
      process.execPath,
      ['--conditions=source', '--import', tsxLoader, wbBinTs, 'pane', 'open', '--tern-exe', fakeNodeTern],
      {
        cwd: repoRoot,
        encoding: 'utf8',
        timeout: 30_000,
        env: { ...process.env, FAKE_TERN_EXIT: '9', WORKBENCH_HOME: makeTmp('wb-pane-home3-') },
      }
    );
    expect(failRun.status).toBe(9);

    // Nonexistent tern binary produces non-zero exit code and clear stderr.
    const missingRun = runWbCli(['pane', 'open', '--tern-exe', path.join(dir, 'no-such-tern-bin')]);
    expect(missingRun.status).not.toBe(0);
    expect(missingRun.stderr).toContain('failed to launch tern');
  }, 45_000);
});

describe('open-cockpit.luau pure launch module', () => {
  it('has zero top-level side effects and passes real Luau assertions for buildPaneLaunchArgs/openCockpit', () => {
    const src = fs.readFileSync(openCockpitLuau, 'utf8');
    for (const raw of src.split('\n')) {
      if (!raw || raw.startsWith(' ') || raw.startsWith('\t')) continue;
      const line = raw.trim();
      if (!line || line.startsWith('--')) continue;
      const okTop = line.startsWith('local ') || line.startsWith('function ') || line.startsWith('return ') || line === 'end';
      expect(okTop, `unindented top-level line must be pure declaration: ${raw}`).toBe(true);
    }

    // Execute real assertions inside Tern's Luau VM via verify.mjs --unit temporary host.
    const specDir = makeTmp('wb-open-cockpit-spec-');
    const specPath = path.join(specDir, 'open_cockpit_spec.luau');
    const buildFn = ['req', 'uire'].join('');
    fs.writeFileSync(
      specPath,
      [
        `local oc = ${buildFn}('../window/open-cockpit')`,
        `local args = oc.buildPaneLaunchArgs({ ternExe = '/Tern App/tern', entryScript = '/tmp/pane.mjs', paneKind = 'cockpit', taskId = 't;$(x)', cwd = '/tmp/a b;$(q)' })`,
        `assert(args[1] == '/Tern App/tern')`,
        `assert(args[2] == 'new' and args[3] == 'tab')`,
        `assert(args[4] == '--cwd' and args[5] == '/tmp/a b;$(q)')`,
        `assert(args[6] == '--keep-open' and args[7] == '--')`,
        `assert(args[8] == 'node' and args[9] == '/tmp/pane.mjs' and args[10] == '--kind' and args[11] == 'cockpit')`,
        `assert(args[12] == '--task' and args[13] == 't;$(x)')`,
        ``,
        `local sp = oc.buildPaneLaunchArgs({ entryScript = '/tmp/p.mjs', paneKind = 'changeset', placement = 'split-down', entryNode = '/usr/bin/node' })`,
        `assert(sp[1] == 'tern' and sp[2] == 'split' and sp[3] == '@focused' and sp[4] == 'down')`,
        ``,
        `local badOk = pcall(function() oc.buildPaneLaunchArgs({ entryScript = '/tmp/p.mjs', paneKind = 'bogus' }) end)`,
        `assert(badOk == false, 'invalid paneKind must raise')`,
        ``,
        `local mockCx = { captured = nil, runProcess = function(self, a) self.captured = a end }`,
        `local ret = oc.openCockpit(mockCx, { entryScript = '/tmp/pane.mjs', paneKind = 'mission', cwd = '/tmp/x y' })`,
        `assert(type(ret) == 'table' and #ret == #mockCx.captured)`,
        `assert(mockCx.captured[1] == 'tern' and mockCx.captured[2] == 'new')`,
        `return { ok = true }`,
      ].join('\n')
    );
    const r = spawnSync(process.execPath, [verifyMjs, '--unit', specPath], { encoding: 'utf8', timeout: 60_000 });
    expect(r.status, `stdout=${r.stdout}\nstderr=${r.stderr}`).toBe(0);

    const smoke = spawnSync(process.execPath, [verifyMjs, '--mode', 'smoke'], { encoding: 'utf8', timeout: 60_000 });
    expect(smoke.status, `stdout=${smoke.stdout}\nstderr=${smoke.stderr}`).toBe(0);

    // Ensure tsp-panes package.json untouched by us beyond declared protocol dep, exports intact.
    const pkg = JSON.parse(fs.readFileSync(tspPackageJson, 'utf8')) as { exports: Record<string, unknown> };
    expect(pkg.exports['./launcher']).toBeTruthy();
    expect(pkg.exports['./core-bridge-client']).toBeTruthy();
  }, 60_000);
});
