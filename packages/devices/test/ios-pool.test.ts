import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { cleanupIosDevice, verifyWbDeviceForDestructiveAction, IosDeviceSafetyError } from '../src/cleanup-ios.js';
import { IosPool } from '../src/ios-pool.js';
import { DeviceBroker } from '../src/leases.js';
import { DatabaseSync } from 'node:sqlite';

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
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-iospool-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

function makeExecSpy(handler: (argv: string[]) => { exitCode: number; stdout?: string; stderr?: string } | void) {
  const calls: string[][] = [];
  const exec = async (argv: string[]) => {
    calls.push([...argv]);
    const r = handler(argv) ?? { exitCode: 0, stdout: '', stderr: '' };
    return { exitCode: r.exitCode, stdout: r.stdout ?? '', stderr: r.stderr ?? '' };
  };
  return { exec, calls };
}

const wbDeviceRow = { id: 'dev-wb-1', native_id: 'UDID-WB-1', name: 'WB-pool-0', owned_by_workbench: 1, state: 'clean' };
const activeLease = { leaseId: 'lease-1', deviceId: 'dev-wb-1', nativeId: 'UDID-WB-1', fencingToken: 7, status: 'active' };

describe('verifyWbDeviceForDestructiveAction three gates', () => {
  it('passes valid WB device with matching active lease and rejects non-WB, wrong prefix, mismatched lease/token before any spawn', async () => {
    expect(verifyWbDeviceForDestructiveAction(wbDeviceRow, activeLease, { activeLease }).ok).toBe(true);

    const { exec, calls } = makeExecSpy(() => ({ exitCode: 0 }));
    const badCases: Array<[Record<string, unknown>, Record<string, unknown>, { activeLease?: unknown } | undefined]> = [
      [{ ...wbDeviceRow, owned_by_workbench: 0 }, activeLease, { activeLease }],
      [{ ...wbDeviceRow, name: 'iPhone 17' }, activeLease, { activeLease }],
      [wbDeviceRow, { ...activeLease, deviceId: 'someone-else-device' }, { activeLease }],
      [wbDeviceRow, { ...activeLease, fencingToken: 99 }, { activeLease }],
      [wbDeviceRow, { ...activeLease, status: 'released' }, { activeLease }],
    ];

    for (const [row, lease, ctx] of badCases) {
      expect(() => verifyWbDeviceForDestructiveAction(row, lease, ctx as never)).toThrow(IosDeviceSafetyError);
      await expect(cleanupIosDevice({ lease: lease as never, mode: 'L2', targetBundleIds: ['com.example.app'], deviceRow: row as never, activeLease: ctx?.activeLease as never, allowErase: true, exec })).rejects.toThrow(IosDeviceSafetyError);
    }
    expect(calls.filter((c) => c.includes('erase')).length).toBe(0);
    expect(calls.length).toBe(0);
  });

  it('static source check: all simctl erase/shutdown/delete command builds live only inside guarded helper that calls verify', () => {
    const src = fs.readFileSync(path.resolve(HERE, '../src/cleanup-ios.ts'), 'utf8') + '\n' + fs.readFileSync(path.resolve(HERE, '../src/ios-pool.ts'), 'utf8');
    const helperStart = src.indexOf('async function execGuardedSimctlDestructive(');
    expect(helperStart).toBeGreaterThan(0);
    // Find command literal occurrences of destructive simctl subcommands in argv positions: ['xcrun', 'simctl', 'erase' etc.
    const directArgvRe = /\[\s*['"]xcrun['"]\s*,\s*['"]simctl['"]\s*,\s*['"](?:erase|shutdown|delete)['"]/g;
    const directHits = src.match(directArgvRe) ?? [];
    expect(directHits.length).toBe(0);
    // Ensure the guarded helper itself invokes verify before exec and handles all three subcommands.
    const helperBody = src.slice(helperStart, helperStart + 1200);
    const vIdx = helperBody.indexOf('verifyWbDeviceForDestructiveAction(');
    const eIdx = helperBody.indexOf('exec(');
    expect(vIdx).toBeGreaterThan(0);
    expect(eIdx).toBeGreaterThan(vIdx);
  });
});

describe('cleanupIosDevice L1 whitelist and L2 explicit gates', () => {
  it('L1 terminates/uninstalls only targetBundleIds whitelist and never runs erase', async () => {
    const { exec, calls } = makeExecSpy(() => ({ exitCode: 0 }));
    const res = await cleanupIosDevice({
      lease: activeLease,
      mode: 'L1',
      targetBundleIds: ['com.example.wbtoy'],
      deviceRow: wbDeviceRow,
      activeLease,
      exec,
    });
    expect(res.ok).toBe(true);
    expect(res.terminated).toEqual(['com.example.wbtoy']);
    expect(res.uninstalled).toEqual(['com.example.wbtoy']);
    for (const argv of calls) {
      expect(argv.includes('erase')).toBe(false);
      expect(argv.includes('shutdown')).toBe(false);
      expect(argv.includes('delete')).toBe(false);
      if (argv.includes('terminate') || argv.includes('uninstall')) {
        const pkg = argv[argv.length - 1];
        expect(pkg).toBe('com.example.wbtoy');
      }
    }

    // Shell metacharacter bundle id rejected before any command runs.
    calls.length = 0;
    await expect(cleanupIosDevice({ lease: activeLease, mode: 'L1', targetBundleIds: ['com.example.app; rm -rf /'], deviceRow: wbDeviceRow, activeLease, exec })).rejects.toThrow();
    expect(calls.length).toBe(0);
  });

  it('L1 on non-WB device terminates whitelist but never uninstalls; L2 with allowErase=false never erases', async () => {
    const nonWb = { ...wbDeviceRow, owned_by_workbench: 0, name: 'UserDevice' };
    const { exec, calls } = makeExecSpy(() => ({ exitCode: 0 }));
    await cleanupIosDevice({ lease: activeLease, mode: 'L1', targetBundleIds: ['com.example.app'], deviceRow: nonWb, exec });
    expect(calls.some((c) => c.includes('terminate'))).toBe(true);
    expect(calls.some((c) => c.includes('uninstall'))).toBe(false);
    expect(calls.some((c) => c.includes('erase'))).toBe(false);

    calls.length = 0;
    const l2NoPerm = await cleanupIosDevice({ lease: activeLease, mode: 'L2', targetBundleIds: [], deviceRow: wbDeviceRow, activeLease, allowErase: false, exec });
    expect(l2NoPerm.ok).toBe(false);
    expect(calls.length).toBe(0);

    // L2 with allowErase=true on WB active lease runs shutdown then erase once each.
    const okL2 = await cleanupIosDevice({ lease: activeLease, mode: 'L2', deviceRow: wbDeviceRow, activeLease, allowErase: true, exec });
    expect(okL2.ok).toBe(true);
    expect(okL2.erased).toBe(true);
    expect(calls.some((c) => c[2] === 'shutdown' && c[3] === 'UDID-WB-1')).toBe(true);
    expect(calls.filter((c) => c[2] === 'erase').length).toBe(1);
  });
});

describe('IosPool provision suffix collision retry, boot concurrency cap and quarantine replacement', () => {
  it('provision retries name conflicts with new suffix and registers owned WB rows in DB', async () => {
    const pdir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-iospool-'));
    dirs.push(pdir);
    const db = new DatabaseSync(path.join(pdir, 'p.db'));
    dbs.push(db);
    db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '001_core.sql'), 'utf8'));
    db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '003_workflow_verification.sql'), 'utf8'));
    const createdUdids: string[] = [];
    let counter = 0;
    const { exec } = makeExecSpy((argv) => {
      if (argv[2] === 'create') {
        const name = argv[3];
        counter += 1;
        if (name === 'WB-alpha-0') return { exitCode: 1, stderr: 'Invalid name: Device named WB-alpha-0 already exists' };
        const u = 'SIM-NEW-' + counter;
        createdUdids.push(u);
        return { exitCode: 0, stdout: u + '\n' };
      }
      return { exitCode: 0 };
    });
    const pool = new IosPool({ db, exec });
    const created = await pool.provision({ poolSpec: { poolId: 'alpha' }, count: 2 });
    expect(created.map((c) => c.name)).toEqual(['WB-alpha-1', 'WB-alpha-2']);
    expect(created.length).toBe(2);
    expect(createdUdids.length).toBe(2);
    const rows = db.prepare("SELECT name, owned_by_workbench FROM devices ORDER BY name").all() as Array<{ name: string; owned_by_workbench: number }>;
    expect(rows.map((r) => r.name)).toEqual(['WB-alpha-1', 'WB-alpha-2']);
    expect(rows.every((r) => r.owned_by_workbench === 1)).toBe(true);
    db.close();
  });

  it('bootMany limits concurrent simctl boot processes to <=3 (or configured cap)', async () => {
    let inFlight = 0;
    let maxInFlight = 0;
    const exec = async (argv: string[]) => {
      if (argv[2] === 'boot') {
        inFlight += 1;
        if (inFlight > maxInFlight) maxInFlight = inFlight;
        await new Promise((r) => setTimeout(r, 40));
        inFlight -= 1;
      }
      return { exitCode: 0, stdout: '', stderr: '' };
    };
    const pool = new IosPool({ exec });
    await pool.provision({ poolSpec: { poolId: 'boot', maxConcurrentBoots: 3 }, count: 0 }).catch(() => {});
    // Configure cap via poolSpec on a small create then boot 8 ids directly.
    await pool.bootMany(['u1', 'u2', 'u3', 'u4', 'u5', 'u6', 'u7', 'u8'], { maxConcurrent: 3 });
    expect(maxInFlight).toBe(3);
  });

  it('healthCheck failure marks quarantine in DB/broker and asynchronously replaces device', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-iospool-'));
    dirs.push(dir);
    const db = new DatabaseSync(path.join(dir, 'h.db'));
    dbs.push(db);
    db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '001_core.sql'), 'utf8'));
    db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '003_workflow_verification.sql'), 'utf8'));
    const broker = new DeviceBroker(db);

    let counter = 10;
    const exec = async (argv: string[]) => {
      if (argv[2] === 'create') {
        counter += 1;
        return { exitCode: 0, stdout: `UDID-REPL-${counter}\n`, stderr: '' };
      }
      if (argv[2] === 'list') {
        return {
          exitCode: 0,
          stdout: JSON.stringify({ devices: { 'com.apple.CoreSimulator.SimRuntime.iOS-18-5': [{ udid: 'UDID-BAD', name: 'WB-h-0', state: 'Shutdown', isAvailable: true }] } }),
          stderr: '',
        };
      }
      return { exitCode: 0, stdout: '', stderr: '' };
    };
    const pool = new IosPool({ db, exec, broker });
    const prov = await pool.provision({ poolSpec: { poolId: 'h' }, count: 1 });
    void prov;

    // Insert specific failing device row to health-check directly.
    const now = Date.now();
    db.prepare('INSERT INTO devices (id, platform, kind, native_id, name, owned_by_workbench, pool_id, state, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?,?)')
      .run('dev-bad', 'ios', 'simulator', 'UDID-BAD', 'WB-h-bad', 1, 'h', 'clean', now, now);

    const h = await pool.healthCheck('UDID-BAD', { poolSpec: { poolId: 'h' } });
    expect(h.healthy).toBe(false);
    expect(h.quarantined).toBe(true);
    expect(h.replacementStarted).toBe(true);
    await pool.waitForReplacements();

    expect((db.prepare('SELECT state FROM devices WHERE native_id = ?').get('UDID-BAD') as { state: string }).state).toBe('quarantined');
    const replRows = db.prepare("SELECT count(*) AS c FROM devices WHERE native_id LIKE 'UDID-REPL-%'").get() as { c: number };
    expect(replRows.c).toBeGreaterThanOrEqual(1);
  });
});
