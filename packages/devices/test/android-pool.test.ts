import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import type { ChildProcess } from 'node:child_process';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { AndroidPool } from '../src/android-pool.js';
import { cleanupAndroidDevice, tryCleanupAndroidDevice, AndroidCleanupSafetyError } from '../src/cleanup-android.js';
import { DeviceBroker } from '../src/leases.js';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const MIGRATIONS_DIR = path.resolve(HERE, '..', '..', 'storage', 'migrations');
const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

afterEach(() => {
  while (dbs.length) { try { dbs.pop()!.close(); } catch { /* closed */ } }
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-andpool-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

class FakeChild extends EventEmitter {
  pid: number;
  stdout = new PassThrough();
  stderr = new PassThrough();
  exitCode: number | null = null;
  killedWith: string[] = [];
  constructor(pid: number) { super(); this.pid = pid; }
  kill(sig: string): boolean {
    this.killedWith.push(sig);
    if (this.exitCode === null) {
      this.exitCode = sig === 'SIGKILL' ? null : 0;
      queueMicrotask(() => {
        this.emit('exit', this.exitCode, sig);
        this.emit('close', this.exitCode, sig);
      });
    }
    return true;
  }
  simulateExit(code = 0) {
    if (this.exitCode === null) {
      this.exitCode = code;
      this.emit('exit', code, null);
      this.emit('close', code, null);
    }
  }
}

function makeDb(): DatabaseSync {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-andpool-'));
  dirs.push(dir);
  const db = new DatabaseSync(path.join(dir, 'ap.db'));
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '001_core.sql'), 'utf8'));
  db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '003_workflow_verification.sql'), 'utf8'));
  dbs.push(db);
  return db;
}

describe('AndroidPool AVD naming, ports, dirs and process lifecycle', () => {
  it('two parallel AVDs get distinct ports, serials and AVD storage paths and register managed_processes with port release after exit', async () => {
    const db = makeDb();
    const avdRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-andpool-'));
    dirs.push(avdRoot);
    const execCalls: Array<{ argv: string[]; opts?: unknown }> = [];
    const exec = async (argv: string[], opts?: unknown) => {
      execCalls.push({ argv, opts });
      return { exitCode: 0, stdout: '', stderr: '' };
    };

    let nextPid = 5000;
    const children: FakeChild[] = [];
    const spawnImpl = (argv: string[]) => {
      void argv;
      nextPid += 1;
      const c = new FakeChild(nextPid);
      children.push(c);
      return c as unknown as ChildProcess;
    };

    const pool = new AndroidPool({ db, exec, spawnImpl, avdRoot });
    const prov = await pool.provision({ avdSpec: { poolName: 'pool35', basePort: 5554 }, indices: [0, 1] });
    expect(prov.map((p) => p.avdName)).toEqual(['wb_pool35_0', 'wb_pool35_1']);
    expect(prov[0].port).toBe(5554);
    expect(prov[1].port).toBe(5556);
    expect(prov[0].serial).toBe('emulator-5554');
    expect(prov[1].serial).toBe('emulator-5556');
    expect(prov[0].avdDir).not.toBe(prov[1].avdDir);
    expect(prov[0].avdHome).not.toBe(prov[1].avdHome);

    // Validate avdmanager argv uses non-interactive input and --force only if requested for WB namespace.
    const createCalls = execCalls.filter((c) => c.argv.includes('avdmanager') || c.argv[0].endsWith('avdmanager'));
    expect(createCalls.length).toBe(2);
    for (const c of createCalls) {
      expect((c.opts as { input?: string }).input).toBe('no\n');
      expect(c.argv).not.toContain('--force');
    }

    const s1 = await pool.startAvd({ avdSpec: { poolName: 'pool35' }, record: prov[0] });
    const s2 = await pool.startAvd({ avdSpec: { poolName: 'pool35' }, record: prov[1] });
    expect(s1.argv).toEqual(expect.arrayContaining(['-avd', 'wb_pool35_0', '-port', '5554', '-no-window', '-no-audio', '-no-boot-anim', '-gpu', '-no-snapshot-save']));
    expect(s2.argv).toContain('5556');
    expect(s1.record.serial).not.toBe(s2.record.serial);

    // Port cannot be double-allocated while first emulator child still running.
    await expect(pool.startAvd({ avdSpec: { poolName: 'pool35' }, record: prov[0] })).rejects.toThrow();

    const mp = db.prepare("SELECT * FROM managed_processes WHERE kind = 'android-emulator' ORDER BY pid").all() as Array<{ id: string; pid: number; process_start_token: string; ended_at: number | null; status: string }>;
    expect(mp.length).toBe(2);
    expect(mp.every((r) => r.ended_at === null && r.process_start_token.length > 0)).toBe(true);
    expect(pool.getAllocatedPorts()).toEqual([5554, 5556]);

    // Process still running -> port stays reserved; once it exits -> port released.
    children[0].simulateExit(0);
    await new Promise((r) => setTimeout(r, 10));
    expect(pool.getAllocatedPorts()).toEqual([5556]);
    const mpAfter = db.prepare('SELECT ended_at FROM managed_processes WHERE id = ?').get(mp[0].id) as { ended_at: number | null };
    expect(mpAfter.ended_at).not.toBeNull();

    await pool.stopAvd('wb_pool35_1');
  });

  it('rejects invalid odd or out-of-range console ports', async () => {
    const avdRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-andpool-'));
    dirs.push(avdRoot);
    const pool = new AndroidPool({ exec: async () => ({ exitCode: 0, stdout: '', stderr: '' }), avdRoot });
    await expect(pool.provision({ avdSpec: { poolName: 'p', basePort: 5555 }, indices: [0] })).rejects.toThrow(/Invalid emulator console port/);
    await expect(pool.provision({ avdSpec: { poolName: 'p', basePort: 5680 }, indices: [2] })).rejects.toThrow(/Invalid emulator console port/);
  });

  it('boot timeout marks AVD quarantined and excludes it from available pool while never running pm clear', async () => {
    const db = makeDb();
    const avdRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-andpool-'));
    dirs.push(avdRoot);
    const broker = new DeviceBroker(db);
    const adbCalls: string[][] = [];

    const exec = async (argv: string[]) => {
      adbCalls.push(argv);
      if (argv.includes('getprop')) return { exitCode: 0, stdout: '0\n', stderr: '' };
      return { exitCode: 0, stdout: '', stderr: '' };
    };
    let fakeNow = 1_000_000;
    const clock = { now: () => fakeNow };
    const sleep = async (ms: number) => { fakeNow += ms; };

    const pool = new AndroidPool({ db, exec, broker, clock, sleep, avdRoot });
    const prov = await pool.provision({ avdSpec: { poolName: 'slowboot', basePort: 5560 }, indices: [0] });
    await pool.startAvd({ avdSpec: { poolName: 'slowboot' }, record: prov[0] });

    const boot = await pool.waitForBoot({ serial: prov[0].serial, spec: { bootTimeoutMs: 5000, bootPollIntervalMs: 100 } });
    expect(boot.booted).toBe(false);
    expect(boot.timedOut).toBe(true);
    expect(boot.quarantined).toBe(true);
    expect((db.prepare('SELECT state FROM devices WHERE native_id = ?').get(prov[0].serial) as { state: string }).state).toBe('quarantined');
    expect(pool.listAvailable().some((d) => d.nativeId === prov[0].serial)).toBe(false);

    // Every adb call (not avdmanager) has exact `-s <serial>` at position 1,2.
    const adbOnly = adbCalls.filter((a) => path.basename(a[0]) === 'adb');
    expect(adbOnly.length).toBeGreaterThan(3);
    for (const a of adbOnly) {
      expect(a[1]).toBe('-s');
      expect(a[2]).toBe(prov[0].serial);
      expect(a).not.toContain('clear');
    }
  });
});

describe('cleanupAndroidDevice L1 pm clear safety', () => {
  it('rejects shell metacharacters and non-allowlisted packages before spawning, and always uses adb -s serial array argv', async () => {
    const calls: string[][] = [];
    const exec = async (argv: string[]) => {
      calls.push(argv);
      return { exitCode: 0, stdout: '1\n', stderr: '' };
    };
    const deviceRow = { id: 'd1', native_id: 'emulator-5554', name: 'wb_pool_0', owned_by_workbench: 1 };

    for (const badPkg of ['com.good.pkg; rm -rf /', 'com.good.pkg $(id)', 'com.good.pkg`id`', 'com.good.pkg && reboot', 'com.good pkg']) {
      await expect(cleanupAndroidDevice({
        serial: 'emulator-5554',
        mode: 'L1',
        targetPackages: [badPkg],
        packageAllowlist: ['com.good.pkg'],
        deviceRow,
        exec,
      })).rejects.toThrow(AndroidCleanupSafetyError);
    }
    expect(calls.length).toBe(0);

    await expect(cleanupAndroidDevice({
      serial: 'emulator-5554',
      mode: 'L1',
      targetPackages: ['com.evil.notallowed'],
      packageAllowlist: ['com.example.wbtoy'],
      deviceRow,
      exec,
    })).rejects.toThrow(/allowlist/i);
    expect(calls.length).toBe(0);

    const ok = await cleanupAndroidDevice({
      serial: 'emulator-5554',
      mode: 'L1',
      targetDebugPackages: ['com.example.wbtoy.debug'],
      packageAllowlist: ['com.example.wbtoy.debug'],
      deviceRow,
      exec,
    });
    expect(ok.ok).toBe(true);
    expect(ok.clearedPackages).toEqual(['com.example.wbtoy.debug']);
    const pmClear = calls.find((c) => c.includes('pm'));
    expect(pmClear).toEqual(['adb', '-s', 'emulator-5554', 'shell', 'pm', 'clear', 'com.example.wbtoy.debug']);
    for (const c of calls) {
      expect(c[1]).toBe('-s');
      expect(c[2]).toBe('emulator-5554');
    }

    // Non-WB device refused without explicit authorization.
    const nonWb = await tryCleanupAndroidDevice({ serial: 'R58M123', targetPackages: ['com.example.wbtoy'], deviceRow: { id: 'u1', native_id: 'R58M123', name: 'user phone', owned_by_workbench: 0 }, exec });
    expect(nonWb.ok).toBe(false);
    expect(calls.filter((c) => c.includes('R58M123')).length).toBe(0);
  });
});
