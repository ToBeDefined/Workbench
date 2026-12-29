import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { collectInventory, collectInventoryDetailed } from '../src/inventory.js';
import { DeviceRepo } from '../src/device-repo.js';
import { computeDeviceCapabilities } from '../src/capabilities.js';
import type { InventoryExecFn } from '../src/inventory.js';
import type { DeviceTarget } from '@wb/contracts/devices';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const MIGRATIONS_DIR = path.resolve(HERE, '..', '..', 'storage', 'migrations');

const dbs: DatabaseSync[] = [];
const dirs: string[] = [];

afterEach(() => {
  while (dbs.length) {
    try { dbs.pop()!.close(); } catch { /* closed */ }
  }
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-dev-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

function makeDb(): DatabaseSync {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-dev-'));
  dirs.push(dir);
  const db = new DatabaseSync(path.join(dir, 'devices.db'));
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '001_core.sql'), 'utf8'));
  db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '003_workflow_verification.sql'), 'utf8'));
  dbs.push(db);
  return db;
}

const SIMCTL_JSON = JSON.stringify({
  devices: {
    'com.apple.CoreSimulator.SimRuntime.iOS-18-5': [
      { udid: 'SIM-UDID-WB', name: 'WB-iOS18-0', state: 'Booted', isAvailable: true, deviceTypeIdentifier: 'com.apple.CoreSimulator.SimDeviceType.iPhone-16' },
      { udid: 'SIM-UDID-FAKE', name: 'WB-fake', state: 'Shutdown', isAvailable: true },
      { udid: 'SIM-UDID-USER', name: 'iPhone 16 Pro', state: 'Booted', isAvailable: true },
    ],
  },
});

const XCTRACE_TEXT = `== Devices ==
Mac Studio (00006000-0012345678901234)
Werner's iPhone (18.1) (00008110-001A2B3C4D5E6F7)

== Simulators ==
iPhone 16 Pro (18.5) (SIM-UDID-USER)
`;

const ADB_DEVICES = `List of devices attached
emulator-5554\tdevice product:sdk_gphone64 model:sdk_gphone64_arm64 device:emu64
R58M12ABC\tdevice product:pa3q model:SM_S938B device:pa3q
emulator-5560\toffline
`;

function makeExec(map: Record<string, { exitCode?: number; stdout?: string; stderr?: string } | Error>, calls: string[][]) {
  const exec: InventoryExecFn = (argv) => {
    calls.push(argv);
    const key = argv.join(' ');
    const hit = map[key];
    if (hit instanceof Error) return Promise.reject(hit);
    if (!hit) return { exitCode: 1, stdout: '', stderr: 'ENOENT: not found' };
    return { exitCode: hit.exitCode ?? 0, stdout: hit.stdout ?? '', stderr: hit.stderr ?? '' };
  };
  return exec;
}

describe('collectInventory read-only aggregation and ownership rules', () => {
  it('sets ownedByWorkbench=true only with managed prefix AND devices table record; same-name WB-fake not in DB stays false', async () => {
    const db = makeDb();
    const repo = new DeviceRepo(db);
    const now = Date.now();

    const seed = (over: Partial<DeviceTarget>) => DeviceTargetFields(over, now);
    repo.upsertInventory([
      seed({ id: 'dev_wb_real', platform: 'ios', kind: 'simulator', nativeId: 'SIM-UDID-WB', name: 'WB-iOS18-0', ownedByWorkbench: true, poolId: 'wb-ios-default' }),
      seed({ id: 'dev_fake_seeded_zero', platform: 'ios', kind: 'simulator', nativeId: 'SIM-UDID-FAKE-OTHER', name: 'WB-other', ownedByWorkbench: false }),
      seed({ id: 'dev_renamed', platform: 'ios', kind: 'simulator', nativeId: 'SIM-UDID-USER', name: 'WB-renamed', ownedByWorkbench: true }),
    ]);

    const calls: string[][] = [];
    const exec = makeExec({
      'xcrun simctl list devices --json': { stdout: SIMCTL_JSON },
      'xcrun xctrace list devices': { stdout: XCTRACE_TEXT },
      'adb devices -l': { stdout: ADB_DEVICES },
      'emulator -list-avds': { stdout: 'wb_avd_pool_0\nPixel_8_UserAVD\n' },
    }, calls);

    const devices = await collectInventory({ db, exec });
    expect(calls.length).toBe(4);

    const wbSim = devices.find((d) => d.nativeId === 'SIM-UDID-WB')!;
    expect(wbSim.ownedByWorkbench).toBe(true);
    expect(wbSim.id).toBe('dev_wb_real');
    expect(wbSim.poolId).toBe('wb-ios-default');

    const fakeSim = devices.find((d) => d.nativeId === 'SIM-UDID-FAKE')!;
    expect(fakeSim.name).toBe('WB-fake');
    expect(fakeSim.ownedByWorkbench).toBe(false);

    const userPhoneSim = devices.find((d) => d.nativeId === 'SIM-UDID-USER')!;
    // Name no longer has WB- prefix -> ownedByWorkbench false even though DB row had owned=1.
    expect(userPhoneSim.name).toBe('iPhone 16 Pro');
    expect(userPhoneSim.ownedByWorkbench).toBe(false);

    const physicalIos = devices.find((d) => d.nativeId === '00008110-001A2B3C4D5E6F7')!;
    expect(physicalIos.kind).toBe('physical');
    expect(physicalIos.osVersion).toBe('18.1');
    expect(physicalIos.capabilities.hardwareButtons).toBe(false);
    expect(physicalIos.capabilities.appDataReset).toBe(false);
    expect(physicalIos.capabilities.appLifecycleInstallLaunch).toBe(false);

    const androidPhys = devices.find((d) => d.nativeId === 'R58M12ABC')!;
    expect(androidPhys.kind).toBe('physical');
    expect(androidPhys.modelIdentifier).toBe('SM_S938B');

    const avd = devices.find((d) => d.nativeId === 'wb_avd_pool_0')!;
    expect(avd.kind).toBe('emulator');
    expect(avd.ownedByWorkbench).toBe(false);

    // Read-only command spy: none of the issued commands may contain mutating verbs.
    const forbidden = ['boot', 'erase', 'install', 'delete', 'create', 'shutdown', 'uninstall', 'clear'];
    for (const argv of calls) {
      const joined = argv.join(' ');
      for (const verb of forbidden) {
        expect(joined.includes(verb), `command ${joined} must not contain '${verb}'`).toBe(false);
      }
    }
  });

  it('adb missing (ENOENT/timeout) only adds partial warning while iOS inventory still returns', async () => {
    const calls: string[][] = [];
    const exec = makeExec({
      'xcrun simctl list devices --json': { stdout: SIMCTL_JSON },
      'xcrun xctrace list devices': { stdout: XCTRACE_TEXT },
      'adb devices -l': new Error('spawn adb ENOENT'),
      // emulator -list-avds omitted -> exit 1
    }, calls);

    const warnings: string[] = [];
    const detailed = await collectInventoryDetailed({ exec, onWarning: (w) => warnings.push(w) });
    expect(detailed.sources.find((s) => s.source === 'ios-simulator')?.ok).toBe(true);
    expect(detailed.sources.find((s) => s.source === 'android-adb')?.ok).toBe(false);
    expect(detailed.sources.find((s) => s.source === 'android-avd')?.ok).toBe(false);
    expect(detailed.devices.some((d) => d.nativeId === 'SIM-UDID-WB')).toBe(true);
    expect(detailed.warnings.length).toBeGreaterThanOrEqual(2);

    const plainArr = await collectInventory({ exec });
    expect(Array.isArray(plainArr)).toBe(true);
    expect((plainArr as unknown as { warnings: string[] }).warnings.length).toBeGreaterThanOrEqual(2);
    expect(warnings.length).toBeGreaterThanOrEqual(2);
  });
});

describe('DeviceRepo pure DB CRUD without device commands', () => {
  it('upsertInventory, findById, markState and list work and DeviceRepo exposes no exec command runner', () => {
    const db = makeDb();
    const repo = new DeviceRepo(db, { now: () => 1_700_000_000_000 });
    expect((repo as unknown as Record<string, unknown>).exec).toBeUndefined();

    const target = DeviceTargetFields({ id: 'd1', platform: 'android', kind: 'emulator', nativeId: 'wb_avd_1', name: 'wb_avd_1', ownedByWorkbench: true }, 1_700_000_000_000);
    expect(repo.upsertInventory([target])).toBe(1);
    expect(repo.findById('d1')?.name).toBe('wb_avd_1');
    expect(repo.findByNativeId('android', 'wb_avd_1')?.id).toBe('d1');

    const marked = repo.markState('d1', 'quarantined');
    expect(marked?.state).toBe('quarantined');
    expect(repo.list({ state: 'quarantined' }).length).toBe(1);
    expect(repo.list({ ownedOnly: true, platform: 'android' }).length).toBe(1);
    expect(() => repo.markState('d1', 'not-a-state' as never)).toThrow();

    // Re-upsert keeps same DB id by (platform, native_id).
    const again = DeviceTargetFields({ id: 'different-id', platform: 'android', kind: 'emulator', nativeId: 'wb_avd_1', name: 'wb_avd_1-renamed', ownedByWorkbench: true }, 1_700_000_100_000);
    repo.upsertInventory([again]);
    expect(repo.findById('d1')?.name).toBe('wb_avd_1-renamed');
    expect(repo.findById('d1')?.state).toBe('clean');
  });
});

describe('computeDeviceCapabilities physical iOS matrix', () => {
  it('physical iPhone lacks hardwareButtons/appDataReset and uses touch tapLabelMode', () => {
    const caps = computeDeviceCapabilities('ios', 'physical');
    expect(caps.hardwareButtons).toBe(false);
    expect(caps.appDataReset).toBe(false);
    expect(caps.appLifecycleInstallLaunch).toBe(false);
    expect(caps.tapLabelMode).toBe('touch');
    expect(caps.screenshot).toBe(true);
  });
});

function DeviceTargetFields(over: Partial<DeviceTarget> & Pick<DeviceTarget, 'id' | 'platform' | 'kind' | 'nativeId' | 'name'>, now: number): DeviceTarget {
  void now;
  const base = computeDeviceCapabilities(over.platform, over.kind);
  return {
    id: over.id,
    platform: over.platform,
    kind: over.kind,
    nativeId: over.nativeId,
    name: over.name,
    osVersion: over.osVersion ?? '18.0',
    runtimeOrImage: over.runtimeOrImage ?? '',
    modelIdentifier: over.modelIdentifier ?? '',
    ownedByWorkbench: over.ownedByWorkbench ?? false,
    poolId: over.poolId ?? 'default',
    hostRunnerId: over.hostRunnerId ?? 'local',
    capabilities: over.capabilities ?? base,
    labels: over.labels ?? {},
    state: over.state ?? 'clean',
  };
}
