import type { DeviceLease, UiAction, UiObservation } from '@wb/contracts/devices';
import type { MobileScenarioSpec } from '@wb/contracts/verification';
import type { UiDriver } from './ports.js';
import { classifyFailure } from './failure-classify.js';

export type ScenarioVerdict = 'pass' | 'fail' | 'inconclusive' | 'infrastructure_error';

export interface ScenarioStepRecord {
  stepIndex: number;
  action: UiAction;
  verdict: string;
  ok: boolean;
  uiSummaryBefore: string;
  uiSummaryAfter: string;
  screenshotArtifactId?: string | undefined;
  changed?: boolean | undefined;
  summary?: string | undefined;
  at: number;
}

export interface ScenarioRunResult {
  scenarioId: string;
  scenarioName?: string | undefined;
  successCriteria: string[];
  verdict: ScenarioVerdict;
  failureCategory: 'product_fail' | 'infrastructure_error' | 'inconclusive' | null;
  reasonCode: string;
  summary: string;
  steps: ScenarioStepRecord[];
  crashDetected: boolean;
  crashArtifactIds: string[];
  screenshotArtifactIds: string[];
  startedAt: number;
  endedAt: number;
  durationMs: number;
  stoppedEarly: boolean;
  maxSteps: number;
  stepsPlanned: number;
}

export interface ScenarioExecOptions {
  driver: UiDriver;
  lease: DeviceLease;
  scenario: MobileScenarioSpec;
  maxUiStepsPerScenario: number;
  clock: () => number;
  screenshotEveryStep?: boolean | undefined;
}

function obsSummary(obs: UiObservation | undefined | null, fallbackSummary = ''): string {
  const parts: string[] = [];
  if (obs?.outline) parts.push(obs.outline.replace(/\s+/g, ' ').trim().slice(0, 500));
  if (obs?.affordances && obs.affordances.length > 0 && parts.join(' ').length < 200) {
    parts.push(`labels=[${obs.affordances.slice(0, 20).map((a) => a.label).join(', ')}]`);
  }
  if (parts.length === 0 && fallbackSummary) parts.push(fallbackSummary.slice(0, 500));
  return parts.join(' ').slice(0, 600);
}

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export async function executeScenario(opts: ScenarioExecOptions): Promise<ScenarioRunResult> {
  const { driver, lease, scenario } = opts;
  const startedAt = opts.clock();
  const globalMax = Number.isInteger(opts.maxUiStepsPerScenario) && opts.maxUiStepsPerScenario > 0 ? opts.maxUiStepsPerScenario : 50;
  const maxSteps = Math.max(1, Math.min(globalMax, scenario.maxUiSteps && scenario.maxUiSteps > 0 ? scenario.maxUiSteps : globalMax));
  const steps = Array.isArray(scenario.steps) ? scenario.steps : [];
  const criteria = Array.isArray(scenario.successCriteria) ? scenario.successCriteria.filter((c) => typeof c === 'string' && c.trim().length > 0) : [];

  const stepRecords: ScenarioStepRecord[] = [];
  const crashIds: string[] = [];
  const shotIds: string[] = [];

  const finish = (partial: {
    verdict: ScenarioVerdict;
    failureCategory: 'product_fail' | 'infrastructure_error' | 'inconclusive' | null;
    reasonCode: string;
    summary: string;
    crashDetected: boolean;
    crashArtifactIds: string[];
    screenshotArtifactIds: string[];
    stoppedEarly: boolean;
  }): ScenarioRunResult => {
    const endedAt = opts.clock();
    const out: ScenarioRunResult = {
      scenarioId: scenario.id,
      successCriteria: criteria,
      verdict: partial.verdict,
      failureCategory: partial.failureCategory,
      reasonCode: partial.reasonCode,
      summary: partial.summary.slice(0, 8000),
      steps: stepRecords,
      crashDetected: partial.crashDetected,
      crashArtifactIds: partial.crashArtifactIds,
      screenshotArtifactIds: partial.screenshotArtifactIds,
      startedAt,
      endedAt,
      durationMs: Math.max(0, endedAt - startedAt),
      stoppedEarly: partial.stoppedEarly,
      maxSteps,
      stepsPlanned: steps.length,
    };
    if (scenario.name !== undefined) out.scenarioName = scenario.name;
    return out;
  };

  // Pre-condition: written success criteria must exist before starting any UI action.
  if (criteria.length === 0 || criteria.length !== (scenario.successCriteria?.length ?? 0)) {
    return finish({
      verdict: 'inconclusive',
      failureCategory: 'inconclusive',
      reasonCode: 'MISSING_SUCCESS_CRITERIA',
      summary: 'Scenario lacks explicit written successCriteria; refusing model-self-reported pass',
      crashDetected: false,
      crashArtifactIds: [],
      screenshotArtifactIds: [],
      stoppedEarly: true,
    });
  }

  const budgetMs = scenario.timeoutMs;
  let consecutiveNoProgress = 0;
  let stepsExecuted = 0;
  let hitStepCap = false;

  for (let i = 0; i < steps.length; i++) {
    if (stepsExecuted >= maxSteps) {
      hitStepCap = true;
      break;
    }
    const nowBefore = opts.clock();
    if (budgetMs !== undefined && nowBefore - startedAt > budgetMs) {
      return finish({
        verdict: 'inconclusive',
        failureCategory: 'inconclusive',
        reasonCode: 'SCENARIO_TIMEOUT',
        summary: `Scenario timeout budget ${budgetMs}ms exceeded before step ${i} after ${stepsExecuted} steps`,
        crashDetected: false,
        crashArtifactIds: crashIds,
        screenshotArtifactIds: shotIds,
        stoppedEarly: true,
      });
    }

    const action = steps[i];
    let beforeObs: UiObservation | undefined;
    try {
      beforeObs = await driver.observe(lease, {
        includeScreenshot: Boolean(opts.screenshotEveryStep),
      });
    } catch (err) {
      const cls = classifyFailure({ message: errorText(err) });
      const verdict: ScenarioVerdict = cls.category === 'infrastructure_error' ? 'infrastructure_error' : cls.category === 'product_fail' ? 'fail' : 'inconclusive';
      return finish({
        verdict,
        failureCategory: cls.category,
        reasonCode: cls.reasonCode,
        summary: `observe before step ${i} failed: ${errorText(err)}`,
        crashDetected: false,
        crashArtifactIds: crashIds,
        screenshotArtifactIds: shotIds,
        stoppedEarly: true,
      });
    }

    const uiSummaryBefore = obsSummary(beforeObs);
    let actRes;
    try {
      const actOpts: { timeoutMs?: number; verify?: { expect?: string; expectGone?: string; timeoutMs?: number } } = {
        timeoutMs: budgetMs !== undefined ? Math.max(50, budgetMs - (opts.clock() - startedAt)) : 15_000,
      };
      if (action.kind === 'tap' && (action.expect || action.expectGone)) {
        actOpts.verify = {};
        if (action.expect !== undefined) actOpts.verify.expect = action.expect;
        if (action.expectGone !== undefined) actOpts.verify.expectGone = action.expectGone;
      }
      actRes = await driver.act(lease, action, actOpts);
    } catch (err) {
      const cls = classifyFailure({ message: errorText(err) });
      const verdict: ScenarioVerdict = cls.category === 'infrastructure_error' ? 'infrastructure_error' : cls.category === 'product_fail' ? 'fail' : 'inconclusive';
      const rec: ScenarioStepRecord = {
        stepIndex: i,
        action,
        verdict: 'exception',
        ok: false,
        uiSummaryBefore,
        uiSummaryAfter: errorText(err).slice(0, 400),
        summary: errorText(err).slice(0, 400),
        at: opts.clock(),
      };
      stepRecords.push(rec);
      stepsExecuted += 1;
      return finish({
        verdict,
        failureCategory: cls.category,
        reasonCode: cls.reasonCode,
        summary: `UI driver act threw at step ${i} (${action.kind}): ${errorText(err)} [${cls.reasonCode}]`,
        crashDetected: false,
        crashArtifactIds: crashIds,
        screenshotArtifactIds: shotIds,
        stoppedEarly: true,
      });
    }

    stepsExecuted += 1;
    const isCrash = actRes.verdict === 'crash_detected' || actRes.crashDetected === true;
    let afterObs: UiObservation | undefined = actRes.observation;
    if (!afterObs) {
      try {
        afterObs = await driver.observe(lease, { includeScreenshot: Boolean(opts.screenshotEveryStep) });
      } catch {
        afterObs = undefined;
      }
    }

    const shotId = actRes.screenshotArtifactId ?? afterObs?.screenshotArtifactId ?? beforeObs?.screenshotArtifactId;
    if (shotId) shotIds.push(shotId);
    if (actRes.crashArtifactId) crashIds.push(actRes.crashArtifactId);

    const rec: ScenarioStepRecord = {
      stepIndex: i,
      action,
      verdict: String(actRes.verdict ?? 'result_unknown'),
      ok: false,
      uiSummaryBefore,
      uiSummaryAfter: obsSummary(afterObs, actRes.summary ?? ''),
      at: opts.clock(),
    };
    if (shotId) rec.screenshotArtifactId = shotId;
    if (typeof actRes.changed === 'boolean') rec.changed = actRes.changed;
    if (actRes.summary !== undefined) rec.summary = actRes.summary.slice(0, 500);

    if (isCrash) {
      rec.ok = false;
      stepRecords.push(rec);
      const cls = classifyFailure({ crashDetected: true, isAppCodeCrash: true, message: actRes.summary || 'UI action reported crash_detected' });
      return finish({
        verdict: 'fail',
        failureCategory: 'product_fail',
        reasonCode: cls.reasonCode || 'APP_CRASH_DETECTED',
        summary: `App crash detected at scenario step ${i} (${action.kind}): ${actRes.summary ?? ''}`.trim(),
        crashDetected: true,
        crashArtifactIds: crashIds,
        screenshotArtifactIds: shotIds,
        stoppedEarly: true,
      });
    }

    const confirmed = actRes.verdict === 'confirmed' || actRes.ok === true;
    if (confirmed) {
      rec.ok = true;
      consecutiveNoProgress = 0;
      stepRecords.push(rec);
      continue;
    }

    // Explicit wait assertion (label/text expected present or absent) with sent_no_change fails assertion immediately.
    if (action.kind === 'wait' && (action.label || action.text) && actRes.verdict === 'sent_no_change') {
      rec.ok = false;
      stepRecords.push(rec);
      const targetDesc = action.label ?? action.text;
      const cls = classifyFailure({ assertionFailed: true, message: `expected ${action.absent ? 'absent' : 'present'} '${targetDesc}': ${actRes.summary ?? ''}` });
      return finish({
        verdict: 'fail',
        failureCategory: 'product_fail',
        reasonCode: 'ASSERTION_FAILED',
        summary: `Assertion failed on wait step ${i}: expected '${targetDesc}' ${action.absent ? 'absent' : 'present'} (${cls.reasonCode}); ${actRes.summary ?? ''}`,
        crashDetected: false,
        crashArtifactIds: crashIds,
        screenshotArtifactIds: shotIds,
        stoppedEarly: true,
      });
    }

    // Non-confirmed outcome without hard assertion: track consecutive no-progress stagnation (max 3).
    consecutiveNoProgress += 1;
    rec.ok = false;
    stepRecords.push(rec);
    if (consecutiveNoProgress >= 3) {
      return finish({
        verdict: 'inconclusive',
        failureCategory: 'inconclusive',
        reasonCode: 'NO_PROGRESS_3_CONSECUTIVE',
        summary: `Stopped after 3 consecutive non-progressing UI actions (last verdict=${actRes.verdict}) to avoid infinite loops`,
        crashDetected: false,
        crashArtifactIds: crashIds,
        screenshotArtifactIds: shotIds,
        stoppedEarly: true,
      });
    }
  }

  if (hitStepCap || stepsExecuted < steps.length) {
    return finish({
      verdict: 'inconclusive',
      failureCategory: 'inconclusive',
      reasonCode: 'MAX_UI_STEPS_EXCEEDED',
      summary: `Scenario ${scenario.id} exceeded maxUiStepsPerScenario=${maxSteps} (planned ${steps.length} steps, executed ${stepsExecuted}); stopped deterministically`,
      crashDetected: false,
      crashArtifactIds: crashIds,
      screenshotArtifactIds: shotIds,
      stoppedEarly: true,
    });
  }

  return finish({
    verdict: 'pass',
    failureCategory: null,
    reasonCode: 'ALL_STEPS_CONFIRMED',
    summary: `Scenario '${scenario.id}' completed all ${stepsExecuted} steps within max ${maxSteps}; criteria: ${criteria.join('; ').slice(0, 300)}`,
    crashDetected: false,
    crashArtifactIds: crashIds,
    screenshotArtifactIds: shotIds,
    stoppedEarly: false,
  });
}
