import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync, spawn } from 'node:child_process';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { openArtifactStore } from '@wb/artifacts/cas';
import { LeaseCoordinator } from '../src/pool/lease-coordinator.js';
import { closeAllHostLockConnections } from '../src/pool/host-lock.js';
import { DirectoryPoolBroker } from '../src/pool/directory-pool-broker.js';
import { ScriptBootstrapAdapter } from '../src/pool/script-bootstrap.js';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];
const procs: number[] = [];

afterEach(() => {
  for (const pid of procs.splice(0)) {
    try { process.kill(pid, 'SIGKILL'); } catch {}
  }
  closeAllHostLockConnections();
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 }); } catch {}
  }
});

function makeTmp(prefix = 'wb-script-bs-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  dirs.push(d);
  return d;
}

function git(cwd: string, args: string[]): string {
  return execFileSync('git', ['-c', 'user.name=BS Test', '-c', 'user.email=bs@test.local', '-c', 'core.hooksPath=/dev/null', ...args], {
    cwd,
    encoding: 'utf8',
    timeout: 20_000,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { PATH: process.env.PATH || '/usr/bin:/bin', HOME: cwd, GIT_CONFIG_NOSYSTEM: '1', GIT_TERMINAL_PROMPT: '0', LC_ALL: 'C' },
  }).trim();
}

function isPidAlive(pid: number): boolean {
  try { process.kill(pid, 0); return true; } catch (e) { return Boolean(e && (e as NodeJS.ErrnoException).code === 'EPERM'); }
}

function initRepo(dir: string): string {
  fs.mkdirSync(dir, { recursive: true });
  git(dir, ['init', '-q', '-b', 'main']);
  fs.writeFileSync(path.join(dir, 'base.txt'), 'base\n');
  git(dir, ['add', '.']);
  git(dir, ['commit', '-qm', 'base']);
  return git(dir, ['rev-parse', 'HEAD']);
}

function writeExecutableScript(dir: string, name: string, body: string): string {
  const p = path.join(dir, name);
  fs.writeFileSync(p, `#!/usr/bin/env node\n${body}\n`, { mode: 0o755 });
  fs.chmodSync(p, 0o755);
  return p;
}

async function setupBsEnv(opts: { allowedExternalScripts?: string[]; killGraceMs?: number; baseEnv?: Record<string, string> } = {}) {
  const dir = makeTmp('wb-bs-env-');
  const db = openDatabase(path.join(dir, 'wb.db'));
  runMigrations(db);
  dbs.push(db);
  const cas = await openArtifactStore({ casRoot: path.join(dir, 'cas'), db });
  const lc = new LeaseCoordinator({ db, hostLockDir: path.join(dir, 'hl') });
  const broker = new DirectoryPoolBroker(db, cas, lc, { stateDir: path.join(dir, 'broker-state') });
  const adapter = new ScriptBootstrapAdapter({
    db,
    stateDir: path.join(dir, 'bs-state'),
    ...(opts.allowedExternalScripts !== undefined ? { allowedExternalScripts: opts.allowedExternalScripts } : {}),
    ...(opts.killGraceMs !== undefined ? { killGraceMs: opts.killGraceMs } : {}),
    ...(opts.baseEnv !== undefined ? { baseEnv: opts.baseEnv } : {}),
  });
  return { dir, db, cas, lc, broker, adapter };
}

describe('ScriptBootstrapAdapter sandbox & pre-execution guards', () => {
  it('sha256 mismatch rejects with POLICY_DENIED script_sha256_mismatch before spawn (script never executes, no managed_processes row)', async () => {
    const { adapter, db } = await setupBsEnv();
    const slot = makeTmp('wb-bs-sha-slot-');
    initRepo(slot);
    const marker = path.join(slot, 'should-not-exist.flag');
    writeExecutableScript(slot, 'build.mjs', `import fs from 'node:fs'; fs.writeFileSync(${JSON.stringify(marker)}, 'ran');`);

    await expect(
      adapter.runBootstrapScript(slot, { kind: 'script', argv: ['./build.mjs'], sha256: '0'.repeat(64), timeoutMs: 5_000 } as never),
    ).rejects.toMatchObject({ code: 'POLICY_DENIED', reasonCode: 'script_sha256_mismatch' });

    expect(fs.existsSync(marker)).toBe(false);
    expect(Number((db.prepare('SELECT COUNT(*) AS c FROM managed_processes').get() as { c: number }).c)).toBe(0);

    // Correct sha256 passes (script creates .futuclient-root so post-check passes)
    const okScript = writeExecutableScript(slot, 'ok.mjs', `
      import fs from 'node:fs';
      fs.writeFileSync('.futuclient-root', 'root');
      fs.writeFileSync(${JSON.stringify(marker)}, 'ran-ok');
    `);
    const okSha = crypto.createHash('sha256').update(fs.readFileSync(okScript)).digest('hex');
    const res = await adapter.runBootstrapScript(slot, { kind: 'script', argv: ['./ok.mjs'], sha256: okSha, timeoutMs: 10_000 });
    expect(res.ok).toBe(true);
    expect(fs.existsSync(marker)).toBe(true);
  });

  it('rejects shell -c wrapping, relative symlink escape outside slot, and non-whitelisted absolute script', async () => {
    const { adapter } = await setupBsEnv();
    const slot = makeTmp('wb-bs-path-slot-');
    initRepo(slot);
    fs.writeFileSync(path.join(slot, '.futuclient-root'), 'm\n');

    const outsideDir = makeTmp('wb-bs-outside-');
    const outsideScript = writeExecutableScript(outsideDir, 'outside.mjs', `import fs from 'node:fs'; fs.writeFileSync(${JSON.stringify(path.join(slot, 'escaped.flag'))}, '1');`);
    fs.symlinkSync(outsideScript, path.join(slot, 'evil-link.mjs'));

    // shell -c forbidden (schema and runtime both guard)
    await expect(adapter.runBootstrapScript(slot, { kind: 'script', argv: ['sh', '-c', 'echo hi'], timeoutMs: 5_000 } as never)).rejects.toMatchObject({
      code: 'POLICY_DENIED',
      reasonCode: 'forbidden_shell_wrap',
    });
    // Runtime re-check with non-sh binary name wrapping bash flags or bash argv
    await expect(adapter.runBootstrapScript(slot, { kind: 'script', argv: ['bash', '-c', 'echo hi'], timeoutMs: 5_000 } as never)).rejects.toBeTruthy();

    // Symlink inside slot resolving outside slot -> script_path_outside_slot, POLICY_DENIED
    await expect(adapter.runBootstrapScript(slot, { kind: 'script', argv: ['./evil-link.mjs'], timeoutMs: 5_000 } as never)).rejects.toMatchObject({
      code: 'POLICY_DENIED',
      reasonCode: 'script_path_outside_slot',
    });
    expect(fs.existsSync(path.join(slot, 'escaped.flag'))).toBe(false);

    // Relative .. escape
    const outsideScript2 = path.join(path.dirname(slot), 'outside2.mjs');
    writeExecutableScript(path.dirname(slot), 'outside2.mjs', '');
    void outsideScript2;
    await expect(adapter.runBootstrapScript(slot, { kind: 'script', argv: ['../outside2.mjs'], timeoutMs: 5_000 } as never)).rejects.toMatchObject({
      code: 'POLICY_DENIED',
      reasonCode: 'script_path_outside_slot',
    });

    // Absolute external script without whitelist -> script_path_not_allowed
    await expect(adapter.runBootstrapScript(slot, { kind: 'script', argv: [outsideScript], timeoutMs: 5_000 } as never)).rejects.toMatchObject({
      code: 'POLICY_DENIED',
      reasonCode: 'script_path_not_allowed',
    });

    // Absolute external script WITH whitelist -> allowed and runs
    const okExternal = writeExecutableScript(outsideDir, 'allowed-ext.mjs', `
      import fs from 'node:fs';
      fs.writeFileSync('.futuclient-root', 'root');
      fs.writeFileSync('external-ran.txt', 'ok');
    `);
    const { adapter: adapterWithAllow } = await setupBsEnv({ allowedExternalScripts: [okExternal] });
    const r = await adapterWithAllow.runBootstrapScript(slot, { kind: 'script', argv: [okExternal], timeoutMs: 10_000 } as never);
    expect(r.ok).toBe(true);
    expect(fs.existsSync(path.join(slot, 'external-ran.txt'))).toBe(true);
  });

  it('strict env allowlist (PATH/HOME/USER/LANG/TMPDIR only + allowlisted vars + GIT_TERMINAL_PROMPT/FTC_PLAIN; SSH_AUTH_SOCK only when task-authorized)', async () => {
    const baseEnv: Record<string, string> = {
      PATH: process.env.PATH || '/usr/bin:/bin',
      HOME: makeTmp('wb-bs-home-'),
      USER: 'bsuser',
      LANG: 'C.UTF-8',
      TMPDIR: os.tmpdir(),
      SSH_AUTH_SOCK: '/tmp/fake-agent.sock',
      WB_FAKE_SECRET_SENTINEL: 'super-secret-value-should-never-leak',
      ALLOWED_EXTRA_VAR: 'allowed-value-123',
    };
    const { adapter } = await setupBsEnv({ baseEnv });
    const slot = makeTmp('wb-bs-env-slot-');
    initRepo(slot);

    const outFile = path.join(slot, 'env-dump.json');
    writeExecutableScript(slot, 'dump-env.mjs', `
      import fs from 'node:fs';
      fs.writeFileSync(${JSON.stringify(outFile)}, JSON.stringify({ cwd: process.cwd(), keys: Object.keys(process.env).sort(), env: process.env }));
      fs.writeFileSync('.futuclient-root', 'm');
    `);

    const r1 = await adapter.runBootstrapScript(slot, { kind: 'script', argv: ['./dump-env.mjs'], envAllowlist: ['ALLOWED_EXTRA_VAR'], remoteWrites: 'local-only', timeoutMs: 10_000 });
    expect(r1.ok).toBe(true);
    const dump1 = JSON.parse(fs.readFileSync(outFile, 'utf8')) as { cwd: string; env: Record<string, string>; keys: string[] };
    expect(dump1.cwd).toBe(fs.realpathSync.native(slot));
    expect(dump1.env.WB_FAKE_SECRET_SENTINEL).toBeUndefined();
    expect(dump1.env.ALLOWED_EXTRA_VAR).toBe('allowed-value-123');
    expect(dump1.env.GIT_TERMINAL_PROMPT).toBe('0');
    expect(dump1.env.FTC_PLAIN).toBe('1');
    expect(dump1.env.SSH_AUTH_SOCK).toBeUndefined();
    // Every key in child env is within documented allowlist
    const allowedKeys = new Set(['PATH', 'HOME', 'USER', 'LANG', 'TMPDIR', 'ALLOWED_EXTRA_VAR', 'GIT_TERMINAL_PROMPT', 'FTC_PLAIN', '__CF_USER_TEXT_ENCODING']);
    for (const k of dump1.keys) expect(allowedKeys.has(k), `env key '${k}' in strict allowlist`).toBe(true);

    const r2 = await adapter.runBootstrapScript(slot, { kind: 'script', argv: ['./dump-env.mjs'], remoteWrites: 'task-authorized', timeoutMs: 10_000 });
    expect(r2.ok).toBe(true);
    const dump2 = JSON.parse(fs.readFileSync(outFile, 'utf8')) as { env: Record<string, string> };
    expect(dump2.env.SSH_AUTH_SOCK).toBe('/tmp/fake-agent.sock');
    expect(dump2.env.WB_FAKE_SECRET_SENTINEL).toBeUndefined(); // not in envAllowlist -> still excluded even in task-authorized
    expect(dump2.env.ALLOWED_EXTRA_VAR).toBeUndefined();
  });
});

describe('ScriptBootstrapAdapter process-group timeout, partial failure quarantine and success inventory', () => {
  it('timeout kills only bootstrap pgid (SIGTERM-ignoring leader + grandchild killed by SIGKILL after grace) while unrelated different-pgid process survives; slot quarantined and never acquired', async () => {
    const { db, broker, adapter } = await setupBsEnv({ killGraceMs: 400 });
    const parent = makeTmp('wb-bs-pool-parent-');
    const slotDir = path.join(parent, 'pullSlot');
    initRepo(slotDir);
    fs.writeFileSync(path.join(slotDir, '.futuclient-root'), 'm\n');
    git(slotDir, ['add', '.futuclient-root']);
    git(slotDir, ['commit', '-qm', 'marker']);

    const imp = broker.importPool({ projectKey: 'bs-proj', runnerId: 'local', parentDir: parent, ownership: 'dedicated', slotDirs: ['pullSlot'] });
    await broker.admit(imp.slots[0]!.id);
    const acq = await broker.acquireForTask({ taskId: 'bs-task', runnerId: 'local', projectKey: 'bs-proj' });
    expect(acq.ok).toBe(true);

    // Unrelated daemon process in its OWN different pgid (must survive bootstrap group kill)
    const unrelated = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000);'], { stdio: 'ignore', detached: true });
    procs.push(unrelated.pid!);

    const pidInfoFile = path.join(slotDir, 'pids.json');
    writeExecutableScript(slotDir, 'hang-tree.mjs', `
      import fs from 'node:fs';
      import { spawn } from 'node:child_process';
      process.on('SIGTERM', () => {});
      const gc = spawn(process.execPath, ['-e', 'process.on("SIGTERM", () => {}); setInterval(() => {}, 1000);'], { stdio: 'ignore' });
      fs.writeFileSync(${JSON.stringify(pidInfoFile)}, JSON.stringify({ leader: process.pid, grandchild: gc.pid }));
      setInterval(() => {}, 1000);
    `);

    const t0 = Date.now();
    const res = await adapter.runBootstrapScript(
      slotDir,
      { kind: 'script', argv: ['./hang-tree.mjs'], timeoutMs: 1_200, cwdRelPath: '.' } as never,
      { taskId: 'bs-task', lease: { leaseId: acq.leaseId, meta: {} } },
    );
    expect(Date.now() - t0).toBeLessThan(8_000);
    expect(res.ok).toBe(false);
    expect(res.timedOut).toBe(true);
    expect(res.quarantined).toBe(true);
    expect(res.reasonCode).toBe('bootstrap_script_failed');

    await new Promise((r) => setTimeout(r, 150));
    const pids = JSON.parse(fs.readFileSync(pidInfoFile, 'utf8')) as { leader: number; grandchild: number };
    expect(res.pgid).toBe(pids.leader);
    expect(pids.leader).toBe(res.pid);
    expect(isPidAlive(pids.leader)).toBe(false); // leader dead
    expect(isPidAlive(pids.grandchild)).toBe(false); // grandchild in same pgid dead
    expect(isPidAlive(unrelated.pid!)).toBe(true); // unrelated process survived

    // managed_processes row updated to timeout with process_start_token, and lease meta recorded pid
    const mp = db.prepare('SELECT status, ended_at, process_start_token FROM managed_processes WHERE pid = ?').get(pids.leader) as { status: string; ended_at: number | null; process_start_token: string };
    expect(mp.status).toBe('timeout');
    expect(mp.ended_at).not.toBeNull();
    expect(mp.process_start_token.length).toBeGreaterThan(0);

    // Slot quarantined & enabled=0 -> never selected by subsequent acquire
    expect(broker.getSlot(acq.slotId).state).toBe('quarantined');
    expect(broker.getSlot(acq.slotId).enabled).toBe(false);
    await expect(broker.acquireForTask({ taskId: 'after-bs-fail', projectKey: 'bs-proj', maxWaitMs: 30 })).rejects.toMatchObject({
      code: 'WORKTREE_BUSY',
      reasonCode: 'pool_exhausted',
    });
  }, 25_000);

  it('non-zero partial bootstrap failure keeps scene and quarantines slot without publishing partial modules list', async () => {
    const { db, broker, adapter } = await setupBsEnv();
    const parent = makeTmp('wb-bs-partial-parent-');
    const slotDir = path.join(parent, 'partSlot');
    initRepo(slotDir);
    const imp = broker.importPool({ projectKey: 'part-proj', runnerId: 'local', parentDir: parent, ownership: 'dedicated', slotDirs: ['partSlot'] });
    await broker.admit(imp.slots[0]!.id);
    const acq = await broker.acquireForTask({ taskId: 'part-task', runnerId: 'local', projectKey: 'part-proj' });

    const modulesBefore = broker.getSlot(acq.slotId).modules;
    writeExecutableScript(slotDir, 'partial-pull.mjs', `
      import fs from 'node:fs';
      import { execFileSync } from 'node:child_process';
      fs.writeFileSync('.futuclient-root', 'root');
      fs.mkdirSync('modules/pulled-a', { recursive: true });
      execFileSync('git', ['init', '-q', '-b', 'main', 'modules/pulled-a'], { stdio: 'ignore' });
      execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '--allow-empty', '-qm', 'a'], { cwd: 'modules/pulled-a', stdio: 'ignore' });
      process.stderr.write('network fetch failed for modules/pulled-b\\n');
      process.exit(7);
    `);

    const res = await adapter.runBootstrapScript(slotDir, { kind: 'script', argv: ['./partial-pull.mjs'], timeoutMs: 15_000 } as never, { taskId: 'part-task' });
    expect(res.ok).toBe(false);
    expect(res.exitCode).toBe(7);
    expect(res.quarantined).toBe(true);
    expect(res.reasonCode).toBe('bootstrap_script_failed');

    // Scene preserved (partial pulled-a repo still on disk, not cleaned over), slot quarantined, modules_json NOT updated to partial list
    expect(fs.existsSync(path.join(slotDir, 'modules', 'pulled-a', '.git'))).toBe(true);
    const afterSlot = broker.getSlot(acq.slotId);
    expect(afterSlot.state).toBe('quarantined');
    expect(afterSlot.modules).toEqual(modulesBefore);
    expect(fs.existsSync(res.logFilePath)).toBe(true);
    expect(res.logSha256).toMatch(/^[0-9a-f]{64}$/);

    const mpStatus = (db.prepare('SELECT status FROM managed_processes WHERE pid = ?').get(res.pid) as { status: string }).status;
    expect(mpStatus).toBe('failed');
  });

  it('exit 0 bootstrap verifies .futuclient-root and declared modules inside slot and updates modules_json; exit 0 without root marker quarantines', async () => {
    const { db, broker, adapter } = await setupBsEnv();
    const parent = makeTmp('wb-bs-ok-parent-');
    const slotDir = path.join(parent, 'okSlot');
    initRepo(slotDir);
    const imp = broker.importPool({ projectKey: 'ok-bs-proj', runnerId: 'local', parentDir: parent, ownership: 'dedicated', slotDirs: ['okSlot'] });
    await broker.admit(imp.slots[0]!.id);
    const acq = await broker.acquireForTask({ taskId: 'ok-task', runnerId: 'local', projectKey: 'ok-bs-proj' });

    writeExecutableScript(slotDir, 'good-pull.mjs', `
      import fs from 'node:fs';
      import { execFileSync } from 'node:child_process';
      fs.writeFileSync('.futuclient-root', 'root marker');
      for (const m of ['modules/android', 'modules/ios']) {
        fs.mkdirSync(m, { recursive: true });
        execFileSync('git', ['init', '-q', '-b', 'main', m], { stdio: 'ignore' });
        execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '--allow-empty', '-qm', 'init'], { cwd: m, stdio: 'ignore' });
      }
      console.log('bootstrap pulled modules done');
    `);

    const res = await adapter.runBootstrapScript(
      slotDir,
      { kind: 'script', argv: ['./good-pull.mjs'], timeoutMs: 20_000, cwdRelPath: '.' } as never,
      { taskId: 'ok-task', expectedModules: ['modules/android', 'modules/ios'] },
    );
    expect(res.ok).toBe(true);
    expect(res.quarantined).toBe(false);
    expect(res.modules).toContain('modules/android');
    expect(res.modules).toContain('modules/ios');
    const updatedModules = JSON.parse((db.prepare('SELECT modules_json FROM pool_slots WHERE id = ?').get(acq.slotId) as { modules_json: string }).modules_json) as string[];
    expect(updatedModules).toContain('modules/android');
    expect(updatedModules).toContain('modules/ios');
    expect(res.logSha256).toBe(crypto.createHash('sha256').update(fs.readFileSync(res.logFilePath)).digest('hex'));

    // Exit 0 without .futuclient-root verification failure -> quarantine
    const parent2 = makeTmp('wb-bs-no-marker-parent-');
    const slot2 = path.join(parent2, 'noMarkSlot');
    initRepo(slot2);
    const imp2 = broker.importPool({ projectKey: 'nomark-proj', runnerId: 'local', parentDir: parent2, ownership: 'dedicated', slotDirs: ['noMarkSlot'] });
    await broker.admit(imp2.slots[0]!.id);
    await broker.acquireForTask({ taskId: 'nomark-task', projectKey: 'nomark-proj' });
    writeExecutableScript(slot2, 'no-marker.mjs', `process.exit(0);`);
    const rBad = await adapter.runBootstrapScript(slot2, { kind: 'script', argv: ['./no-marker.mjs'], timeoutMs: 10_000 } as never, { taskId: 'nomark-task' });
    expect(rBad.ok).toBe(false);
    expect(rBad.quarantined).toBe(true);
    expect(rBad.reasonCode).toBe('bootstrap_script_failed');
    expect(broker.getSlot(imp2.slots[0]!.id).state).toBe('quarantined');
  });

  it('lease.meta object receives spawned process entry (pid/pgid/process_start_token) for downstream release cleanup', async () => {
    const { adapter, lc, db } = await setupBsEnv();
    const slot = makeTmp('wb-bs-lease-meta-');
    initRepo(slot);
    fs.writeFileSync(path.join(slot, '.futuclient-root'), 'm\n');
    db.prepare("INSERT INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES ('lm-task', 't', 't', 'running', 'A2', '{}', '{}', 1, 1)").run();
    const leaseHandles = await lc.acquire(
      [{ resourceKey: 'bs-lease-meta-test', kind: 'custom' }],
      { ownerTaskId: 'lm-task', runnerId: 'local', meta: {} },
    );
    const lh = leaseHandles[0]!;
    const metaObj: Record<string, unknown> = {};
    writeExecutableScript(slot, 'quick.mjs', `
      await new Promise(r => setTimeout(r, 200));
      process.exit(0);
    `);
    const p = adapter.runBootstrapScript(slot, { kind: 'script', argv: ['./quick.mjs'], timeoutMs: 10_000 } as never, {
      taskId: 'lm-task',
      lease: { id: lh.id, meta: metaObj },
    });
    await new Promise((r) => setTimeout(r, 120));
    const procsMeta = metaObj.processes as Array<{ pid: number; pgid: number; process_start_token: string }>;
    expect(Array.isArray(procsMeta) && procsMeta.length).toBe(1);
    expect(procsMeta[0]!.pid).toBeGreaterThan(0);
    expect(procsMeta[0]!.process_start_token.length).toBeGreaterThan(0);
    const dbMeta = JSON.parse((db.prepare('SELECT meta_json FROM resource_leases WHERE id = ?').get(lh.id) as { meta_json: string }).meta_json) as { processes: unknown[] };
    expect(dbMeta.processes).toHaveLength(1);

    const res = await p;
    expect(res.ok).toBe(true);
    await lc.releaseMany(leaseHandles);
  });
});
