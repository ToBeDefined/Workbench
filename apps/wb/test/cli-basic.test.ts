import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, execFileSync, type ChildProcess } from 'node:child_process';
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';
import { WbClient } from '../src/client.js';
import { connectOrLaunch, type ConnectOrLaunchResult } from '../src/daemon-launch.js';
import { discoverCommands, runCli, DuplicateCommandError } from '../src/bin.js';

const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..', '..');
const BIN_TS = path.join(REPO_ROOT, 'apps', 'wb', 'src', 'bin.ts');
const tsxLoaderUrl = import.meta.resolve('tsx');

const tmpDirs: string[] = [];
const trackedClients: WbClient[] = [];
const trackedDaemonPids = new Set<number>();
const trackedChildren: ChildProcess[] = [];

const realWbHome = path.join(os.homedir(), '.workbench');
let realWbSnapshotBefore: string;

function snapshotDirMetadata(dir: string): string {
  try {
    const st = fs.statSync(dir);
    if (!st.isDirectory()) return 'not-a-dir';
    const entries = fs
      .readdirSync(dir)
      .sort()
      .map((name) => {
        const s = fs.lstatSync(path.join(dir, name));
        return `${name}:${s.mtimeMs}:${s.size}`;
      });
    return JSON.stringify({ exists: true, mtimeMs: st.mtimeMs, entries });
  } catch {
    return JSON.stringify({ exists: false });
  }
}

beforeAll(() => {
  realWbSnapshotBefore = snapshotDirMetadata(realWbHome);
});

afterAll(() => {
  expect(snapshotDirMetadata(realWbHome)).toBe(realWbSnapshotBefore);
});

afterEach(async () => {
  while (trackedClients.length) {
    const c = trackedClients.pop()!;
    try { await c.close(); } catch {}
  }
  for (const ch of trackedChildren.splice(0)) {
    if (ch.exitCode === null && ch.signalCode === null && ch.pid) {
      try { ch.kill('SIGKILL'); } catch {}
    }
  }
  const pidsToSignal = Array.from(trackedDaemonPids);
  for (const pid of pidsToSignal) {
    if (isPidAlive(pid)) {
      try { process.kill(pid, 'SIGTERM'); } catch {}
    }
  }
  const t0 = Date.now();
  for (const pid of pidsToSignal) {
    while (isPidAlive(pid) && Date.now() - t0 < 5_000) {
      await new Promise((r) => setTimeout(r, 30));
    }
    if (isPidAlive(pid)) {
      try { process.kill(pid, 'SIGKILL'); } catch {}
      await new Promise((r) => setTimeout(r, 50));
    }
    trackedDaemonPids.delete(pid);
  }
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    try { fs.rmSync(d, { recursive: true, force: true, maxRetries: 3, retryDelay: 50 }); } catch {}
  }
});

function isPidAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return (err as NodeJS.ErrnoException).code === 'EPERM';
  }
}

function makeTmp(prefix = 'wb-cli-test-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tmpDirs.push(d);
  return d;
}

function writeFakeOmp(dir: string): string {
  fs.mkdirSync(dir, { recursive: true });
  const bin = path.join(dir, 'fake-omp');
  const script = `#!/usr/bin/env node
const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');

const argv = process.argv.slice(2);
if (argv.includes('--version')) {
  process.stdout.write('omp/19.8.15\\n');
  process.exit(0);
}
if (argv[0] === 'session' && argv[1] === 'lease') {
  process.stdout.write(JSON.stringify({ held: [], unknown: [] }) + '\\n');
  process.exit(0);
}
const getIdx = (flag) => { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; };
const sessionDir = getIdx('--session-dir');
const sessionId = getIdx('--session-id') || 'sess-fake-0001';
const sessionFile = sessionDir ? path.join(sessionDir, sessionId + '.jsonl') : undefined;
if (sessionFile) { try { fs.mkdirSync(sessionDir, { recursive: true }); fs.writeFileSync(sessionFile, '', { flag: 'a' }); } catch {} }

let streaming = false;
let heldPromptId = null;
const send = (o) => { try { process.stdout.write(JSON.stringify(o) + '\\n'); } catch {} };
send({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1, 2], maxFrameBytes: 1048576, maxReassembledFrameBytes: 67108864 });

function completeTurn(promptId, text, status = 'completed') {
  streaming = false;
  send({ type: 'message_end', message: { role: 'assistant', content: [{ type: 'text', text }], stopReason: 'stop' }, messageId: 'm_' + String(promptId) });
  send({ type: 'agent_end', messages: [], isTerminal: true, yielded: true });
  send({ type: 'prompt_result', id: promptId, agentInvoked: true, status, sessionSettled: true });
  send({ type: 'session_settled', reason: status });
}

const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  let f;
  try { f = JSON.parse(line); } catch { return; }
  if (f.type === 'negotiate_protocol') {
    send({ type: 'response', id: f.id, command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } });
    return;
  }
  if (f.type === 'get_state') {
    send({ type: 'response', id: f.id, command: 'get_state', success: true, data: {
      sessionId, sessionFile, model: { id: 'demo', provider: 'demo' }, thinkingLevel: 'medium',
      isStreaming: streaming, isSettled: !streaming, hasPendingAsyncWork: false, isCompacting: false, queuedMessageCount: 0,
    } });
    return;
  }
  if (f.type === 'abort') {
    send({ type: 'response', id: f.id, command: 'abort', success: true });
    const target = heldPromptId || 'aborted';
    heldPromptId = null;
    completeTurn(target, 'aborted', 'aborted');
    return;
  }
  if (f.type === 'prompt') {
    const msg = String(f.message || '');
    send({ type: 'response', id: f.id, command: 'prompt', success: true });
    if (msg.includes('hold-until-abort')) {
      streaming = true;
      heldPromptId = f.id;
      send({ type: 'agent_start' });
      return;
    }
    streaming = true;
    try { fs.writeFileSync(path.join(process.cwd(), 'fake-out.txt'), msg + '\\n'); } catch {}
    send({ type: 'agent_start' });
    completeTurn(f.id, 'fake reply: ' + msg.slice(0, 40));
    return;
  }
  send({ type: 'response', id: f.id, command: String(f.type), success: true, data: {} });
});
process.stdin.on('end', () => process.exit(0));
process.stdin.on('close', () => process.exit(0));
process.on('SIGTERM', () => process.exit(0));
`;
  fs.writeFileSync(bin, script, { mode: 0o755 });
  fs.chmodSync(bin, 0o755);
  return bin;
}

function makeGitRepo(dir: string): { repoDir: string; baseSha: string } {
  const repoDir = path.join(dir, 'repo');
  fs.mkdirSync(repoDir, { recursive: true });
  const git = (args: string[]) =>
    execFileSync('git', ['-c', 'user.name=WB Test', '-c', 'user.email=wb@example.com', ...args], {
      cwd: repoDir,
      encoding: 'utf8',
      env: { PATH: process.env.PATH || '/usr/bin:/bin', HOME: repoDir, GIT_CONFIG_NOSYSTEM: '1' },
    });
  git(['init', '-q']);
  fs.writeFileSync(path.join(repoDir, 'README.md'), 'hello\n');
  git(['add', '.']);
  git(['commit', '-qm', 'init']);
  return { repoDir, baseSha: git(['rev-parse', 'HEAD']).trim() };
}

function parseJsonLines(stdout: string): Array<Record<string, unknown>> {
  const lines = stdout.split('\n').filter((l) => l.length > 0);
  expect(lines.length).toBeGreaterThan(0);
  return lines.map((l) => JSON.parse(l) as Record<string, unknown>);
}

interface SpawnCliResult {
  code: number | null;
  signal: NodeJS.Signals | null;
  stdout: string;
  stderr: string;
}

function spawnWb(
  argv: string[],
  opts: { home: string; ompBinary: string; extraEnv?: Record<string, string> },
): { child: ChildProcess; done: Promise<SpawnCliResult> } {
  const child = spawn(process.execPath, ['--import', tsxLoaderUrl, BIN_TS, ...argv], {
    env: {
      ...process.env,
      WORKBENCH_HOME: opts.home,
      WB_OMP_BINARY: opts.ompBinary,
      ...opts.extraEnv,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  trackedChildren.push(child);
  let stdout = '';
  let stderr = '';
  child.stdout?.on('data', (d) => { stdout += String(d); });
  child.stderr?.on('data', (d) => { stderr += String(d); });
  const done = new Promise<SpawnCliResult>((resolve, reject) => {
    const timer = setTimeout(() => {
      try { child.kill('SIGKILL'); } catch {}
      reject(new Error(`wb ${argv.join(' ')} timed out; stderr=${stderr}`));
    }, 30_000);
    child.once('error', (err) => {
      clearTimeout(timer);
      reject(err);
    });
    child.once('exit', (code, signal) => {
      clearTimeout(timer);
      resolve({ code, signal, stdout, stderr });
    });
  });
  return { child, done };
}

async function launchDaemonInProcess(home: string, fakeOmp: string): Promise<{ client: WbClient; health: Record<string, unknown>; pid: number }> {
  const res: ConnectOrLaunchResult = await connectOrLaunch({
    workbenchHome: home,
    ompBinaryPath: fakeOmp,
    env: process.env,
  });
  trackedClients.push(res.client);
  const pid = Number(res.health.pid);
  expect(pid).toBeGreaterThan(0);
  trackedDaemonPids.add(pid);
  return { client: res.client, health: res.health, pid };
}

describe('M0-CLI-01 command discovery and conflict handling', () => {
  it('discovers doctor/task/run, ignores test files and directories', async () => {
    const table = await discoverCommands();
    expect([...table.keys()].sort()).toEqual(expect.arrayContaining(['doctor', 'run', 'task']));
    for (const [name, cmd] of table) {
      expect(cmd.name).toBe(name);
      expect(typeof cmd.summary).toBe('string');
      expect(typeof cmd.run).toBe('function');
    }

    const dir = makeTmp();
    const custom = path.join(dir, 'commands');
    fs.mkdirSync(path.join(custom, 'subdir.js'), { recursive: true });
    fs.writeFileSync(path.join(custom, 'package.json'), JSON.stringify({ type: 'module' }));
    fs.writeFileSync(path.join(custom, '01-alpha.js'), 'export const command = { name: "alpha", summary: "a", run: async () => 0 };\n');
    fs.writeFileSync(path.join(custom, '02-beta.js'), 'export const command = { name: "beta", summary: "b", run: async () => 0 };\n');
    fs.writeFileSync(path.join(custom, 'alpha.test.js'), 'throw new Error("test file must not be loaded");\n');
    fs.writeFileSync(path.join(custom, 'types.d.ts'), 'declare const x: string;\n');

    const customTable = await discoverCommands({ commandsDir: custom });
    expect([...customTable.keys()]).toEqual(['alpha', 'beta']);
  });

  it('duplicate command names throw DuplicateCommandError and runCli exits non-zero', async () => {
    const dir = makeTmp();
    const dupDir = path.join(dir, 'dup');
    fs.mkdirSync(dupDir, { recursive: true });
    fs.writeFileSync(path.join(dupDir, 'package.json'), JSON.stringify({ type: 'module' }));
    fs.writeFileSync(path.join(dupDir, 'a.js'), 'export const command = { name: "same", summary: "a", run: async () => 0 };\n');
    fs.writeFileSync(path.join(dupDir, 'b.js'), 'export const command = { name: "same", summary: "b", run: async () => 0 };\n');

    await expect(discoverCommands({ commandsDir: dupDir })).rejects.toBeInstanceOf(DuplicateCommandError);

    let stderr = '';
    const code = await runCli(['same', '--json'], {
      commandsDir: dupDir,
      stdout: () => {},
      stderr: (s) => { stderr += s; },
    });
    expect(code).not.toBe(0);
    expect(stderr).toContain("Duplicate command name 'same'");
  });
});

describe('M0-CLI-01 --json purity, help and exit codes (2/3/4/130)', () => {
  it('--help works globally and per command; --json outputs valid JSON lines', async () => {
    const home = makeTmp();
    let out = '';
    let err = '';

    out = '';
    expect(await runCli(['--help'], { env: { ...process.env, WORKBENCH_HOME: home }, stdout: (s) => { out += s; }, stderr: (s) => { err += s; } })).toBe(0);
    expect(out).toContain('Commands:');
    expect(out).toContain('doctor');

    out = '';
    expect(await runCli(['run', '--help'], { env: { ...process.env, WORKBENCH_HOME: home }, stdout: (s) => { out += s; }, stderr: (s) => { err += s; } })).toBe(0);
    expect(out).toContain('watch');
    expect(out).toContain('--json');

    out = '';
    expect(await runCli(['--help', '--json'], { env: { ...process.env, WORKBENCH_HOME: home }, stdout: (s) => { out += s; }, stderr: (s) => { err += s; } })).toBe(0);
    const helpJson = parseJsonLines(out);
    expect(helpJson[0]!.ok).toBe(true);
    expect(err).toBe('');
  });

  it('doctor --json and error paths in --json emit only valid JSON lines on stdout', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());

    const doc = await spawnWb(['doctor', '--json'], { home, ompBinary: fakeOmp }).done;
    expect(doc.code).toBe(0);
    const docLines = parseJsonLines(doc.stdout);
    expect(docLines[0]!.ok).toBe(true);
    expect((docLines[0]!.daemon as { reachable: boolean }).reachable).toBe(false);
    // doctor without --spawn must NOT auto-start a daemon
    expect(fs.existsSync(path.join(home, 'd.sock'))).toBe(false);

    const unknown = await spawnWb(['no-such-command', '--json'], { home, ompBinary: fakeOmp }).done;
    expect(unknown.code).toBe(2);
    const uj = parseJsonLines(unknown.stdout);
    expect(uj[0]!.ok).toBe(false);
    expect((uj[0]!.error as { exitCode: number }).exitCode).toBe(2);

    const badFlag = await spawnWb(['task', 'list', '--bogus-flag', '--json'], { home, ompBinary: fakeOmp }).done;
    expect(badFlag.code).toBe(2);
    parseJsonLines(badFlag.stdout);

    const badLimit = await spawnWb(['task', 'list', '--limit', 'not-a-number', '--json'], { home, ompBinary: fakeOmp }).done;
    expect(badLimit.code).toBe(2);
    parseJsonLines(badLimit.stdout);

    const missingArg = await spawnWb(['task', 'get', '--json'], { home, ompBinary: fakeOmp }).done;
    expect(missingArg.code).toBe(2);
    parseJsonLines(missingArg.stdout);

    // --no-spawn on unreachable daemon -> exit 4
    const unreachable = await spawnWb(['task', 'list', '--json', '--no-spawn'], { home, ompBinary: fakeOmp }).done;
    expect(unreachable.code).toBe(4);
    const unJson = parseJsonLines(unreachable.stdout);
    expect(unJson[0]!.ok).toBe(false);
    expect(fs.existsSync(path.join(home, 'd.sock'))).toBe(false);
  });

  it('business rejection returns exit 3, and SIGINT during task wait returns exit 130', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const { repoDir } = makeGitRepo(makeTmp());
    const { pid } = await launchDaemonInProcess(home, fakeOmp);
    expect(isPidAlive(pid)).toBe(true);

    const notFoundRun = await spawnWb(['run', 'cancel', 'run_does_not_exist_123', '--json'], { home, ompBinary: fakeOmp }).done;
    expect(notFoundRun.code).toBe(3);
    const nfJson = parseJsonLines(notFoundRun.stdout)[0]!;
    expect(nfJson.ok).toBe(false);
    expect((nfJson.error as { domainCode: string }).domainCode).toBe('NOT_FOUND');

    const notFoundTask = await spawnWb(['task', 'get', 'task_missing_999', '--json'], { home, ompBinary: fakeOmp }).done;
    expect(notFoundTask.code).toBe(3);
    parseJsonLines(notFoundTask.stdout);

    // Start blocking `task run` on a hold prompt via task run? Use hold by creating task + prompt directly then `run watch`:
    const c = await connectOrLaunch({ workbenchHome: home, noSpawn: true, ompBinaryPath: fakeOmp });
    trackedClients.push(c.client);
    const created = await c.client.request<{ taskId: string }>('task.create', {
      spec: { title: 'sigint test', objective: 'hold', cwd: repoDir },
    });
    const sub = await c.client.request<{ runId: string }>('prompt.submit', {
      taskId: created.taskId,
      text: 'hold-until-abort for sigint',
    });

    const watcher = spawnWb(['run', 'watch', sub.runId, '--json', '--timeout-ms', '20000'], { home, ompBinary: fakeOmp });
    // Give watcher time to connect & subscribe
    await new Promise((r) => setTimeout(r, 1_200));
    watcher.child.kill('SIGINT');
    const wExit = await watcher.done;
    expect(wExit.signal).toBeNull();
    expect(wExit.code).toBe(130);
    // Every line emitted by interrupted watch in --json mode is still valid JSON
    if (wExit.stdout.trim().length > 0) parseJsonLines(wExit.stdout);
  }, 40_000);
});

describe('M0-CLI-01 daemon auto-launch concurrency and single-daemon guarantee', () => {
  it('8 concurrent connectOrLaunch calls spawn exactly ONE daemon process', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());

    const results = await Promise.all(
      Array.from({ length: 8 }, () =>
        connectOrLaunch({ workbenchHome: home, ompBinaryPath: fakeOmp, env: process.env }),
      ),
    );

    for (const r of results) {
      trackedClients.push(r.client);
      trackedDaemonPids.add(Number(r.health.pid));
    }
    const spawnedFlags = results.map((r) => r.spawned);
    expect(spawnedFlags.filter(Boolean).length).toBe(1);

    const pids = new Set(results.map((r) => Number(r.health.pid)));
    expect(pids.size).toBe(1);
    const daemonPid = [...pids][0]!;
    expect(daemonPid).toBeGreaterThan(0);
    expect(fs.existsSync(path.join(home, 'spawn.lock.d'))).toBe(false);

    // All clients close -> daemon stays alive and socket still healthy via --no-spawn.
    for (const c of trackedClients.splice(0)) await c.close();
    const again = await connectOrLaunch({ workbenchHome: home, noSpawn: true });
    trackedClients.push(again.client);
    expect(Number(again.health.pid)).toBe(daemonPid);
  }, 40_000);

  it('6 concurrent real wb CLI processes starting from cold home launch exactly one daemon', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());

    const procs = Array.from({ length: 6 }, () =>
      spawnWb(['task', 'list', '--json'], { home, ompBinary: fakeOmp }),
    );
    const exits = await Promise.all(procs.map((p) => p.done));
    for (const e of exits) {
      expect(e.code).toBe(0);
      const j = parseJsonLines(e.stdout)[0]!;
      expect(j.ok).toBe(true);
      expect(Array.isArray(j.tasks)).toBe(true);
    }

    // Inspect daemon.log startup banners: only one daemon pid ever bound this home.
    const logText = fs.readFileSync(path.join(home, 'daemon.log'), 'utf8');
    const bannerPids = new Set<number>();
    for (const m of logText.matchAll(/\[workbenchd\] listening on .+ \(pid (\d+),/g)) {
      bannerPids.add(Number(m[1]));
    }
    expect(bannerPids.size).toBe(1);
    const daemonPid = [...bannerPids][0]!;
    expect(isPidAlive(daemonPid)).toBe(true);
    trackedDaemonPids.add(daemonPid);
    expect(fs.existsSync(path.join(home, 'spawn.lock.d'))).toBe(false);
  }, 45_000);
});

describe('M0-CLI-01 task and run end-to-end over UDS via real CLI', () => {
  it('task create/list/get/run and run watch/cancel/resume work end-to-end', async () => {
    const home = makeTmp();
    const fakeOmp = writeFakeOmp(makeTmp());
    const { repoDir, baseSha } = makeGitRepo(makeTmp());

    // No daemon running initially: task create auto-launches it.
    const create = await spawnWb(
      ['task', 'create', '--title', 'CLI created', '--objective', 'cli objective', '--repo', repoDir, '--json'],
      { home, ompBinary: fakeOmp },
    ).done;
    expect(create.code).toBe(0);
    const createJson = parseJsonLines(create.stdout)[0]!;
    const taskId = String(createJson.taskId);
    expect(taskId).toMatch(/^task_/);

    // Find daemon pid via health to ensure cleanup even if later assertions fail.
    const launched = await launchDaemonInProcess(home, fakeOmp);
    expect(launched.pid).toBeGreaterThan(0);

    const list = await spawnWb(['task', 'list', '--json'], { home, ompBinary: fakeOmp }).done;
    expect(list.code).toBe(0);
    const listTasks = parseJsonLines(list.stdout)[0]!.tasks as Array<{ id: string }>;
    expect(listTasks.some((t) => t.id === taskId)).toBe(true);

    const get = await spawnWb(['task', 'get', taskId, '--json'], { home, ompBinary: fakeOmp }).done;
    expect(get.code).toBe(0);
    expect((parseJsonLines(get.stdout)[0]!.task as { id: string }).id).toBe(taskId);

    // Full blocking task run -> done, checkpoint, diffStat, sessionFile, worktree isolation
    const runTask = await spawnWb(
      ['task', 'run', '--repo', repoDir, '--objective', 'fix the thing from cli', '--json'],
      { home, ompBinary: fakeOmp },
    ).done;
    expect(runTask.code).toBe(0);
    const rtJson = parseJsonLines(runTask.stdout)[0]!;
    expect(rtJson.status).toBe('done');
    expect(rtJson.ok).toBe(true);
    expect(String(rtJson.checkpointTreeHash)).toMatch(/^[0-9a-f]{40}$/);
    expect(String(rtJson.diffStat)).toContain('fake-out.txt');
    expect(String(rtJson.sessionFile)).toBeTruthy();
    const wtPath = String(rtJson.worktreePath);
    expect(fs.existsSync(path.join(wtPath, 'fake-out.txt'))).toBe(true);
    expect(fs.existsSync(path.join(repoDir, 'fake-out.txt'))).toBe(false);
    expect(execFileSync('git', ['rev-parse', 'HEAD'], { cwd: repoDir, encoding: 'utf8' }).trim()).toBe(baseSha);

    // run cancel / resume and run watch stream rendering (human + json)
    const holdTask = await spawnWb(
      ['task', 'create', '--title', 'hold watch', '--objective', 'hold run', '--repo', repoDir, '--json'],
      { home, ompBinary: fakeOmp },
    ).done;
    const holdTaskId = String(parseJsonLines(holdTask.stdout)[0]!.taskId);
    const sub = await launched.client.request<{ runId: string }>('prompt.submit', {
      taskId: holdTaskId,
      text: 'hold-until-abort for watch',
    });
    const runId = sub.runId;

    // Human-mode watch in child; cancel it from another CLI after watcher connects.
    const humanWatch = spawnWb(['run', 'watch', runId, '--timeout-ms', '15000'], { home, ompBinary: fakeOmp });
    await new Promise((r) => setTimeout(r, 1_200));
    const cancel = await spawnWb(['run', 'cancel', runId, '--json'], { home, ompBinary: fakeOmp }).done;
    expect(cancel.code).toBe(0);
    expect(parseJsonLines(cancel.stdout)[0]!.cancelled).toBe(true);
    const watchExit = await humanWatch.done;
    expect(watchExit.code).toBe(0);
    expect(watchExit.stdout).toContain('diffStat');
    expect(watchExit.stdout).toContain('sessionFile:');

    // Resume cancelled run -> status running, exit 0
    const resume = await spawnWb(['run', 'resume', runId, '--json'], { home, ompBinary: fakeOmp }).done;
    expect(resume.code).toBe(0);
    expect(parseJsonLines(resume.stdout)[0]!.status).toBe('running');
    await spawnWb(['run', 'cancel', runId], { home, ompBinary: fakeOmp }).done;

    // `wb run watch --json` on an already completed run replays terminal event and prints NDJSON result
    const completedRunId = String(rtJson.runId);
    const jsonWatch = await spawnWb(['run', 'watch', completedRunId, '--json', '--timeout-ms', '10000'], { home, ompBinary: fakeOmp }).done;
    expect(jsonWatch.code).toBe(0);
    const jwLines = parseJsonLines(jsonWatch.stdout);
    const resultLine = jwLines[jwLines.length - 1]!;
    expect(resultLine.kind).toBe('result');
    expect(resultLine.status).toBe('succeeded');
    expect(String(resultLine.diffStat)).toContain('fake-out.txt');
    expect(String(resultLine.sessionFile)).toBeTruthy();
  }, 60_000);
});
