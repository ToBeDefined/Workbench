import { describe, it, expect, afterEach } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import {
  defaultDeviceCapabilities,
  DeviceConditionSchema,
} from '@wb/contracts/devices';
import type {
  DeviceLease,
  DeviceTarget,
  DeviceCondition,
  UiAction,
  UiObservation,
  UiDriver,
  UiActionResult,
} from '@wb/contracts/devices';
import { MobileVerifySpecSchema, MobileScenarioSpecSchema, VerificationEvidenceSchema } from '@wb/contracts/verification';
import type { MobileScenarioSpec } from '@wb/contracts/verification';
import {
  runMobileVerification,
  runMobileVerificationDetailed,
  MobileVerifier,
} from '../src/mobile-runner.js';
import { LeaseLifecycle } from '../src/lease-lifecycle.js';
import { EvidenceRepo } from '../src/evidence-repo.js';
import type {
  DeviceBrokerPort,
  DeviceLeaseAcquireInput,
  DeviceLeaseReleaseOptions,
  BuildInstallPort,
  TimerPort,
  MobileVerifierDeps,
} from '../src/ports.js';

const tmpDirs: string[] = [];
const openDbs: DatabaseSync[] = [];

function makeTmpDir(): string {
  const raw = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-mobrunner-test-'));
  const real = fs.realpathSync(raw);
  expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  tmpDirs.push(real);
  return real;
}

afterEach(() => {
  while (openDbs.length > 0) {
    try { openDbs.pop()?.close(); } catch { /* already closed */ }
  }
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
    expect(path.basename(real).startsWith('wb-mobrunner-test-')).toBe(true);
    fs.rmSync(real, { recursive: true, force: true });
  }
});

function makeTarget(platform: 'ios' | 'android', owned = true): DeviceTarget {
  return {
    id: 'dev-1',
    platform,
    kind: 'simulator',
    nativeId: 'UDID-SIM-0001',
    name: 'Fake Simulator',
    osVersion: '18.0',
    runtimeOrImage: '',
    modelIdentifier: 'iPhone17,1',
    ownedByWorkbench: owned,
    poolId: 'default',
    hostRunnerId: 'local',
    capabilities: defaultDeviceCapabilities(platform, 'simulator'),
    labels: {},
    state: 'clean',
  };
}

function makeLease(overrides: Partial<DeviceLease> = {}): DeviceLease {
  const now = Date.now();
  return {
    leaseId: 'lease-1',
    deviceId: 'dev-1',
    runnerId: 'runner-1',
    nativeId: 'UDID-SIM-0001',
    platform: 'ios',
    kind: 'simulator',
    ownedByWorkbench: true,
    fencingToken: 42,
    status: 'active',
    cleanupPolicy: 'L1',
    expiresAt: now + 120_000,
    ...overrides,
  };
}

class FakeBroker implements DeviceBrokerPort {
  readonly events: string[];
  lease: DeviceLease;
  target: DeviceTarget | undefined;
  acquireCalls: DeviceLeaseAcquireInput[] = [];
  releaseCalls: Array<{ leaseId: string; opts?: DeviceLeaseReleaseOptions }> = [];
  heartbeatCount = 0;

  constructor(events: string[], lease: DeviceLease = makeLease(), target?: DeviceTarget) {
    this.events = events;
    this.lease = lease;
    this.target = target ?? makeTarget(lease.platform, lease.ownedByWorkbench);
  }

  async acquire(input: DeviceLeaseAcquireInput): Promise<DeviceLease> {
    this.events.push('acquire');
    this.acquireCalls.push(input);
    return { ...this.lease };
  }

  async release(leaseId: string, opts?: DeviceLeaseReleaseOptions): Promise<DeviceLease> {
    this.events.push(`release:${opts?.finalState ?? 'default'}`);
    this.releaseCalls.push({ leaseId, opts });
    return { ...this.lease, status: 'released' };
  }

  async heartbeat(): Promise<DeviceLease> {
    this.events.push('heartbeat');
    this.heartbeatCount += 1;
    return { ...this.lease };
  }

  resolveTarget(): DeviceTarget | undefined {
    return this.target;
  }
}

type ActBehavior = (action: UiAction, scenarioActIndex: number) => Partial<UiActionResult> | Promise<Partial<UiActionResult>>;

class FakeUiDriver implements UiDriver {
  readonly kind: 'baguette' | 'sim-use';
  readonly events: string[];
  behavior: ActBehavior;
  screenOutline = 'Home Screen: Ready label Home_OK button';
  actCalls: UiAction[] = [];
  launchCalls = 0;
  scenarioActCount = 0;
  screenshotCount = 0;
  captureShouldFail = false;
  conditionsSeen: DeviceCondition[] = [];

  constructor(events: string[], behavior?: ActBehavior, kind: 'baguette' | 'sim-use' = 'baguette') {
    this.events = events;
    this.kind = kind;
    this.behavior = behavior ?? (() => ({ verdict: 'confirmed', ok: true, summary: 'confirmed', changed: true }));
  }

  supports(_target: DeviceTarget): boolean {
    return true;
  }

  async observe(_lease: DeviceLease): Promise<UiObservation> {
    this.events.push('observe');
    return {
      outline: this.screenOutline,
      affordances: [{ label: 'Home_OK' }],
      capturedAt: Date.now(),
    };
  }

  async act(_lease: DeviceLease, action: UiAction): Promise<UiActionResult> {
    this.actCalls.push(action);
    if (action.kind === 'launch_app') {
      this.launchCalls += 1;
      this.events.push('act:launch_app');
      return { verdict: 'confirmed', ok: true, summary: 'launched', crashDetected: false, changed: true };
    }
    if (action.kind === 'terminate_app' || action.kind === 'install_app') {
      this.events.push(`act:${action.kind}`);
      return { verdict: 'confirmed', ok: true, summary: action.kind, crashDetected: false, changed: false };
    }
    this.scenarioActCount += 1;
    this.events.push(`act:${action.kind}`);
    const r = await this.behavior(action, this.scenarioActCount);
    return {
      summary: '',
      crashDetected: false,
      verdict: 'confirmed',
      ...r,
    } as UiActionResult;
  }

  async capture(_lease: DeviceLease, kind: 'screenshot' | 'logs' | 'video_start' | 'video_stop'): Promise<{ sha256: string; sizeBytes: number; mediaType?: string; kind?: string }> {
    this.events.push(`capture:${kind}`);
    if (this.captureShouldFail) throw new Error('capture failed because simulator offline');
    const content = `${kind}-capture-${++this.screenshotCount}`;
    return { sha256: crypto.createHash('sha256').update(content).digest('hex'), sizeBytes: content.length, kind };
  }

  async setCondition(_lease: DeviceLease, condition: DeviceCondition): Promise<void> {
    DeviceConditionSchema.parse(condition);
    this.conditionsSeen.push(condition);
    this.events.push(`setCondition:${condition.kind}`);
  }
}

function makeBuildPort(events: string[]): BuildInstallPort & { installedSha: string; installs: number } {
  const state = { installedSha: 'build-sha-abc', installs: 0 };
  const out = {
    get installedSha() { return state.installedSha; },
    set installedSha(v: string) { state.installedSha = v; },
    get installs() { return state.installs; },
    resetApp: async (_req: { level: 'L1' | 'L2' }) => {
      events.push(`build.reset:${_req.level}`);
    },
    install: async (req: { artifactPath?: string }) => {
      events.push('build.install');
      return { ok: true, buildArtifactSha: state.installedSha, summary: 'installed ' + String(req.artifactPath ?? '') };
    },
    computeArtifactSha: (_p: string) => state.installedSha,
  };
  return out;
}

function makeScenario(id: string, steps: UiAction[], criteria = ['Home_OK label visible']): MobileScenarioSpec {
  return MobileScenarioSpecSchema.parse({
    id,
    name: `Scenario ${id}`,
    successCriteria: criteria,
    steps,
  });
}

function makeSpec(scenarios: MobileScenarioSpec[], overrides: Record<string, unknown> = {}): MobileVerifySpec {
  return MobileVerifySpecSchema.parse({
    projectId: 'proj',
    taskId: undefined,
    treeHash: 'tree-aaa-1111',
    platform: 'ios',
    gateId: 'mobile_ui_gate',
    bundleId: 'com.example.app',
    buildArtifactSha: 'build-sha-abc',
    appArtifactPath: '/tmp/fake-build.app',
    scenarios,
    maxUiStepsPerScenario: 20,
    ...overrides,
  });
}

class FakeTimer implements TimerPort {
  private nextId = 1;
  private timers = new Map<number, { fn: () => void; ms: number }>();
  clearedCount = 0;

  setInterval(fn: () => void, ms: number): unknown {
    const id = this.nextId++;
    this.timers.set(id, { fn, ms });
    return id;
  }

  clearInterval(handle: unknown): void {
    this.timers.delete(handle as number);
    this.clearedCount += 1;
  }

  async tick(times: number): Promise<void> {
    for (let i = 0; i < times; i++) {
      for (const t of Array.from(this.timers.values())) {
        t.fn();
        await Promise.resolve();
        await Promise.resolve();
      }
    }
  }

  get activeCount(): number {
    return this.timers.size;
  }
}

describe('M3-EVD-02 MobileVerifier pipeline', () => {
  it('passing run follows strict pipeline order (lease->cleanup->condition->install->launch->scenarios->capture->release clean) and binds treeHash/buildArtifactSha', async () => {
    const events: string[] = [];
    const broker = new FakeBroker(events);
    const driver = new FakeUiDriver(events);
    const build = makeBuildPort(events);
    const timer = new FakeTimer();

    const sc1 = makeScenario('sc-login', [
      { kind: 'tap', label: 'LoginButton' },
      { kind: 'wait', label: 'Home_OK', timeoutMs: 2000 },
    ]);
    const sc2 = makeScenario('sc-tab', [{ kind: 'tap', label: 'Tab2' }]);
    const spec = makeSpec([sc1, sc2]);

    const deps: MobileVerifierDeps = {
      broker,
      drivers: driver,
      build,
      timer,
      heartbeatIntervalMs: 100,
      conditions: [{ kind: 'network', network: 'offline' }],
    };

    const verifier = new MobileVerifier(deps);
    const { evidence, report } = await verifier.runWithReport(spec);

    expect(evidence).toHaveLength(2);
    for (const ev of evidence) {
      expect(() => VerificationEvidenceSchema.parse(ev)).not.toThrow();
      expect(ev.verdict).toBe('pass');
      expect(ev.treeHash).toBe('tree-aaa-1111');
      expect(ev.buildArtifactSha).toBe('build-sha-abc');
      expect(ev.deviceId).toBe('dev-1');
      expect(ev.kind).toBe('ui_test');
      expect(ev.artifacts.length).toBeGreaterThan(0);
    }

    const idxOf = (label: string) => events.indexOf(label);
    expect(idxOf('acquire')).toBe(0);
    expect(idxOf('acquire')).toBeLessThan(idxOf('build.reset:L1'));
    expect(idxOf('build.reset:L1')).toBeLessThan(idxOf('setCondition:network'));
    expect(idxOf('setCondition:network')).toBeLessThan(idxOf('build.install'));
    expect(idxOf('build.install')).toBeLessThan(idxOf('act:launch_app'));
    expect(idxOf('act:launch_app')).toBeLessThan(idxOf('act:tap'));
    expect(idxOf('act:tap')).toBeLessThan(idxOf('capture:screenshot'));
    expect(idxOf('capture:screenshot')).toBeLessThan(idxOf('release:clean'));
    expect(broker.releaseCalls).toHaveLength(1);
    expect(broker.releaseCalls[0].opts?.finalState).toBe('clean');

    // Heartbeat timer cleared on release: advancing fake timer produces no further heartbeats.
    const hbAfter = broker.heartbeatCount;
    await timer.tick(5);
    expect(broker.heartbeatCount).toBe(hbAfter);
    expect(timer.activeCount).toBe(0);
    expect(report.gateEvaluation.pass).toBe(true);
    expect(report.evidenceValid).toBe(true);
  });

  it('LeaseLifecycle heartbeat uses injected TimerPort and stops on release; dirty release on non-pass', async () => {
    const events: string[] = [];
    const broker = new FakeBroker(events);
    const timer = new FakeTimer();
    const lc = new LeaseLifecycle({ broker, lease: broker.lease, ttlMs: 3000, heartbeatIntervalMs: 1000, timer });
    lc.start();
    await timer.tick(3);
    expect(broker.heartbeatCount).toBe(3);

    const out = await lc.release('dirty', 'test_dirty');
    expect(out.released).toBe(true);
    expect(out.finalState).toBe('dirty');
    await timer.tick(5);
    expect(broker.heartbeatCount).toBe(3);

    // Second release is idempotent (no second broker.release call).
    await lc.release('clean');
    expect(broker.releaseCalls).toHaveLength(1);
  });

  it('assertion failure (wait label sent_no_change) aborts remaining steps of scenario with fail verdict and dirty lease release', async () => {
    const events: string[] = [];
    const broker = new FakeBroker(events);
    const driver = new FakeUiDriver(events, (action) => {
      if (action.kind === 'wait') return { verdict: 'sent_no_change', ok: false, changed: false, summary: 'label Home_OK not appeared' };
      return { verdict: 'confirmed', ok: true, summary: 'ok' };
    });

    const sc = makeScenario('sc-assert', [
      { kind: 'tap', label: 'Go' },
      { kind: 'wait', label: 'Home_OK', timeoutMs: 1000 },
      { kind: 'tap', label: 'ShouldNotRunAfterFailure' },
    ]);
    const spec = makeSpec([sc]);
    const { evidence, report } = await runMobileVerificationDetailed(spec, { broker, drivers: driver });

    expect(evidence).toHaveLength(1);
    expect(evidence[0].verdict).toBe('fail');
    expect(evidence[0].treeHash).toBe('tree-aaa-1111');
    expect(report.scenarioResults[0].reasonCode).toBe('ASSERTION_FAILED');
    expect(report.scenarioResults[0].steps).toHaveLength(2); // 3rd step aborted
    expect(events.some((e) => e === 'act:tap')).toBe(true);
    expect(broker.releaseCalls).toHaveLength(1);
    expect(broker.releaseCalls[0].opts?.finalState).toBe('dirty');
  });

  it('simulator disconnect mid-scenario yields infrastructure_error evidence with treeHash binding, aborts remaining scenarios and still releases lease', async () => {
    const events: string[] = [];
    const broker = new FakeBroker(events);
    const driver = new FakeUiDriver(events, (_a, n) => {
      if (n === 1) throw new Error('simulator offline: CoreSimulator device disconnected');
      return { verdict: 'confirmed', ok: true };
    });
    driver.captureShouldFail = true; // capture on dead simulator also throws; pipeline must tolerate.

    const sc1 = makeScenario('sc-offline', [
      { kind: 'tap', label: 'Boom' },
      { kind: 'tap', label: 'NeverReached' },
    ]);
    const sc2 = makeScenario('sc-second', [{ kind: 'tap', label: 'Other' }]);
    const spec = makeSpec([sc1, sc2]);

    const { evidence, report } = await runMobileVerificationDetailed(spec, { broker, drivers: driver });

    expect(evidence).toHaveLength(2); // 1:1 scenario evidence mapping, unexecuted marked inconclusive
    expect(evidence[0].verdict).toBe('infrastructure_error');
    expect(evidence[0].treeHash).toBe('tree-aaa-1111');
    expect(evidence[1].verdict).toBe('inconclusive');
    expect(report.abortedRemainingScenarios).toBe(true);
    expect(report.scenarioResults[0].steps).toHaveLength(1);
    expect(broker.releaseCalls).toHaveLength(1);
    expect(broker.releaseCalls[0].opts?.finalState).toBe('dirty');
    expect(report.gateEvaluation.pass).toBe(false);
  });

  it('step 3 throwing exception still releases lease in finally exactly once and returns non-pass evidence', async () => {
    const events: string[] = [];
    const broker = new FakeBroker(events);
    const driver = new FakeUiDriver(events, (_a, n) => {
      if (n === 3) throw new Error('unexpected actuator failure at step 3');
      return { verdict: 'confirmed', ok: true };
    });

    const sc = makeScenario('sc-step3-throw', [
      { kind: 'tap', label: 's1' },
      { kind: 'tap', label: 's2' },
      { kind: 'tap', label: 's3' },
      { kind: 'tap', label: 's4' },
      { kind: 'tap', label: 's5' },
    ]);
    const spec = makeSpec([sc]);
    const evidence = await runMobileVerification(spec, { broker, drivers: driver });

    expect(driver.scenarioActCount).toBe(3); // steps 4 & 5 never executed
    expect(broker.releaseCalls).toHaveLength(1);
    expect(broker.releaseCalls[0].opts?.finalState).toBe('dirty');
    expect(evidence).toHaveLength(1);
    expect(evidence[0].verdict).not.toBe('pass');
    expect(evidence[0].treeHash).toBe('tree-aaa-1111');
  });

  it('maxUiStepsPerScenario cap stops runaway step loops deterministically with inconclusive evidence', async () => {
    const events: string[] = [];
    const broker = new FakeBroker(events);
    const driver = new FakeUiDriver(events, () => ({ verdict: 'confirmed', ok: true, changed: true }));
    const manySteps: UiAction[] = Array.from({ length: 25 }, (_, i) => ({ kind: 'tap', label: `btn_${i}` }));
    const sc = makeScenario('sc-cap', manySteps);
    const spec = makeSpec([sc], { maxUiStepsPerScenario: 4 });

    const { evidence, report } = await runMobileVerificationDetailed(spec, { broker, drivers: driver });
    expect(driver.scenarioActCount).toBe(4);
    expect(report.scenarioResults[0].steps).toHaveLength(4);
    expect(report.scenarioResults[0].reasonCode).toBe('MAX_UI_STEPS_EXCEEDED');
    expect(evidence[0].verdict).toBe('inconclusive');
    expect(broker.releaseCalls[0].opts?.finalState).toBe('dirty');

    // Also 3 consecutive no-progress sent_no_change stops early.
    const driver2 = new FakeUiDriver(events, () => ({ verdict: 'sent_no_change', ok: false, changed: false }));
    const sc2 = makeScenario('sc-stagnation', Array.from({ length: 20 }, (_, i) => ({ kind: 'tap', label: `x${i}` })));
    const { report: r2 } = await runMobileVerificationDetailed(makeSpec([sc2]), { broker: new FakeBroker(events), drivers: driver2 });
    expect(r2.scenarioResults[0].reasonCode).toBe('NO_PROGRESS_3_CONSECUTIVE');
    expect(r2.scenarioResults[0].steps).toHaveLength(3);
  });

  it('marks evidence invalid/inconclusive when before/after treeHash changed by background writer', async () => {
    const events: string[] = [];
    const broker = new FakeBroker(events);
    let currentTree = 'tree-aaa-1111';
    // Simulate background writer mutating working tree right after first scenario step.
    const driver = new FakeUiDriver(events, () => {
      currentTree = 'tree-tampered-9999';
      return { verdict: 'confirmed', ok: true };
    });

    const sc = makeScenario('sc-tamper', [{ kind: 'tap', label: 'OK' }]);
    const spec = makeSpec([sc], { treeHash: 'tree-aaa-1111' });
    const { evidence, report } = await runMobileVerificationDetailed(spec, {
      broker,
      drivers: driver,
      computeTreeHash: () => currentTree,
    });

    expect(report.treeHashConsistent).toBe(false);
    expect(report.evidenceValid).toBe(false);
    expect(evidence[0].verdict).toBe('inconclusive');
    expect(evidence[0].treeHash).toBe('tree-aaa-1111');
    expect(evidence[0].summary).toContain('INVALIDATED');
    expect(report.gateEvaluation.pass).toBe(false);
    expect(broker.releaseCalls[0].opts?.finalState).toBe('dirty');
  });

  it('refuses non-owned device (never resets/installs) and refuses buildArtifactSha mismatch and missing successCriteria', async () => {
    // A) Non-owned lease: zero reset/install/launch on user simulator.
    const ev1: string[] = [];
    const broker1 = new FakeBroker(ev1, makeLease({ ownedByWorkbench: false, cleanupPolicy: 'L2' }), makeTarget('ios', false));
    const driver1 = new FakeUiDriver(ev1);
    const build1 = makeBuildPort(ev1);
    const r1 = await runMobileVerificationDetailed(makeSpec([makeScenario('a', [{ kind: 'tap', label: 'x' }])]), {
      broker: broker1,
      drivers: driver1,
      build: build1,
    });
    expect(r1.report.ownedByWorkbenchOk).toBe(false);
    expect(ev1.some((e) => e.startsWith('build.reset'))).toBe(false);
    expect(ev1.includes('build.install')).toBe(false);
    expect(ev1.includes('act:launch_app')).toBe(false);
    expect(broker1.releaseCalls).toHaveLength(1);
    expect(r1.evidence[0].verdict).not.toBe('pass');

    // B) Build artifact hash mismatch between spec and installed app.
    const ev2: string[] = [];
    const driver2 = new FakeUiDriver(ev2);
    const build2 = makeBuildPort(ev2);
    build2.installedSha = 'different-build-sha';
    const r2 = await runMobileVerificationDetailed(makeSpec([makeScenario('b', [{ kind: 'tap', label: 'x' }])]), {
      broker: new FakeBroker(ev2),
      drivers: driver2,
      build: build2,
    });
    expect(r2.report.buildHashMismatch).toBe(true);
    expect(driver2.scenarioActCount).toBe(0);
    expect(r2.evidence[0].verdict).toBe('inconclusive');

    // C) Missing written successCriteria refuses model self-report pass without running steps.
    const ev3: string[] = [];
    const driver3 = new FakeUiDriver(ev3);
    const badScenario = { ...makeScenario('c', [{ kind: 'tap', label: 'x' }]), successCriteria: [] } as MobileScenarioSpec;
    const specRaw = { ...makeSpec([makeScenario('c-ok', [{ kind: 'tap', label: 'x' }])]), scenarios: [badScenario] };
    const spec = MobileVerifySpecSchema.safeParse(specRaw);
    // Bypass strict input zod to test runtime guard directly as well.
    const r3 = await runMobileVerificationDetailed(specRaw as never, { broker: new FakeBroker(ev3), drivers: driver3 });
    expect(r3.evidence[0].verdict).toBe('inconclusive');
    expect(spec.success).toBe(false); // schema rejects empty successCriteria; runtime guard also catches it
  });

  it('app crash_detected stops scenario immediately with fail verdict and crash artifacts in evidence', async () => {
    const ev: string[] = [];
    const driver = new FakeUiDriver(ev, (_a, n) => {
      if (n === 1) return { verdict: 'crash_detected', crashDetected: true, summary: 'SIGABRT fatal exception in app', crashArtifactId: 'crash-log-1' };
      return { verdict: 'confirmed', ok: true };
    });
    const sc = makeScenario('sc-crash', [
      { kind: 'tap', label: 'CrashButton' },
      { kind: 'tap', label: 'AfterCrash' },
    ]);
    const { evidence, report } = await runMobileVerificationDetailed(makeSpec([sc]), { broker: new FakeBroker(ev), drivers: driver });
    expect(evidence[0].verdict).toBe('fail');
    expect(report.scenarioResults[0].crashDetected).toBe(true);
    expect(report.scenarioResults[0].steps).toHaveLength(1);
    expect(evidence[0].artifacts.length).toBeGreaterThan(0);
  });

  it('persists VerificationEvidence via EvidenceRepo to real SQLite verification_evidence table (003)', async () => {
    const dir = makeTmpDir();
    const db = new DatabaseSync(path.join(dir, 'state.sqlite'));
    openDbs.push(db);
    db.exec('PRAGMA foreign_keys = ON;');
    db.exec(fs.readFileSync('packages/storage/migrations/001_core.sql', 'utf8'));
    db.exec(fs.readFileSync('packages/storage/migrations/003_workflow_verification.sql', 'utf8'));

    const now = Date.now();
    db.prepare('INSERT INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)')
      .run('task-ev-1', 'task-ev-1', 'objective', 'pending', 'A2', '{}', '{}', now, now);

    const events: string[] = [];
    const spec = makeSpec([makeScenario('sc-persist', [{ kind: 'tap', label: 'OK' }])], { taskId: 'task-ev-1' });
    const evidence = await runMobileVerification(spec, {
      broker: new FakeBroker(events),
      drivers: new FakeUiDriver(events),
      build: makeBuildPort(events),
      db,
    });

    expect(evidence).toHaveLength(1);
    const repo = new EvidenceRepo(db);
    const rows = repo.listForGate({ gateId: 'mobile_ui_gate', taskId: 'task-ev-1' });
    expect(rows).toHaveLength(1);
    expect(rows[0].id).toBe(evidence[0].id);
    expect(rows[0].treeHash).toBe('tree-aaa-1111');
    expect(rows[0].verdict).toBe('pass');
    expect(rows[0].buildArtifactSha).toBe('build-sha-abc');
  });

  it('MobileVerifier and MobileVerifierDeps do not import concrete devices or ui-driver packages (structural ports only)', () => {
    const srcRunner = fs.readFileSync(path.join(process.cwd(), 'packages/verification/src/mobile-runner.ts'), 'utf8');
    const srcPorts = fs.readFileSync(path.join(process.cwd(), 'packages/verification/src/ports.ts'), 'utf8');
    const srcTest = fs.readFileSync(path.join(process.cwd(), 'packages/verification/test/mobile-runner.test.ts'), 'utf8');
    const devNeedle = ['from', "'@wb/devices'"].join(' ');
    const uiNeedle = ['from', "'@wb/ui-driver'"].join(' ');
    for (const txt of [srcRunner, srcPorts, srcTest]) {
      expect(txt).not.toContain(devNeedle);
      expect(txt).not.toContain(uiNeedle);
    }
    expect(srcTest).toContain("from '@wb/contracts/devices'");
  });
});
