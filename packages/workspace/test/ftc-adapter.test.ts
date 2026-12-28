import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { openArtifactStore } from '@wb/artifacts/cas';
import { LeaseCoordinator } from '../src/pool/lease-coordinator.js';
import { closeAllHostLockConnections } from '../src/pool/host-lock.js';
import { DirectoryPoolBroker, probeFtcBuildLockAvailable } from '../src/pool/directory-pool-broker.js';
import { readCasBytes } from '../src/pool/slot-snapshot-backup.js';
import {
  FtcWorkspaceAdapter,
  buildFtcEnv,
  assertNoForbiddenFtcFlags,
  probeFtcCapabilities,
  clearFtcHelpCache,
  defaultFtcSpawnRunner,
  type FtcRunnerOptions,
  type FtcSpawnRunner,
} from '../src/pool/ftc-adapter.js';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];
const children: ChildProcess[] = [];
const realFtcHome = path.join(os.homedir(), '.ftc');
let realFtcHomeSnapshot = '';

function snapshotDirMeta(p: string): string {
  try {
    const st = fs.lstatSync(p);
    const entries = st.isDirectory() ? fs.readdirSync(p).sort().map((n) => {
      const s = fs.lstatSync(path.join(p, n));
      return `${n}:${s.mtimeMs}:${s.size}`;
    }) : [];
    return JSON.stringify({ m: st.mtimeMs, entries });
  } catch {
    return 'missing';
  }
}

beforeEach(() => {
  realFtcHomeSnapshot = snapshotDirMeta(realFtcHome);
});

afterEach(() => {
  for (const ch of children.splice(0)) {
    if (ch.exitCode === null && ch.signalCode === null) {
      try { ch.kill('SIGKILL'); } catch {}
    }
  }
  closeAllHostLockConnections();
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 }); } catch {}
  }
  clearFtcHelpCache();
  expect(snapshotDirMeta(realFtcHome)).toBe(realFtcHomeSnapshot);
});

function makeTmp(prefix = 'wb-ftc-t-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  dirs.push(d);
  return d;
}

function git(cwd: string, args: string[], allowFail = false): string {
  try {
    return execFileSync('git', ['-c', 'user.name=FTC Test', '-c', 'user.email=ftc@test.local', '-c', 'core.hooksPath=/dev/null', ...args], {
      cwd,
      encoding: 'utf8',
      timeout: 20_000,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { PATH: process.env.PATH || '/usr/bin:/bin', HOME: cwd, GIT_CONFIG_NOSYSTEM: '1', GIT_TERMINAL_PROMPT: '0', LC_ALL: 'C' },
    }).trim();
  } catch (e) {
    if (allowFail) return '';
    throw e;
  }
}

const DEFAULT_HELP = {
  wrapper: 'ftc wrapper help\n  --wrapper-help\n  --json\n',
  create: 'Usage: ftc create <branch> [modules...]\n  --no-push  skip pushing remote branch\n  --json\n',
  add: 'Usage: ftc add <modules...>\n  --local-only\n  --no-push\n',
  switch: 'Usage: ftc switch <branch>\n  --all\n  --no-push\n  --json\n',
  merge: 'Usage: ftc merge <source>\n  --continue\n  --force\n',
};

function makeFakeFtc(envDir: string, helpOverride: Partial<typeof DEFAULT_HELP> = {}): { bin: string; callLog: string; helpFile: string } {
  const helpFile = path.join(envDir, 'help-texts.json');
  const help = { ...DEFAULT_HELP, ...helpOverride };
  fs.writeFileSync(helpFile, JSON.stringify(help));
  const callLog = path.join(envDir, 'ftc-calls.jsonl');
  const bin = path.join(envDir, 'fake-ftc.mjs');
  const src = `#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';

const argv = process.argv.slice(2);
const help = JSON.parse(fs.readFileSync(${JSON.stringify(helpFile)}, 'utf8'));
const callLog = ${JSON.stringify(callLog)};
const wsRoot = process.env.FTC_WORKSPACE_ROOT || '';

const rec = {
  argv, cwd: process.cwd(), pid: process.pid, ts: Date.now(),
  stdinIsTTY: Boolean(process.stdin.isTTY),
  env: {
    FTC_WORKSPACE_ROOT: process.env.FTC_WORKSPACE_ROOT ?? null,
    FTC_PLAIN: process.env.FTC_PLAIN ?? null,
    FTC_CLI_ROOT: process.env.FTC_CLI_ROOT ?? null,
    FTC_AGENT_SESSION_ROOT: process.env.FTC_AGENT_SESSION_ROOT ?? null,
    CI: process.env.CI ?? null,
    GIT_TERMINAL_PROMPT: process.env.GIT_TERMINAL_PROMPT ?? null,
  },
};
fs.appendFileSync(callLog, JSON.stringify(rec) + '\\n');

const isHelp = argv.includes('--help') || argv.includes('--wrapper-help') || argv[0] === '--version';
if (argv.includes('--version')) { process.stdout.write('ftc 1.0.0-fake\\n'); process.exit(0); }
if (isHelp) {
  if (argv.includes('--wrapper-help')) process.stdout.write(help.wrapper);
  else if (argv[0] === 'create') process.stdout.write(help.create);
  else if (argv[0] === 'add') process.stdout.write(help.add);
  else if (argv[0] === 'switch') process.stdout.write(help.switch);
  else if (argv[0] === 'merge') process.stdout.write(help.merge);
  else process.stdout.write(help.wrapper);
  process.exit(0);
}

// Simulate interactive menu hang when FTC_PLAIN missing and auto_stash non-empty
const autoStash = wsRoot ? path.join(wsRoot, '.ftc', 'auto_stash') : '';
if (process.env.FTC_PLAIN !== '1' && autoStash && fs.existsSync(autoStash) && fs.readdirSync(autoStash).length > 0) {
  process.stdout.write('Please select auto_stash recovery action (interactive p.select)...\\n');
  setInterval(() => {}, 1000);
} else {
  const sub = argv[0];
  if (sub === 'status') {
    process.stdout.write(JSON.stringify({ ok: true, workspaceRoot: wsRoot }) + '\\n');
    process.exit(0);
  } else if (sub === 'switch') {
    fs.writeFileSync(path.join(wsRoot, 'switch-state.json'), JSON.stringify({ branch: argv[1], all: argv.includes('--all') }));
    process.stdout.write('switched ' + argv[1] + '\\n');
    process.exit(0);
  } else if (sub === 'add') {
    const mods = argv.slice(1).filter(a => !a.startsWith('--'));
    const cfgDir = path.join(wsRoot, 'config', 'branch');
    fs.mkdirSync(cfgDir, { recursive: true });
    fs.writeFileSync(path.join(cfgDir, 'added-modules.json'), JSON.stringify(mods));
    if (fs.existsSync(path.join(cfgDir, '.git'))) {
      execFileSync('git', ['-c', 'user.name=fake', '-c', 'user.email=f@t', 'add', '.'], { cwd: cfgDir, stdio: 'ignore' });
      execFileSync('git', ['-c', 'user.name=fake', '-c', 'user.email=f@t', 'commit', '-qm', 'add modules'], { cwd: cfgDir, stdio: 'ignore' });
    }
    process.stdout.write('added modules\\n');
    process.exit(0);
  } else if (sub === 'create') {
    const branch = argv[1];
    const noPush = argv.includes('--no-push');
    fs.writeFileSync(path.join(wsRoot, 'create-result.json'), JSON.stringify({ branch, argv, noPush }));
    if (!noPush) fs.writeFileSync(path.join(wsRoot, 'REMOTE_BRANCH_CREATED.marker'), 'simulated remote branch created');
    process.stdout.write('created ' + branch + '\\n');
    process.exit(0);
  } else if (sub === 'merge') {
    if (argv.includes('--continue')) {
      fs.writeFileSync(path.join(wsRoot, 'merge-continued.json'), JSON.stringify({ argv }));
      process.stdout.write('merge continued\\n');
      process.exit(0);
    }
    if (argv.includes('conflict-branch')) {
      fs.writeFileSync(path.join(wsRoot, 'merge-conflict.txt'), 'CONFLICT marker file');
      process.stderr.write('CONFLICT (content): Merge conflict in src/calc.js\\n');
      process.exit(1);
    }
    const cfgDir = path.join(wsRoot, 'config', 'branch');
    if (fs.existsSync(path.join(cfgDir, '.git'))) {
      execFileSync('git', ['-c', 'user.name=fake', '-c', 'user.email=f@t', 'commit', '--allow-empty', '-qm', 'ftc merge config branch update'], { cwd: cfgDir, stdio: 'ignore' });
    }
    process.stdout.write('merged\\n');
    process.exit(0);
  }
  process.stdout.write('ok\\n');
  process.exit(0);
}
`;
  fs.writeFileSync(bin, src, { mode: 0o755 });
  fs.chmodSync(bin, 0o755);
  return { bin, callLog, helpFile };
}

function initGitRepo(dir: string, withRemoteRef = false): string {
  fs.mkdirSync(dir, { recursive: true });
  git(dir, ['init', '-q', '-b', 'main']);
  fs.writeFileSync(path.join(dir, 'README.md'), 'hello\n');
  git(dir, ['add', '.']);
  git(dir, ['commit', '-qm', 'init']);
  if (withRemoteRef) git(dir, ['update-ref', 'refs/remotes/origin/main', 'HEAD']);
  return git(dir, ['rev-parse', 'HEAD']);
}

function makeFtcSlot(slotDir: string, withCfgBranch = false): void {
  initGitRepo(slotDir, true);
  fs.writeFileSync(path.join(slotDir, '.futuclient-root'), 'root marker\n');
  fs.writeFileSync(path.join(slotDir, '.gitignore'), 'Pods/\nbuild/\n');
  git(slotDir, ['add', '.gitignore']);
  git(slotDir, ['commit', '-qm', 'add gitignore']);
  git(slotDir, ['update-ref', 'refs/remotes/origin/main', 'HEAD']);
  if (withCfgBranch) {
    const cfg = path.join(slotDir, 'config', 'branch');
    initGitRepo(cfg, true);
  }
}

async function setupFtcEnv(opts: { helpOverride?: Partial<typeof DEFAULT_HELP>; cas?: unknown } = {}) {
  const dir = makeTmp('wb-ftc-env-');
  const db = openDatabase(path.join(dir, 'wb.db'));
  runMigrations(db);
  dbs.push(db);
  const fake = makeFakeFtc(dir, opts.helpOverride ?? {});
  const cas = opts.cas ?? await openArtifactStore({ casRoot: path.join(dir, 'cas'), db });
  const adapter = new FtcWorkspaceAdapter({ db, ftcBin: fake.bin, stateDir: path.join(dir, 'state'), cas: cas as never });
  const lc = new LeaseCoordinator({ db, hostLockDir: path.join(dir, 'hl') });
  const broker = new DirectoryPoolBroker(db, cas as never, lc, { stateDir: path.join(dir, 'broker-state') });
  return { dir, db, adapter, fake, cas: cas as Awaited<ReturnType<typeof openArtifactStore>>, broker, lc };
}

function readCalls(callLog: string): Array<Record<string, unknown>> {
  if (!fs.existsSync(callLog)) return [];
  return fs.readFileSync(callLog, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l) as Record<string, unknown>);
}

describe('ftc help cache and environment / forbidden flag guards', () => {
  it('probes only read-only --help, caches by realpath+mtime, and parses exact option sets', async () => {
    const dir = makeTmp('wb-ftc-help-');
    const { bin } = makeFakeFtc(dir);
    let calls = 0;
    const runner: FtcSpawnRunner = (prog, args, opts: FtcRunnerOptions) => {
      calls += 1;
      expect(opts.timeoutMs).toBe(20_000);
      expect(opts.env.FTC_PLAIN).toBe('1');
      return defaultFtcSpawnRunner(prog, args, opts);
    };
    const c1 = await probeFtcCapabilities({ ftcBin: bin, workspaceRoot: dir, runner });
    expect(calls).toBe(5);
    expect(c1.helpTextSha256).toMatch(/^[0-9a-f]{64}$/);
    expect(c1.supportsNoPush).toBe(true);
    expect(c1.createSupportsNoPush).toBe(true);
    expect(c1.supportsAll).toBe(true);
    expect(c1.localOnlyFlag).toBe('--local-only');
    expect(c1.switchFlagHints).toContain('--all');

    const c2 = await probeFtcCapabilities({ ftcBin: bin, workspaceRoot: dir, runner });
    expect(c2.cached).toBe(true);
    expect(calls).toBe(5); // cache hit -> 0 extra process spawns

    // mtime bump invalidates cache
    const future = new Date(Date.now() + 60_000);
    fs.utimesSync(bin, future, future);
    const c3 = await probeFtcCapabilities({ ftcBin: bin, workspaceRoot: dir, runner });
    expect(c3.cached).toBe(false);
    expect(calls).toBe(10);

    // Custom help lacking --no-push and --all -> flags not advertised
    const noPushHelp = { create: 'Usage: ftc create <branch>\n', switch: 'Usage: ftc switch <b>\n' };
    const f2 = makeFakeFtc(makeTmp('wb-ftc-help2-'), noPushHelp);
    const cap2 = await probeFtcCapabilities({ ftcBin: f2.bin, workspaceRoot: dir });
    expect(cap2.createSupportsNoPush).toBe(false);
    expect(cap2.supportsAll).toBe(false);
  });

  it('buildFtcEnv enforces FTC_WORKSPACE_ROOT priority, FTC_PLAIN=1, removes FTC_CLI_ROOT and CI, and never passes forbidden wrapper flags', async () => {
    const slot = makeTmp('fake-FutuClient1-slot');
    makeFtcSlot(slot);
    const sub = path.join(slot, 'android', 'trader');
    fs.mkdirSync(sub, { recursive: true });
    const stateDir = makeTmp('wb-ftc-state-');

    const env = buildFtcEnv(slot, { stateDir, slotId: 's1', baseEnv: { PATH: process.env.PATH || '', HOME: stateDir, FTC_CLI_ROOT: '/bad/cli', CI: 'true', FTC_WORKSPACE_ROOT: '/wrong' } });
    expect(env.FTC_WORKSPACE_ROOT).toBe(path.resolve(slot));
    expect(env.FTC_PLAIN).toBe('1');
    expect(env.FTC_CLI_ROOT).toBeUndefined();
    expect(env.CI).toBeUndefined();
    expect(env.GIT_TERMINAL_PROMPT).toBe('0');
    expect(env.FTC_AGENT_SESSION_ROOT!.startsWith(path.resolve(stateDir))).toBe(true);

    const { adapter, fake } = await setupFtcEnv({});
    const r = await adapter.runFtc(['status', '--json'], { slotDir: slot, cwd: sub, timeoutMs: 5_000 });
    expect(r.exitCode).toBe(0);
    const calls = readCalls(fake.callLog).filter((c) => !(c.argv as string[]).includes('--help'));
    expect(calls).toHaveLength(1);
    const c0 = calls[0]!;
    expect(c0.cwd).toBe(fs.realpathSync.native(sub));
    expect((c0.env as Record<string, unknown>).FTC_WORKSPACE_ROOT).toBe(path.resolve(slot));
    expect((c0.env as Record<string, unknown>).FTC_PLAIN).toBe('1');
    expect((c0.env as Record<string, unknown>).FTC_CLI_ROOT).toBeNull();
    expect((c0.env as Record<string, unknown>).CI).toBeNull();
    expect(c0.stdinIsTTY).toBe(false);

    // Forbidden wrapper flags rejected before any spawn with POLICY_DENIED + forbidden_ftc_flag
    const nonHelp = () => readCalls(fake.callLog).filter((c) => !(c.argv as string[]).includes('--help') && !(c.argv as string[]).includes('--wrapper-help') && !(c.argv as string[]).includes('--version'));
    const nonHelpBefore = nonHelp().length;
    for (const badFlag of ['-W', '--worktree', '--last-worktree', '-L', '--cli-latest', '-S', '--sandbox', '--lab', '-A']) {
      await expect(adapter.runFtc(['switch', 'main', badFlag], { slotDir: slot })).rejects.toMatchObject({
        code: 'POLICY_DENIED',
        reasonCode: 'forbidden_ftc_flag',
      });
      // Also via moduleArgs in prepareBaseline
      await expect(adapter.prepareBaseline(slot, { kind: 'ftc', entryBranch: 'main', moduleArgs: [badFlag] }, {})).rejects.toMatchObject({
        code: 'POLICY_DENIED',
        reasonCode: 'forbidden_ftc_flag',
      });
    }
    expect(() => assertNoForbiddenFtcFlags(['create', 'x', '--worktree=/tmp/x'])).toThrow();
    const nonHelpAfter = nonHelp().length;
    expect(nonHelpAfter).toBe(nonHelpBefore); // 0 extra fake ftc spawns for rejected flags

    // ftc push and ftc config personal write hard blocked
    await expect(adapter.runFtc(['push', 'origin'], { slotDir: slot })).rejects.toMatchObject({ code: 'POLICY_DENIED' });
    await expect(adapter.runFtc(['config', 'set', 'foo', 'bar'], { slotDir: slot })).rejects.toMatchObject({
      code: 'POLICY_DENIED',
      reasonCode: 'ftc_personal_config_write_denied',
    });
    const nonHelpFinal = nonHelp().length;
    expect(nonHelpFinal).toBe(nonHelpBefore);
  });

  it('pending auto_stash: non-interactive query completes in <2s while control without FTC_PLAIN hangs; default mutating precheck throws pending_auto_stash and quarantines slot', async () => {
    const { broker, adapter, fake } = await setupFtcEnv({});
    const parent = makeTmp('wb-ftc-pool-');
    const slotDir = path.join(parent, 'F1');
    makeFtcSlot(slotDir);
    const imp = broker.importPool({ projectKey: 'ftc-p', parentDir: parent, ownership: 'borrowed', slotDirs: ['F1'] });
    await broker.admit(imp.slots[0]!.id, { confirmDirtyBaseline: true });
    const acq = await broker.acquireForTask({ taskId: 'ftc-task', projectKey: 'ftc-p', selector: { ownership: 'borrowed' } as never });

    // Seed non-empty .ftc/auto_stash and .ftc/locks/build-workspace.lock
    const autoStashDir = path.join(slotDir, '.ftc', 'auto_stash');
    fs.mkdirSync(autoStashDir, { recursive: true });
    fs.writeFileSync(path.join(autoStashDir, 'stash-001.json'), '{"stash":"abc"}\n');
    const lockFile = path.join(slotDir, '.ftc', 'locks', 'build-workspace.lock');
    fs.mkdirSync(path.dirname(lockFile), { recursive: true });
    fs.writeFileSync(lockFile, '');
    const lockInodeBefore = fs.lstatSync(lockFile).ino;

    // Spawn external python3 process holding non-blocking flock on build-workspace.lock
    const py = spawn('python3', ['-c', 'import fcntl,sys,time\nf=open(sys.argv[1],"r+")\nfcntl.flock(f.fileno(), fcntl.LOCK_EX)\nprint("LOCKED", flush=True)\ntime.sleep(30)\n', lockFile], { stdio: ['ignore', 'pipe', 'ignore'] });
    children.push(py);
    await new Promise<void>((resolve) => py.stdout?.once('data', () => resolve()));

    // External build lock detected as busy via non-blocking flock probe
    expect(await probeFtcBuildLockAvailable(slotDir)).toBe(false);

    // 1. Control run without FTC_PLAIN hangs (proves fake script really simulates interactive hang)
    const tCtrl = Date.now();
    const ctrl = await new Promise<{ ms: number; out: string }>((resolve) => {
      const c = spawn(adapter.ftcBin, ['switch', 'main'], { cwd: slotDir, env: { ...process.env, FTC_PLAIN: '', FTC_WORKSPACE_ROOT: slotDir }, stdio: ['ignore', 'pipe', 'pipe'] });
      let out = '';
      c.stdout?.on('data', (d) => { out += String(d); });
      setTimeout(() => {
        try { c.kill('SIGKILL'); } catch {}
      }, 1_200);
      c.on('close', () => resolve({ ms: Date.now() - tCtrl, out }));
    });
    expect(ctrl.out).toContain('Please select auto_stash');
    expect(ctrl.ms).toBeGreaterThanOrEqual(1_000);

    // 2. Adapter read-only query completes fast (<2s) via FTC_PLAIN=1 stdin ignore, without deleting lock file
    const tQ = Date.now();
    const q = await adapter.query(slotDir, 'status');
    expect(Date.now() - tQ).toBeLessThan(2_000);
    expect(q.ok).toBe(true);
    expect(fs.lstatSync(lockFile).ino).toBe(lockInodeBefore);

    // 3. Default mutating workflow precheck intercepts pending_auto_stash (<2s), 0 switch calls spawned, slot quarantined
    const switchCallsBefore = readCalls(fake.callLog).filter((c) => (c.argv as string[])[0] === 'switch' && !(c.argv as string[]).includes('--help')).length;
    const tPre = Date.now();
    await expect(adapter.prepareBaseline(slotDir, { kind: 'ftc', entryBranch: 'feat/x' }, { leaseHandle: { assertValid: async () => {} } })).rejects.toMatchObject({
      code: 'INFRA_ERROR',
      reasonCode: 'pending_auto_stash',
    });
    expect(Date.now() - tPre).toBeLessThan(2_000);
    const switchCallsAfter = readCalls(fake.callLog).filter((c) => (c.argv as string[])[0] === 'switch' && !(c.argv as string[]).includes('--help')).length;
    expect(switchCallsAfter).toBe(switchCallsBefore);
    expect(broker.getSlot(acq.slotId).state).toBe('quarantined');
    expect(fs.lstatSync(lockFile).ino).toBe(lockInodeBefore); // lock inode never changed or deleted

    try { py.kill('SIGKILL'); } catch {}
  }, 20_000);
});

describe('FtcWorkspaceAdapter workflows authorization, backup and conflicts', () => {
  it('addModules requires publish auth unless localOnly flag confirmed; never uses create to add modules', async () => {
    const { adapter, fake } = await setupFtcEnv({});
    const slot = path.join(makeTmp('wb-ftc-ws-'), 'slotA');
    makeFtcSlot(slot, true);

    const addCalls = () => readCalls(fake.callLog).filter((c) => (c.argv as string[])[0] === 'add' && !(c.argv as string[]).includes('--help'));

    await expect(adapter.addModules(slot, ['modA'], { remoteWrites: 'local-only' })).resolves.toMatchObject({ ok: true });
    expect((addCalls().pop()!.argv as string[])).toContain('--local-only');

    await expect(adapter.addModules(slot, ['modB'], {})).rejects.toMatchObject({
      code: 'POLICY_DENIED',
      reasonCode: 'remote_publish_unauthorized',
    });
    expect(addCalls()).toHaveLength(1); // unauthorized add did not spawn

    const okAdd = await adapter.addModules(slot, ['modB'], { allowRemoteConfigPublish: true, remoteWrites: 'task-authorized' });
    expect(okAdd.ok).toBe(true);
    expect((addCalls().pop()!.argv as string[])[0]).toBe('add');
  });

  it('createRequirement full-scope protection and remoteWrites/local-only help --no-push matrix', async () => {
    // With --no-push supported in create help
    const { adapter, fake } = await setupFtcEnv({});
    const slot = path.join(makeTmp('wb-ftc-cr-'), 'slotC');
    makeFtcSlot(slot, true);

    const createCalls = () => readCalls(fake.callLog).filter((c) => (c.argv as string[])[0] === 'create' && !(c.argv as string[]).includes('--help'));

    // Misusing create as add-modules -> rejected before spawn
    await expect(adapter.createRequirement(slot, { branch: 'feat/x', modules: ['m1'], purpose: 'add-modules' }, { allowRemoteBranchCreate: true })).rejects.toMatchObject({ code: 'POLICY_DENIED' });
    await expect(adapter.createRequirement(slot, { branch: 'feat/x', modules: ['m1'] }, { allowRemoteBranchCreate: true })).rejects.toMatchObject({ code: 'POLICY_DENIED' });
    expect(createCalls()).toHaveLength(0);

    // local-only with supportsNoPush -> --no-push appended and no remote marker
    const r1 = await adapter.createRequirement(slot, { branch: 'feat/local', fullScopeModules: ['m1', 'm2'], fullScope: true }, { remoteWrites: 'local-only' });
    expect(r1.ok).toBe(true);
    expect(r1.argv).toContain('--no-push');
    expect(fs.existsSync(path.join(slot, 'REMOTE_BRANCH_CREATED.marker'))).toBe(false);

    // Unauthorized remote create -> POLICY_DENIED, no spawn
    await expect(adapter.createRequirement(slot, { branch: 'feat/remote', fullScopeModules: ['m1'] }, {})).rejects.toMatchObject({
      code: 'POLICY_DENIED',
      reasonCode: 'remote_publish_unauthorized',
    });
    expect(createCalls()).toHaveLength(1);

    // Authorized remote create -> no --no-push, remote marker written
    fs.rmSync(path.join(slot, 'REMOTE_BRANCH_CREATED.marker'), { force: true });
    const r3 = await adapter.createRequirement(slot, { branch: 'feat/remote', fullScopeModules: ['m1'] }, { remoteWrites: 'task-authorized', allowRemoteBranchCreate: true });
    expect(r3.ok).toBe(true);
    expect(r3.argv).not.toContain('--no-push');
    expect(fs.existsSync(path.join(slot, 'REMOTE_BRANCH_CREATED.marker'))).toBe(true);

    // local-only WITHOUT --no-push in create help -> refuse instead of hard-running remote side effects
    const envNoPushMissing = await setupFtcEnv({ helpOverride: { create: 'Usage: ftc create <branch>\n' } });
    const slot2 = path.join(envNoPushMissing.dir, 's2');
    makeFtcSlot(slot2);
    await expect(envNoPushMissing.adapter.createRequirement(slot2, { branch: 'feat/np', fullScopeModules: ['m1'] }, { remoteWrites: 'local-only' })).rejects.toMatchObject({
      code: 'POLICY_DENIED',
      reasonCode: 'remote_publish_unauthorized',
    });
    expect(createCalls()).toHaveLength(2); // only r1 and r3 ran create in first env
    expect(readCalls(envNoPushMissing.fake.callLog).filter((c) => (c.argv as string[])[0] === 'create' && !(c.argv as string[]).includes('--help'))).toHaveLength(0);
  });

  it('switch merges help flag verification & pre-switch bundle backup recovers unpushed config/branch commit; merge conflicts preserve scene and never auto --force', async () => {
    const { adapter, fake, cas, broker, db } = await setupFtcEnv({});
    const parent = makeTmp('wb-ftc-merge-parent-');
    const slot = path.join(parent, 'mslot');
    makeFtcSlot(slot, true);
    const cfgRepo = path.join(slot, 'config', 'branch');
    const cfgBase = git(cfgRepo, ['rev-parse', 'refs/remotes/origin/main']);

    // Put an unpushed commit on config/branch BEFORE merge
    fs.writeFileSync(path.join(cfgRepo, 'pre-existing.txt'), 'pre merge unpushed\n');
    git(cfgRepo, ['add', '.']);
    git(cfgRepo, ['commit', '-qm', 'pre-existing unpushed config commit']);
    const preUnpushedSha = git(cfgRepo, ['rev-parse', 'HEAD']);

    const imp = broker.importPool({ projectKey: 'mrg-proj', parentDir: parent, ownership: 'dedicated', slotDirs: ['mslot'] });
    // admit with confirmDirtyBaseline? config/branch has unpushed commit on remote-ref repo -> admit keeps pending unless confirm -> use confirmDirtyBaseline true (baseline treeHash clean since commit clean worktree)
    await broker.admit(imp.slots[0]!.id, { confirmDirtyBaseline: true });

    // switch before merge: creates pre-switch backup and switch succeeds
    const sw = await adapter.prepareBaseline(slot, { kind: 'ftc', entryBranch: 'release/stable', scope: 'registered' }, { remoteWrites: 'local-only' });
    expect(sw.ok).toBe(true);
    expect(sw.switched).toBe(true);
    expect(sw.argv).toContain('--all');
    expect(fs.existsSync(String(sw.backupManifestPath))).toBe(true);
    const swCall = readCalls(fake.callLog).filter((c) => (c.argv as string[])[0] === 'switch').pop()!;
    expect(swCall.argv).toEqual(['switch', 'release/stable', '--all']);
    expect((swCall.env as Record<string, unknown>).FTC_WORKSPACE_ROOT).toBe(path.resolve(slot));

    // merge creates additional unpushed commit on config/branch and exit 0
    const m1 = await adapter.mergeUpstream(slot, { source: 'develop' }, { remoteWrites: 'local-only' });
    expect(m1.ok).toBe(true);
    expect((m1.argv as string[])).not.toContain('--force');
    expect(fs.existsSync(path.join(cfgRepo, 'pre-existing.txt'))).toBe(true);

    // Verify pre-merge backup bundle captured unpushed config/branch commits and is fetchable into base-prerequisite repo
    const m1ManifestPath = String(m1.backupManifestPath);
    const manifestOnDisk = JSON.parse(fs.readFileSync(m1ManifestPath, 'utf8')) as { repos: Array<{ relPath: string; needsBundle: boolean; bundleSha256?: string }> };
    const cfgEntry = manifestOnDisk.repos.find((r) => r.relPath === 'config/branch');
    expect(cfgEntry).toBeDefined();
    expect(cfgEntry!.needsBundle).toBe(true);
    expect(cfgEntry!.bundleSha256).toBeTruthy();

    const bundleBuf = await readCasBytes(cas, cfgEntry!.bundleSha256!);
    const bDir = makeTmp('wb-ftc-bundle-chk-');
    const bundlePath = path.join(bDir, 'cfg.bundle');
    fs.writeFileSync(bundlePath, bundleBuf);
    const fresh = path.join(bDir, 'fresh');
    initGitRepo(fresh);
    git(fresh, ['fetch', '-q', cfgRepo, 'refs/remotes/origin/main']);
    expect(git(fresh, ['cat-file', '-t', cfgBase])).toBe('commit');
    expect(git(fresh, ['cat-file', '-t', preUnpushedSha], true)).toBe(''); // unpushed commit absent before bundle fetch
    execFileSync('git', ['bundle', 'verify', bundlePath], { cwd: fresh, stdio: 'pipe' });
    git(fresh, ['fetch', bundlePath, 'HEAD']);
    expect(git(fresh, ['rev-parse', 'FETCH_HEAD'])).toBe(preUnpushedSha); // pre-merge HEAD recovered via incremental bundle

    // Merge conflict: preserve scene, structured conflict repos, Gate suggested, never --force or clean
    const mConflict = await adapter.mergeUpstream(slot, { source: 'conflict-branch' }, { remoteWrites: 'local-only' });
    expect(mConflict.ok).toBe(false);
    expect(mConflict.reasonCode).toBe('merge_conflict_needs_human');
    expect(Array.isArray(mConflict.conflictRepos) && (mConflict.conflictRepos as unknown[]).length).toBeGreaterThan(0);
    expect(mConflict.keepScene).toBe(true);
    expect(mConflict.gateSuggested).toBe(true);
    expect(mConflict.argv as string[]).not.toContain('--force');
    expect(fs.existsSync(path.join(slot, 'merge-conflict.txt'))).toBe(true); // conflict scene file left intact

    // Explicit --force without auth.force rejected before spawn
    await expect(adapter.mergeUpstream(slot, { source: 'develop', extraArgs: ['--force'] }, { remoteWrites: 'local-only' })).rejects.toMatchObject({ code: 'POLICY_DENIED' });

    // continueMerge only when advertised, and never re-supplies source
    const cm = await adapter.continueMerge(slot, {});
    expect(cm.ok).toBe(true);
    expect(cm.argv).toEqual(['merge', '--continue']);

    // Without --continue in help, continueMerge rejects rather than restarting with source
    const envNoCont = await setupFtcEnv({ helpOverride: { merge: 'Usage: ftc merge <source>\n' } });
    const slotNc = path.join(envNoCont.dir, 'slot-nc');
    makeFtcSlot(slotNc);
    await expect(envNoCont.adapter.continueMerge(slotNc, {})).rejects.toMatchObject({ reasonCode: 'ftc_flag_unsupported' });
    void db;
  });
});
