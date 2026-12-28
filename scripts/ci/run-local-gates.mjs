#!/usr/bin/env node
/**
 * Local & CI one-command quality gates (M0-ENG-02).
 *
 * Usage:
 *   node scripts/ci/run-local-gates.mjs [--scope all|changed] [--with-integration] [--fail-fast]
 *   node scripts/ci/run-local-gates.mjs --self-test
 *   node scripts/ci/run-local-gates.mjs --help
 *
 * All subprocesses run via array argv with shell:false, and always force:
 *   WB_RUN_LIVE_MODEL_TESTS=0, WB_RUN_SIM_TESTS=0, WB_GITLAB_SANDBOX_TOKEN=""
 * so local/CI gates can NEVER trigger paid models, external GitLab sandbox writes, or simulator control.
 */
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const SCRIPT_PATH = fileURLToPath(import.meta.url);
const REPO_ROOT = path.resolve(path.dirname(SCRIPT_PATH), '..', '..');
const DEFAULT_STEP_TIMEOUT_MS = 10 * 60 * 1000;

function nodeCmd(scriptRelPath, args = []) {
  return [process.execPath, scriptRelPath, ...args];
}

function pnpmCmd(args = []) {
  return [process.platform === 'win32' ? 'pnpm.cmd' : 'pnpm', ...args];
}

function safeGateEnv() {
  const env = { ...process.env };
  // Remove live-model endpoint overrides that an operator shell might have exported; gates are offline-only.
  delete env.WB_LIVE_MODEL_BASE_URL;
  delete env.WB_LIVE_MODEL_ID;
  delete env.WB_LIVE_MODEL_API_KEY;
  delete env.WB_RUN_SIM_TESTS;
  delete env.WB_RUN_LIVE_MODEL_TESTS;
  env.WB_RUN_LIVE_MODEL_TESTS = '0';
  env.WB_RUN_SIM_TESTS = '0';
  env.WB_GITLAB_SANDBOX_TOKEN = '';
  env.GIT_TERMINAL_PROMPT = '0';
  env.NO_COLOR = '1';
  return env;
}

export function parseGateArgs(argv) {
  const opts = { scope: 'all', withIntegration: false, failFast: false, selfTest: false, help: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--scope') {
      opts.scope = argv[++i] || '';
      if (!['all', 'changed'].includes(opts.scope)) throw new Error(`--scope must be "all" or "changed", got "${opts.scope}"`);
    } else if (a.startsWith('--scope=')) {
      opts.scope = a.slice('--scope='.length);
      if (!['all', 'changed'].includes(opts.scope)) throw new Error(`--scope must be "all" or "changed"`);
    } else if (a === '--with-integration') opts.withIntegration = true;
    else if (a === '--fail-fast') opts.failFast = true;
    else if (a === '--self-test') opts.selfTest = true;
    else if (a === '--help' || a === '-h') opts.help = true;
    else throw new Error(`Unknown argument: ${a}`);
  }
  return opts;
}

export function defaultExecStep(step, ctx) {
  const started = Date.now();
  const r = spawnSync(step.argv[0], step.argv.slice(1), {
    cwd: ctx.cwd,
    env: { ...ctx.env, ...(step.env || {}) },
    shell: false,
    encoding: 'utf8',
    timeout: step.timeoutMs || DEFAULT_STEP_TIMEOUT_MS,
    maxBuffer: 64 * 1024 * 1024,
    killSignal: 'SIGKILL',
  });
  const durationMs = Date.now() - started;
  if (r.error) {
    return { code: typeof r.status === 'number' ? r.status : 1, signal: r.signal || null, error: String(r.error.message || r.error), stdout: r.stdout || '', stderr: r.stderr || '', durationMs };
  }
  return { code: typeof r.status === 'number' ? r.status : 1, signal: r.signal || null, error: null, stdout: r.stdout || '', stderr: r.stderr || '', durationMs };
}

function tailLines(text, n = 40) {
  const lines = (text || '').split('\n').filter((_, i, arr) => !(i === arr.length - 1 && arr[i] === ''));
  return lines.slice(-n).join('\n');
}

/**
 * Runs every step in fixed order via `execStep` and aggregates all failures (no stop-on-first-failure
 * unless opts.failFast). Returns { ok, exitCode, results, failedSteps, summaryText }.
 */
export function runGates(steps, execStep, opts = {}) {
  const logger = opts.logger || ((s) => process.stdout.write(s + '\n'));
  const cwd = opts.cwd || REPO_ROOT;
  const env = opts.env || safeGateEnv();
  const results = [];
  const failedSteps = [];

  logger(`Running ${steps.length} quality gate step(s) (scope=${opts.scope || 'all'}, withIntegration=${!!opts.withIntegration})...`);
  for (let i = 0; i < steps.length; i++) {
    const step = steps[i];
    logger(`[GATE ${i + 1}/${steps.length}] ${step.name}`);
    const r = execStep(step, { cwd, env, index: i });
    const ok = r.code === 0 && !r.error;
    const entry = { name: step.name, group: step.group || 'default', argv: step.argv, ok, ...r };
    results.push(entry);
    if (!ok) {
      failedSteps.push(step.name);
      logger(`[FAIL] ${step.name} (exit=${r.code}${r.signal ? ', signal=' + r.signal : ''}, ${r.durationMs}ms)`);
      if (opts.failFast) {
        logger(`Stopping early due to --fail-fast after failed step "${step.name}".`);
        break;
      }
    } else {
      logger(`[PASS] ${step.name} (${r.durationMs}ms)`);
    }
  }

  const passedCount = results.filter((r) => r.ok).length;
  const summaryLines = [
    '',
    '================ Quality Gate Summary ================',
    `Total executed: ${results.length} | Passed: ${passedCount} | Failed: ${failedSteps.length}`,
  ];
  if (failedSteps.length) {
    summaryLines.push(`Failed steps: ${failedSteps.join(', ')}`);
    for (const r of results.filter((x) => !x.ok)) {
      summaryLines.push(`--- FAILED STEP: ${r.name} (exit=${r.code}, group=${r.group}) ---`);
      const outTail = tailLines(r.stdout, 30);
      const errTail = tailLines(r.stderr, 30);
      if (r.error) summaryLines.push(`Error: ${r.error}`);
      if (outTail) summaryLines.push(`[stdout tail]\n${outTail}`);
      if (errTail) summaryLines.push(`[stderr tail]\n${errTail}`);
    }
  } else {
    summaryLines.push('All quality gates passed.');
  }
  const summaryText = summaryLines.join('\n');
  logger(summaryText);

  return {
    ok: failedSteps.length === 0,
    exitCode: failedSteps.length === 0 ? 0 : 1,
    results,
    failedSteps,
    summaryText,
  };
}

function detectChangedScope(cwd) {
  const files = new Set();
  const r1 = spawnSync('git', ['diff', '--name-only', '--relative', 'HEAD'], { cwd, encoding: 'utf8', shell: false });
  if (r1.status === 0) for (const l of r1.stdout.split('\n')) if (l.trim()) files.add(l.trim());
  const r2 = spawnSync('git', ['ls-files', '--others', '--exclude-standard'], { cwd, encoding: 'utf8', shell: false });
  if (r2.status === 0) for (const l of r2.stdout.split('\n')) if (l.trim()) files.add(l.trim());

  const pkgDirs = new Set();
  let broadChange = files.size === 0;
  for (const f of files) {
    const m = f.match(/^(packages|apps|clients)\/([^/]+)\//);
    if (m) pkgDirs.add(`${m[1]}/${m[2]}`);
    else if (f.startsWith('docs/') || f.startsWith('.github/')) {
      // docs and workflow changes don't affect TS typecheck scope, still run static gates
    } else {
      broadChange = true;
    }
  }
  return { files: [...files], pkgDirs: [...pkgDirs], broadChange, narrow: pkgDirs.size > 0 && !broadChange };
}

export function buildDefaultSteps(opts, cwd = REPO_ROOT) {
  const steps = [
    { name: 'plan-check', group: 'static', argv: nodeCmd('scripts/plan/validate-and-render.mjs', ['--check']) },
    { name: 'import-boundaries', group: 'static', argv: nodeCmd('scripts/check-import-boundaries.mjs') },
    { name: 'exports-contract-check', group: 'static', argv: nodeCmd('scripts/sync-package-exports.mjs', ['--check']) },
    { name: 'architecture-audit', group: 'static', argv: nodeCmd('scripts/plan/audit-architecture.mjs') },
  ];

  if (opts.scope === 'changed') {
    const changed = detectChangedScope(cwd);
    if (changed.narrow) {
      const filters = changed.pkgDirs.flatMap((d) => {
        const pkgJsonPath = path.join(cwd, d, 'package.json');
        if (!fs.existsSync(pkgJsonPath)) return [];
        const name = JSON.parse(fs.readFileSync(pkgJsonPath, 'utf8')).name;
        return ['--filter', name];
      });
      steps.push({
        name: 'typecheck-changed',
        group: 'typecheck',
        argv: pnpmCmd([...filters, '-r', '--if-present', 'run', 'typecheck']),
      });
      const testDirs = changed.pkgDirs
        .map((d) => path.join(d, 'test'))
        .filter((rel) => fs.existsSync(path.join(cwd, rel)));
      if (testDirs.length) {
        steps.push({ name: 'test-changed', group: 'test', argv: pnpmCmd(['exec', 'vitest', 'run', ...testDirs]) });
      }
      return steps;
    }
  }

  steps.push({ name: 'typecheck', group: 'typecheck', argv: pnpmCmd(['-r', '--if-present', 'run', 'typecheck']) });
  const vitestArgs = ['exec', 'vitest', 'run'];
  steps.push({
    name: opts.withIntegration ? 'test-unit-contract-integration' : 'test-unit-contract',
    group: 'test',
    argv: pnpmCmd(vitestArgs),
  });
  if (opts.withIntegration) {
    steps.push({
      name: 'plan-dag-self-test',
      group: 'integration',
      argv: nodeCmd('scripts/plan/validate-and-render.mjs', ['--self-test']),
    });
    steps.push({
      name: 'boundary-checker-self-test',
      group: 'integration',
      argv: nodeCmd('scripts/check-import-boundaries.mjs', ['--self-test']),
    });
    steps.push({
      name: 'm0-e2e-crash-recovery',
      group: 'integration',
      argv: nodeCmd('test-e2e/m0/run-all.mjs'),
      timeoutMs: 180_000,
    });
  }
  return steps;
}

// ---------------------------------------------------------------------------
// Workflow YAML offline validator (used by --self-test and CI)
// ---------------------------------------------------------------------------

export function extractJobBlocks(yamlText) {
  const lines = yamlText.split('\n');
  const jobsIdx = lines.findIndex((l) => /^jobs:\s*(#.*)?$/.test(l));
  if (jobsIdx < 0) throw new Error('workflow YAML missing top-level jobs: block');
  const blocks = new Map();
  let curName = null;
  for (let i = jobsIdx + 1; i < lines.length; i++) {
    const line = lines[i];
    if (/^\S/.test(line)) break; // next top-level key
    const m = line.match(/^ {2}([A-Za-z0-9_-]+):\s*(#.*)?$/);
    if (m) {
      curName = m[1];
      blocks.set(curName, []);
    } else if (curName) {
      blocks.get(curName).push(line);
    }
  }
  return blocks;
}

export function validateWorkflowText(yamlText) {
  const errors = [];
  const assert = (cond, msg) => { if (!cond) errors.push(msg); };

  assert(/pull_request:/.test(yamlText), 'workflow must run on pull_request');
  assert(/node-version:\s*['"]?24/.test(yamlText), 'workflow must pin Node 24');
  assert(/pnpm\/action-setup@v\d+/.test(yamlText), 'workflow must use pnpm/action-setup');
  assert(/version:\s*['"]?11\.17\.0/.test(yamlText), 'workflow must pin pnpm version 11.17.0');
  assert(/cache:\s*['"]?pnpm['"]?/.test(yamlText), 'workflow must enable pnpm store cache via setup-node cache: pnpm');
  assert(!/cache[^\n]*target/.test(yamlText), 'workflow must not cache build target directories');
  assert(/permissions:\s*\n\s*contents:\s*read/.test(yamlText), 'workflow must declare least-privilege permissions contents: read');

  const jobs = extractJobBlocks(yamlText);
  assert(jobs.size >= 1, 'workflow must define at least one job');
  for (const [jobName, lines] of jobs) {
    const body = lines.join('\n');
    // Default jobs (every job in this workflow must be safe for PR CI)
    assert(/WB_RUN_LIVE_MODEL_TESTS:\s*["']0["']/.test(body), `job "${jobName}" must set WB_RUN_LIVE_MODEL_TESTS: "0"`);
    assert(/WB_RUN_SIM_TESTS:\s*["']0["']/.test(body), `job "${jobName}" must set WB_RUN_SIM_TESTS: "0"`);
    assert(/WB_GITLAB_SANDBOX_TOKEN:\s*["']{2}/.test(body), `job "${jobName}" must explicitly clear WB_GITLAB_SANDBOX_TOKEN to ""`);
    assert(!/WB_RUN_LIVE_MODEL_TESTS:\s*["']?1["']?/.test(body), `job "${jobName}" enables WB_RUN_LIVE_MODEL_TESTS`);
    assert(!/WB_RUN_SIM_TESTS:\s*["']?1["']?/.test(body), `job "${jobName}" enables WB_RUN_SIM_TESTS`);
    assert(!/WB_RUN_LIVE_MODEL_TESTS=1/.test(body) && !/WB_RUN_SIM_TESTS=1/.test(body), `job "${jobName}" shell command enables real-model or sim tests`);
    assert(!/secrets\./.test(body), `job "${jobName}" references secrets (default PR jobs must use zero secrets/tokens)`);
    assert(!/capture-omp-rpc\.mjs\s+--execute\b/.test(body) && !/probe-mobile-sim\.mjs\s+--execute\b/.test(body), `job "${jobName}" runs live model / sim spike execution`);
    const scrubbed = body.replace(/WB_GITLAB_SANDBOX_TOKEN:\s*["']{2}/g, '');
    assert(!/WB_GITLAB_SANDBOX_TOKEN:/.test(scrubbed), `job "${jobName}" sets non-empty WB_GITLAB_SANDBOX_TOKEN`);
  }
  return { ok: errors.length === 0, errors, jobNames: [...jobs.keys()] };
}

// ---------------------------------------------------------------------------
// Self-test
// ---------------------------------------------------------------------------

function runSelfTest() {
  const failures = [];
  const assert = (cond, msg) => { if (!cond) failures.push(msg); };

  // 1. Simulate failing subprocesses using REAL spawned node processes that exit non-zero.
  const simulatedSteps = [
    { name: 'sim-step-alpha-ok', group: 'static', argv: [process.execPath, '-e', 'console.log("ALPHA_OK")'] },
    { name: 'sim-step-beta-fails', group: 'test', argv: [process.execPath, '-e', 'console.error("BOOM_BETA"); process.exit(7)'] },
    { name: 'sim-step-gamma-ok-after-failure', group: 'test', argv: [process.execPath, '-e', 'console.log("GAMMA_RAN")'] },
    { name: 'sim-step-delta-fails', group: 'typecheck', argv: [process.execPath, '-e', 'console.error("BOOM_DELTA"); process.exit(3)'] },
  ];
  const logs = [];
  const res = runGates(simulatedSteps, defaultExecStep, {
    cwd: REPO_ROOT,
    env: safeGateEnv(),
    logger: (s) => logs.push(s),
  });
  assert(res.exitCode !== 0 && res.exitCode === 1, 'runGates must return non-zero exitCode (1) when subprocesses fail');
  assert(!res.ok, 'runGates result ok must be false when any step fails');
  assert(res.failedSteps.join(',') === 'sim-step-beta-fails,sim-step-delta-fails', `failedSteps must list exactly failed steps in order, got ${JSON.stringify(res.failedSteps)}`);
  assert(res.results.length === 4, 'aggregation must continue running steps after a failure');
  const combinedLog = logs.join('\n');
  assert(combinedLog.includes('Failed steps: sim-step-beta-fails, sim-step-delta-fails'), 'summary must explicitly list failed step names');
  assert(combinedLog.includes('sim-step-beta-fails') && combinedLog.includes('BOOM_BETA'), 'summary must include failed step stderr tail (BOOM_BETA)');
  assert(combinedLog.includes('BOOM_DELTA'), 'summary must include second failed step stderr tail (BOOM_DELTA)');
  assert(logs.some((l) => l.includes('[PASS] sim-step-gamma-ok-after-failure')), 'step after a failure must still be executed and reported PASS');

  // failFast option stops after first failure when requested
  const ffLogs = [];
  const resFF = runGates(simulatedSteps, defaultExecStep, { cwd: REPO_ROOT, env: safeGateEnv(), failFast: true, logger: (s) => ffLogs.push(s) });
  assert(resFF.exitCode === 1 && resFF.results.length === 2 && resFF.failedSteps.length === 1, 'failFast mode must stop immediately after first failing step');

  // All-success simulated steps yield exitCode 0
  const okRes = runGates([simulatedSteps[0], simulatedSteps[2]], defaultExecStep, { cwd: REPO_ROOT, env: safeGateEnv(), logger: () => {} });
  assert(okRes.exitCode === 0 && okRes.ok, 'all passing steps must produce exitCode 0');

  // Verify safeGateEnv always overrides hostile ambient env to offline values
  const hostileEnv = safeGateEnv.call(null);
  assert(hostileEnv.WB_RUN_LIVE_MODEL_TESTS === '0' && hostileEnv.WB_RUN_SIM_TESTS === '0' && hostileEnv.WB_GITLAB_SANDBOX_TOKEN === '', 'safeGateEnv must force offline env values');

  // 1b. buildDefaultSteps withIntegration must include M0 E2E crash-recovery step under <3min budget
  const integrationSteps = buildDefaultSteps({ scope: 'all', withIntegration: true, failFast: false, selfTest: false, help: false }, REPO_ROOT);
  const e2eStep = integrationSteps.find((st) => st.name === 'm0-e2e-crash-recovery');
  assert(Boolean(e2eStep), 'withIntegration steps must include m0-e2e-crash-recovery');
  if (e2eStep) {
    assert(e2eStep.argv.includes('test-e2e/m0/run-all.mjs'), 'm0-e2e-crash-recovery must run test-e2e/m0/run-all.mjs');
    assert(typeof e2eStep.timeoutMs === 'number' && e2eStep.timeoutMs <= 180_000, 'm0-e2e-crash-recovery timeoutMs must be <= 180000');
  }

  // 2. Validate actual .github/workflows/ci.yml
  const ciPath = path.join(REPO_ROOT, '.github', 'workflows', 'ci.yml');
  assert(fs.existsSync(ciPath), '.github/workflows/ci.yml must exist');
  if (fs.existsSync(ciPath)) {
    const ciText = fs.readFileSync(ciPath, 'utf8');
    const v = validateWorkflowText(ciText);
    assert(v.ok, `workflow validation failed: ${v.errors.join('; ')}`);

    // Negative test: injecting a live-model flag or secret into a job body must be caught by validator
    const tampered1 = ciText.replace('WB_RUN_LIVE_MODEL_TESTS: "0"', 'WB_RUN_LIVE_MODEL_TESTS: "1"');
    assert(!validateWorkflowText(tampered1).ok, 'workflow validator must reject WB_RUN_LIVE_MODEL_TESTS: "1"');
    const tampered2 = ciText.replace('name: Run local quality gates', 'env:\n          GITLAB_TOKEN: ${{ secrets.GITLAB_TOKEN }}\n        run: echo bad\n        # name: Run local quality gates');
    assert(!validateWorkflowText(tampered2).ok, 'workflow validator must reject secrets.* usage in default job');
  }

  if (failures.length) {
    process.stderr.write(`run-local-gates --self-test FAILED:\n${failures.map((f) => `  - ${f}`).join('\n')}\n`);
    return 1;
  }
  process.stdout.write('run-local-gates --self-test OK: simulated failing subprocesses aggregated non-zero with failed step list; workflow YAML env/token guard passed.\n');
  return 0;
}

async function main() {
  const opts = parseGateArgs(process.argv.slice(2));
  if (opts.help) {
    process.stdout.write('Usage: run-local-gates.mjs [--scope all|changed] [--with-integration] [--fail-fast] [--self-test]\n');
    return 0;
  }
  if (opts.selfTest) return runSelfTest();

  const steps = buildDefaultSteps(opts, REPO_ROOT);
  const res = runGates(steps, defaultExecStep, {
    cwd: REPO_ROOT,
    env: safeGateEnv(),
    failFast: opts.failFast,
    scope: opts.scope,
    withIntegration: opts.withIntegration,
  });
  return res.exitCode;
}

if (process.argv[1] && path.resolve(process.argv[1]) === SCRIPT_PATH) {
  main().then((code) => {
    process.exitCode = code ?? 0;
  }).catch((e) => {
    process.stderr.write(`run-local-gates failed: ${e?.message || e}\n`);
    process.exitCode = 1;
  });
}
