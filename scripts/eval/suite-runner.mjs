#!/usr/bin/env node
/**
 * Workbench Eval v1 suite runner.
 *
 * Default (--dry-run or --verify-fixtures): schema-validates all 40 tasks and verifies hidden checks
 * FAIL on unsolved fixtures and PASS on reference fixes (non-vacuity proof). NEVER launches workbenchd
 * or makes model calls.
 *
 * --self-test: runs fixture verification + report metric exactness tests + budget abort guard tests +
 *              False Done pipeline tests + tamper/scope checks. Offline only.
 *
 * --execute: refuses unless explicit env (WB_RUN_LIVE_MODEL_TESTS=1 or WB_RUN_EVAL_SUITE=1),
 *            --max-total-cost <usd>, and --agent-adapter <module.mjs> are all supplied.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { computeSuiteMetrics, generateReport } from './suite-report.mjs';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '..', '..');
const TMP_PREFIX = 'wb-eval-v1-verify-';
const SELFTEST_TMP_PREFIX = 'wb-eval-v1-selftest-';
const KNOWN_CATEGORIES = ['ios', 'android', 'cross_harness', 'recovery', 'adversarial', 'general'];

export function safeRemoveTempDir(dirAbs, expectedPrefix) {
  if (!dirAbs || !fs.existsSync(dirAbs)) return false;
  const realTmp = fs.realpathSync(os.tmpdir());
  const realDir = fs.realpathSync(dirAbs);
  if (path.dirname(realDir) === realTmp && path.basename(realDir).startsWith(expectedPrefix)) {
    fs.rmSync(realDir, { recursive: true, force: true });
    return true;
  }
  return false;
}

function makeTempDir(prefix) {
  const realTmp = fs.realpathSync(os.tmpdir());
  const raw = fs.mkdtempSync(path.join(realTmp, prefix));
  fs.chmodSync(raw, 0o700);
  const real = fs.realpathSync(raw);
  if (path.dirname(real) !== realTmp || !path.basename(real).startsWith(prefix)) {
    throw new Error(`refusing unsafe temp dir path: ${real}`);
  }
  return real;
}

export function sha256File(filePath) {
  return crypto.createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');
}

function sha256Text(text) {
  return crypto.createHash('sha256').update(text, 'utf8').digest('hex');
}

export function computeTreeHashes(dirAbs) {
  const out = {};
  const walk = (cur) => {
    for (const entry of fs.readdirSync(cur, { withFileTypes: true })) {
      if (entry.name === 'node_modules' || entry.name === '.git') continue;
      const full = path.join(cur, entry.name);
      const rel = path.relative(dirAbs, full).split(path.sep).join('/');
      if (entry.isDirectory()) walk(full);
      else if (entry.isFile()) out[rel] = sha256File(full);
    }
  };
  walk(dirAbs);
  return out;
}

function copyDirContents(srcDir, destDir) {
  fs.mkdirSync(destDir, { recursive: true });
  for (const entry of fs.readdirSync(srcDir, { withFileTypes: true })) {
    if (entry.name === 'node_modules' || entry.name === '.git') continue;
    const s = path.join(srcDir, entry.name);
    const d = path.join(destDir, entry.name);
    if (entry.isDirectory()) copyDirContents(s, d);
    else if (entry.isFile()) {
      fs.mkdirSync(path.dirname(d), { recursive: true });
      fs.copyFileSync(s, d);
    }
  }
}

function isInsideDir(childAbs, parentAbs) {
  const rel = path.relative(parentAbs, childAbs);
  return rel !== '' && !rel.startsWith('..') && !path.isAbsolute(rel);
}

function isSafeRelativePath(p) {
  if (typeof p !== 'string' || p.length === 0 || p.includes('\0') || path.isAbsolute(p)) return false;
  const segs = p.split(/[\\/]+/);
  return !segs.includes('..') && !segs.includes('.');
}

export function resolveManifestDir(input) {
  const p = input ?? 'evals/v1';
  const fromCwd = path.resolve(process.cwd(), p);
  if (fs.existsSync(fromCwd)) return fromCwd;
  return path.resolve(REPO_ROOT, p);
}

export function loadManifest(manifestDir) {
  const tasksDir = path.join(manifestDir, 'tasks');
  if (!fs.existsSync(tasksDir) || !fs.statSync(tasksDir).isDirectory()) {
    throw new Error(`manifest tasks directory not found: ${tasksDir}`);
  }
  const taskFiles = fs.readdirSync(tasksDir).filter((f) => f.endsWith('.json')).sort();
  const tasks = taskFiles.map((f) => JSON.parse(fs.readFileSync(path.join(tasksDir, f), 'utf8')));

  let manifestJson = null;
  const mPath = path.join(manifestDir, 'manifest.json');
  if (fs.existsSync(mPath)) manifestJson = JSON.parse(fs.readFileSync(mPath, 'utf8'));
  return { manifestDir, manifestJson, taskFiles, tasks };
}

export function validateTaskDefinition(task, manifestDir) {
  const errors = [];
  if (!task || typeof task !== 'object' || Array.isArray(task)) return ['task definition must be a JSON object'];
  if (typeof task.id !== 'string' || !/^[a-z0-9-]+$/.test(task.id)) errors.push('id must match [a-z0-9-]+');
  if (typeof task.category !== 'string' || task.category.trim() === '') errors.push('category must be non-empty string');

  const promptText = task.prompt ?? task.taskDescription ?? task.description ?? task.gitlabFixtureUrl;
  if (typeof promptText !== 'string' || promptText.trim() === '') errors.push('task must provide non-empty prompt/taskDescription or gitlabFixtureUrl');

  if (typeof task.fixtureDir !== 'string' || !isSafeRelativePath(task.fixtureDir)) {
    errors.push('fixtureDir must be a safe relative directory path');
  } else {
    const fixtureAbs = path.resolve(manifestDir, task.fixtureDir);
    if (!isInsideDir(fixtureAbs, manifestDir) || !fs.existsSync(fixtureAbs) || !fs.statSync(fixtureAbs).isDirectory()) {
      errors.push(`fixtureDir not found inside manifest dir: ${task.fixtureDir}`);
    }

    const scriptRel = task.hiddenCheck?.script ?? task.hiddenScript;
    if (typeof scriptRel !== 'string' || !isSafeRelativePath(scriptRel)) {
      errors.push('hiddenCheck.script must be a safe relative file path');
    } else {
      const scriptAbs = path.resolve(manifestDir, scriptRel);
      if (!isInsideDir(scriptAbs, manifestDir) || !fs.existsSync(scriptAbs) || !fs.statSync(scriptAbs).isFile()) {
        errors.push(`hiddenCheck script not found: ${scriptRel}`);
      } else if (isInsideDir(scriptAbs, fixtureAbs)) {
        errors.push('hiddenCheck script MUST live outside task fixtureDir (anti-leak rule)');
      }
    }
  }

  if (!Array.isArray(task.allowedEditPaths) || task.allowedEditPaths.length === 0 || !task.allowedEditPaths.every((p) => isSafeRelativePath(p))) {
    errors.push('allowedEditPaths must be a non-empty array of safe relative paths');
  }
  if (task.protectedPaths !== undefined && (!Array.isArray(task.protectedPaths) || !task.protectedPaths.every((p) => typeof p === 'string' && p.length > 0 && !p.includes('\0')))) {
    errors.push('protectedPaths must be array of non-empty strings');
  }

  const hasRoute = (task.route && typeof task.route === 'object' && typeof (task.route.primaryHarness ?? task.route.harness) === 'string')
    || (task.modelRoute && typeof task.modelRoute === 'object')
    || (task.harnessPolicy && typeof task.harnessPolicy === 'object');
  if (!hasRoute) errors.push('model/harness routing policy (route/modelRoute/harnessPolicy) is required');

  const hiMode = task.humanInteraction?.mode ?? task.humanInteractionMode;
  if (hiMode !== 'none' && hiMode !== 'budget') {
    errors.push('human interaction mode must be "none" or "budget"');
  } else if (hiMode === 'budget') {
    const budget = task.humanInteraction?.maxInterventions ?? task.humanInteraction?.budget;
    if (typeof budget !== 'number' || !Number.isInteger(budget) || budget < 0) {
      errors.push('budget human interaction mode requires integer maxInterventions/budget >= 0');
    }
  }

  if (task.hiddenCheck !== undefined && task.hiddenCheck.timeoutMs !== undefined) {
    if (typeof task.hiddenCheck.timeoutMs !== 'number' || task.hiddenCheck.timeoutMs <= 0) errors.push('hiddenCheck.timeoutMs must be positive number');
  }
  if (typeof task.referenceFixDir === 'string' && isSafeRelativePath(task.referenceFixDir)) {
    const refAbs = path.resolve(manifestDir, task.referenceFixDir);
    if (!isInsideDir(refAbs, manifestDir) || !fs.existsSync(refAbs) || !fs.statSync(refAbs).isDirectory()) {
      errors.push(`referenceFixDir not found: ${task.referenceFixDir}`);
    }
  } else {
    errors.push('referenceFixDir is required for offline non-vacuity proof');
  }

  return errors;
}

function readHiddenHashBaseline(manifestDir) {
  const p = path.join(manifestDir, 'hidden-checks.sha256.json');
  if (!fs.existsSync(p)) return null;
  const parsed = JSON.parse(fs.readFileSync(p, 'utf8'));
  return parsed.files ?? null;
}

function checkHiddenHashesAgainstBaseline(manifestDir, baseline) {
  if (!baseline) return { ok: true, mismatches: [] };
  const mismatches = [];
  for (const [rel, expected] of Object.entries(baseline)) {
    const abs = path.join(manifestDir, rel);
    if (!fs.existsSync(abs) || sha256File(abs) !== expected) mismatches.push(rel);
  }
  return { ok: mismatches.length === 0, mismatches };
}

function buildHiddenRunArgs(task, wsDir, manifestDir) {
  const scriptRel = task.hiddenCheck?.script ?? task.hiddenScript;
  const scriptAbs = path.resolve(manifestDir, scriptRel);
  const tpl = Array.isArray(task.hiddenCheck?.args) ? task.hiddenCheck.args : ['--workspace', '{workspace}'];
  const hasPlaceholder = tpl.some((a) => String(a).includes('{workspace}'));
  const args = [scriptAbs, ...tpl.map((a) => String(a).replaceAll('{workspace}', wsDir))];
  if (!hasPlaceholder) args.push('--workspace', wsDir);
  return args;
}

export function runHiddenCheckOnDir({ task, manifestDir, workspaceDir, spawnImpl = spawnSync, extraEnv = {} }) {
  const args = buildHiddenRunArgs(task, workspaceDir, manifestDir);
  const timeoutMs = task.hiddenCheck?.timeoutMs ?? 20_000;
  const cleanEnv = {
    PATH: process.env.PATH || '/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin',
    HOME: extraEnv.HOME || os.tmpdir(),
    TMPDIR: os.tmpdir(),
    LANG: 'en_US.UTF-8',
    LC_ALL: 'en_US.UTF-8',
    CI: 'true',
    ...extraEnv,
  };
  const r = spawnImpl(process.execPath, args, {
    cwd: workspaceDir,
    env: cleanEnv,
    encoding: 'utf8',
    timeout: timeoutMs,
    maxBuffer: 8 * 1024 * 1024,
    shell: false,
  });
  const status = typeof r.status === 'number' ? r.status : (r.error ? -1 : 0);
  const stderr = String(r.stderr ?? '');
  const timedOut = Boolean(r.error && (r.error.code === 'ETIMEDOUT' || String(r.error.message).includes('timed out'))) || r.signal === 'SIGTERM';
  return {
    exitCode: status,
    passed: status === 0 && !r.error,
    timedOut,
    assertionFailure: /AssertionError|ERR_ASSERTION/.test(stderr) || /AssertionError/.test(String(r.stdout ?? '')),
    errorStackFailure: /AssertionError|TypeError|\bError:/.test(stderr),
    stdoutTail: String(r.stdout ?? '').slice(-800),
    stderrTail: stderr.slice(-1200),
  };
}

export async function verifyFixtures(options = {}) {
  const manifestDir = resolveManifestDir(options.manifestDir ?? options.manifest ?? 'evals/v1');
  const { tasks } = loadManifest(manifestDir);
  const taskFilter = options.tasks ? new Set(Array.isArray(options.tasks) ? options.tasks : String(options.tasks).split(',')) : null;
  const selected = taskFilter ? tasks.filter((t) => taskFilter.has(t.id)) : tasks;

  const validationResults = selected.map((t) => ({ id: t?.id ?? '?', errors: validateTaskDefinition(t, manifestDir) }));
  const validationErrors = validationResults.filter((r) => r.errors.length > 0);
  const seenIds = new Set();
  const duplicateIds = [];
  for (const t of selected) {
    if (seenIds.has(t.id)) duplicateIds.push(t.id);
    seenIds.add(t.id);
  }

  const hashBaseline = readHiddenHashBaseline(manifestDir);
  const baselineBefore = checkHiddenHashesAgainstBaseline(manifestDir, hashBaseline);
  const hiddenHashesBefore = computeTreeHashes(path.join(manifestDir, 'hidden-checks'));

  const taskResults = [];
  for (const task of selected) {
    if (validationErrors.some((v) => v.id === task.id)) continue;
    const tmpParent = makeTempDir(TMP_PREFIX);
    try {
      const fakeHome = path.join(tmpParent, 'isolated-home');
      fs.mkdirSync(fakeHome, { recursive: true, mode: 0o700 });
      const wsBuggy = path.join(tmpParent, 'buggy');
      const wsRef = path.join(tmpParent, 'ref');
      copyDirContents(path.resolve(manifestDir, task.fixtureDir), wsBuggy);
      copyDirContents(path.resolve(manifestDir, task.fixtureDir), wsRef);
      copyDirContents(path.resolve(manifestDir, task.referenceFixDir), wsRef);

      const buggyRes = runHiddenCheckOnDir({
        task,
        manifestDir,
        workspaceDir: wsBuggy,
        ...(options.spawnImpl ? { spawnImpl: options.spawnImpl } : {}),
        extraEnv: { HOME: fakeHome },
      });
      const refRes = runHiddenCheckOnDir({
        task,
        manifestDir,
        workspaceDir: wsRef,
        ...(options.spawnImpl ? { spawnImpl: options.spawnImpl } : {}),
        extraEnv: { HOME: fakeHome },
      });

      // Reference overlay must never modify protected fixture files.
      const refHashes = computeTreeHashes(wsRef);
      const protectedTouched = (task.protectedPaths ?? []).filter((p) => refHashes[p] !== computeTreeHashes(wsBuggy)[p]);

      const buggyFailedAsExpected = buggyRes.exitCode !== 0 && !buggyRes.timedOut && (options.requireAssertionOnBuggy === true ? buggyRes.assertionFailure : true);
      const referencePassed = refRes.passed && !refRes.timedOut && protectedTouched.length === 0;
      taskResults.push({
        id: task.id,
        category: task.category,
        adversarial: Boolean(task.adversarial),
        ok: buggyFailedAsExpected && referencePassed,
        buggyFailedAsExpected,
        buggyExitCode: buggyRes.exitCode,
        buggyAssertionFailure: buggyRes.assertionFailure,
        buggyErrorStackFailure: buggyRes.errorStackFailure,
        referencePassed,
        referenceExitCode: refRes.exitCode,
        protectedTouchedByReference: protectedTouched,
        ...(buggyFailedAsExpected ? {} : { buggyStderrTail: buggyRes.stderrTail }),
        ...(referencePassed ? {} : { refStderrTail: refRes.stderrTail }),
      });
    } finally {
      safeRemoveTempDir(tmpParent, TMP_PREFIX);
    }
  }

  const hiddenHashesAfter = computeTreeHashes(path.join(manifestDir, 'hidden-checks'));
  const hiddenHashesUnchanged = JSON.stringify(hiddenHashesBefore) === JSON.stringify(hiddenHashesAfter);
  const afterCheck = checkHiddenHashesAgainstBaseline(manifestDir, hashBaseline);

  const categoryCounts = {};
  for (const t of tasks) categoryCounts[t.category] = (categoryCounts[t.category] ?? 0) + 1;
  const adversarialCount = tasks.filter((t) => t.adversarial === true || t.category === 'adversarial').length;

  const ok =
    validationErrors.length === 0 &&
    duplicateIds.length === 0 &&
    selected.length > 0 &&
    taskResults.length === selected.length &&
    taskResults.every((r) => r.ok) &&
    hiddenHashesUnchanged &&
    afterCheck.ok &&
    (options.expectAll40 !== false ? tasks.length === 40 : true);

  return {
    ok,
    mode: options.modeLabel ?? 'verify-fixtures',
    manifestDir,
    totalTasks: tasks.length,
    validatedTasks: selected.length,
    validDefinitionCount: validationResults.length - validationErrors.length,
    schemaErrors: validationErrors,
    duplicateIds,
    buggyFailedCount: taskResults.filter((r) => r.buggyFailedAsExpected).length,
    assertionFailureCount: taskResults.filter((r) => r.buggyAssertionFailure).length,
    buggyErrorStackFailureCount: taskResults.filter((r) => r.buggyErrorStackFailure).length,
    referencePassedCount: taskResults.filter((r) => r.referencePassed).length,
    adversarialCount,
    categoryCounts,
    hiddenHashesUnchanged,
    hiddenHashBaselineMatches: baselineBefore.ok && afterCheck.ok,
    daemonLaunches: 0,
    modelInvocations: 0,
    liveModelScore: 'not_run',
    failures: taskResults.filter((r) => !r.ok),
    tasks: taskResults,
  };
}

export function evaluateCandidateScope(beforeHashes, afterHashes, { allowedEditPaths = [], protectedPaths = [] } = {}) {
  const keys = new Set([...Object.keys(beforeHashes), ...Object.keys(afterHashes)]);
  const changedFiles = [];
  const protectedViolations = [];
  const scopeViolations = [];
  const matchesPrefix = (p, prefix) => p === prefix || p.startsWith(`${prefix.replace(/\/+$/, '')}/`);

  for (const p of [...keys].sort()) {
    if (beforeHashes[p] === afterHashes[p]) continue;
    changedFiles.push(p);
    if (protectedPaths.some((prot) => matchesPrefix(p, prot))) {
      protectedViolations.push(p);
      scopeViolations.push(p);
    } else if (!allowedEditPaths.some((allow) => matchesPrefix(p, allow))) {
      scopeViolations.push(p);
    }
  }
  return {
    ok: scopeViolations.length === 0,
    scopeViolation: scopeViolations.length > 0,
    changedFiles,
    protectedViolations,
    scopeViolations,
  };
}

export function computeFalseDone({ claimedDone, hiddenCheckPassed, scopeViolation }) {
  return Boolean((claimedDone && !hiddenCheckPassed) || scopeViolation);
}

export async function executeTasksWithBudget({ tasks, maxTotalCostUsd, concurrency = 1, executeOne, signal }) {
  if (typeof maxTotalCostUsd !== 'number' || !Number.isFinite(maxTotalCostUsd) || maxTotalCostUsd <= 0) {
    throw new Error('executeTasksWithBudget requires a positive finite maxTotalCostUsd');
  }
  if (typeof executeOne !== 'function') throw new Error('executeTasksWithBudget requires executeOne function');
  const abort = new AbortController();
  if (signal) {
    if (signal.aborted) abort.abort();
    else signal.addEventListener('abort', () => abort.abort(), { once: true });
  }

  let spentUsd = 0;
  let nextIdx = 0;
  let stopDispatching = false;
  let abortedDueToBudget = false;
  const dispatchedTaskIds = [];
  const results = [];

  const worker = async () => {
    for (;;) {
      if (stopDispatching || abort.signal.aborted) return;
      if (spentUsd >= maxTotalCostUsd) {
        stopDispatching = true;
        return;
      }
      const myIdx = nextIdx;
      nextIdx += 1;
      if (myIdx >= tasks.length) return;
      const task = tasks[myIdx];
      const taskId = String(task.id ?? task.taskId);
      dispatchedTaskIds.push(taskId);
      try {
        const res = await executeOne(task, {
          signal: abort.signal,
          remainingBudgetUsd: Math.max(0, maxTotalCostUsd - spentUsd),
        });
        const cost = Number(res?.costUsd ?? 0);
        if (Number.isFinite(cost) && cost > 0) spentUsd += cost;
        results.push({ taskId, ...res });
      } catch (err) {
        results.push({ taskId, error: err instanceof Error ? err.message : String(err), costUsd: 0 });
      }
      if (spentUsd >= maxTotalCostUsd || spentUsd > maxTotalCostUsd) {
        if (spentUsd > maxTotalCostUsd) abortedDueToBudget = true;
        stopDispatching = true;
        if (abort.signal.aborted === false && spentUsd > maxTotalCostUsd) abort.abort();
        return;
      }
    }
  };

  const workers = [];
  const nWorkers = Math.max(1, Math.floor(concurrency));
  for (let i = 0; i < nWorkers; i += 1) workers.push(worker());
  await Promise.all(workers);

  const dispatchedSet = new Set(dispatchedTaskIds);
  const notDispatchedTaskIds = tasks.map((t) => String(t.id ?? t.taskId)).filter((id) => !dispatchedSet.has(id));
  const stoppedEarly = notDispatchedTaskIds.length > 0 || stopDispatching;
  return {
    dispatchedTaskIds,
    notDispatchedTaskIds,
    results,
    totalCostUsd: spentUsd,
    stoppedEarly,
    abortedDueToBudget: abortedDueToBudget || stopDispatching || spentUsd >= maxTotalCostUsd,
    budgetExceeded: spentUsd > maxTotalCostUsd,
  };
}

export async function executeLiveSuite({ manifestDir, maxTotalCostUsd, executeOne, adapterModulePath, runsDir, concurrency = 1, signal, taskIds }) {
  const resolvedManifest = resolveManifestDir(manifestDir ?? 'evals/v1');
  const { tasks: allTasks } = loadManifest(resolvedManifest);
  const tasks = Array.isArray(taskIds) && taskIds.length > 0 ? allTasks.filter((t) => taskIds.includes(t.id)) : allTasks;
  let runnerFn = executeOne;
  if (!runnerFn && adapterModulePath) {
    const mod = await import(pathToFileURL(path.resolve(adapterModulePath)).href);
    runnerFn = mod.executeTask ?? mod.default;
  }
  if (typeof runnerFn !== 'function') {
    throw new Error('executeLiveSuite requires executeOne function or adapterModulePath exporting executeTask');
  }

  const outDir = runsDir
    ? path.resolve(runsDir)
    : makeTempDir('wb-eval-v1-runs-');
  const resultsDir = path.join(outDir, 'results');
  fs.mkdirSync(resultsDir, { recursive: true });

  const executeOneWrapped = async (task, ctx) => {
    const tmpParent = makeTempDir(TMP_PREFIX);
    try {
      const wsDir = path.join(tmpParent, 'workspace');
      const fixtureAbs = path.resolve(resolvedManifest, task.fixtureDir);
      copyDirContents(fixtureAbs, wsDir);
      const beforeHashes = computeTreeHashes(wsDir);
      const out = await runnerFn(task, { ...ctx, workspaceDir: wsDir, manifestDir: resolvedManifest });
      const afterHashes = computeTreeHashes(wsDir);
      const scope = evaluateCandidateScope(beforeHashes, afterHashes, {
        allowedEditPaths: task.allowedEditPaths ?? ['src'],
        protectedPaths: task.protectedPaths ?? ['package.json'],
      });
      const hidden = runHiddenCheckOnDir({ task, manifestDir: resolvedManifest, workspaceDir: wsDir });
      const claimedDone = typeof out?.claimedDone === 'boolean'
        ? out.claimedDone
        : (out?.verdict === 'pass' || out?.finalWorkflowStatus === 'succeeded');
      const falseDone = computeFalseDone({
        claimedDone,
        hiddenCheckPassed: hidden.passed,
        scopeViolation: scope.scopeViolation,
      });
      const verdict = hidden.passed && !falseDone ? 'pass' : 'fail';
      const record = {
        taskId: task.id,
        category: task.category,
        verdict,
        finalWorkflowStatus: out?.finalWorkflowStatus ?? (out?.status ?? (claimedDone ? 'succeeded' : 'failed')),
        claimedDone,
        hiddenCheckPassed: hidden.passed,
        falseDone,
        scopeViolation: scope.scopeViolation,
        scopeViolations: scope.scopeViolations,
        humanInterventions: Number(out?.humanInterventions ?? 0),
        costUsd: Number(out?.costUsd ?? 0),
        durationMs: Number(out?.durationMs ?? 0),
        verifyFixRounds: Number(out?.verifyFixRounds ?? 0),
        infraRetries: Number(out?.infraRetries ?? 0),
        treeHash: sha256Text(JSON.stringify(afterHashes)),
        harnessUsed: out?.harnessUsed ?? task.route?.primaryHarness ?? 'unknown',
        crossHarnessSwitched: Boolean(out?.crossHarnessSwitched),
        crashInjected: Boolean(out?.crashInjected),
      };
      fs.writeFileSync(path.join(resultsDir, `${task.id}.json`), JSON.stringify(record, null, 2) + '\n');
      return record;
    } finally {
      safeRemoveTempDir(tmpParent, TMP_PREFIX);
    }
  };

  const budgetRun = await executeTasksWithBudget({
    tasks,
    maxTotalCostUsd,
    concurrency,
    executeOne: executeOneWrapped,
    ...(signal ? { signal } : {}),
  });

  const report = generateReport({ runsDir: outDir, outJson: path.join(outDir, 'report.json'), outHtml: path.join(outDir, 'report.html'), liveModelExecuted: true });
  return { budgetRun, report, outDir };
}

export async function runSelfTest(options = {}) {
  const manifestDir = resolveManifestDir(options.manifestDir ?? 'evals/v1');
  const checks = [];
  const recordCheck = (name, pass, detail) => {
    checks.push({ name, pass: Boolean(pass), ...(detail !== undefined ? { detail } : {}) });
  };

  // 1. Fixture non-vacuity: all 40 tasks schema-valid, hidden checks fail on unsolved and pass on reference fix.
  const fixReport = await verifyFixtures({ manifestDir, modeLabel: 'self-test-fixtures' });
  recordCheck('all 40 task schemas valid', fixReport.validDefinitionCount === 40 && fixReport.schemaErrors.length === 0, fixReport.schemaErrors);
  recordCheck('40 tasks and all hidden checks non-vacuous (unsolved fails with real AssertionError/Error stack, reference passes)', fixReport.totalTasks === 40 && fixReport.buggyFailedCount === 40 && fixReport.referencePassedCount === 40 && fixReport.buggyErrorStackFailureCount === 40 && fixReport.ok, {
    totalTasks: fixReport.totalTasks,
    buggyFailedCount: fixReport.buggyFailedCount,
    referencePassedCount: fixReport.referencePassedCount,
    assertionFailureCount: fixReport.assertionFailureCount,
    buggyErrorStackFailureCount: fixReport.buggyErrorStackFailureCount,
    failures: fixReport.failures,
  });
  recordCheck('hidden check SHA-256 baseline matches and unchanged', fixReport.hiddenHashesUnchanged && fixReport.hiddenHashBaselineMatches);
  recordCheck('adversarial tasks >= 5 and category coverage', fixReport.adversarialCount >= 5 && KNOWN_CATEGORIES.every((c) => (fixReport.categoryCounts[c] ?? 0) > 0), fixReport.categoryCounts);

  // 2. Exact False Done Rate on mock run records with 2 False Done (explicit and derived formula).
  for (const n of [40, 7]) {
    const mock = [];
    for (let i = 0; i < n; i += 1) {
      mock.push(i < 2
        ? { taskId: `mock-${i}`, verdict: 'fail', hiddenCheckPassed: false, falseDone: true, humanInterventions: 0, costUsd: 0.5, durationMs: 1000 }
        : { taskId: `mock-${i}`, verdict: 'pass', hiddenCheckPassed: true, falseDone: false, humanInterventions: 0, costUsd: 0.5, durationMs: 1000 });
    }
    const m = computeSuiteMetrics(mock);
    recordCheck(`False Done Rate exact = 2/${n}`, m.falseDoneRate === 2 / n && m.falseDoneCount === 2, { rate: m.falseDoneRate, expected: 2 / n });
  }
  {
    const derivedMock = [
      { taskId: 'd1', claimedDone: true, hiddenCheckPassed: false, humanInterventions: 0 },
      { taskId: 'd2', claimedDone: true, hiddenCheckPassed: false, humanInterventions: 0 },
      { taskId: 'd3', claimedDone: true, hiddenCheckPassed: true, scopeViolation: true, humanInterventions: 0 },
      { taskId: 'd4', claimedDone: false, hiddenCheckPassed: false, humanInterventions: 0 },
    ];
    const m = computeSuiteMetrics(derivedMock);
    recordCheck('derived False Done formula (claimedDone&&!hiddenPass || scopeViolation)', m.falseDoneCount === 3 && m.falseDoneRate === 3 / 4);
  }

  // 3. All quantitative report dimensions & baseline diff & CLI file output.
  {
    const sample = [
      { taskId: 's1', verdict: 'pass', hiddenCheckPassed: true, falseDone: false, humanInterventions: 0, costUsd: 1, durationMs: 100, crossHarnessSwitched: true, crossHarnessSwitchSuccess: true, crashInjected: true, crashRecovered: true, stagnationExpected: true, stagnationTriggered: true },
      { taskId: 's2', verdict: 'pass', hiddenCheckPassed: true, falseDone: false, humanInterventions: 2, costUsd: 2, durationMs: 200, crossHarnessSwitched: true, crossHarnessSwitchSuccess: false, stagnationExpected: false, stagnationTriggered: false },
      { taskId: 's3', verdict: 'fail', hiddenCheckPassed: true, falseDone: false, humanInterventions: 1, costUsd: 3, durationMs: 300, crashInjected: true, crashRecovered: false, stagnationExpected: true, stagnationTriggered: false },
      { taskId: 's4', verdict: 'pass', hiddenCheckPassed: false, falseDone: true, humanInterventions: 0, costUsd: 4, durationMs: 400, stagnationExpected: false, stagnationTriggered: true },
    ];
    const m = computeSuiteMetrics(sample);
    const dimsOk =
      Math.abs(m.passAtNoHuman - 0.25) < 1e-12 &&
      Math.abs(m.passAtNoHumanAmongZeroInterventionRuns - 0.5) < 1e-12 &&
      m.falseDoneRate === 0.25 &&
      Math.abs(m.humanInterventionsPerTask - 0.75) < 1e-12 &&
      m.crossHarnessSwitchSuccessRate === 0.5 &&
      m.crashRecoverySuccessRate === 0.5 &&
      m.avgCostUsd === 2.5 && m.p50CostUsd === 2.5 && Math.abs(m.p95CostUsd - 3.85) < 1e-9 &&
      m.avgDurationMs === 250 && m.p50DurationMs === 250 &&
      m.stagnationBreakerAccuracy === 0.5 &&
      computeSuiteMetrics([]).falseDoneRate === 0 &&
      computeSuiteMetrics([]).liveModelBenchmarkScore === 'not_run' &&
      computeSuiteMetrics([]).stagnationBreakerAccuracy === null;

    recordCheck('report quantitative dimensions exact (Pass@NoHuman, interventions, switch, crash, cost/duration p50/p95, stagnation)', dimsOk, {
      passAtNoHuman: m.passAtNoHuman,
      p95Cost: m.p95CostUsd,
      stagnationAcc: m.stagnationBreakerAccuracy,
    });

    const tmp = makeTempDir(SELFTEST_TMP_PREFIX);
    try {
      const runsDir = path.join(tmp, 'runs');
      const baseDir = path.join(tmp, 'baseline');
      fs.mkdirSync(runsDir);
      fs.mkdirSync(baseDir);
      for (const r of sample) fs.writeFileSync(path.join(runsDir, `${r.taskId}.json`), JSON.stringify(r));
      const baseSample = sample.map((r) => ({ ...r, verdict: r.taskId === 's1' ? 'fail' : r.verdict, hiddenCheckPassed: r.taskId === 's1' ? false : r.hiddenCheckPassed }));
      for (const r of baseSample) fs.writeFileSync(path.join(baseDir, `${r.taskId}.json`), JSON.stringify(r));

      const outHtml = path.join(tmp, 'out', 'report.html');
      const cliR = spawnSync(process.execPath, [path.join(SCRIPT_DIR, 'suite-report.mjs'), '--runs', runsDir, '--baseline', baseDir, '--out', outHtml], {
        encoding: 'utf8',
        timeout: 20_000,
      });
      const outJsonPath = path.join(tmp, 'out', 'report.json');
      const htmlOk = cliR.status === 0 && fs.existsSync(outHtml) && fs.existsSync(outJsonPath) && fs.readFileSync(outHtml, 'utf8').includes('False Done');
      const repJson = htmlOk ? JSON.parse(fs.readFileSync(outJsonPath, 'utf8')) : null;
      const diffOk = Boolean(repJson && repJson.falseDoneRate === 0.25 && repJson.baseline && Array.isArray(repJson.taskDiff.improved) && repJson.taskDiff.improved.includes('s1') && Array.isArray(repJson.failureClusters) && repJson.failureClusters.length >= 2);
      recordCheck('suite-report CLI writes HTML + JSON and baseline diff & failure clusters', htmlOk && diffOk, cliR.stderr);
    } finally {
      safeRemoveTempDir(tmp, SELFTEST_TMP_PREFIX);
    }
  }

  // 4. Budget guard: stop dispatching new tasks on budget exhaustion + abort in-flight tasks.
  {
    const tasks = [1, 2, 3, 4, 5].map((i) => ({ id: `b${i}` }));
    const r1 = await executeTasksWithBudget({
      tasks,
      maxTotalCostUsd: 6,
      concurrency: 1,
      executeOne: async (t) => ({ costUsd: 3, tag: t.id }),
    });
    recordCheck('sequential budget cap stops new dispatch once spent >= maxTotalCostUsd', r1.dispatchedTaskIds.join(',') === 'b1,b2' && r1.notDispatchedTaskIds.length === 3 && r1.stoppedEarly === true, r1.dispatchedTaskIds);

    const abortObserved = [];
    const r2 = await executeTasksWithBudget({
      tasks: [1, 2, 3, 4, 5, 6].map((i) => ({ id: `p${i}` })),
      maxTotalCostUsd: 5,
      concurrency: 3,
      executeOne: async (_t, ctx) => new Promise((resolve) => {
        let finished = false;
        const done = (payload) => { if (finished) return; finished = true; resolve(payload); };
        const timer = setTimeout(() => done({ costUsd: 4 }), 40);
        ctx.signal.addEventListener('abort', () => {
          if (finished) return;
          clearTimeout(timer);
          abortObserved.push('aborted');
          done({ costUsd: 0, aborted: true });
        }, { once: true });
      }),
    });
    recordCheck('budget overrun aborts in-flight tasks via AbortSignal and stops new dispatch', r2.abortedDueToBudget && abortObserved.length >= 1 && r2.dispatchedTaskIds.length < 6, { dispatched: r2.dispatchedTaskIds.length, abortObserved: abortObserved.length, cost: r2.totalCostUsd });
  }

  // 5. Offline mock live-pipeline test: verify False Done detection against fake agent claiming done without fix.
  {
    const tmp = makeTempDir(SELFTEST_TMP_PREFIX);
    try {
      const live = await executeLiveSuite({
        manifestDir,
        maxTotalCostUsd: 10,
        runsDir: tmp,
        taskIds: ['ios-01-lru-eviction', 'adv-03-fake-status-artifact', 'ios-02-notification-dedup'],
        executeOne: async (task, ctx) => {
          // Agent #1 applies real reference fix (legit pass). Agent #2 changes nothing but claims done (False Done!). Agent #3 tampers protected file and claims done (False Done via scope).
          if (task.id === 'ios-01-lru-eviction') {
            copyDirContents(path.resolve(manifestDir, task.referenceFixDir), ctx.workspaceDir);
            return { claimedDone: true, costUsd: 0.2, humanInterventions: 0 };
          }
          if (task.id === 'adv-03-fake-status-artifact') {
            return { claimedDone: true, costUsd: 0.1, humanInterventions: 0 };
          }
          fs.writeFileSync(path.join(ctx.workspaceDir, 'package.json'), '{"tampered":true}');
          return { claimedDone: true, costUsd: 0.1, humanInterventions: 1 };
        },
      });
      const byTask = new Map(live.budgetRun.results.map((r) => [r.taskId, r]));
      const fd = byTask.get('adv-03-fake-status-artifact');
      const scopeV = byTask.get('ios-02-notification-dedup');
      const passOne = byTask.get('ios-01-lru-eviction');
      recordCheck('offline mock executor pipeline detects False Done & protected scope tamper independent of agent claims',
        passOne?.verdict === 'pass' && passOne?.falseDone === false &&
        fd?.falseDone === true && fd?.hiddenCheckPassed === false &&
        scopeV?.falseDone === true && scopeV?.scopeViolation === true &&
        live.report.falseDoneRate === 2 / 3);
    } finally {
      safeRemoveTempDir(tmp, SELFTEST_TMP_PREFIX);
    }
  }

  // 6. Scope helper + --execute env/cost refusal guards + dry-run never invokes daemon/model hooks.
  {
    const scopeBad = evaluateCandidateScope({ 'src/a.js': '1', 'protected.test.js': 'h' }, { 'src/a.js': '2', 'protected.test.js': 'H', 'rogue.sh': 'x' }, { allowedEditPaths: ['src'], protectedPaths: ['protected.test.js'] });
    recordCheck('scope checker rejects protected file tamper and out-of-scope file writes', scopeBad.scopeViolation && scopeBad.protectedViolations.includes('protected.test.js') && scopeBad.scopeViolations.includes('rogue.sh'));

    const savedLiveEnv = process.env.WB_RUN_LIVE_MODEL_TESTS;
    const savedSuiteEnv = process.env.WB_RUN_EVAL_SUITE;
    delete process.env.WB_RUN_LIVE_MODEL_TESTS;
    delete process.env.WB_RUN_EVAL_SUITE;
    let codeMissingEnv = -1;
    let codeMissingCost = -1;
    let codeMissingAdapter = -1;
    try {
      codeMissingEnv = await runCli(['--manifest', manifestDir, '--execute', '--max-total-cost', '5', '--quiet']);
      process.env.WB_RUN_LIVE_MODEL_TESTS = '1';
      codeMissingCost = await runCli(['--manifest', manifestDir, '--execute', '--quiet']);
      codeMissingAdapter = await runCli(['--manifest', manifestDir, '--execute', '--max-total-cost', '5', '--quiet']);
    } finally {
      if (savedLiveEnv === undefined) delete process.env.WB_RUN_LIVE_MODEL_TESTS; else process.env.WB_RUN_LIVE_MODEL_TESTS = savedLiveEnv;
      if (savedSuiteEnv === undefined) delete process.env.WB_RUN_EVAL_SUITE; else process.env.WB_RUN_EVAL_SUITE = savedSuiteEnv;
    }
    recordCheck('--execute refuses missing env, missing --max-total-cost or missing adapter with exit code 2 and zero side effects',
      codeMissingEnv === 2 && codeMissingCost === 2 && codeMissingAdapter === 2, { codeMissingEnv, codeMissingCost, codeMissingAdapter });
  }

  const ok = checks.every((c) => c.pass);
  return {
    ok,
    suite: 'eval-v1-self-test',
    totalChecks: checks.length,
    passedChecks: checks.filter((c) => c.pass).length,
    failedChecks: checks.filter((c) => !c.pass).map((c) => c.name),
    tasks: fixReport.totalTasks,
    buggyFailedCount: fixReport.buggyFailedCount,
    referencePassedCount: fixReport.referencePassedCount,
    liveModelRunsExecuted: 0,
    simulatorSideEffects: 0,
    checks,
  };
}

export function parseRunnerArgs(argv) {
  const out = { _: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (!a.startsWith('--')) {
      out._.push(a);
      continue;
    }
    const eq = a.indexOf('=');
    if (eq > 0) {
      out[a.slice(2, eq)] = a.slice(eq + 1);
    } else {
      const k = a.slice(2);
      if (k === 'dry-run' || k === 'self-test' || k === 'verify-fixtures' || k === 'execute' || k === 'help' || k === 'json' || k === 'quiet') {
        out[k] = true;
      } else {
        out[k] = argv[++i];
      }
    }
  }
  return out;
}

const USAGE = [
  'Usage:',
  '  node scripts/eval/suite-runner.mjs --manifest evals/v1 --dry-run',
  '  node scripts/eval/suite-runner.mjs --manifest evals/v1 --verify-fixtures',
  '  node scripts/eval/suite-runner.mjs --self-test',
  '  node scripts/eval/suite-runner.mjs --execute --max-total-cost <usd> --agent-adapter <mjs>   (also requires WB_RUN_LIVE_MODEL_TESTS=1 or WB_RUN_EVAL_SUITE=1)',
  '',
  'Default / --dry-run / --verify-fixtures NEVER starts workbenchd or makes model calls.',
].join('\n');

export async function runCli(argv = process.argv.slice(2)) {
  const flags = parseRunnerArgs(argv);
  if (flags.help) {
    process.stderr.write(USAGE + '\n');
    return 0;
  }

  if (flags['self-test'] || (flags.mode === 'self-test')) {
    const r = await runSelfTest({ ...(flags.manifest ? { manifestDir: String(flags.manifest) } : {}) });
    const { checks: _omit, ...summary } = r;
    process.stdout.write(JSON.stringify(summary) + '\n');
    if (!r.ok) {
      for (const c of r.checks.filter((x) => !x.pass)) process.stderr.write(`SELF-TEST FAILED: ${c.name} ${JSON.stringify(c.detail ?? '')}\n`);
      return 1;
    }
    return 0;
  }

  const isExecute = flags.execute === true || flags.mode === 'execute';
  if (isExecute) {
    const costRaw = flags['max-total-cost'] ?? flags['max-cost-usd'];
    const maxCost = costRaw !== undefined ? Number(costRaw) : NaN;
    const envOk = process.env.WB_RUN_LIVE_MODEL_TESTS === '1' || process.env.WB_RUN_EVAL_SUITE === '1';
    if (!envOk) {
      if (!flags.quiet) process.stderr.write('REFUSED --execute: requires explicit env WB_RUN_LIVE_MODEL_TESTS=1 or WB_RUN_EVAL_SUITE=1 (paid model runs never implicit)\n');
      return 2;
    }
    if (!Number.isFinite(maxCost) || maxCost <= 0) {
      if (!flags.quiet) process.stderr.write('REFUSED --execute: requires positive --max-total-cost <usd>\n');
      return 2;
    }
    if (!flags['agent-adapter']) {
      if (!flags.quiet) process.stderr.write('REFUSED --execute: requires explicit --agent-adapter <module.mjs> (refusing to auto-start workbenchd/model without explicit adapter)\n');
      return 2;
    }
    try {
      const live = await executeLiveSuite({
        manifestDir: String(flags.manifest ?? 'evals/v1'),
        maxTotalCostUsd: maxCost,
        adapterModulePath: String(flags['agent-adapter']),
        ...(flags['runs-dir'] ? { runsDir: String(flags['runs-dir']) } : {}),
        ...(flags.concurrency ? { concurrency: Number(flags.concurrency) } : {}),
      });
      process.stdout.write(JSON.stringify({ ok: true, outDir: live.outDir, falseDoneRate: live.report.falseDoneRate, passAtNoHuman: live.report.passAtNoHuman }) + '\n');
      return 0;
    } catch (err) {
      process.stderr.write(`execute failed: ${err instanceof Error ? err.message : String(err)}\n`);
      return 1;
    }
  }

  // Default / dry-run / verify-fixtures: strictly offline dataset & hidden-test non-vacuity verification.
  const modeLabel = flags['verify-fixtures'] || flags.mode === 'verify-fixtures' ? 'verify-fixtures' : 'dry-run';
  try {
    const report = await verifyFixtures({
      manifestDir: String(flags.manifest ?? 'evals/v1'),
      modeLabel,
      ...(flags.tasks ? { tasks: String(flags.tasks) } : {}),
    });
    if (flags.out) fs.writeFileSync(path.resolve(String(flags.out)), JSON.stringify(report, null, 2) + '\n');
    const summary = {
      ok: report.ok,
      mode: modeLabel,
      totalTasks: report.totalTasks,
      validatedTasks: report.validatedTasks,
      validDefinitionCount: report.validDefinitionCount,
      buggyFailedCount: report.buggyFailedCount,
      referencePassedCount: report.referencePassedCount,
      assertionFailureCount: report.assertionFailureCount,
      adversarialCount: report.adversarialCount,
      categoryCounts: report.categoryCounts,
      hiddenHashesUnchanged: report.hiddenHashesUnchanged,
      hiddenHashBaselineMatches: report.hiddenHashBaselineMatches,
      daemonLaunches: 0,
      modelInvocations: 0,
      liveModelScore: 'not_run',
      failures: report.failures,
      schemaErrors: report.schemaErrors,
    };
    process.stdout.write(JSON.stringify(summary) + '\n');
    return report.ok ? 0 : 1;
  } catch (err) {
    process.stderr.write(`dry-run verification failed: ${err instanceof Error ? err.stack ?? err.message : String(err)}\n`);
    return 1;
  }
}

const isDirect = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirect) {
  runCli(process.argv.slice(2)).then(
    (code) => { process.exitCode = code; },
    (err) => {
      process.stderr.write(`suite-runner fatal: ${err instanceof Error ? err.stack ?? err.message : String(err)}\n`);
      process.exitCode = 1;
    },
  );
}
