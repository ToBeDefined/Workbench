import crypto from 'node:crypto';
import { DeviceConditionSchema, defaultDeviceCapabilities } from '@wb/contracts/devices';
import type { DeviceLease, DeviceTarget, DeviceCondition } from '@wb/contracts/devices';
import type { ArtifactRef } from '@wb/contracts/evidence';
import { VerificationEvidenceSchema } from '@wb/contracts/verification';
import type { VerificationEvidence, MobileVerifySpec, MobileScenarioSpec } from '@wb/contracts/verification';
import type { MobileVerifierDeps, EvidenceRepositoryPort, SqliteDbLike } from './ports.js';
import { resolveUiDriverFromSource } from './ports.js';
import { EvidenceRepo } from './evidence-repo.js';
import { evaluateGates } from './gate-evaluator.js';
import type { GateEvaluationOutput } from './gate-evaluator.js';
import { classifyFailure } from './failure-classify.js';
import { LeaseLifecycle, planCleanupPolicy } from './lease-lifecycle.js';
import type { LeaseReleaseOutcome } from './lease-lifecycle.js';
import { executeScenario } from './scenario-exec.js';
import type { ScenarioRunResult, ScenarioVerdict } from './scenario-exec.js';

export interface MobileVerifyReport {
  runId: string;
  gateId: string;
  platform: 'ios' | 'android';
  treeHashBound: string;
  treeHashBefore: string;
  treeHashAfter: string;
  treeHashConsistent: boolean;
  evidenceValid: boolean;
  invalidationReason?: string | undefined;
  buildArtifactSha?: string | undefined;
  buildHashMismatch: boolean;
  deviceId?: string | undefined;
  leaseId?: string | undefined;
  ownedByWorkbenchOk: boolean;
  cleanupLevel: 'none' | 'L1' | 'L2';
  conditionsApplied: number;
  abortedRemainingScenarios: boolean;
  pipelineError?: string | undefined;
  warnings: string[];
  scenarioResults: ScenarioRunResult[];
  release: LeaseReleaseOutcome;
  gateEvaluation: GateEvaluationOutput;
  persistedIds: string[];
}

export interface MobileVerifyRunOutput {
  evidence: VerificationEvidence[];
  report: MobileVerifyReport;
}

function sha256Hex(s: string): string {
  return crypto.createHash('sha256').update(s, 'utf8').digest('hex');
}

function toArtifactRef(input: unknown, kindHint: string): ArtifactRef | null {
  if (typeof input === 'string' && input.trim()) {
    return { sha256: sha256Hex(`artifact:${input}`), sizeBytes: 0, kind: kindHint, preview: input.slice(0, 300) };
  }
  if (input && typeof input === 'object') {
    const r = input as Record<string, unknown>;
    const shaRaw = typeof r.sha256 === 'string' ? r.sha256.toLowerCase() : '';
    const sha = /^[0-9a-f]{64}$/.test(shaRaw) ? shaRaw : sha256Hex(JSON.stringify(r));
    const size = typeof r.sizeBytes === 'number' && Number.isFinite(r.sizeBytes) && r.sizeBytes >= 0 ? Math.floor(r.sizeBytes) : 0;
    const out: ArtifactRef = { sha256: sha, sizeBytes: size };
    if (typeof r.mediaType === 'string') out.mediaType = r.mediaType;
    if (typeof r.kind === 'string') out.kind = r.kind;
    else out.kind = kindHint;
    if (typeof r.preview === 'string') out.preview = r.preview.slice(0, 4000);
    return out;
  }
  return null;
}

function dedupArtifacts(items: ArtifactRef[]): ArtifactRef[] {
  const seen = new Set<string>();
  const out: ArtifactRef[] = [];
  for (const a of items) {
    if (!seen.has(a.sha256)) {
      seen.add(a.sha256);
      out.push(a);
    }
  }
  return out;
}

function makeSkippedResult(sc: MobileScenarioSpec, clock: () => number, reasonCode: string, summary: string, verdict: ScenarioVerdict, failureCategory: ScenarioRunResult['failureCategory'] = 'inconclusive', crashDetected = false): ScenarioRunResult {
  const now = Math.max(0, Math.floor(clock()));
  return {
    scenarioId: sc.id,
    scenarioName: sc.name,
    successCriteria: sc.successCriteria ?? [],
    verdict,
    failureCategory,
    reasonCode,
    summary,
    steps: [],
    crashDetected,
    crashArtifactIds: [],
    screenshotArtifactIds: [],
    startedAt: now,
    endedAt: now,
    durationMs: 0,
    stoppedEarly: true,
    maxSteps: sc.maxUiSteps ?? 50,
    stepsPlanned: sc.steps?.length ?? 0,
  };
}

async function safeComputeCurrentTreeHash(spec: MobileVerifySpec, deps: MobileVerifierDeps): Promise<string> {
  if (deps.computeTreeHash) return String(await deps.computeTreeHash(deps.worktreePath));
  if (deps.getCurrentTreeHash) return String(await deps.getCurrentTreeHash());
  return spec.treeHash;
}

export async function runMobileVerificationDetailed(spec: MobileVerifySpec, deps: MobileVerifierDeps): Promise<MobileVerifyRunOutput> {
  const runId = `mvr_${crypto.randomUUID().slice(0, 12)}`;
  const gateId = spec.gateId ?? 'mobile_ui';
  const clock = deps.clock ?? deps.now ?? (() => Date.now());
  const maxStepsGlobal = spec.maxUiStepsPerScenario && spec.maxUiStepsPerScenario > 0 ? spec.maxUiStepsPerScenario : 50;
  const scenarios = spec.scenarios ?? [];
  const resultsByIdx: Array<ScenarioRunResult | null> = scenarios.map(() => null);
  const warnings: string[] = [];

  let lease: DeviceLease | undefined;
  let lifecycle: LeaseLifecycle | undefined;
  let ownedByWorkbenchOk = false;
  let cleanupLevel: 'none' | 'L1' | 'L2' = 'none';
  let conditionsApplied = 0;
  let buildHashMismatch = false;
  let abortedRemaining = false;
  let pipelineError: string | undefined;
  let boundBuildArtifactSha: string | undefined = spec.buildArtifactSha;
  let driver: ReturnType<typeof resolveUiDriverFromSource> | undefined;
  const finalCaptureArtifacts: ArtifactRef[] = [];
  let treeHashBefore = spec.treeHash;
  let treeHashAfter = spec.treeHash;

  const recordRemainingAsSkipped = (startIdx: number, reasonCode: string, msg: string, verdict: ScenarioVerdict, category: ScenarioRunResult['failureCategory'] = 'inconclusive') => {
    for (let j = startIdx; j < scenarios.length; j++) {
      if (resultsByIdx[j] === null) {
        resultsByIdx[j] = makeSkippedResult(scenarios[j], clock, reasonCode, msg, verdict, category);
      }
    }
  };

  // Step 1: acquire lease.
  try {
    const reqInput = (spec.requirement ?? { platform: spec.platform }) as Record<string, unknown>;
    lease = await deps.broker.acquire({
      requirement: { platform: spec.platform, allowOwnedOnly: true, ...reqInput },
      owner: {
        runnerId: deps.leaseRunnerId ?? 'mobile-verifier',
        taskId: spec.taskId,
        workUnitId: spec.workUnitId,
      },
      ttlMs: deps.leaseTtlMs ?? 60_000,
    });
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    const cls = classifyFailure({ message: msg });
    const verdict: ScenarioVerdict = cls.category === 'infrastructure_error' ? 'infrastructure_error' : 'inconclusive';
    pipelineError = `lease acquire failed: ${msg}`;
    recordRemainingAsSkipped(0, cls.reasonCode, pipelineError, verdict, cls.category);
    treeHashAfter = await safeComputeCurrentTreeHash(spec, deps).catch(() => spec.treeHash);
    return finalizeRun(spec, deps, {
      runId,
      gateId,
      treeHashBefore,
      treeHashAfter,
      resultsByIdx,
      scenarios,
      buildArtifactSha: boundBuildArtifactSha,
      buildHashMismatch,
      ownedByWorkbenchOk: false,
      cleanupLevel,
      conditionsApplied,
      abortedRemaining: true,
      pipelineError,
      warnings,
      release: { attempted: false, released: false, finalState: 'dirty' },
      clock,
    });
  }

  // Lease acquired: everything inside this block is guaranteed by outer finally to release the lease.
  const ttlMs = deps.leaseTtlMs ?? 60_000;
  lifecycle = new LeaseLifecycle({
    broker: deps.broker,
    lease,
    ttlMs,
    heartbeatIntervalMs: deps.heartbeatIntervalMs,
    timer: deps.timer,
    onHeartbeatError: (e) => warnings.push(`lease heartbeat error: ${e instanceof Error ? e.message : String(e)}`),
  });
  lifecycle.start();

  let finalStateForRelease: 'clean' | 'dirty' = 'dirty';
  let releaseOutcome: LeaseReleaseOutcome = { attempted: false, released: false, finalState: 'dirty' };

  try {
    treeHashBefore = await safeComputeCurrentTreeHash(spec, deps);
    ownedByWorkbenchOk = lease.ownedByWorkbench === true;

    // Resolve DeviceTarget for UiDriver.supports and capability checks.
    let target: DeviceTarget | undefined;
    if (deps.broker.resolveTarget) target = await deps.broker.resolveTarget(lease.deviceId);
    else if (deps.broker.getTarget) target = await deps.broker.getTarget(lease.deviceId);
    if (!target) {
      const attached = (lease as unknown as { target?: DeviceTarget }).target;
      if (attached && typeof attached === 'object') target = attached;
    }
    if (!target) {
      target = {
        id: lease.deviceId,
        platform: lease.platform,
        kind: lease.kind,
        nativeId: lease.nativeId,
        name: lease.nativeId,
        osVersion: '',
        runtimeOrImage: '',
        modelIdentifier: '',
        ownedByWorkbench: lease.ownedByWorkbench,
        poolId: 'default',
        hostRunnerId: lease.runnerId ?? 'local',
        capabilities: defaultDeviceCapabilities(lease.platform, lease.kind),
        labels: {},
      };
    }
    if (target.ownedByWorkbench === false) ownedByWorkbenchOk = false;

    if (!ownedByWorkbenchOk) {
      throw Object.assign(new Error('Device is not ownedByWorkbench; refusing reset/install on user device'), { reasonCode: 'DEVICE_NOT_OWNED_BY_WORKBENCH' });
    }

    const driverSource = deps.drivers ?? deps.driverRegistry;
    if (!driverSource) throw new Error('MobileVerifierDeps requires drivers or driverRegistry port');
    driver = resolveUiDriverFromSource(driverSource, target, spec.platform);

    // Cleanup policy -> L1/L2 reset.
    const cleanup = planCleanupPolicy(lease.cleanupPolicy, target.state, ownedByWorkbenchOk);
    cleanupLevel = cleanup.level;
    if (cleanup.level === 'L1' || cleanup.level === 'L2') {
      const appBundle = spec.bundleId ?? spec.applicationId;
      if (deps.build?.resetApp) {
        const r = await deps.build.resetApp({
          lease,
          target,
          level: cleanup.level,
          bundleId: spec.bundleId,
          applicationId: spec.applicationId,
        });
        if (r && typeof r === 'object' && r.ok === false) {
          throw new Error(`resetApp ${cleanup.level} failed: ${r.error ?? r.summary ?? 'unknown'}`);
        }
      } else if (appBundle) {
        // Best-effort L1 app restart fallback when BuildInstallPort has no resetApp hook.
        await driver.act(lease, { kind: 'terminate_app', bundleId: appBundle, applicationId: appBundle });
      } else {
        warnings.push(`${cleanup.level} requested without build.resetApp port and no bundleId; proceeded without reset`);
      }
    }

    // setCondition (arm) before install per frozen pipeline order.
    const rawConds: unknown = deps.conditions ?? (spec as unknown as { conditions?: unknown }).conditions ?? spec.requirement?.conditions;
    if (Array.isArray(rawConds) && rawConds.length > 0) {
      for (const raw of rawConds) {
        const cond = DeviceConditionSchema.parse(raw) as DeviceCondition;
        if (!driver.setCondition) {
          warnings.push(`driver lacks setCondition; condition '${cond.kind}' not applied`);
          continue;
        }
        await driver.setCondition(lease, cond, { timeoutMs: 15_000 });
        conditionsApplied += 1;
      }
    }

    // install and verify app/apk build hash.
    if (spec.appArtifactPath) {
      let computedSha: string | undefined;
      if (deps.build?.computeArtifactSha) {
        computedSha = String(await deps.build.computeArtifactSha(spec.appArtifactPath));
      }
      let installedSha: string | undefined;
      if (deps.build?.install) {
        const res = await deps.build.install({
          lease,
          target,
          platform: spec.platform,
          artifactPath: spec.appArtifactPath,
          bundleId: spec.bundleId,
          applicationId: spec.applicationId,
          expectedBuildArtifactSha: spec.buildArtifactSha ?? computedSha,
        });
        if (!res.ok) {
          const cls = classifyFailure({ message: res.error ?? res.summary ?? 'app install failed' });
          throw Object.assign(new Error(`Install failed: ${res.error ?? res.summary ?? ''}`), { reasonCode: cls.reasonCode, infraCategory: cls.category });
        }
        installedSha = res.buildArtifactSha ?? res.sha256;
      } else {
        const installAction: { kind: 'install_app'; artifactPath: string; sha256?: string } = { kind: 'install_app', artifactPath: spec.appArtifactPath };
        const expectSha = spec.buildArtifactSha ?? computedSha;
        if (expectSha !== undefined) installAction.sha256 = expectSha;
        const actRes = await driver.act(lease, installAction, { timeoutMs: 120_000 });
        if (actRes.verdict === 'crash_detected' || actRes.crashDetected || actRes.ok === false) {
          throw new Error(`Install action failed: ${actRes.summary ?? actRes.verdict}`);
        }
      }

      const actualSha = installedSha ?? computedSha ?? spec.buildArtifactSha;
      boundBuildArtifactSha = spec.buildArtifactSha ?? actualSha;
      if (spec.buildArtifactSha && actualSha && spec.buildArtifactSha !== actualSha) {
        buildHashMismatch = true;
        throw Object.assign(new Error(`Build artifact hash mismatch: expected ${spec.buildArtifactSha}, actual installed ${actualSha}`), { reasonCode: 'BUILD_ARTIFACT_HASH_MISMATCH' });
      }
    }

    // launch (relaunch).
    const launchAction: { kind: 'launch_app'; restart: boolean; bundleId?: string; applicationId?: string } = { kind: 'launch_app', restart: true };
    if (spec.bundleId) launchAction.bundleId = spec.bundleId;
    if (spec.applicationId) launchAction.applicationId = spec.applicationId;
    const launchRes = await driver.act(lease, launchAction, { timeoutMs: 30_000 });
    if (launchRes.verdict === 'crash_detected' || launchRes.crashDetected) {
      for (let i = 0; i < scenarios.length; i++) {
        resultsByIdx[i] = makeSkippedResult(scenarios[i], clock, 'APP_CRASH_ON_LAUNCH', `App crashed on launch: ${launchRes.summary ?? ''}`, 'fail', 'product_fail', true);
      }
      pipelineError = 'app crashed on launch';
    } else {
      for (let i = 0; i < scenarios.length; i++) {
        const sc = scenarios[i];
        const sr = await executeScenario({
          driver,
          lease,
          scenario: sc,
          maxUiStepsPerScenario: maxStepsGlobal,
          clock,
        });
        resultsByIdx[i] = sr;
        if (sr.verdict === 'infrastructure_error') {
          // Device offline / XPC failure: remaining scenarios on dead device would be spurious -> abort remaining.
          abortedRemaining = true;
          recordRemainingAsSkipped(i + 1, 'SKIPPED_AFTER_DEVICE_INFRA_ERROR', `Skipped after device infrastructure error in scenario '${sc.id}'`, 'inconclusive');
          break;
        }
      }
    }
  } catch (err) {
    const e = err as { message?: string; reasonCode?: string };
    const msg = e?.message ?? String(err);
    pipelineError = msg;
    const reasonCode = e?.reasonCode ?? classifyFailure({ message: msg }).reasonCode;
    const cls = classifyFailure({ message: msg });
    const verdict: ScenarioVerdict = buildHashMismatch
      ? 'inconclusive'
      : reasonCode === 'DEVICE_NOT_OWNED_BY_WORKBENCH'
        ? 'infrastructure_error'
        : cls.category === 'infrastructure_error'
          ? 'infrastructure_error'
          : cls.category === 'product_fail'
            ? 'fail'
            : 'inconclusive';
    const cat: ScenarioRunResult['failureCategory'] = buildHashMismatch
      ? 'inconclusive'
      : reasonCode === 'DEVICE_NOT_OWNED_BY_WORKBENCH'
        ? 'infrastructure_error'
        : cls.category;
    recordRemainingAsSkipped(0, reasonCode, msg, verdict, cat);
    abortedRemaining = verdict === 'infrastructure_error';
  } finally {
    // Final captures (screenshot/log/crash) happen before lease release, and tolerate offline capture failure.
    if (driver && lease) {
      try {
        const shot = await driver.capture(lease, 'screenshot', { timeoutMs: 15_000 });
        const ref = toArtifactRef(shot, 'screenshot');
        if (ref) finalCaptureArtifacts.push(ref);
      } catch (e) {
        warnings.push(`final screenshot capture failed: ${e instanceof Error ? e.message : String(e)}`);
      }
      try {
        const logs = await driver.capture(lease, 'logs', { timeoutMs: 15_000 });
        const ref = toArtifactRef(logs, 'logs');
        if (ref) finalCaptureArtifacts.push(ref);
      } catch {
        // Logs capture optional; ignore on crashed/offline device.
      }
    }

    try {
      treeHashAfter = await safeComputeCurrentTreeHash(spec, deps);
    } catch (e) {
      treeHashAfter = 'unknown-after-error';
      warnings.push(`after treeHash check failed: ${e instanceof Error ? e.message : String(e)}`);
    }

    // Determine clean vs dirty release from scenario outcomes so far.
    const allFilled = resultsByIdx.every((r) => r !== null);
    const allPassSoFar = allFilled && resultsByIdx.every((r) => r!.verdict === 'pass');
    const treeConsistentSoFar = treeHashBefore === spec.treeHash && treeHashAfter === treeHashBefore;
    finalStateForRelease = allPassSoFar && treeConsistentSoFar && ownedByWorkbenchOk && !buildHashMismatch ? 'clean' : 'dirty';

    if (lifecycle && lease) {
      releaseOutcome = await lifecycle.release(finalStateForRelease, finalStateForRelease === 'clean' ? 'mobile_verification_passed' : 'mobile_verification_dirty');
    } else {
      releaseOutcome = { attempted: false, released: false, finalState: finalStateForRelease };
    }
  }

  return finalizeRun(spec, deps, {
    runId,
    gateId,
    treeHashBefore,
    treeHashAfter,
    resultsByIdx,
    scenarios,
    buildArtifactSha: boundBuildArtifactSha,
    buildHashMismatch,
    ownedByWorkbenchOk,
    cleanupLevel,
    conditionsApplied,
    abortedRemaining,
    pipelineError,
    warnings,
    release: releaseOutcome,
    finalCaptureArtifacts,
    clock,
    scenarioLeaseDeviceId: lease.deviceId,
    scenarioLeaseId: lease.leaseId,
    scenarioLeaseRunnerId: lease.runnerId ?? deps.leaseRunnerId,
  });
}

interface FinalizeArgs {
  runId: string;
  gateId: string;
  treeHashBefore: string;
  treeHashAfter: string;
  resultsByIdx: Array<ScenarioRunResult | null>;
  scenarios: MobileScenarioSpec[];
  buildArtifactSha?: string | undefined;
  buildHashMismatch: boolean;
  ownedByWorkbenchOk: boolean;
  cleanupLevel: 'none' | 'L1' | 'L2';
  conditionsApplied: number;
  abortedRemaining: boolean;
  pipelineError?: string | undefined;
  warnings: string[];
  release: LeaseReleaseOutcome;
  finalCaptureArtifacts?: ArtifactRef[];
  clock: () => number;
  scenarioLeaseDeviceId?: string | undefined;
  scenarioLeaseId?: string | undefined;
  scenarioLeaseRunnerId?: string | undefined;
}

function finalizeRun(
  spec: MobileVerifySpec,
  deps: MobileVerifierDeps,
  a: FinalizeArgs,
): MobileVerifyRunOutput {
  const treeHashConsistent = a.treeHashBefore === spec.treeHash && a.treeHashAfter === a.treeHashBefore && a.treeHashBefore.length > 0;
  let invalidationReason: string | undefined;
  if (!treeHashConsistent) {
    invalidationReason = `treeHash changed during verification (bound=${spec.treeHash}, before=${a.treeHashBefore}, after=${a.treeHashAfter}); evidence invalidated as stale`;
  } else if (!a.release.released && a.release.attempted) {
    a.warnings.push('lease release did not confirm on first attempts; recovery reconciler must reclaim');
  }

  const evidence: VerificationEvidence[] = [];
  for (let i = 0; i < a.scenarios.length; i++) {
    const sc = a.scenarios[i];
    const sr: ScenarioRunResult = a.resultsByIdx[i] ?? makeSkippedResult(sc, a.clock, 'NOT_EXECUTED', 'Scenario did not run', 'inconclusive');

    let verdict: VerificationEvidence['verdict'] = sr.verdict;
    if (treeHashConsistent === false && verdict === 'pass') verdict = 'inconclusive';
    if (verdict === 'pass' && !a.ownedByWorkbenchOk) verdict = 'infrastructure_error';
    if (verdict === 'pass' && a.buildHashMismatch) verdict = 'inconclusive';

    const artInputs: unknown[] = [...(a.finalCaptureArtifacts ?? [])];
    for (const s of sr.screenshotArtifactIds) artInputs.push(s);
    for (const c of sr.crashArtifactIds) artInputs.push(c);
    const artifacts: ArtifactRef[] = [];
    for (const raw of artInputs) {
      const ref = toArtifactRef(raw, 'screenshot');
      if (ref) artifacts.push(ref);
    }

    const summaryBase = `${sr.reasonCode}: ${sr.summary} (steps ${sr.steps.length}/${sr.stepsPlanned})`;
    const summary = (invalidationReason ? `[INVALIDATED: ${invalidationReason}] ` : '') + summaryBase;
    const createdAt = Math.max(0, Math.floor(a.clock()));

    const ev: Record<string, unknown> = {
      id: `ev_${a.runId}_${sc.id}_${i}`,
      kind: 'ui_test',
      verdict,
      treeHash: spec.treeHash,
      artifacts: dedupArtifacts(artifacts),
      createdAt,
      summary: summary.slice(0, 8000),
      criterionId: sc.id,
      provenance: {
        authorKind: 'workbench_policy',
        threadId: (spec as unknown as { threadId?: string }).threadId ?? spec.taskId ?? `mobile-run-${a.runId}`,
        treeHash: spec.treeHash,
      },
    };
    if (spec.taskId !== undefined) ev.taskId = spec.taskId;
    if (spec.workUnitId !== undefined) ev.workUnitId = spec.workUnitId;
    if (a.buildArtifactSha !== undefined && a.buildArtifactSha.length > 0) ev.buildArtifactSha = a.buildArtifactSha;
    const runnerId = a.scenarioLeaseRunnerId ?? deps.leaseRunnerId;
    if (runnerId !== undefined) ev.runnerId = runnerId;
    if (a.scenarioLeaseDeviceId !== undefined) ev.deviceId = a.scenarioLeaseDeviceId;

    evidence.push(VerificationEvidenceSchema.parse(ev));
  }

  // Persist through injected EvidenceRepositoryPort or construct local EvidenceRepo on injected db.
  const repo: EvidenceRepositoryPort | undefined = deps.evidenceRepo ?? (deps.db ? new EvidenceRepo(deps.db as SqliteDbLike) : undefined);
  const persistedIds: string[] = [];
  if (repo) {
    for (let i = 0; i < evidence.length; i++) {
      const ev = evidence[i];
      const sc = a.scenarios[i];
      const rec = {
        id: ev.id,
        gateId: a.gateId,
        criterionId: ev.criterionId ?? sc.id,
        kind: ev.kind,
        verdict: ev.verdict,
        treeHash: ev.treeHash,
        buildArtifactSha: ev.buildArtifactSha,
        taskId: ev.taskId,
        workUnitId: ev.workUnitId,
        runnerId: ev.runnerId,
        deviceId: ev.deviceId,
        summary: ev.summary,
        originalFailureSeen: ev.verdict !== 'pass',
        artifacts: ev.artifacts.map((a) => {
          const item: { sha256: string; sizeBytes: number; mediaType?: string; kind?: string; preview?: string } = { sha256: a.sha256, sizeBytes: a.sizeBytes };
          if (a.mediaType !== undefined) item.mediaType = a.mediaType;
          if (a.kind !== undefined) item.kind = a.kind;
          if (a.preview !== undefined) item.preview = a.preview;
          return item;
        }),
        provenance: ev.provenance,
        createdAt: ev.createdAt,
        durationMs: 0,
        startedAt: ev.createdAt,
      };
      repo.saveEvidence(rec);
      persistedIds.push(ev.id);
    }
  }

  const evidencesWithGate = evidence.map((ev) => ({ ...ev, gateId: a.gateId }));
  const gateEvaluation = evaluateGates({
    requiredGateIds: [a.gateId],
    currentTreeHash: spec.treeHash,
    currentTreeHashRecheck: treeHashConsistent ? spec.treeHash : a.treeHashAfter,
    evidences: evidencesWithGate,
    policy: { allowFlakyPass: spec.allowFlakyPass === true },
    now: evidence[0]?.createdAt ?? 0,
  });

  const report: MobileVerifyReport = {
    runId: a.runId,
    gateId: a.gateId,
    platform: spec.platform,
    treeHashBound: spec.treeHash,
    treeHashBefore: a.treeHashBefore,
    treeHashAfter: a.treeHashAfter,
    treeHashConsistent,
    buildHashMismatch: a.buildHashMismatch,
    evidenceValid: treeHashConsistent && a.ownedByWorkbenchOk && !a.buildHashMismatch && gateEvaluation.pass,
    invalidationReason,
    deviceId: a.scenarioLeaseDeviceId,
    leaseId: a.scenarioLeaseId,
    ownedByWorkbenchOk: a.ownedByWorkbenchOk,
    cleanupLevel: a.cleanupLevel,
    conditionsApplied: a.conditionsApplied,
    abortedRemainingScenarios: a.abortedRemaining,
    pipelineError: a.pipelineError,
    warnings: a.warnings,
    scenarioResults: a.resultsByIdx.map((r, idx) => r ?? makeSkippedResult(a.scenarios[idx], a.clock, 'NOT_EXECUTED', 'not executed', 'inconclusive')),
    release: a.release,
    gateEvaluation,
    persistedIds,
  };
  if (a.buildArtifactSha !== undefined) report.buildArtifactSha = a.buildArtifactSha;

  return { evidence, report };
}

export async function runMobileVerification(spec: MobileVerifySpec, deps: MobileVerifierDeps): Promise<VerificationEvidence[]> {
  const out = await runMobileVerificationDetailed(spec, deps);
  return out.evidence;
}

export class MobileVerifier {
  private readonly deps: MobileVerifierDeps;
  private _lastReport: MobileVerifyReport | null = null;

  constructor(deps: MobileVerifierDeps) {
    this.deps = deps;
  }

  get lastReport(): MobileVerifyReport | null {
    return this._lastReport;
  }

  async run(spec: MobileVerifySpec): Promise<VerificationEvidence[]> {
    const out = await runMobileVerificationDetailed(spec, this.deps);
    this._lastReport = out.report;
    return out.evidence;
  }

  async runWithReport(spec: MobileVerifySpec): Promise<MobileVerifyRunOutput> {
    const out = await runMobileVerificationDetailed(spec, this.deps);
    this._lastReport = out.report;
    return out;
  }
}
