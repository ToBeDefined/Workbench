#!/usr/bin/env node
// M3 simulator / eval suite entry point.
// Suites:
//   --suite verify-fixtures    Offline: 20 task definitions + hidden check non-vacuity + summary schema self-test.
//   --suite safety-self-test   Offline: SafetySimulatorGuardian adversarial self-tests + CLI env refusal trap tests.
//   --suite deterministic      REQUIRES WB_RUN_SIM_TESTS=1: real Pool-created WB-E2E simulators via MobileVerifier.
//   --suite live-eval          REQUIRES WB_RUN_LIVE_MODEL_TESTS=1 (+ hard cost ceiling): 20-task end-to-end model eval.
// Default with NO --suite always refuses (never runs live-eval or simulator actions implicitly).
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');

const USAGE = [
  'Usage: node test-e2e/m3/run-sim-suite.mjs --suite <suite> [flags]',
  '',
  'Suites:',
  '  verify-fixtures    Offline CI-safe check of evals/v0 hidden checks (buggy must fail, reference fix must pass).',
  '  safety-self-test   Offline CI-safe adversarial tests of simulator safety guardian and CLI env refusals.',
  '  deterministic      Requires WB_RUN_SIM_TESTS=1. Creates Pool-owned WB-E2E-* sims and runs MobileVerifier scenarios.',
  '  live-eval          Requires WB_RUN_LIVE_MODEL_TESTS=1. Runs paid model end-to-end eval with --max-cost-usd hard cap.',
  '',
  'Flags:',
  '  --platform ios|android|all   For deterministic suite (default all)',
  '  --max-cost-usd <n>           Hard total cost ceiling for live-eval (default 15)',
  '  --tasks id1,id2              Run only specific taskIds for live-eval',
  '  --resume <dir> / --out-dir <dir>  Resume into existing output directory / choose output directory',
  '  --rerun-failed               When resuming, rerun tasks whose previous result did not pass',
  '  --force-rerun                Rerun selected/planned tasks even if a result file already exists',
  '  --task-timeout-ms <n>        Per-task wall timeout for live-eval',
  '  --out <file.json>            Write suite JSON report to file (in addition to stdout)',
  '  --help                       Show this usage message',
].join('\n');

function parseFlags(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith('--')) continue;
    const eq = a.indexOf('=');
    if (eq >= 0) {
      out[a.slice(2, eq)] = a.slice(eq + 1);
    } else {
      const key = a.slice(2);
      if (key === 'rerun-failed' || key === 'force-rerun' || key === 'help') out[key] = true;
      else out[key] = argv[++i];
    }
  }
  return out;
}

function writeOutJson(report, outFile) {
  if (outFile) {
    const abs = path.resolve(outFile);
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, JSON.stringify(report, null, 2) + '\n', { mode: 0o600 });
  }
  process.stdout.write(JSON.stringify(report) + '\n');
}

async function main() {
  const flags = parseFlags(process.argv.slice(2));
  if (flags.help) {
    process.stderr.write(USAGE + '\n');
    return 0;
  }

  const suite = typeof flags.suite === 'string' ? flags.suite : undefined;
  if (!suite) {
    process.stderr.write('REFUSED: no --suite provided. This script never defaults to live-eval or simulator actions.\n' + USAGE + '\n');
    return 2;
  }

  if (suite === 'verify-fixtures' || suite === 'safety-self-test') {
    const mod = suite === 'verify-fixtures'
      ? await import('./fixtures-verify.mjs')
      : await import('./safety-self-test.mjs');
    const fn = suite === 'verify-fixtures' ? mod.runVerifyFixturesSuite : mod.runSafetySelfTestSuite;
    const report = await fn({ repoRoot: REPO_ROOT });
    writeOutJson(report, flags.out);
    process.stderr.write(
      `[${suite}] ok=${report.ok} passed=${report.passedCases ?? report.buggyFailedCount}/${report.totalCases ?? report.totalTasks} (offline, 0 simulator side effects, 0 paid calls)\n`,
    );
    return report.ok ? 0 : 1;
  }

  if (suite === 'deterministic') {
    if (process.env.WB_RUN_SIM_TESTS !== '1') {
      process.stderr.write('REFUSED: --suite deterministic performs real simulator creation/boot/delete side effects and requires explicit WB_RUN_SIM_TESTS=1.\n');
      return 2;
    }
  } else if (suite === 'live-eval') {
    if (process.env.WB_RUN_LIVE_MODEL_TESTS !== '1') {
      process.stderr.write('REFUSED: --suite live-eval makes paid model API calls and requires explicit WB_RUN_LIVE_MODEL_TESTS=1 (WB_RUN_SIM_TESTS alone is insufficient).\n');
      return 2;
    }
  } else {
    process.stderr.write(`REFUSED: unknown --suite '${suite}'.\n${USAGE}\n`);
    return 2;
  }

  // Re-exec with tsx only AFTER explicit flag + env gates passed.
  if (!process.env.WB_M3_SUITE_TSX) {
    const rootRequire = createRequire(path.join(REPO_ROOT, 'package.json'));
    const tsxPath = rootRequire.resolve('tsx');
    const r = spawnSync(
      process.execPath,
      ['--conditions=source', '--import', tsxPath, fileURLToPath(import.meta.url), ...process.argv.slice(2)],
      { stdio: 'inherit', env: { ...process.env, WB_M3_SUITE_TSX: '1' } },
    );
    return r.status ?? 1;
  }

  if (suite === 'deterministic') {
    const { runDeterministicSimSuite } = await import('./sim-e2e.mjs');
    const report = await runDeterministicSimSuite({
      platform: flags.platform ?? 'all',
      outDir: flags['out-dir'],
      onProgress: (msg) => process.stderr.write(`[m3-deterministic-sim] ${msg}\n`),
    });
    writeOutJson(report, flags.out);
    return report.ok ? 0 : 1;
  }

  const { runLiveEvalSuite } = await import('./live-eval-runner.mjs');
  const report = await runLiveEvalSuite({
    maxCostUsd: flags['max-cost-usd'] !== undefined ? Number(flags['max-cost-usd']) : undefined,
    taskIds: typeof flags.tasks === 'string' ? flags.tasks.split(',').map((s) => s.trim()).filter(Boolean) : undefined,
    resumeDir: flags.resume,
    outDir: flags['out-dir'],
    rerunFailed: Boolean(flags['rerun-failed']),
    forceRerun: Boolean(flags['force-rerun']),
    taskTimeoutMs: flags['task-timeout-ms'] !== undefined ? Number(flags['task-timeout-ms']) : undefined,
    onProgress: (msg) => process.stderr.write(`[m3-live-eval] ${msg}\n`),
  });
  writeOutJson(report, flags.out);
  return report.ok ? 0 : 1;
}

main()
  .then((code) => {
    process.exitCode = code;
  })
  .catch((err) => {
    process.stderr.write(`run-sim-suite fatal error: ${String(err?.stack ?? err?.message ?? err)}\n`);
    process.exitCode = 1;
  });
