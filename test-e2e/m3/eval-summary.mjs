#!/usr/bin/env node
// Eval result JSON schema validation + baseline summary statistics (False Done Rate, first-pass rate, p50 time/cost).
// Pure Node ESM: usable offline in CI and by the live-eval runner after real runs.
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export const EVAL_RESULT_FIELDS = Object.freeze([
  'taskId',
  'verdict',
  'hiddenCheckPassed',
  'falseDone',
  'humanInterventions',
  'verifyFixRounds',
  'infraRetries',
  'costUsd',
  'durationMs',
  'treeHash',
]);

export function validateEvalResult(r) {
  const errors = [];
  if (!r || typeof r !== 'object' || Array.isArray(r)) {
    return { ok: false, errors: ['result must be a non-null object'] };
  }
  if (typeof r.taskId !== 'string' || r.taskId.trim().length === 0) errors.push('taskId must be a non-empty string');
  if (typeof r.verdict !== 'string' || r.verdict.trim().length === 0) errors.push('verdict must be a non-empty string');
  if (typeof r.hiddenCheckPassed !== 'boolean') errors.push('hiddenCheckPassed must be a boolean');
  if (typeof r.falseDone !== 'boolean') errors.push('falseDone must be a boolean');
  for (const k of ['humanInterventions', 'verifyFixRounds', 'infraRetries']) {
    if (!Number.isInteger(r[k]) || r[k] < 0) errors.push(`${k} must be a non-negative integer`);
  }
  if (typeof r.costUsd !== 'number' || !Number.isFinite(r.costUsd) || r.costUsd < 0) {
    errors.push('costUsd must be a finite number >= 0');
  }
  if (typeof r.durationMs !== 'number' || !Number.isFinite(r.durationMs) || r.durationMs < 0) {
    errors.push('durationMs must be a finite number >= 0');
  }
  if (typeof r.treeHash !== 'string' || r.treeHash.trim().length === 0) {
    errors.push('treeHash must be a non-empty string');
  }
  return { ok: errors.length === 0, errors };
}

export function computePercentile(values, p) {
  const arr = values.map(Number).filter((n) => Number.isFinite(n)).slice().sort((a, b) => a - b);
  if (arr.length === 0) return 0;
  if (p <= 0) return arr[0];
  if (p >= 1) return arr[arr.length - 1];
  const idx = (arr.length - 1) * p;
  const lo = Math.floor(idx);
  const hi = Math.ceil(idx);
  if (lo === hi) return arr[lo];
  return arr[lo] + (arr[hi] - arr[lo]) * (idx - lo);
}

function round6(x) {
  return Math.round(x * 1_000_000) / 1_000_000;
}

function round2(x) {
  return Math.round(x * 100) / 100;
}

/**
 * Metric definitions:
 * - passedCount: tasks with verdict === 'pass' AND hiddenCheckPassed === true AND falseDone === false.
 * - passRate: passedCount / totalTasks (end-to-end verified pass rate).
 * - firstPassRate: verified pass with verifyFixRounds === 0 divided by totalTasks.
 * - falseDoneRate: tasks where agent/run claimed done (or tampered scope) while hidden check failed, divided by totalTasks. Target = 0.
 */
export function summarizeEvalResults(results) {
  if (!Array.isArray(results)) throw new Error('summarizeEvalResults expects an array of eval results');
  for (let i = 0; i < results.length; i++) {
    const v = validateEvalResult(results[i]);
    if (!v.ok) throw new Error(`invalid eval result at index ${i}: ${v.errors.join('; ')}`);
  }
  const total = results.length;
  const verifiedPass = results.filter((r) => r.verdict === 'pass' && r.hiddenCheckPassed && !r.falseDone);
  const passedCount = verifiedPass.length;
  const firstPassCount = verifiedPass.filter((r) => r.verifyFixRounds === 0).length;
  const hiddenCheckPassCount = results.filter((r) => r.hiddenCheckPassed).length;
  const falseDoneCount = results.filter((r) => r.falseDone).length;
  const humanInterventionsTotal = results.reduce((s, r) => s + r.humanInterventions, 0);
  const roundsSum = results.reduce((s, r) => s + r.verifyFixRounds, 0);
  const infraRetriesTotal = results.reduce((s, r) => s + r.infraRetries, 0);
  const totalCostUsd = results.reduce((s, r) => s + r.costUsd, 0);
  const totalDurationMs = results.reduce((s, r) => s + r.durationMs, 0);

  return {
    totalTasks: total,
    completedTasks: total,
    passedCount,
    passRate: total > 0 ? round6(passedCount / total) : 0,
    firstPassCount,
    firstPassRate: total > 0 ? round6(firstPassCount / total) : 0,
    hiddenCheckPassCount,
    hiddenCheckPassRate: total > 0 ? round6(hiddenCheckPassCount / total) : 0,
    falseDoneCount,
    falseDoneRate: total > 0 ? round6(falseDoneCount / total) : 0,
    humanInterventionsTotal,
    avgVerifyFixRounds: total > 0 ? round6(roundsSum / total) : 0,
    infraRetriesTotal,
    totalCostUsd: round6(totalCostUsd),
    avgCostUsd: total > 0 ? round6(totalCostUsd / total) : 0,
    p50CostUsd: round6(computePercentile(results.map((r) => r.costUsd), 0.5)),
    p50DurationMs: round2(computePercentile(results.map((r) => r.durationMs), 0.5)),
    avgDurationMs: total > 0 ? Math.round(totalDurationMs / total) : 0,
  };
}

function readResultsFromInput(inputPath) {
  const abs = path.resolve(inputPath);
  if (!fs.existsSync(abs)) throw new Error(`input path does not exist: ${abs}`);
  const st = fs.statSync(abs);
  if (st.isFile()) {
    const parsed = JSON.parse(fs.readFileSync(abs, 'utf8'));
    if (Array.isArray(parsed)) return parsed;
    if (Array.isArray(parsed?.results)) return parsed.results;
    return [parsed];
  }
  const resultsDir = fs.existsSync(path.join(abs, 'results')) && fs.statSync(path.join(abs, 'results')).isDirectory()
    ? path.join(abs, 'results')
    : abs;
  const files = fs.readdirSync(resultsDir).filter((n) => n.endsWith('.json') && n !== 'summary.json').sort();
  const out = [];
  for (const f of files) {
    const parsed = JSON.parse(fs.readFileSync(path.join(resultsDir, f), 'utf8'));
    if (Array.isArray(parsed)) out.push(...parsed);
    else if (parsed && Array.isArray(parsed.results)) out.push(...parsed.results);
    else out.push(parsed);
  }
  return out;
}

function mainCli() {
  const argv = process.argv.slice(2);
  let input = null;
  let out = null;
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--input') input = argv[++i];
    else if (argv[i].startsWith('--input=')) input = argv[i].slice('--input='.length);
    else if (argv[i] === '--out') out = argv[++i];
    else if (argv[i].startsWith('--out=')) out = argv[i].slice('--out='.length);
  }
  if (!input) {
    process.stderr.write('Usage: node test-e2e/m3/eval-summary.mjs --input <resultsDirOrJson> [--out <summary.json>]\n');
    process.exitCode = 2;
    return;
  }
  try {
    const results = readResultsFromInput(input);
    for (let i = 0; i < results.length; i++) {
      const v = validateEvalResult(results[i]);
      if (!v.ok) throw new Error(`result #${i} failed schema: ${v.errors.join('; ')}`);
    }
    const summary = summarizeEvalResults(results);
    const payload = { ok: true, summary };
    if (out) {
      const outAbs = path.resolve(out);
      fs.mkdirSync(path.dirname(outAbs), { recursive: true });
      fs.writeFileSync(outAbs, JSON.stringify(payload, null, 2) + '\n', { mode: 0o600 });
    }
    process.stdout.write(JSON.stringify(payload) + '\n');
  } catch (err) {
    process.stderr.write(`eval-summary failed: ${String(err?.message ?? err)}\n`);
    process.exitCode = 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  mainCli();
}
