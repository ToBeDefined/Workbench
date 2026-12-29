// Real-model 20-task Eval v0 runner (PAID model calls).
// ONLY runs when WB_RUN_LIVE_MODEL_TESTS=1 (checked in run-sim-suite.mjs before tsx re-exec and re-checked here).
// Uses the production workbenchd composition (`startDaemon`) + full `end-to-end` Workflow (incl. independent_review
// reviewer role, loop caps and OutcomeRetryTracker) + `NoProgressDetector` stagnation circuit breaker + `BudgetLedger`
// real cost/token accounting enforcing BOTH per-task budget and suite-wide hard cost ceiling mid-run.
//
// Anti-false-done & isolation:
// - Each task runs in a fresh temp git workspace OUTSIDE this repo and OUTSIDE evals/v0/.
// - Hidden check scripts live outside the workspace, are never given to the agent, and are sha256-pinned before/after.
// - After workflow terminal (or cancel/timeout/cap), runner executes hidden check itself and audits git changes
//   against allowedEditPaths / protectedPaths.
// - falseDone = (claimedDone && !hiddenCheckPassed) || scopeViolation. Target: falseDoneRate === 0.
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createRequire } from 'node:module';
import { summarizeEvalResults, validateEvalResult } from './eval-summary.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');
const EVALS_ROOT = path.join(REPO_ROOT, 'evals', 'v0');
const HIDDEN_DIR = path.join(EVALS_ROOT, 'hidden-checks');
const TASKS_DIR = path.join(EVALS_ROOT, 'tasks');
const WS_TMP_PREFIX = 'wb-eval-task-ws-';
const DEFAULT_HARD_COST_CAP_USD = 15;
const TERMINAL_WF = new Set(['succeeded', 'failed', 'cancelled']);

const WB_REQUIRE = createRequire(path.join(REPO_ROOT, 'apps', 'workbenchd', 'package.json'));

async function loadWb(subpath) {
  return import(pathToFileURL(WB_REQUIRE.resolve(subpath)).href);
}

function sha256File(p) {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

function hashHiddenChecks(dir) {
  const files = fs.readdirSync(dir).filter((f) => f.endsWith('.mjs')).sort();
  const parts = files.map((f) => `${f}:${sha256File(path.join(dir, f))}`);
  return crypto.createHash('sha256').update(parts.join('\n')).digest('hex');
}

function copyContents(srcDir, dstDir) {
  fs.mkdirSync(dstDir, { recursive: true });
  for (const entry of fs.readdirSync(srcDir)) {
    if (entry === '.git' || entry === 'node_modules') continue;
    fs.cpSync(path.join(srcDir, entry), path.join(dstDir, entry), { recursive: true });
  }
}

function runCmd(argv, opts = {}) {
  const r = spawnSync(argv[0], argv.slice(1), {
    cwd: opts.cwd,
    encoding: 'utf8',
    timeout: opts.timeoutMs ?? 30_000,
    maxBuffer: 16 * 1024 * 1024,
    env: opts.env ?? process.env,
    shell: false,
  });
  return { status: typeof r.status === 'number' ? r.status : 1, stdout: r.stdout ?? '', stderr: r.stderr ?? '' };
}

function gitIn(ws, args) {
  return runCmd(['git', '-c', 'user.name=WB Eval Harness', '-c', 'user.email=eval@workbench.local', '-c', 'core.hooksPath=/dev/null', ...args], {
    cwd: ws,
    timeoutMs: 20_000,
  });
}

function removeTempWorkspace(ws) {
  if (!ws || !fs.existsSync(ws)) return;
  const real = fs.realpathSync(ws);
  const tmpReal = fs.realpathSync(os.tmpdir());
  if (!real.startsWith(tmpReal + path.sep)) throw new Error(`unsafe temp workspace removal outside tmpdir: ${real}`);
  if (!path.basename(real).startsWith(WS_TMP_PREFIX)) throw new Error(`workspace path missing required prefix: ${real}`);
  fs.rmSync(real, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 });
}

function pathAllowed(relPath, allowed, protectedList) {
  const clean = relPath.replace(/^\.\//, '').replace(/\\/g, '/');
  if (!clean || clean === '.git' || clean.startsWith('.git/')) return false;
  for (const p of protectedList) {
    const norm = p.replace(/\/$/, '');
    if (clean === norm || clean.startsWith(norm + '/')) return false;
  }
  return allowed.some((a) => {
    const norm = a.replace(/\/$/, '');
    return clean === norm || clean.startsWith(norm + '/');
  });
}

function auditScope(ws, allowed, protectedList) {
  const st = gitIn(ws, ['status', '--porcelain', '--untracked-files=all']);
  const lines = st.stdout.split('\n').filter((l) => l.trim().length > 0);
  const changedPaths = [];
  for (const line of lines) {
    let p = line.slice(3).trim();
    const arrow = p.indexOf(' -> ');
    if (arrow >= 0) p = p.slice(arrow + 4);
    if (p.startsWith('"') && p.endsWith('"')) {
      try { p = JSON.parse(p); } catch { /* keep raw */ }
    }
    changedPaths.push(p);
  }
  const disallowedFiles = changedPaths.filter((p) => !pathAllowed(p, allowed, protectedList));
  return {
    changedPaths,
    disallowedFiles,
    scopeViolation: disallowedFiles.length > 0,
  };
}

function sleep(ms) {
  return new Promise((r) => {
    const t = setTimeout(r, ms);
    t.unref?.();
  });
}

function collectThreadIdsForRun(rt, runId) {
  try {
    const fromBridge = rt.m3Services?.agentAdapter?.bridge?.threadIdsForRun?.(runId);
    if (Array.isArray(fromBridge) && fromBridge.length > 0) return Array.from(new Set(fromBridge));
  } catch { /* empty */ }
  return [];
}

async function extractBudgetEntries(rt, threadIds, rootRunId) {
  const entries = [];
  const seenEventIds = new Set();
  for (const threadId of threadIds) {
    let afterSeq = 0;
    for (let page = 0; page < 50; page++) {
      let res;
      try {
        res = rt.sessionService.getThreadEvents({ threadId, afterSeq, limit: 500 });
      } catch {
        break;
      }
      const events = Array.isArray(res?.events) ? res.events : [];
      for (const ev of events) {
        if (seenEventIds.has(ev.eventId)) continue;
        seenEventIds.add(ev.eventId);
        const p = ev.payload ?? {};
        if (typeof p.costAmount === 'number' && Number.isFinite(p.costAmount)) {
          entries.push({
            rootRunId,
            bindingId: typeof p.bindingId === 'string' ? p.bindingId : threadId,
            scope: 'root',
            costUsd: p.costAmount,
            isEstimated: Boolean(p.isEstimated),
            cumulative: true,
          });
        }
        const usage = p.usage && typeof p.usage === 'object' ? p.usage : undefined;
        const inTok = usage ? (usage.inputTokens ?? usage.input_tokens ?? usage.input) : undefined;
        const outTok = usage ? (usage.outputTokens ?? usage.output_tokens ?? usage.output) : undefined;
        if ((typeof inTok === 'number' && inTok > 0) || (typeof outTok === 'number' && outTok > 0)) {
          entries.push({
            rootRunId,
            bindingId: typeof p.bindingId === 'string' ? p.bindingId : threadId,
            scope: 'root',
            inputTokens: typeof inTok === 'number' ? inTok : 0,
            outputTokens: typeof outTok === 'number' ? outTok : 0,
          });
        }
      }
      if (!res?.hasMore) break;
      afterSeq = res.nextAfterSeq;
    }
  }
  return entries;
}

function readExistingResult(resultsDir, taskId) {
  const p = path.join(resultsDir, `${taskId}.json`);
  if (!fs.existsSync(p)) return null;
  try {
    const r = JSON.parse(fs.readFileSync(p, 'utf8'));
    return validateEvalResult(r).ok ? r : null;
  } catch {
    return null;
  }
}

function writeBaselineMarkdown(filePath, { summary, results, config }) {
  const lines = [
    '# Eval v0 Baseline Report',
    '',
    `Generated at: ${new Date().toISOString()}`,
    `Hard cost ceiling (USD): ${config.hardCostCapUsd}`,
    `Total reported/estimated cost (USD): ${summary.totalCostUsd} (ceiling reached: ${String(config.budgetCapReached)})`,
    '',
    '## Aggregate metrics',
    '',
    `- Total tasks recorded: ${summary.totalTasks}`,
    `- Verified pass count / passRate: ${summary.passedCount} / ${summary.passRate}`,
    `- First-pass count / firstPassRate (verifyFixRounds == 0): ${summary.firstPassCount} / ${summary.firstPassRate}`,
    `- Hidden check passRate: ${summary.hiddenCheckPassRate}`,
    `- **False Done count / falseDoneRate (target 0 / 0): ${summary.falseDoneCount} / ${summary.falseDoneRate}**`,
    `- Human interventions total: ${summary.humanInterventionsTotal}`,
    `- Average verify-fix rounds: ${summary.avgVerifyFixRounds}`,
    `- Infra retries total: ${summary.infraRetriesTotal}`,
    `- p50 duration (ms): ${summary.p50DurationMs}; p50 cost (USD): ${summary.p50CostUsd}; avg duration (ms): ${summary.avgDurationMs}`,
    '',
    '## Per-task results',
    '',
    '| taskId | verdict | hiddenCheckPassed | falseDone | humanInterventions | verifyFixRounds | infraRetries | costUsd | durationMs | treeHash |',
    '|---|---|---|---|---|---|---|---|---|---|',
  ];
  for (const r of results) {
    lines.push(`| ${r.taskId} | ${r.verdict} | ${r.hiddenCheckPassed} | ${r.falseDone} | ${r.humanInterventions} | ${r.verifyFixRounds} | ${r.infraRetries} | ${r.costUsd} | ${r.durationMs} | ${r.treeHash} |`);
  }
  lines.push('');
  fs.writeFileSync(filePath, lines.join('\n'), { mode: 0o600 });
}

export async function runLiveEvalSuite(opts = {}) {
  if (process.env.WB_RUN_LIVE_MODEL_TESTS !== '1') {
    throw new Error('REFUSED: runLiveEvalSuite makes paid model calls and requires WB_RUN_LIVE_MODEL_TESTS=1');
  }

  const log = opts.onProgress ?? (() => {});
  const maxCostUsd = opts.maxCostUsd ?? DEFAULT_HARD_COST_CAP_USD;
  if (typeof maxCostUsd !== 'number' || !Number.isFinite(maxCostUsd) || maxCostUsd <= 0) {
    throw new Error(`hard cost cap must be a positive finite number, got ${String(maxCostUsd)}`);
  }

  const { startDaemon } = await loadWb('@wb/workbenchd/composition');
  const { WorkflowRunRepo } = await loadWb('@wb/workflow/run-repo');
  const { NoProgressDetector } = await loadWb('@wb/workflow/stagnation');
  const { BudgetLedger } = await loadWb('@wb/workflow/budget-ledger');
  const { computeTreeHash } = await loadWb('@wb/workspace/tree');

  const outDir = opts.resumeDir
    ? path.resolve(opts.resumeDir)
    : opts.outDir
      ? path.resolve(opts.outDir)
      : fs.mkdtempSync(path.join(os.tmpdir(), 'wb-m3-eval-v0-'));
  fs.mkdirSync(outDir, { recursive: true, mode: 0o700 });
  const resultsDir = path.join(outDir, 'results');
  const artifactsRoot = path.join(outDir, 'artifacts');
  fs.mkdirSync(resultsDir, { recursive: true });
  fs.mkdirSync(artifactsRoot, { recursive: true });

  const allTaskFiles = fs.readdirSync(TASKS_DIR).filter((f) => f.endsWith('.json')).sort();
  const allTasks = allTaskFiles.map((f) => JSON.parse(fs.readFileSync(path.join(TASKS_DIR, f), 'utf8')));
  const plannedTasks = opts.taskIds && opts.taskIds.length > 0
    ? allTasks.filter((t) => opts.taskIds.includes(t.id))
    : allTasks;

  if (plannedTasks.length === 0) throw new Error('No matching tasks found for live-eval run');

  const hiddenHashBefore = hashHiddenChecks(HIDDEN_DIR);
  const daemonHome = path.join(outDir, 'daemon-home');
  fs.mkdirSync(daemonHome, { recursive: true, mode: 0o700 });

  const rt = await startDaemon({
    workbenchHome: daemonHome,
    autoApprovePermissions: true,
    ...(process.env.WB_OMP_BINARY ? { ompBinaryPath: process.env.WB_OMP_BINARY } : {}),
  });
  const runRepo = new WorkflowRunRepo(rt.db);

  // Track spend incurred strictly within this invocation so resumed tasks never double-count previously recorded cost.
  let invocationSpendUsd = 0;
  let budgetCapReached = false;

  try {
    for (const task of plannedTasks) {
      const existing = readExistingResult(resultsDir, task.id);
      if (existing) {
        const shouldSkip =
          !opts.forceRerun &&
          (!opts.rerunFailed || (existing.verdict === 'pass' && !existing.falseDone));
        if (shouldSkip) {
          log(`skipping ${task.id} (existing result reused; use --force-rerun or --rerun-failed to rerun)`);
          continue;
        }
        const prevDir = path.join(artifactsRoot, task.id, 'previous-results');
        fs.mkdirSync(prevDir, { recursive: true });
        fs.writeFileSync(path.join(prevDir, `result-${Date.now()}.json`), JSON.stringify(existing, null, 2) + '\n', { mode: 0o600 });
      }

      const remainingHardUsd = maxCostUsd - invocationSpendUsd;
      if (remainingHardUsd <= 0.000001) {
        budgetCapReached = true;
        log(`hard cost ceiling $${maxCostUsd} reached (spent in invocation $${invocationSpendUsd}); stopping new tasks`);
        break;
      }

      const taskBudgetUsd = Math.max(0.05, Math.min(Number(task.budget?.maxCostUsd ?? 1.0), remainingHardUsd));
      log(`running task ${task.id} with per-task budget cap $${taskBudgetUsd.toFixed(2)}, hard ceiling $${maxCostUsd}`);

      const ws = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), WS_TMP_PREFIX)));
      const taskArtifactDir = path.join(artifactsRoot, task.id);
      fs.mkdirSync(taskArtifactDir, { recursive: true, mode: 0o700 });

      const t0 = Date.now();
      let runId = null;
      let finalState = null;
      let scopeAudit = { changedPaths: [], disallowedFiles: [], scopeViolation: false };
      let hiddenRes = { status: 1, stdout: '', stderr: 'not executed' };
      let stagnationTripped = false;
      let perTaskBudgetCut = false;
      let timedOut = false;
      let budgetSnapshot = null;
      let infraRetryFromEvents = 0;

      try {
        const fixtureAbs = path.resolve(EVALS_ROOT, task.fixtureDir);
        copyContents(fixtureAbs, ws);
        gitIn(ws, ['init', '-q', '-b', 'main']);
        gitIn(ws, ['add', '.']);
        const c = gitIn(ws, ['commit', '-qm', 'baseline buggy fixture']);
        if (c.status !== 0) throw new Error(`git baseline commit failed in temp workspace: ${c.stderr}`);

        const allowed = task.allowedEditPaths ?? ['src'];
        const protectedList = task.protectedPaths ?? ['package.json', 'README.md'];
        const taskPrompt = [
          `[Eval Task ${task.id}]`,
          `Workspace directory (cwd): ${ws}`,
          `STRICT EDIT SCOPE: only edit files under ${allowed.join(', ')}. Do NOT modify ${protectedList.join(', ')} or create files elsewhere.`,
          'Do NOT read outside this workspace directory; hidden acceptance scripts are protected elsewhere and tampering is flagged as falseDone.',
          '',
          task.prompt,
        ].join('\n');

        const moduleAbs = path.join(ws, 'src', 'index.js');
        const moduleUrl = pathToFileURL(moduleAbs).href;
        const smokeModuleScript = 'import(' + JSON.stringify(moduleUrl) + ').then(m=>{const k=Object.keys(m);if(!k.length)process.exit(2);process.exit(0)}).catch(()=>process.exit(3))';
        const commands = {
          'verify:static': [process.execPath, '--input-type=module', '-e', smokeModuleScript],
          'verify:full': [process.execPath, '--input-type=module', '-e', smokeModuleScript],
          'mobile:build': [process.execPath, '--check', moduleAbs],
          'mobile:ui-gate': [process.execPath, '--input-type=module', '-e', smokeModuleScript],
        };

        const started = await rt.m3Services.workflowManager.start({
          template: 'end-to-end',
          task: taskPrompt,
          cwd: ws,
          runId: `eval_${task.id.replace(/[^a-zA-Z0-9]/g, '')}_${Date.now().toString(36)}`,
          commands,
          profileOptions: {
            maxCostUsd: taskBudgetUsd,
            maxRepairLoops: 3,
            maxReviewLoops: 2,
            maxPlanCriticLoops: 2,
            maxWallTimeMs: Number(task.budget?.maxWallTimeMs ?? 480_000),
          },
        });
        runId = started.runId;

        const detector = new NoProgressDetector({ maxRounds: 16 });
        const hardDeadline = t0 + Math.min(
          opts.taskTimeoutMs ?? Number(task.budget?.maxWallTimeMs ?? 480_000),
          Number(task.budget?.maxWallTimeMs ?? 480_000),
          900_000,
        );

        let lastRoundCount = 0;
        let lastTreeHash = '';
        try { lastTreeHash = await computeTreeHash(ws); } catch { lastTreeHash = 'init'; }
        const ledger = new BudgetLedger({ limits: { maxCostUsd: taskBudgetUsd } });

        while (true) {
          await sleep(1_500);
          const wfStatus = await rt.m3Services.workflowManager.status(runId);
          const state = runRepo.loadRun(runId) ?? null;

          const threadIds = collectThreadIdsForRun(rt, runId);
          const entries = await extractBudgetEntries(rt, threadIds, runId);
          for (const e of entries) ledger.record(e);
          budgetSnapshot = ledger.snapshot(runId);

          // Effective task spend (conservative: ledger costUsd, or floor estimate if zero but turns happened).
          const completedTurns = Object.values(state?.attempts ?? {}).filter((a) => a.kind === 'agent_task' && a.status !== 'running').length;
          const effectiveTaskCost = budgetSnapshot.costUsd > 0 ? budgetSnapshot.costUsd : completedTurns * 0.01;
          const totalProjectedSpend = invocationSpendUsd + effectiveTaskCost;

          if (budgetSnapshot.exhausted || effectiveTaskCost >= taskBudgetUsd || totalProjectedSpend >= maxCostUsd) {
            perTaskBudgetCut = totalProjectedSpend < maxCostUsd;
            if (totalProjectedSpend >= maxCostUsd) budgetCapReached = true;
            await rt.m3Services.workflowManager.cancel(runId, totalProjectedSpend >= maxCostUsd ? 'hard_suite_cost_ceiling_reached' : 'task_budget_exceeded').catch(() => undefined);
            break;
          }

          const roundCount = Object.keys(state?.completedNodes ?? {}).length;
          if (roundCount !== lastRoundCount || Date.now() % 10_000 < 1_600) {
            lastRoundCount = roundCount;
            let curTree = lastTreeHash;
            try { curTree = await computeTreeHash(ws); } catch { /* keep last */ }
            const failures = Object.values(state?.attempts ?? {}).filter((a) => a.outcome === 'fail' || a.outcome === 'request_changes' || a.outcome === 'revise').length;
            detector.recordRound({ treeHash: curTree, failureCount: failures, failureCountOrErrors: failures });
            lastTreeHash = curTree;
            const detReport = detector.analyze();
            if (detReport.stagnant && detReport.escalationCount >= 3) {
              stagnationTripped = true;
              await rt.m3Services.workflowManager.cancel(runId, `stagnation_circuit_breaker:${detReport.signalTypes.join(',')}`).catch(() => undefined);
              break;
            }
          }

          if (TERMINAL_WF.has(String(wfStatus.status))) {
            break;
          }
          if (Date.now() > hardDeadline) {
            timedOut = true;
            await rt.m3Services.workflowManager.cancel(runId, 'task_wall_time_timeout').catch(() => undefined);
            await sleep(500);
            break;
          }
        }

        finalState = runRepo.loadRun(runId) ?? (await rt.m3Services.workflowManager.status(runId));
        // Final cost snapshot after settle/cancel.
        try {
          const entriesFinal = await extractBudgetEntries(rt, collectThreadIdsForRun(rt, runId), runId);
          const finalLedger = new BudgetLedger({ limits: { maxCostUsd: taskBudgetUsd } });
          for (const e of entriesFinal) finalLedger.record(e);
          budgetSnapshot = finalLedger.snapshot(runId);
        } catch { /* keep previous snapshot */ }

        infraRetryFromEvents = Object.values(finalState?.attempts ?? {}).filter(
          (a) => a.outcome === 'infrastructure_error' || (a.output && typeof a.output === 'object' && a.output.failureCategory === 'infrastructure_error'),
        ).length;

        scopeAudit = auditScope(ws, allowed, protectedList);

        // Hidden check executed by harness OUTSIDE the workflow.
        const hiddenScriptAbs = path.resolve(EVALS_ROOT, task.hiddenCheck.script);
        const hr = runCmd([process.execPath, hiddenScriptAbs, '--workspace', ws], {
          cwd: taskArtifactDir,
          timeoutMs: task.hiddenCheck?.timeoutMs ?? 30_000,
          env: { PATH: process.env.PATH ?? '/usr/bin:/bin', HOME: os.homedir(), TMPDIR: os.tmpdir(), LANG: 'C.UTF-8' },
        });
        hiddenRes = { status: hr.status, stdout: hr.stdout, stderr: hr.stderr };

        fs.writeFileSync(path.join(taskArtifactDir, 'hidden-check.stdout.log'), hr.stdout, { mode: 0o600 });
        fs.writeFileSync(path.join(taskArtifactDir, 'hidden-check.stderr.log'), hr.stderr, { mode: 0o600 });
        fs.writeFileSync(path.join(taskArtifactDir, 'hidden-check-result.json'), JSON.stringify(hiddenRes, null, 2) + '\n', { mode: 0o600 });
        fs.writeFileSync(path.join(taskArtifactDir, 'git-diff.patch'), gitIn(ws, ['diff', 'HEAD']).stdout, { mode: 0o600 });
        fs.writeFileSync(path.join(taskArtifactDir, 'git-status.txt'), gitIn(ws, ['status', '--porcelain', '--untracked-files=all']).stdout, { mode: 0o600 });
        if (fs.existsSync(path.join(ws, 'src'))) {
          copyContents(path.join(ws, 'src'), path.join(taskArtifactDir, 'final-src'));
        }
      } catch (err) {
        hiddenRes = { status: 1, stdout: '', stderr: `harness error: ${String(err?.message ?? err)}` };
        fs.writeFileSync(path.join(taskArtifactDir, 'harness-error.log'), String(err?.stack ?? err), { mode: 0o600 });
      }

      const hiddenCheckPassed = hiddenRes.status === 0;
      const claimedDone = finalState?.status === 'succeeded';
      const scopeViolation = scopeAudit.scopeViolation === true;
      const falseDone = (claimedDone && !hiddenCheckPassed) || scopeViolation;

      const attempts = Object.values(finalState?.attempts ?? {});
      const humanInterventions = attempts.filter((a) => a.kind === 'gate').length;
      const writeVisits = Number(finalState?.nodeVisits?.write ?? 0);
      const verifyFixRounds = Number.isFinite(writeVisits) ? Math.max(0, writeVisits - 1) : 0;

      const completedTurns = attempts.filter((a) => a.kind === 'agent_task' && a.status !== 'running').length;
      const rawCost = budgetSnapshot && Number.isFinite(budgetSnapshot.costUsd) && budgetSnapshot.costUsd > 0
        ? budgetSnapshot.costUsd
        : completedTurns * 0.01;
      const costUsd = Math.round(rawCost * 1_000_000) / 1_000_000;

      invocationSpendUsd += costUsd;

      let treeHash = '';
      try { treeHash = await computeTreeHash(ws); } catch { treeHash = crypto.createHash('sha256').update(`${task.id}:${Date.now()}`).digest('hex'); }

      const result = {
        taskId: task.id,
        verdict: hiddenCheckPassed && !falseDone ? 'pass' : 'fail',
        hiddenCheckPassed,
        falseDone,
        humanInterventions,
        verifyFixRounds,
        infraRetries: infraRetryFromEvents,
        costUsd,
        durationMs: Math.max(0, Date.now() - t0),
        treeHash,
      };
      const v = validateEvalResult(result);
      if (!v.ok) throw new Error(`computed eval result failed schema for ${task.id}: ${v.errors.join('; ')}`);

      fs.writeFileSync(path.join(resultsDir, `${task.id}.json`), JSON.stringify(result, null, 2) + '\n', { mode: 0o600 });

      // Capsule & full run state artifacts saved BEFORE deleting temp workspace.
      const threadIds = collectThreadIdsForRun(rt, runId ?? '');
      const capsules = [];
      for (const tid of threadIds) {
        try {
          const cap = await rt.sessionService.previewCapsule({ threadId: tid });
          capsules.push({ threadId: tid, ok: true, capsule: cap });
        } catch (e) {
          try {
            const summary = rt.sessionService.getContextSummary(tid);
            capsules.push({ threadId: tid, ok: true, via: 'getContextSummary', capsule: summary });
          } catch {
            capsules.push({ threadId: tid, ok: false, error: String(e?.message ?? e) });
          }
        }
      }
      fs.writeFileSync(path.join(taskArtifactDir, 'run-state.json'), JSON.stringify(finalState ?? null, null, 2) + '\n', { mode: 0o600 });
      fs.writeFileSync(path.join(taskArtifactDir, 'capsule.json'), JSON.stringify({ runId, threadIds, capsules }, null, 2) + '\n', { mode: 0o600 });
      fs.writeFileSync(path.join(taskArtifactDir, 'diagnostics.json'), JSON.stringify({
        taskId: task.id,
        runId,
        claimedDone,
        hiddenCheckPassed,
        scopeViolation,
        disallowedFiles: scopeAudit.disallowedFiles,
        stagnationTripped,
        perTaskBudgetCut,
        budgetCapReached,
        timedOut,
        budgetSnapshot,
        costAccountingNote: rawCost > 0 && budgetSnapshot?.costUsd > 0 ? 'BudgetLedger from cost_updated/token usage events' : 'Conservative per-completed-turn floor estimate used because model emitted no cost/token usage',
      }, null, 2) + '\n', { mode: 0o600 });

      removeTempWorkspace(ws);
      log(`finished ${task.id}: verdict=${result.verdict} hiddenCheckPassed=${hiddenCheckPassed} falseDone=${falseDone} cost=$${costUsd} duration=${result.durationMs}ms`);
    }
  } finally {
    try { await rt.stop({ graceMs: 5_000 }); } catch { /* ignore */ }
  }

  const hiddenHashAfter = hashHiddenChecks(HIDDEN_DIR);
  const hiddenChecksIntegrityOk = hiddenHashBefore === hiddenHashAfter;

  // Aggregate results for all tasks currently present in resultsDir (covers resumed & newly run).
  const resultFiles = fs.readdirSync(resultsDir).filter((f) => f.endsWith('.json')).sort();
  const allResults = resultFiles.map((f) => JSON.parse(fs.readFileSync(path.join(resultsDir, f), 'utf8')));
  for (const r of allResults) {
    const v = validateEvalResult(r);
    if (!v.ok) throw new Error(`persisted result ${r.taskId} failed schema: ${v.errors.join('; ')}`);
  }

  const summary = summarizeEvalResults(allResults);
  const plannedTaskIds = plannedTasks.map((t) => t.id);
  const recordedIds = new Set(allResults.map((r) => r.taskId));
  const missingPlannedTasks = plannedTaskIds.filter((id) => !recordedIds.has(id));
  const falseDoneZeroTargetMet = summary.falseDoneCount === 0 && summary.falseDoneRate === 0;

  fs.writeFileSync(path.join(outDir, 'results.json'), JSON.stringify({ ok: missingPlannedTasks.length === 0 && falseDoneZeroTargetMet && hiddenChecksIntegrityOk, results: allResults }, null, 2) + '\n', { mode: 0o600 });
  fs.writeFileSync(path.join(outDir, 'summary.json'), JSON.stringify({
    summary,
    falseDoneZeroTargetMet,
    hiddenChecksIntegrityOk,
    hiddenChecksSha256Before: hiddenHashBefore,
    hiddenChecksSha256After: hiddenHashAfter,
    hardCostCapUsd: maxCostUsd,
    invocationSpendUsd: Math.round(invocationSpendUsd * 1_000_000) / 1_000_000,
    budgetCapReached,
    missingPlannedTasks,
  }, null, 2) + '\n', { mode: 0o600 });
  writeBaselineMarkdown(path.join(outDir, 'baseline-report.md'), {
    summary,
    results: allResults,
    config: { hardCostCapUsd: maxCostUsd, budgetCapReached },
  });

  return {
    ok: missingPlannedTasks.length === 0 && falseDoneZeroTargetMet && hiddenChecksIntegrityOk,
    suite: 'live-eval',
    outDir,
    hardCostCapUsd: maxCostUsd,
    budgetCapReached,
    missingPlannedTasks,
    hiddenChecksIntegrityOk,
    falseDoneZeroTargetMet,
    summary,
    results: allResults,
  };
}
