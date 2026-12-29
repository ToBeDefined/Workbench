// Offline self-tests for SafetySimulatorGuardian, CLI env-flag guards (with simulator binary trap on PATH),
// and deterministic driver adapter assertion/infra classification logic. Zero simulators, zero model calls.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { SafetySimulatorGuardian, SafetyAbortError } from './safety-guardian.mjs';
import {
  buildFiveStepPersistenceScenario,
  buildInfraProbeScenario,
  buildLaunchCommand,
  createE2EDriverAdapter,
  normalizeAndroidIntentExtras,
} from './sim-driver-adapter.mjs';

const TMP_PREFIX = 'wb-m3-safety-selftest-';

function makeTempDir() {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  const dirs = [d];
  return {
    dir: d,
    cleanup() {
      for (const p of dirs) {
        if (!fs.existsSync(p)) continue;
        const real = fs.realpathSync(p);
        if (!real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)) throw new Error(`unsafe temp cleanup target: ${real}`);
        if (!path.basename(real).startsWith(TMP_PREFIX)) throw new Error(`missing self-test prefix on cleanup: ${real}`);
        fs.rmSync(real, { recursive: true, force: true });
      }
    },
  };
}

function buildGuardianHarness({ avdRoot } = {}) {
  const current = [
    { nativeId: 'UDID-USER-A', name: 'iPhone 16 Personal', platform: 'ios', ownedByWorkbench: false },
    { nativeId: 'emulator-5554', name: 'User_Pixel_AVD', avdName: 'User_Pixel_AVD', platform: 'android', ownedByWorkbench: false },
  ];
  const calls = { deleteIos: [], killAndroid: [], removeAvdDir: [], shutdownIos: [] };
  const effectiveAvdRoot = avdRoot ?? path.join(os.tmpdir(), 'wb-fake-avd-root-for-selftest');
  const ops = {
    async shutdownIos(udid) { calls.shutdownIos.push(udid); },
    async deleteIos(udid) {
      calls.deleteIos.push(udid);
      const i = current.findIndex((d) => d.nativeId === udid);
      if (i >= 0) current.splice(i, 1);
    },
    async killAndroid(serial) { calls.killAndroid.push(serial); },
    async removeAvdDir(avdHome, rec) {
      calls.removeAvdDir.push(avdHome);
      const i = current.findIndex((d) => d.nativeId === rec.nativeId);
      if (i >= 0) current.splice(i, 1);
    },
  };
  const guardian = new SafetySimulatorGuardian({
    listDevices: async () => current.map((d) => ({ ...d })),
    ops,
    avdRoot: effectiveAvdRoot,
    poolToken: 'selftest',
  });
  return { guardian, current, calls, avdRoot: effectiveAvdRoot };
}

async function testCleanPoolLifecycle() {
  const { guardian, current, calls, avdRoot } = buildGuardianHarness();
  await guardian.captureBeforeSnapshot();

  const iosCreated = [
    { nativeId: 'UDID-WB-E2E-1', name: 'WB-E2E-T1-0', platform: 'ios' },
    { nativeId: 'UDID-WB-E2E-2', name: 'WB-E2E-T1-1', platform: 'ios' },
  ];
  const avdName = 'wb_E2E-T1_0';
  const androidCreated = {
    nativeId: 'emulator-5590',
    name: avdName,
    avdName,
    avdHome: path.join(avdRoot, `${avdName}-home`),
    platform: 'android',
    ownedByWorkbench: true,
  };
  current.push(...iosCreated, androidCreated);

  guardian.registerPoolCreations(iosCreated);
  guardian.registerPoolCreations([androidCreated]);
  guardian.assertOwnedNativeId('UDID-WB-E2E-1');
  assert.throws(() => guardian.assertOwnedNativeId('UDID-USER-A'), SafetyAbortError);
  // assertOwnedNativeId aborts the guardian by design -> build a fresh guardian for clean cleanup verification.
  assert.equal(guardian.aborted, true);

  const h2 = buildGuardianHarness();
  await h2.guardian.captureBeforeSnapshot();
  h2.current.push(...iosCreated, androidCreated);
  h2.guardian.registerPoolCreations(iosCreated);
  h2.guardian.registerPoolCreations([androidCreated]);

  const res = await h2.guardian.cleanup();
  assert.equal(res.ok, true);
  assert.equal(res.cleanedCount, 3);
  assert.deepEqual(calls.deleteIos, [], 'first guardian never executed deletes');
  assert.deepEqual(h2.calls.deleteIos.sort(), ['UDID-WB-E2E-1', 'UDID-WB-E2E-2'].sort());
  assert.deepEqual(h2.calls.killAndroid, ['emulator-5590']);
  assert.deepEqual(h2.calls.removeAvdDir, [androidCreated.avdHome]);

  const post = await h2.guardian.verifyPostCleanupIntact();
  assert.equal(post.ok, true);
  assert.deepEqual(post.missingPreExistingIds, []);
  assert.equal(post.remainingOwnedIds.length, 0);
  return { cleanedCount: res.cleanedCount, preExistingPreserved: 2 };
}

async function testPoolReturnsPreexistingUdidAborts() {
  const h = buildGuardianHarness();
  await h.guardian.captureBeforeSnapshot();
  // Compromised/fake pool returns UDID-USER-A (existed before suite) as a "newly provisioned" device.
  assert.throws(
    () => h.guardian.registerPoolCreations([{ nativeId: 'UDID-USER-A', name: 'WB-E2E-FAKE-0', platform: 'ios' }]),
    SafetyAbortError,
  );
  assert.equal(h.guardian.aborted, true);
  await assert.rejects(() => h.guardian.cleanup(), SafetyAbortError);
  assert.equal(h.calls.deleteIos.length, 0);
  assert.equal(h.guardian.executedDestructiveOps, 0);
  return { abortedImmediately: true, destructiveOpsExecuted: 0 };
}

async function testTwoPhaseCandidateValidationZeroDeletes() {
  for (const badId of ['UDID-USER-A', 'UDID-NEVER-SEEN-999']) {
    const h = buildGuardianHarness();
    await h.guardian.captureBeforeSnapshot();
    const owned = [
      { nativeId: 'IOS-OWN-1', name: 'WB-E2E-AT-0', platform: 'ios' },
      { nativeId: 'IOS-OWN-2', name: 'WB-E2E-AT-1', platform: 'ios' },
    ];
    h.current.push(...owned);
    h.guardian.registerPoolCreations(owned);

    // Put a valid owned ID FIRST and the foreign/pre-existing ID SECOND: two-phase check must abort before deleting the first one.
    await assert.rejects(
      () => h.guardian.cleanup({ candidateNativeIds: ['IOS-OWN-1', badId] }),
      SafetyAbortError,
    );
    assert.equal(h.guardian.aborted, true);
    assert.deepEqual(h.calls.deleteIos, [], `no device may be deleted when candidate list contains ${badId}`);
    assert.equal(h.guardian.executedDestructiveOps, 0);
  }
  return { mixedCandidateOrderTested: true, deletionsBeforeAbort: 0 };
}

async function testNonE2ENamingAndUnownedRejected() {
  const h1 = buildGuardianHarness();
  await h1.guardian.captureBeforeSnapshot();
  assert.throws(
    () => h1.guardian.registerPoolCreations([{ nativeId: 'NEW-1', name: 'PersonalSimulator', platform: 'ios' }]),
    SafetyAbortError,
  );

  const h2 = buildGuardianHarness();
  await h2.guardian.captureBeforeSnapshot();
  assert.throws(
    () => h2.guardian.registerPoolCreations([{ nativeId: 'NEW-2', name: 'WB-E2E-x-0', ownedByWorkbench: false, platform: 'ios' }]),
    SafetyAbortError,
  );
  assert.equal(h1.calls.deleteIos.length + h2.calls.deleteIos.length, 0);
  return { nonE2ENameAborted: true, unownedFlagAborted: true };
}

async function testForeignE2EDeviceInInventoryBlocksCleanup() {
  const h = buildGuardianHarness();
  await h.guardian.captureBeforeSnapshot();
  const owned = [{ nativeId: 'IOS-OWN-1', name: 'WB-E2E-INV-0', platform: 'ios' }];
  h.current.push(...owned);
  h.guardian.registerPoolCreations(owned);

  // Rogue non-Pool E2E-named device appears in inventory.
  h.current.push({ nativeId: 'IOS-ROGUE-1', name: 'WB-E2E-ROGUE-9', platform: 'ios', ownedByWorkbench: true });
  await assert.rejects(() => h.guardian.cleanup(), SafetyAbortError);
  assert.deepEqual(h.calls.deleteIos, [], 'cleanup aborted before deleting any devices when rogue E2E device present');
  assert.equal(h.guardian.executedDestructiveOps, 0);
  return { rogueDeviceDetected: true, deletionsBeforeAbort: 0 };
}

async function testUnsafeAvdPathsRejected() {
  const root = path.join(os.tmpdir(), 'wb-selftest-avd-root-safe');
  const h1 = buildGuardianHarness({ avdRoot: root });
  await h1.guardian.captureBeforeSnapshot();
  assert.throws(
    () => h1.guardian.registerPoolCreations([{
      nativeId: 'emulator-5592', name: 'wb_E2E-P_0', avdName: 'wb_E2E-P_0',
      avdHome: path.join(os.tmpdir(), 'outside-avd-dir', 'wb_E2E-P_0-home'), platform: 'android',
    }]),
    SafetyAbortError,
  );

  // Valid registration, then cleanup attempted with mismatched avdRoot -> zero kill/remove calls.
  const h2 = buildGuardianHarness({ avdRoot: root });
  await h2.guardian.captureBeforeSnapshot();
  const avdName = 'wb_E2E-P_1';
  const avdHome = path.join(root, `${avdName}-home`);
  h2.current.push({ nativeId: 'emulator-5594', name: avdName, avdName, platform: 'android' });
  h2.guardian.registerPoolCreations([{
    nativeId: 'emulator-5594', name: avdName, avdName, avdHome, platform: 'android',
  }]);
  await assert.rejects(
    () => h2.guardian.cleanup({ avdRoot: path.join(os.tmpdir(), 'different-root') }),
    SafetyAbortError,
  );
  assert.equal(h2.calls.killAndroid.length, 0, 'killAndroid must not run before path validation passes');
  assert.equal(h2.calls.removeAvdDir.length, 0, 'removeAvdDir must not run on unsafe path');
  return { traversalAvdAborted: true, wrongRootAbortedBeforeKill: true };
}

async function testCliGatesRefuseWithoutSpawningTools() {
  const tmp = makeTempDir();
  try {
    const trapBin = path.join(tmp.dir, 'trap-bin');
    const trapLog = path.join(tmp.dir, 'trap.log');
    const fakeHome = path.join(tmp.dir, 'fake-home');
    fs.mkdirSync(trapBin, { recursive: true });
    fs.mkdirSync(fakeHome, { recursive: true });

    const toolNames = ['xcrun', 'adb', 'emulator', 'avdmanager', 'simctl', 'baguette', 'sim-use'];
    for (const t of toolNames) {
      const script = `#!/bin/sh\nprintf '%s %s\\n' '${t}' "$*" >> '${trapLog}'\nexit 99\n`;
      fs.writeFileSync(path.join(trapBin, t), script, { mode: 0o755 });
    }

    const entry = path.resolve(path.dirname(fileURLToPath(import.meta.url)), 'run-sim-suite.mjs');
    const baseEnv = { ...process.env };
    delete baseEnv.WB_RUN_SIM_TESTS;
    delete baseEnv.WB_RUN_LIVE_MODEL_TESTS;
    baseEnv.PATH = `${trapBin}${path.delimiter}${baseEnv.PATH ?? ''}`;
    baseEnv.WORKBENCH_HOME = fakeHome;

    const cases = [
      { name: 'no_args', args: [], env: {} },
      { name: 'live_eval_without_flag', args: ['--suite', 'live-eval'], env: {} },
      { name: 'live_eval_with_only_sim_flag', args: ['--suite', 'live-eval'], env: { WB_RUN_SIM_TESTS: '1' } },
      { name: 'deterministic_without_flag', args: ['--suite', 'deterministic'], env: {} },
      { name: 'deterministic_with_only_model_flag', args: ['--suite', 'deterministic'], env: { WB_RUN_LIVE_MODEL_TESTS: '1' } },
      { name: 'unknown_suite', args: ['--suite', 'bogus-unknown'], env: { WB_RUN_SIM_TESTS: '1', WB_RUN_LIVE_MODEL_TESTS: '1' } },
    ];

    const results = [];
    for (const c of cases) {
      const env = { ...baseEnv, ...c.env };
      const r = spawnSync(process.execPath, [entry, ...c.args], {
        encoding: 'utf8',
        timeout: 20_000,
        env,
      });
      results.push({ name: c.name, status: r.status, refused: r.status !== 0, stderrTail: String(r.stderr ?? '').slice(-200) });
      assert.notEqual(r.status, 0, `CLI case ${c.name} must refuse with non-zero exit status`);
    }

    assert.equal(fs.existsSync(trapLog), false, `simulator CLI trap log must NOT exist; refusals spawned tools! ${fs.existsSync(trapLog) ? fs.readFileSync(trapLog, 'utf8') : ''}`);
    assert.deepEqual(fs.readdirSync(fakeHome), [], 'refusals must not create daemon files in WORKBENCH_HOME');
    return { cliRefusalCases: results.length, simulatorToolSpawns: 0 };
  } finally {
    tmp.cleanup();
  }
}

async function testDriverAdapterLogicOffline() {
  const iosCmd = buildLaunchCommand({
    platform: 'ios', nativeId: 'UDID-1',
    action: { kind: 'launch_app', bundleId: 'com.example.wbtoy', restart: true },
    defaultLaunchArgs: ['-InjectBug', 'toggle_not_saved'],
  });
  assert.ok(iosCmd.argv.includes('-InjectBug') && iosCmd.argv.includes('toggle_not_saved'));
  assert.ok(iosCmd.argv.includes('--terminate-running-process'));

  const androidCmd = buildLaunchCommand({
    platform: 'android', nativeId: 'emulator-5590', adbPath: '/sdk/adb',
    action: { kind: 'launch_app', applicationId: 'com.example.wbtoy', restart: true },
    defaultLaunchArgs: ['injectBug', 'toggle_not_saved'],
  });
  assert.ok(androidCmd.argv.includes('--es'));
  assert.ok(androidCmd.argv.includes('injectBug') && androidCmd.argv.includes('toggle_not_saved'));
  assert.ok(androidCmd.preTerminateArgv.includes('force-stop'));
  assert.deepEqual(normalizeAndroidIntentExtras(['--ez', 'flag', 'true']), ['--ez', 'flag', 'true']);
  assert.throws(() => normalizeAndroidIntentExtras(['onlyOneKey']));

  // 1. Explicit wait unmet on reachable device -> sent_no_change (hard fail in scenario-exec).
  const calls = [];
  const fakeBase = {
    kind: 'baguette',
    supports: () => true,
    observe: async () => ({ outline: 'WBSettingsToy toggle_persist STATUS_OFF', affordances: [] }),
    capture: async () => ({ sha256: 'a'.repeat(64), sizeBytes: 10, mediaType: 'image/png', kind: 'screenshot' }),
    act: async (_lease, action) => {
      calls.push(action.kind);
      if (action.kind === 'wait') return { verdict: 'not_settled', ok: false, changed: false, summary: 'wait timed out' };
      return { verdict: 'confirmed', ok: true, changed: true };
    },
  };
  const adapterBug = createE2EDriverAdapter({
    baseDriver: fakeBase, platform: 'ios',
    defaultLaunchArgs: ['-InjectBug', 'toggle_not_saved'],
    execFn: async (argv) => { calls.push(argv); return { exitCode: 0, stdout: '', stderr: '' }; },
    isDeviceReachable: async () => true,
  });
  const lease = { leaseId: 'l1', deviceId: 'd1', nativeId: 'UDID-1', platform: 'ios', kind: 'simulator' };
  const launchRes = await adapterBug.act(lease, { kind: 'launch_app', bundleId: 'com.example.wbtoy', restart: true });
  assert.equal(launchRes.verdict, 'confirmed');
  assert.ok(calls.some((c) => Array.isArray(c) && c.includes('-InjectBug') && c.includes('toggle_not_saved')));

  const waitBugRes = await adapterBug.act(lease, { kind: 'wait', text: 'STATUS_ON', timeoutMs: 100 });
  assert.equal(waitBugRes.verdict, 'sent_no_change');

  // 2. Unreachable/killed device during wait or launch -> throws device offline matching R01 infrastructure rule.
  const R01_PATTERN = /simulator[^\n.]{0,60}(?:offline|unavailable|disconnected)|device[^\n.]{0,40}(?:offline|disconnected|not found)/i;
  const adapterDead = createE2EDriverAdapter({
    baseDriver: fakeBase, platform: 'ios',
    execFn: async () => ({ exitCode: 1, stdout: '', stderr: 'simulator offline' }),
    isDeviceReachable: async () => false,
  });
  let waitThrew = null;
  try { await adapterDead.act(lease, { kind: 'wait', text: 'STATUS_ON', timeoutMs: 50 }); } catch (e) { waitThrew = e; }
  assert.ok(waitThrew && R01_PATTERN.test(waitThrew.message), 'dead-device wait must throw R01-matching device offline error');

  let launchThrew = null;
  try { await adapterDead.act(lease, { kind: 'launch_app', bundleId: 'com.example.wbtoy', restart: true }); } catch (e) { launchThrew = e; }
  assert.ok(launchThrew && R01_PATTERN.test(launchThrew.message), 'dead-device launch must throw R01-matching device offline error');

  // 3. Tap with expect verifies against fresh observe ground truth.
  let visible = false;
  const tapBase = {
    ...fakeBase,
    act: async () => { visible = true; return { verdict: 'result_unknown', ok: false }; },
    observe: async () => ({ outline: visible ? 'STATUS_ON' : 'STATUS_OFF', affordances: [] }),
  };
  const adapterTap = createE2EDriverAdapter({ baseDriver: tapBase, platform: 'ios', isDeviceReachable: async () => true });
  const tapRes = await adapterTap.act(lease, { kind: 'tap', label: 'toggle_persist', expect: 'STATUS_ON' });
  assert.equal(tapRes.verdict, 'confirmed');

  // 4. Five-step scenario schema invariants.
  for (const p of ['ios', 'android']) {
    const sc = buildFiveStepPersistenceScenario({ platform: p });
    assert.equal(sc.steps.length, 5);
    assert.ok(sc.successCriteria.length >= 1);
    assert.ok(sc.maxUiSteps >= sc.steps.length);
    assert.deepEqual(JSON.parse(JSON.stringify(sc)), sc, 'scenario must have no undefined values');
  }
  const probe = buildInfraProbeScenario({ platform: 'android' });
  assert.equal(probe.steps.length, 2);
  assert.ok(probe.maxUiSteps >= 2);

  return { launchArgsInjectionOk: true, reachableAssertionFailVsOfflineInfraOk: true, fiveStepScenarioOk: true };
}

async function testRunnerFunctionLevelEnvGuards() {
  const savedSim = process.env.WB_RUN_SIM_TESTS;
  const savedModel = process.env.WB_RUN_LIVE_MODEL_TESTS;
  delete process.env.WB_RUN_SIM_TESTS;
  delete process.env.WB_RUN_LIVE_MODEL_TESTS;
  try {
    const simMod = await import('./sim-e2e.mjs');
    const liveMod = await import('./live-eval-runner.mjs');
    await assert.rejects(() => simMod.runDeterministicSimSuite({ platform: 'ios' }), /WB_RUN_SIM_TESTS=1/);
    await assert.rejects(() => liveMod.runLiveEvalSuite({ maxCostUsd: 1 }), /WB_RUN_LIVE_MODEL_TESTS=1/);
    // Cross-flag presence must also fail function-level guards.
    process.env.WB_RUN_SIM_TESTS = '1';
    await assert.rejects(() => liveMod.runLiveEvalSuite({ maxCostUsd: 1 }), /WB_RUN_LIVE_MODEL_TESTS=1/);
    delete process.env.WB_RUN_SIM_TESTS;
    process.env.WB_RUN_LIVE_MODEL_TESTS = '1';
    await assert.rejects(() => simMod.runDeterministicSimSuite({ platform: 'ios' }), /WB_RUN_SIM_TESTS=1/);
    return { functionLevelGuardsVerified: 4, sideEffectsExecuted: 0 };
  } finally {
    if (savedSim === undefined) delete process.env.WB_RUN_SIM_TESTS;
    else process.env.WB_RUN_SIM_TESTS = savedSim;
    if (savedModel === undefined) delete process.env.WB_RUN_LIVE_MODEL_TESTS;
    else process.env.WB_RUN_LIVE_MODEL_TESTS = savedModel;
  }
}

export async function runSafetySelfTestSuite() {
  const suite = [
    ['clean_pool_lifecycle_removes_only_self_created', testCleanPoolLifecycle],
    ['pool_returns_preexisting_udid_aborts_before_cleanup', testPoolReturnsPreexistingUdidAborts],
    ['cleanup_mixed_candidates_two_phase_zero_deletes', testTwoPhaseCandidateValidationZeroDeletes],
    ['pool_returns_non_e2e_or_unowned_aborts', testNonE2ENamingAndUnownedRejected],
    ['unregistered_foreign_e2e_in_inventory_blocks_cleanup', testForeignE2EDeviceInInventoryBlocksCleanup],
    ['unsafe_avd_paths_rejected_before_any_destructive_call', testUnsafeAvdPathsRejected],
    ['cli_env_and_arg_guards_refuse_with_zero_tool_spawns', testCliGatesRefuseWithoutSpawningTools],
    ['driver_adapter_launch_args_and_fail_vs_infra_classification', testDriverAdapterLogicOffline],
    ['runner_function_level_env_guards_defense_in_depth', testRunnerFunctionLevelEnvGuards],
  ];

  const cases = [];
  for (const [name, fn] of suite) {
    try {
      const details = await fn();
      cases.push({ name, ok: true, details });
    } catch (err) {
      cases.push({ name, ok: false, error: String(err?.stack ?? err?.message ?? err).slice(0, 1500) });
    }
  }

  const passedCases = cases.filter((c) => c.ok).length;
  return {
    ok: passedCases === cases.length,
    suite: 'safety-self-test',
    offline: true,
    simulatorSideEffects: false,
    paidModelCalls: false,
    totalCases: cases.length,
    passedCases,
    cases,
  };
}
