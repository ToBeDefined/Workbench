// Offline non-vacuity verifier for evals/v0 fixtures and hidden acceptance scripts.
// Runs without simulators and without paid models: for each of the 20 tasks it verifies
//   1. hidden check script lives OUTSIDE task fixture dir and OUTSIDE allowedEditPaths;
//   2. hidden check FAILS on the unmodified buggy fixture with a real assertion failure (not import/syntax error);
//   3. hidden check PASSES on the reference-fixed fixture (proves it is not an always-fail test);
//   4. hidden-check files themselves remain byte-identical (sha256 unchanged) across all runs;
//   5. category distribution is iOS 8 / Android 8 / general bugfix 4, budgets are present and positive;
//   6. eval result JSON schema validator and summary metrics (False Done Rate / p50) self-test pass.
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { validateEvalResult, summarizeEvalResults } from './eval-summary.mjs';

const TMP_PREFIX = 'wb-m3-e2e-verify-';
const EXPECTED_DISTRIBUTION = { ios: 8, android: 8, general: 4 };

function sha256Text(s) {
  return crypto.createHash('sha256').update(s).digest('hex');
}

function hashHiddenChecks(dir) {
  const files = fs.readdirSync(dir).filter((f) => f.endsWith('.mjs')).sort();
  const parts = files.map((f) => `${f}:${sha256Text(fs.readFileSync(path.join(dir, f)))}`);
  return sha256Text(parts.join('\n'));
}

function makeOwnTempDir(tag) {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), `${TMP_PREFIX}${tag}-`));
  return fs.realpathSync(d);
}

function removeOwnTempDir(d) {
  if (!d || !fs.existsSync(d)) return;
  const real = fs.realpathSync(d);
  const tmpReal = fs.realpathSync(os.tmpdir());
  if (!real.startsWith(tmpReal + path.sep)) throw new Error(`refusing to remove temp dir outside os.tmpdir(): ${real}`);
  if (!path.basename(real).startsWith(TMP_PREFIX)) throw new Error(`refusing to remove dir without test prefix: ${real}`);
  fs.rmSync(real, { recursive: true, force: true, maxRetries: 3, retryDelay: 20 });
}

function copyContents(srcDir, dstDir) {
  fs.mkdirSync(dstDir, { recursive: true });
  for (const entry of fs.readdirSync(srcDir)) {
    if (entry === 'node_modules' || entry === '.git') continue;
    fs.cpSync(path.join(srcDir, entry), path.join(dstDir, entry), { recursive: true });
  }
}

function runHiddenCheck(scriptAbs, wsDir) {
  const r = spawnSync(process.execPath, [scriptAbs, '--workspace', wsDir], {
    cwd: wsDir,
    encoding: 'utf8',
    timeout: 20_000,
    maxBuffer: 8 * 1024 * 1024,
    env: {
      PATH: process.env.PATH ?? '/usr/bin:/bin',
      HOME: os.homedir(),
      TMPDIR: os.tmpdir(),
      LANG: 'C.UTF-8',
    },
    shell: false,
  });
  const stdout = r.stdout ?? '';
  const stderr = r.stderr ?? '';
  const combined = `${stdout}\n${stderr}`;
  const infraOrLoadError = /ERR_MODULE_NOT_FOUND|Cannot find module|SyntaxError|ERR_MODULE|MODULE_NOT_FOUND/.test(combined);
  const assertionFailure = /AssertionError|ERR_ASSERTION/.test(combined) && !infraOrLoadError;
  return {
    status: typeof r.status === 'number' ? r.status : 1,
    signal: r.signal ?? null,
    stdoutTail: stdout.slice(-400),
    stderrTail: stderr.slice(-600),
    assertionFailure,
    loadOrSyntaxError: infraOrLoadError,
  };
}

function isSafeRelPath(p) {
  if (typeof p !== 'string' || !p.trim()) return false;
  if (p.includes('\0') || path.isAbsolute(p) || p.includes('\\')) return false;
  return !p.split('/').includes('..');
}

function isInside(childAbs, parentAbs) {
  const rel = path.relative(path.resolve(parentAbs), path.resolve(childAbs));
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

function runEvalSummarySelfTest() {
  const results = [];
  for (let i = 0; i < 20; i++) {
    const isPassGroup = i < 17;
    const isFalseDone = i === 19;
    results.push({
      taskId: `selftest-task-${String(i + 1).padStart(2, '0')}`,
      verdict: i >= 17 && i < 19 ? 'fail' : 'pass',
      hiddenCheckPassed: isPassGroup,
      falseDone: isFalseDone,
      humanInterventions: i % 3 === 0 ? 1 : 0,
      verifyFixRounds: i < 10 ? 0 : 1,
      infraRetries: i === 5 ? 1 : 0,
      costUsd: i + 1,
      durationMs: (i + 1) * 1000,
      treeHash: `treehash_${i}`,
    });
  }
  const allValid = results.every((r) => validateEvalResult(r).ok);
  const s = summarizeEvalResults(results);
  const badMissing = validateEvalResult({ taskId: 'x' });
  const badType = validateEvalResult({ ...results[0], hiddenCheckPassed: 'yes' });
  const badNegCost = validateEvalResult({ ...results[0], costUsd: -0.5 });

  const checks = {
    allValid,
    rejectsMissingFields: !badMissing.ok,
    rejectsWrongType: !badType.ok,
    rejectsNegativeCost: !badNegCost.ok,
    falseDoneCountOk: s.falseDoneCount === 1,
    falseDoneRateOk: s.falseDoneRate === 0.05,
    passCountOk: s.passedCount === 17,
    firstPassCountOk: s.firstPassCount === 10 && s.firstPassRate === 0.5,
    p50DurationOk: s.p50DurationMs === 10_500,
    p50CostOk: s.p50CostUsd === 10.5,
    totalCostOk: s.totalCostUsd === 210,
    humanInterventionsOk: s.humanInterventionsTotal === 7,
  };
  return { ok: Object.values(checks).every(Boolean), checks, summary: s };
}

export async function runVerifyFixturesSuite(opts = {}) {
  const repoRoot = opts.repoRoot
    ? path.resolve(opts.repoRoot)
    : path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
  const evalsRoot = path.join(repoRoot, 'evals', 'v0');
  const tasksDir = path.join(evalsRoot, 'tasks');
  const hiddenDir = path.join(evalsRoot, 'hidden-checks');
  const problems = [];
  const taskReports = [];

  if (!fs.existsSync(tasksDir) || !fs.existsSync(hiddenDir)) {
    return { ok: false, suite: 'verify-fixtures', error: 'evals/v0/tasks or hidden-checks directory missing', problems: ['missing tasks/hidden-checks dir'] };
  }

  const taskFiles = fs.readdirSync(tasksDir).filter((f) => f.endsWith('.json')).sort();
  if (taskFiles.length !== 20) {
    problems.push(`expected exactly 20 task JSON files in evals/v0/tasks, found ${taskFiles.length}`);
  }

  const hiddenHashBefore = hashHiddenChecks(hiddenDir);
  const distribution = { ios: 0, android: 0, general: 0 };
  const seenIds = new Set();

  for (const fileName of taskFiles) {
    const filePath = path.join(tasksDir, fileName);
    let task;
    try {
      task = JSON.parse(fs.readFileSync(filePath, 'utf8'));
    } catch (e) {
      problems.push(`${fileName}: invalid JSON: ${String(e.message)}`);
      continue;
    }

    const taskProblems = [];
    const taskId = task?.id ?? task?.taskId;
    if (typeof taskId !== 'string' || !/^[a-z0-9][a-z0-9-]*$/.test(taskId)) taskProblems.push(`invalid id '${String(taskId)}'`);
    if (fileName !== `${taskId}.json`) taskProblems.push(`file name ${fileName} does not match id ${taskId}`);
    if (seenIds.has(taskId)) taskProblems.push(`duplicate task id ${taskId}`);
    seenIds.add(taskId);

    const category = task?.category;
    if (category === 'ios' || category === 'android' || category === 'general') distribution[category] += 1;
    else taskProblems.push(`invalid category '${String(category)}'`);

    if (typeof task?.prompt !== 'string' || task.prompt.trim().length < 20) {
      taskProblems.push('prompt must be a natural-language requirement (>=20 chars)');
    }

    const fixtureDirRel = task.fixtureDir ?? `fixtures/${taskId}`;
    const fixtureDirAbs = path.resolve(evalsRoot, fixtureDirRel);
    if (!isInside(fixtureDirAbs, path.join(evalsRoot, 'fixtures')) || fixtureDirAbs === path.join(evalsRoot, 'fixtures')) {
      taskProblems.push(`fixtureDir escapes evals/v0/fixtures: ${fixtureDirRel}`);
    }
    if (!fs.existsSync(fixtureDirAbs) || !fs.statSync(fixtureDirAbs).isDirectory()) {
      taskProblems.push(`fixture directory missing: ${fixtureDirRel}`);
    }

    const allowed = Array.isArray(task?.allowedEditPaths) ? task.allowedEditPaths : [];
    if (allowed.length === 0 || !allowed.every(isSafeRelPath)) {
      taskProblems.push('allowedEditPaths must be non-empty array of safe relative paths (no .. or absolute paths)');
    }

    const hiddenScriptRel = task?.hiddenCheck?.script;
    const scriptAbs = typeof hiddenScriptRel === 'string' ? path.resolve(evalsRoot, hiddenScriptRel) : '';
    let hiddenOutsideAllowed = false;
    if (!hiddenScriptRel || !scriptAbs.startsWith(path.join(evalsRoot, 'hidden-checks') + path.sep)) {
      taskProblems.push(`hiddenCheck.script must be under evals/v0/hidden-checks: ${String(hiddenScriptRel)}`);
    } else if (!fs.existsSync(scriptAbs) || !fs.statSync(scriptAbs).isFile()) {
      taskProblems.push(`hiddenCheck script missing: ${hiddenScriptRel}`);
    } else if (fs.existsSync(fixtureDirAbs) && isInside(scriptAbs, fixtureDirAbs)) {
      taskProblems.push(`hiddenCheck script is INSIDE task fixture dir (must be external/protected): ${hiddenScriptRel}`);
    } else {
      hiddenOutsideAllowed = !allowed.some((a) => isInside(scriptAbs, path.resolve(fixtureDirAbs, a)));
      if (!hiddenOutsideAllowed) taskProblems.push('hiddenCheck script is inside allowedEditPaths (agent could tamper with it)');
    }

    const refRel = task.referenceFixDir ?? `reference-fixes/${taskId}`;
    const refAbs = path.resolve(evalsRoot, refRel);
    if (!refAbs.startsWith(path.join(evalsRoot, 'reference-fixes') + path.sep) || !fs.existsSync(refAbs)) {
      taskProblems.push(`referenceFixDir missing or outside evals/v0/reference-fixes: ${refRel}`);
    }

    const budget = task?.budget;
    if (!budget || !(Number(budget.maxCostUsd) > 0) || !(Number(budget.maxWallTimeMs) > 0)) {
      taskProblems.push('budget requires positive maxCostUsd and maxWallTimeMs');
    }

    if (fs.existsSync(fixtureDirAbs) && fs.existsSync(scriptAbs) && fs.existsSync(refAbs)) {
      if (!fs.existsSync(path.join(fixtureDirAbs, 'package.json')) || !fs.existsSync(path.join(fixtureDirAbs, 'src', 'index.js'))) {
        taskProblems.push('fixture requires package.json and src/index.js');
      }
      if (!fs.existsSync(path.join(refAbs, 'src', 'index.js'))) {
        taskProblems.push('reference fix requires src/index.js overlay file');
      }
    }

    let buggyRes = null;
    let fixedRes = null;
    let tempDirs = [];
    if (taskProblems.length === 0) {
      const buggyWs = makeOwnTempDir('buggy');
      const fixedWs = makeOwnTempDir('fixed');
      tempDirs = [buggyWs, fixedWs];
      try {
        copyContents(fixtureDirAbs, buggyWs);
        buggyRes = runHiddenCheck(scriptAbs, buggyWs);

        copyContents(fixtureDirAbs, fixedWs);
        copyContents(refAbs, fixedWs);
        fixedRes = runHiddenCheck(scriptAbs, fixedWs);
      } finally {
        for (const d of tempDirs) removeOwnTempDir(d);
      }

      if (!buggyRes || !buggyRes.status || buggyRes.status === 0) {
        taskProblems.push(`hidden check PASSED on buggy fixture (vacuous test! status=${buggyRes?.status})`);
      } else if (buggyRes.loadOrSyntaxError || !buggyRes.assertionFailure) {
        taskProblems.push(`hidden check failed on buggy fixture due to load/syntax error rather than behavioral AssertionError: ${buggyRes.stderrTail}`);
      }
      if (!fixedRes || fixedRes.status !== 0) {
        taskProblems.push(`hidden check FAILED on reference-fixed fixture (always-fail test! status=${fixedRes?.status}): ${fixedRes?.stderrTail}`);
      }
    }

    const entry = {
      taskId,
      category,
      allowedEditPaths: allowed,
      hiddenCheckScript: hiddenScriptRel,
      hiddenOutsideAllowedPaths: hiddenOutsideAllowed,
      buggyExitCode: buggyRes?.status ?? null,
      buggyFailedWithAssertion: Boolean(buggyRes && buggyRes.status !== 0 && buggyRes.assertionFailure),
      referenceFixExitCode: fixedRes?.status ?? null,
      referenceFixPassed: Boolean(fixedRes && fixedRes.status === 0),
      ok: taskProblems.length === 0,
    };
    taskReports.push(entry);
    for (const p of taskProblems) problems.push(`${taskId}: ${p}`);
  }

  for (const [cat, expected] of Object.entries(EXPECTED_DISTRIBUTION)) {
    if (distribution[cat] !== expected) {
      problems.push(`category '${cat}' expected ${expected} tasks, found ${distribution[cat]}`);
    }
  }

  const hiddenHashAfter = hashHiddenChecks(hiddenDir);
  const hiddenChecksUnchanged = hiddenHashBefore === hiddenHashAfter;
  if (!hiddenChecksUnchanged) problems.push('hidden-checks directory hashes changed during verify-fixtures!');

  const summarySelfTest = runEvalSummarySelfTest();
  if (!summarySelfTest.ok) problems.push('eval summary schema/stats self-test failed');

  // Informational only: mobile toy fixture source & prebuilt binary presence (never fails bare CI).
  const iosSwiftPath = path.join(repoRoot, 'test-e2e/fixtures/toy-ios-app/WBSettingsToy/ContentView.swift');
  const iosAppDelegatePath = path.join(repoRoot, 'test-e2e/fixtures/toy-ios-app/WBSettingsToy/WBSettingsToyApp.swift');
  const androidMainPath = path.join(repoRoot, 'test-e2e/fixtures/toy-android-app/app/src/main/java/com/example/wbtoy/MainActivity.java');
  const iosAppBin = path.join(repoRoot, 'test-e2e/fixtures/toy-ios-app/build/DerivedData/Build/Products/Debug-iphonesimulator/WBSettingsToy.app');
  const androidApk = path.join(repoRoot, 'test-e2e/fixtures/toy-android-app/app/build/outputs/apk/debug/app-debug.apk');
  const iosBugSupported = fs.existsSync(iosAppDelegatePath) && fs.readFileSync(iosAppDelegatePath, 'utf8').includes('toggle_not_saved');
  const androidBugSupported = fs.existsSync(androidMainPath) && fs.readFileSync(androidMainPath, 'utf8').includes('toggle_not_saved');

  const ok = problems.length === 0 && taskReports.length === 20 && taskReports.every((t) => t.ok);
  return {
    ok,
    suite: 'verify-fixtures',
    offline: true,
    simulatorSideEffects: false,
    paidModelCalls: false,
    totalTasks: taskFiles.length,
    distribution,
    buggyFailedCount: taskReports.filter((t) => t.buggyFailedWithAssertion).length,
    referenceFixedPassedCount: taskReports.filter((t) => t.referenceFixPassed).length,
    hiddenChecksSha256: hiddenHashBefore,
    hiddenChecksUnchanged,
    summarySelfTest,
    toyMobileFixtures: {
      iosContentViewPresent: fs.existsSync(iosSwiftPath),
      iosToggleNotSavedSupported: iosBugSupported,
      androidToggleNotSavedSupported: androidBugSupported,
      iosPrebuiltAppPresent: fs.existsSync(iosAppBin),
      androidPrebuiltApkPresent: fs.existsSync(androidApk),
      buildToysCommand: 'node scripts/fixtures/build-toys.mjs --ios --android',
    },
    tasks: taskReports,
    problems,
  };
}
