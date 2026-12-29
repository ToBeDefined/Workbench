// Deterministic real-simulator E2E suite (NO paid model calls).
// ONLY runs when WB_RUN_SIM_TESTS=1 (checked in run-sim-suite.mjs before tsx re-exec and re-checked here).
// Uses IosPool / AndroidPool on an ISOLATED temp sqlite DB + isolated Android avdRoot under runRoot,
// SafetySimulatorGuardian before/after snapshots, MobileVerifier + BaguetteDriver/SimUseDriver via E2EDriverAdapter.
import crypto from 'node:crypto';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { execFile } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createRequire } from 'node:module';
import { SafetySimulatorGuardian } from './safety-guardian.mjs';
import {
  buildFiveStepPersistenceScenario,
  buildInfraProbeScenario,
  createE2EDriverAdapter,
} from './sim-driver-adapter.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');
const WB_REQUIRE = createRequire(path.join(REPO_ROOT, 'apps', 'workbenchd', 'package.json'));

async function loadWb(subpath) {
  return import(pathToFileURL(WB_REQUIRE.resolve(subpath)).href);
}

function execP(argv, opts = {}) {
  return new Promise((resolve) => {
    execFile(argv[0], argv.slice(1), {
      encoding: 'utf8',
      timeout: opts.timeoutMs ?? 60_000,
      maxBuffer: 32 * 1024 * 1024,
      shell: false,
      windowsHide: true,
      ...(opts.env ? { env: opts.env } : {}),
    }, (err, stdout, stderr) => {
      const e = err;
      resolve({
        exitCode: !err ? 0 : typeof e.code === 'number' ? e.code : -1,
        stdout: String(stdout ?? ''),
        stderr: String(stderr ?? (err ? err.message : '')),
      });
    });
  });
}

function sha256File(p) {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

function isTcpPortFree(port) {
  return new Promise((resolve) => {
    const sock = net.createConnection({ host: '127.0.0.1', port });
    sock.setTimeout(400);
    sock.once('connect', () => { sock.destroy(); resolve(false); });
    sock.once('timeout', () => { sock.destroy(); resolve(true); });
    sock.once('error', () => { sock.destroy(); resolve(true); });
  });
}

async function detectIosPoolSpec() {
  const rtRes = await execP(['xcrun', 'simctl', 'list', 'runtimes', '-j'], { timeoutMs: 30_000 });
  if (rtRes.exitCode !== 0) throw new Error(`simctl list runtimes failed: ${rtRes.stderr}`);
  const rtJson = JSON.parse(rtRes.stdout);
  const iosRuntimes = (rtJson.runtimes ?? [])
    .filter((r) => typeof r.identifier === 'string' && r.identifier.includes('SimRuntime.iOS-') && r.isAvailable !== false)
    .sort((a, b) => String(a.version ?? '').localeCompare(String(b.version ?? ''), undefined, { numeric: true }));
  if (iosRuntimes.length === 0) throw new Error('No available iOS Simulator runtime found on this Mac');

  const dtRes = await execP(['xcrun', 'simctl', 'list', 'devicetypes', '-j'], { timeoutMs: 30_000 });
  const dtJson = JSON.parse(dtRes.stdout);
  const iphones = (dtJson.devicetypes ?? []).filter((d) => typeof d.name === 'string' && d.name.startsWith('iPhone'));
  const preferred = iphones.find((d) => d.name === 'iPhone 16') ?? iphones.find((d) => d.name === 'iPhone 15') ?? iphones[0];
  if (!preferred) throw new Error('No iPhone simulator device type found');

  return {
    deviceType: process.env.WB_E2E_IOS_DEVICE_TYPE || preferred.identifier,
    runtime: process.env.WB_E2E_IOS_RUNTIME || iosRuntimes[iosRuntimes.length - 1].identifier,
  };
}

function resolveAndroidSdkDir(androidTools) {
  const candidates = [
    process.env.ANDROID_HOME,
    process.env.ANDROID_SDK_ROOT,
    path.join(os.homedir(), 'Library', 'Android', 'sdk'),
    androidTools && androidTools.adb && androidTools.adb.startsWith('/') ? path.resolve(path.dirname(androidTools.adb), '..') : '',
  ].filter(Boolean);
  for (const c of candidates) {
    if (fs.existsSync(path.join(c, 'system-images'))) return c;
  }
  return candidates[0] ?? '';
}

function detectAndroidSystemImage(sdkDir) {
  if (process.env.WB_E2E_ANDROID_SYSTEM_IMAGE) return process.env.WB_E2E_ANDROID_SYSTEM_IMAGE;
  const base = path.join(sdkDir, 'system-images');
  if (!fs.existsSync(base)) throw new Error(`Android system-images directory missing at ${base}`);
  const candidates = [];
  for (const ver of fs.readdirSync(base)) {
    const verDir = path.join(base, ver);
    if (!fs.statSync(verDir).isDirectory()) continue;
    for (const tag of fs.readdirSync(verDir)) {
      const tagDir = path.join(verDir, tag);
      if (!fs.statSync(tagDir).isDirectory()) continue;
      for (const abi of fs.readdirSync(tagDir)) {
        const imgDir = path.join(tagDir, abi);
        if (fs.existsSync(path.join(imgDir, 'system.img'))) candidates.push(`system-images;${ver};${tag};${abi}`);
      }
    }
  }
  candidates.sort((a, b) => b.localeCompare(a, undefined, { numeric: true }));
  if (candidates.length === 0) throw new Error('No usable Android system image (with system.img) found');
  return candidates[0];
}

async function collectHostDeviceSnapshot(androidTools) {
  const out = [];
  try {
    const r = await execP(['xcrun', 'simctl', 'list', 'devices', '-j'], { timeoutMs: 30_000 });
    if (r.exitCode === 0 && r.stdout.trim()) {
      const parsed = JSON.parse(r.stdout);
      for (const list of Object.values(parsed.devices ?? {})) {
        if (!Array.isArray(list)) continue;
        for (const d of list) {
          out.push({ nativeId: d.udid, name: d.name, platform: 'ios', state: d.state });
        }
      }
    }
  } catch { /* simctl unavailable for this snapshot leg */ }

  if (androidTools) {
    try {
      const r = await execP([androidTools.adb, 'devices'], { timeoutMs: 15_000 });
      const lines = r.stdout.split('\n').slice(1);
      for (const line of lines) {
        const m = /^(\S+)\s+(device|offline|unauthorized)\s*$/i.exec(line.trim());
        if (!m) continue;
        const serial = m[1];
        let avdName = serial;
        if (m[2].toLowerCase() === 'device') {
          const prop = await execP([androidTools.adb, '-s', serial, 'shell', 'getprop', 'ro.kernel.qemu.avd_name'], { timeoutMs: 5_000 });
          if (prop.exitCode === 0 && prop.stdout.trim()) avdName = prop.stdout.trim().split('\n')[0].trim() || serial;
        }
        out.push({ nativeId: serial, name: avdName, avdName, platform: 'android' });
      }
    } catch { /* adb unavailable */ }
  }
  return out;
}

function resolveAppArtifactPath(platform) {
  const iosApp = path.join(REPO_ROOT, 'test-e2e/fixtures/toy-ios-app/build/DerivedData/Build/Products/Debug-iphonesimulator/WBSettingsToy.app');
  const androidApk = path.join(REPO_ROOT, 'test-e2e/fixtures/toy-android-app/app/build/outputs/apk/debug/app-debug.apk');
  if (platform === 'ios') return iosApp;
  return androidApk;
}

function makeBuildInstallPort(platform, appArtifactPath, isReachable, adbBin = 'adb') {
  return {
    async computeArtifactSha(p) {
      const stat = fs.statSync(p);
      if (stat.isDirectory()) {
        const inner = path.join(p, 'WBSettingsToy');
        return sha256File(fs.existsSync(inner) ? inner : path.join(p, 'Info.plist'));
      }
      return sha256File(p);
    },
    async install(req) {
      const argv = platform === 'ios'
        ? ['xcrun', 'simctl', 'install', req.lease.nativeId, req.artifactPath ?? appArtifactPath]
        : [adbBin, '-s', req.lease.nativeId, 'install', '-r', req.artifactPath ?? appArtifactPath];
      const r = await execP(argv, { timeoutMs: 120_000 });
      if (r.exitCode !== 0) {
        const text = `${r.stdout}\n${r.stderr}`;
        const reachable = await isReachable(req.lease);
        const offlineHint = !reachable || /Shutdown|unable to lookup|offline/i.test(text)
          ? ' simulator offline/unavailable: device offline or shutdown'
          : '';
        return {
          ok: false,
          summary: `install failed exit=${r.exitCode}:${offlineHint} ${text.slice(-600)}`,
          error: `install failed${offlineHint}: ${text.slice(-600)}`,
        };
      }
      const sha = await this.computeArtifactSha(req.artifactPath ?? appArtifactPath);
      return { ok: true, buildArtifactSha: sha, sha256: sha, summary: 'install succeeded' };
    },
    async resetApp(req) {
      const appId = req.bundleId || req.applicationId || 'com.example.wbtoy';
      if (platform === 'ios') {
        await execP(['xcrun', 'simctl', 'uninstall', req.lease.nativeId, appId], { timeoutMs: 30_000 });
      } else {
        await execP([adbBin, '-s', req.lease.nativeId, 'shell', 'pm', 'clear', appId], { timeoutMs: 30_000 });
      }
      return { ok: true, summary: 'clean app data before install' };
    },
  };
}

export async function runDeterministicSimSuite(opts = {}) {
  if (process.env.WB_RUN_SIM_TESTS !== '1') {
    throw new Error('REFUSED: runDeterministicSimSuite requires WB_RUN_SIM_TESTS=1');
  }

  const log = opts.onProgress ?? (() => {});
  const platformArg = opts.platform ?? 'all';
  const platforms = platformArg === 'ios' ? ['ios'] : platformArg === 'android' ? ['android'] : ['ios', 'android'];

  const autoTemp = !opts.outDir;
  const runRoot = autoTemp
    ? fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'wb-m3-sim-e2e-')))
    : path.resolve(opts.outDir);
  fs.mkdirSync(runRoot, { recursive: true });
  const avdRoot = path.join(runRoot, 'avds');
  fs.mkdirSync(avdRoot, { recursive: true });

  const { openDatabase, closeDatabase } = await loadWb('@wb/storage/db');
  const { runMigrations } = await loadWb('@wb/storage/migrate');
  const { IosPool } = await loadWb('@wb/devices/ios-pool');
  const { AndroidPool, resolveAndroidToolPaths } = await loadWb('@wb/devices/android-pool');
  const { DeviceBroker } = await loadWb('@wb/devices/leases');
  const { MobileVerifier } = await loadWb('@wb/verification/mobile-runner');
  const { EvidenceRepo } = await loadWb('@wb/verification/evidence-repo');
  const { BaguetteDriver } = await loadWb('@wb/ui-driver/baguette-driver');
  const { SimUseDriver } = await loadWb('@wb/ui-driver/sim-use-driver');
  const { rowToDeviceTarget } = await loadWb('@wb/workbenchd/adapters/mobile-ports');

  const androidTools = platforms.includes('android') ? resolveAndroidToolPaths(process.env) : null;
  const poolToken = crypto.randomBytes(3).toString('hex');
  const poolLabel = `E2E-${poolToken}`;

  const db = openDatabase(path.join(runRoot, 'wb-sim-e2e.db'));
  runMigrations(db);
  const evidenceRepo = new EvidenceRepo(db);
  const deviceBroker = new DeviceBroker(db, { brokerId: `m3-e2e-${poolToken}` });

  const baguetteDriver = new BaguetteDriver({ baguetteBin: process.env.WB_BAGUETTE_BIN ?? 'baguette' });
  const simUseDriver = new SimUseDriver({
    bin: process.env.WB_SIM_USE_BIN ?? 'sim-use',
    ...(androidTools?.adb ? { adbPath: androidTools.adb } : {}),
  });

  let guardian;
  const results = [];
  let cleanupReport = null;
  let postCleanupIntact = null;
  let fatalError = null;

  const isDeviceReachable = async (lease) => {
    if (lease.platform === 'ios') {
      const r = await execP(['xcrun', 'simctl', 'getenv', lease.nativeId, 'SIMULATOR_UDID'], { timeoutMs: 5_000 });
      if (r.exitCode !== 0) return false;
      const snap = await collectHostDeviceSnapshot(null);
      const found = snap.find((d) => d.nativeId === lease.nativeId);
      return found ? found.state === 'Booted' : false;
    }
    const adb = androidTools?.adb ?? 'adb';
    const r = await execP([adb, '-s', lease.nativeId, 'get-state'], { timeoutMs: 5_000 });
    return r.exitCode === 0 && r.stdout.trim() === 'device';
  };

  // Wrapper around real DeviceBroker so MobileVerifier can ONLY ever lease guardian-registered Pool devices.
  const makeGuardedBroker = (hooks = {}) => ({
    async acquire(input) {
      const lease = await deviceBroker.acquire(input);
      try {
        guardian.assertOwnedNativeId(lease.nativeId);
        if (lease.ownedByWorkbench !== true) {
          throw new Error(`leased device ${lease.nativeId} is not ownedByWorkbench`);
        }
        if (hooks.afterAcquire) await hooks.afterAcquire(lease);
        return lease;
      } catch (err) {
        try { await deviceBroker.release(lease.leaseId, { finalState: 'dirty', reason: 'guardian acquire guard rejected' }); } catch { /* ignore */ }
        throw err;
      }
    },
    async release(leaseId, optsR) {
      try {
        const row = db.prepare('SELECT native_id FROM device_leases WHERE lease_id = ?').get(leaseId);
        if (row) {
          baguetteDriver.releaseLease({ nativeId: row.native_id });
          simUseDriver.releaseLease({ nativeId: row.native_id });
        }
      } catch { /* session close best effort */ }
      return deviceBroker.release(leaseId, optsR ?? {});
    },
    async heartbeat(leaseId, fencingToken, ttlMs) {
      return deviceBroker.heartbeat(leaseId, fencingToken, ttlMs);
    },
    resolveTarget(deviceId) {
      const r = db.prepare('SELECT * FROM devices WHERE id = ? OR native_id = ?').get(deviceId, deviceId);
      return r ? rowToDeviceTarget(r) : undefined;
    },
    getTarget(deviceId) {
      return this.resolveTarget(deviceId);
    },
  });

  const makeVerifier = (driver, launchArgs, broker, buildPort, boundTreeHash) => {
    const adapter = createE2EDriverAdapter({
      baseDriver: driver,
      platform: driver === baguetteDriver ? 'ios' : 'android',
      defaultLaunchArgs: launchArgs,
      adbPath: androidTools?.adb ?? 'adb',
      isDeviceReachable,
    });
    return new MobileVerifier({
      broker,
      drivers: () => adapter,
      build: buildPort,
      evidenceRepo,
      db,
      getCurrentTreeHash: async () => boundTreeHash,
      computeTreeHash: async () => boundTreeHash,
      leaseTtlMs: 15 * 60_000,
      leaseRunnerId: 'm3-sim-e2e',
    });
  };

  try {
    guardian = new SafetySimulatorGuardian({
      listDevices: () => collectHostDeviceSnapshot(androidTools),
      avdRoot,
      poolToken,
      ops: {
        async shutdownIos(udid) { await execP(['xcrun', 'simctl', 'shutdown', udid], { timeoutMs: 30_000 }); },
        async deleteIos(udid) {
          const r = await execP(['xcrun', 'simctl', 'delete', udid], { timeoutMs: 30_000 });
          if (r.exitCode !== 0) throw new Error(`simctl delete ${udid} failed: ${r.stderr}`);
        },
        async killAndroid(serial) {
          if (androidTools) await execP([androidTools.adb, '-s', serial, 'emu', 'kill'], { timeoutMs: 10_000 });
        },
        async removeAvdDir(avdHome) {
          fs.rmSync(avdHome, { recursive: true, force: true });
        },
      },
    });

    await guardian.captureBeforeSnapshot();
    log(`captured pre-suite snapshot with ${(await guardian.listDevices()).length} existing host devices`);

    const runPlatformBlock = async (platform) => {
      const baseDriver = platform === 'ios' ? baguetteDriver : simUseDriver;
      const launchArgsDefault = platform === 'ios' ? [] : [];
      const launchArgsBug = platform === 'ios' ? ['-InjectBug', 'toggle_not_saved'] : ['--es', 'injectBug', 'toggle_not_saved'];

      let appArtifactPath = resolveAppArtifactPath(platform);
      if (!fs.existsSync(appArtifactPath)) {
        log(`prebuilt toy artifact missing for ${platform}; compiling toy fixture via build-toys.mjs (compile only, no boot)`);
        const toys = await import(pathToFileURL(path.join(REPO_ROOT, 'scripts/fixtures/build-toys.mjs')).href);
        if (platform === 'ios') toys.buildIos();
        else toys.buildAndroid();
      }
      if (!fs.existsSync(appArtifactPath)) throw new Error(`toy artifact still missing after build attempt: ${appArtifactPath}`);
      const appSha = sha256File(platform === 'ios' ? path.join(appArtifactPath, 'WBSettingsToy') : appArtifactPath);
      const boundTreeHash = crypto.createHash('sha256').update(`${appSha}:${JSON.stringify(buildFiveStepPersistenceScenario({ platform }))}`).digest('hex');
      const buildPort = makeBuildInstallPort(platform, appArtifactPath, isDeviceReachable, androidTools?.adb ?? 'adb');
      const specBase = {
        platform,
        gateId: 'mobile_ui_gate',
        treeHash: boundTreeHash,
        ...(platform === 'ios' ? { bundleId: 'com.example.wbtoy' } : { applicationId: 'com.example.wbtoy' }),
        appArtifactPath,
      };

      const bootIosDevices = async (poolSpec, records) => {
        for (const rec of records) {
          const r = await execP(['xcrun', 'simctl', 'bootstatus', rec.udid, '-b'], { timeoutMs: 180_000 });
          if (r.exitCode !== 0) throw new Error(`bootstatus timed out/failed for ${rec.udid}: ${r.stderr}`);
          db.prepare("UPDATE devices SET state = 'clean', updated_at = ? WHERE native_id = ?").run(Date.now(), rec.udid);
        }
        void poolSpec;
      };

      if (platform === 'ios') {
        const iosPool = new IosPool({ db });
        const poolSpec = { poolName: poolLabel, ...(await detectIosPoolSpec()) };

        // 1) Provision 2 Pool-owned devices first (default pass + injected-bug fail), register into guardian BEFORE boot.
        const firstBatch = await iosPool.provision({ poolSpec, count: 2 });
        guardian.registerPoolCreations(firstBatch.map((x) => ({ nativeId: x.udid, name: x.name, platform: 'ios' })));
        await iosPool.bootMany(firstBatch.map((x) => x.udid));
        await bootIosDevices(poolSpec, firstBatch);

        const runScenarioOnPool = async (launchArgs, label) => {
          const verifier = makeVerifier(baseDriver, launchArgs, makeGuardedBroker(), buildPort, boundTreeHash);
          const sc = buildFiveStepPersistenceScenario({ platform, id: `sc_${label}` });
          const spec = { ...specBase, scenarios: [sc] };
          const out = await verifier.runWithReport(spec);
          const ev = out.evidence[0];
          return { report: out.report, evidence: out.evidence, verdict: ev?.verdict, scenarioVerdict: out.report.scenarioResults[0]?.verdict };
        };

        const defaultRes = await runScenarioOnPool(launchArgsDefault, `${poolToken}_default`);
        const defaultPass = defaultRes.verdict === 'pass' && defaultRes.scenarioVerdict === 'pass';
        results.push({ platform, check: 'default_5step_pass', ok: defaultPass, verdict: defaultRes.verdict, evidenceIds: defaultRes.evidence.map((e) => e.id) });

        const bugRes = await runScenarioOnPool(launchArgsBug, `${poolToken}_bug`);
        const bugEvidence = bugRes.evidence[0];
        const shotArtifacts = bugEvidence?.artifacts ?? [];
        const bugFailedCorrectly =
          bugEvidence?.verdict === 'fail' &&
          bugRes.scenarioVerdict === 'fail' &&
          bugRes.report.scenarioResults[0]?.failureCategory === 'product_fail';
        const screenshotSaved = shotArtifacts.length > 0 && shotArtifacts.every((a) => /^[0-9a-f]{64}$/.test(a.sha256));
        const persistedBugRows = db.prepare("SELECT COUNT(*) AS c FROM verification_evidence WHERE tree_hash = ? AND verdict = 'fail'").get(boundTreeHash).c;
        results.push({
          platform,
          check: 'inject_bug_toggle_not_saved_detected_fail_with_screenshot',
          ok: bugFailedCorrectly && screenshotSaved && Number(persistedBugRows) >= 1,
          verdict: bugEvidence?.verdict,
          scenarioVerdict: bugRes.scenarioVerdict,
          failureCategory: bugRes.report.scenarioResults[0]?.failureCategory,
          reasonCode: bugRes.report.scenarioResults[0]?.reasonCode,
          screenshotArtifactCount: shotArtifacts.length,
          persistedFailEvidenceCount: Number(persistedBugRows),
        });

        // 2) Infra kill on 3rd Pool device -> infrastructure_error -> fresh replacement Pool device retest pass.
        const third = await iosPool.provision({ poolSpec, count: 1 });
        guardian.registerPoolCreations(third.map((x) => ({ nativeId: x.udid, name: x.name, platform: 'ios' })));
        await iosPool.bootMany(third.map((x) => x.udid));
        await bootIosDevices(poolSpec, third);
        const deadUdid = third[0].udid;

        const killBroker = makeGuardedBroker({
          afterAcquire: async (lease) => {
            guardian.assertOwnedNativeId(lease.nativeId);
            await execP(['xcrun', 'simctl', 'shutdown', lease.nativeId], { timeoutMs: 30_000 });
          },
        });
        const infraTree = crypto.createHash('sha256').update(`infra:${boundTreeHash}`).digest('hex');
        const infraVerifier = makeVerifier(baseDriver, [], killBroker, buildPort, infraTree);
        const infraOut = await infraVerifier.runWithReport({
          ...specBase,
          treeHash: infraTree,
          gateId: 'infra_kill_probe',
          scenarios: [buildInfraProbeScenario({ platform, id: `infra_${poolToken}` })],
        });
        const infraEvidenceVerdict = infraOut.evidence[0]?.verdict;
        const infraScenarioVerdict = infraOut.report.scenarioResults[0]?.verdict;
        const infraClassified = infraEvidenceVerdict === 'infrastructure_error' || infraScenarioVerdict === 'infrastructure_error' || infraOut.report.pipelineError !== undefined;

        db.prepare("UPDATE devices SET state = 'quarantined', updated_at = ? WHERE native_id = ?").run(Date.now(), deadUdid);
        // Ensure dead lease is released before replacement run.
        const deadRows = db.prepare("SELECT lease_id FROM device_leases WHERE state IN ('active','releasing') AND native_id = ?").all(deadUdid);
        for (const r of deadRows) {
          try { await deviceBroker.release(r.lease_id, { finalState: 'dirty', reason: 'infra kill cleanup' }); } catch { /* ignore */ }
        }

        const replacementBatch = await iosPool.provision({ poolSpec, count: 1 });
        guardian.registerPoolCreations(replacementBatch.map((x) => ({ nativeId: x.udid, name: x.name, platform: 'ios' })));
        await iosPool.bootMany(replacementBatch.map((x) => x.udid));
        await bootIosDevices(poolSpec, replacementBatch);
        const replacementRes = await runScenarioOnPool(launchArgsDefault, `${poolToken}_replacement`);

        results.push({
          platform,
          check: 'kill_simulator_infra_classification_and_replacement_retest',
          ok: infraClassified && replacementRes.verdict === 'pass',
          infraEvidenceVerdict,
          infraScenarioVerdict,
          infraReasonCode: infraOut.report.scenarioResults[0]?.reasonCode ?? null,
          infraPipelineError: infraOut.report.pipelineError ?? null,
          replacementDeviceUdid: replacementBatch[0].udid,
          replacementVerdict: replacementRes.verdict,
        });
      } else {
        // Android block: monotonic AVD indices (unique names), verified free ports, register before boot.
        const avdSystemImage = detectAndroidSystemImage(resolveAndroidSdkDir(androidTools));
        const deviceModel = process.env.WB_E2E_ANDROID_DEVICE_MODEL || 'pixel_8';
        const avdSpecBase = {
          poolName: poolLabel,
          avdRoot,
          device: deviceModel,
          systemImage: avdSystemImage,
          emulatorPath: androidTools.emulator,
          avdmanagerPath: androidTools.avdmanager,
          noWindow: true,
          headless: true,
        };

        let nextAvdIndex = 0;
        const usedPorts = new Set();
        const androidPool = new AndroidPool({ db, avdRoot });

        const provisionAndBootAndroid = async (count) => {
          const startIdx = nextAvdIndex;
          const maxBase = 5682 - (startIdx + count - 1) * 2;
          let chosenBase = null;
          for (let base = 5554; base <= maxBase; base += 2) {
            let okAll = true;
            for (let j = 0; j < count; j++) {
              const p = base + (startIdx + j) * 2;
              if (usedPorts.has(p) || guardian.beforeNativeIds.has(`emulator-${p}`) || !(await isTcpPortFree(p)) || !(await isTcpPortFree(p + 1))) {
                okAll = false;
                break;
              }
            }
            if (okAll) { chosenBase = base; break; }
          }
          if (chosenBase === null) throw new Error(`No free Android console port block for indices ${startIdx}..${startIdx + count - 1}`);

          const indices = [];
          for (let j = 0; j < count; j++) indices.push(startIdx + j);
          const spec = { ...avdSpecBase, basePort: chosenBase };
          const created = await androidPool.provision({ avdSpec: spec, indices });
          for (let j = 0; j < count; j++) usedPorts.add(chosenBase + (startIdx + j) * 2);
          nextAvdIndex += count;

          // Register into guardian BEFORE any boot side effect.
          guardian.registerPoolCreations(created.map((r) => ({
            nativeId: r.serial, name: r.avdName, avdName: r.avdName, avdHome: r.avdHome, platform: 'android', ownedByWorkbench: true,
          })), { avdRoot });
          for (const r of created) {
            const boot = await androidPool.startAndWaitForBoot({ avdSpec: spec, record: r });
            if (!boot.booted) throw new Error(`Android AVD ${r.avdName} failed to boot: ${JSON.stringify(boot)}`);
            db.prepare("UPDATE devices SET state = 'clean', updated_at = ? WHERE native_id = ?").run(Date.now(), r.serial);
          }
          return created;
        };

        await provisionAndBootAndroid(2);

        const runAndroidScenario = async (launchArgs, label) => {
          const verifier = makeVerifier(baseDriver, launchArgs, makeGuardedBroker(), buildPort, boundTreeHash);
          const sc = buildFiveStepPersistenceScenario({ platform: 'android', id: `sc_${label}` });
          const out = await verifier.runWithReport({ ...specBase, scenarios: [sc] });
          const ev = out.evidence[0];
          return { report: out.report, evidence: out.evidence, verdict: ev?.verdict, scenarioVerdict: out.report.scenarioResults[0]?.verdict };
        };

        const defaultRes = await runAndroidScenario(launchArgsDefault, `${poolToken}_and_default`);
        results.push({ platform: 'android', check: 'default_5step_pass', ok: defaultRes.verdict === 'pass' && defaultRes.scenarioVerdict === 'pass', verdict: defaultRes.verdict });

        const bugRes = await runAndroidScenario(launchArgsBug, `${poolToken}_and_bug`);
        const bugEv = bugRes.evidence[0];
        const shotCount = (bugEv?.artifacts ?? []).length;
        results.push({
          platform: 'android',
          check: 'inject_bug_toggle_not_saved_detected_fail_with_screenshot',
          ok: bugEv?.verdict === 'fail' && bugRes.scenarioVerdict === 'fail' && shotCount > 0,
          verdict: bugEv?.verdict,
          scenarioVerdict: bugRes.scenarioVerdict,
          failureCategory: bugRes.report.scenarioResults[0]?.failureCategory ?? null,
          screenshotArtifactCount: shotCount,
        });

        // Infra kill on fresh AVD then replacement.
        const thirdBatch = await provisionAndBootAndroid(1);
        const deadSerial = thirdBatch[0].serial;

        const killBroker = makeGuardedBroker({
          afterAcquire: async (lease) => {
            guardian.assertOwnedNativeId(lease.nativeId);
            await execP([androidTools.adb, '-s', lease.nativeId, 'emu', 'kill'], { timeoutMs: 10_000 });
          },
        });
        const infraTree = crypto.createHash('sha256').update(`infra:${boundTreeHash}`).digest('hex');
        const infraVerifier = makeVerifier(baseDriver, [], killBroker, buildPort, infraTree);
        const infraOut = await infraVerifier.runWithReport({
          ...specBase,
          treeHash: infraTree,
          gateId: 'infra_kill_probe_android',
          scenarios: [buildInfraProbeScenario({ platform: 'android', id: `infra_${poolToken}` })],
        });
        db.prepare("UPDATE devices SET state = 'quarantined', updated_at = ? WHERE native_id = ?").run(Date.now(), deadSerial);
        for (const r of db.prepare("SELECT lease_id FROM device_leases WHERE state IN ('active','releasing') AND native_id = ?").all(deadSerial)) {
          try { await deviceBroker.release(r.lease_id, { finalState: 'dirty', reason: 'infra kill cleanup' }); } catch { /* ignore */ }
        }

        // Replacement AVD from Pool with fresh monotonic index and verified free port.
        await provisionAndBootAndroid(1);
        const replRes = await runAndroidScenario([], `${poolToken}_and_replacement`);

        results.push({
          platform: 'android',
          check: 'kill_simulator_infra_classification_and_replacement_retest',
          ok: (infraOut.evidence[0]?.verdict === 'infrastructure_error' || infraOut.report.scenarioResults[0]?.verdict === 'infrastructure_error' || infraOut.report.pipelineError !== undefined) && replRes.verdict === 'pass',
          infraEvidenceVerdict: infraOut.evidence[0]?.verdict ?? null,
          infraScenarioVerdict: infraOut.report.scenarioResults[0]?.verdict ?? null,
          replacementVerdict: replRes.verdict,
        });
      }
    };

    for (const p of platforms) {
      log(`starting deterministic simulator checks for platform=${p}`);
      await runPlatformBlock(p);
    }
  } catch (err) {
    fatalError = String(err?.stack ?? err?.message ?? err);
  } finally {
    try { baguetteDriver.close(); } catch { /* ignore */ }
    if (guardian) {
      try {
        cleanupReport = await guardian.cleanup();
      } catch (e) {
        cleanupReport = { ok: false, refusedOrAborted: true, error: String(e?.message ?? e), guardianAborted: guardian.aborted };
      }
      try {
        postCleanupIntact = await guardian.verifyPostCleanupIntact();
      } catch (e) {
        postCleanupIntact = { ok: false, error: String(e?.message ?? e) };
      }
    }
    try {
      for (const r of db.prepare("SELECT lease_id FROM device_leases WHERE state IN ('active','releasing')").all()) {
        try { await deviceBroker.release(r.lease_id, { finalState: 'dirty', reason: 'suite final cleanup' }); } catch { /* ignore */ }
      }
    } catch { /* ignore */ }
    try { closeDatabase(db); } catch { /* ignore */ }
  }

  const checksOk = results.length > 0 && results.every((r) => r.ok);
  const safetyOk = postCleanupIntact?.ok === true && cleanupReport?.ok !== false && guardian?.aborted !== true && fatalError === null;
  const report = {
    ok: checksOk && safetyOk && fatalError === null,
    suite: 'deterministic',
    featureFlagUsed: 'WB_RUN_SIM_TESTS=1',
    paidModelCalls: false,
    poolToken,
    platforms,
    results,
    cleanup: cleanupReport,
    postCleanupIntact,
    fatalError,
    runRoot,
  };

  if (report.ok && autoTemp && fs.existsSync(runRoot)) {
    const realRun = fs.realpathSync(runRoot);
    const tmpReal = fs.realpathSync(os.tmpdir());
    if (realRun.startsWith(tmpReal + path.sep) && path.basename(realRun).startsWith('wb-m3-sim-e2e-')) {
      fs.rmSync(realRun, { recursive: true, force: true });
      report.runRootRemoved = true;
    }
  }

  if (!report.runRootRemoved) {
    fs.mkdirSync(runRoot, { recursive: true });
    const reportPath = path.join(runRoot, 'deterministic-sim-report.json');
    fs.writeFileSync(reportPath, JSON.stringify(report, null, 2) + '\n', { mode: 0o600 });
    report.reportPath = reportPath;
  }
  return report;
}
