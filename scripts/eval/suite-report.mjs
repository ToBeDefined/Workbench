#!/usr/bin/env node
/**
 * Workbench Eval v1 quantitative report generator.
 *
 * Usage:
 *   node scripts/eval/suite-report.mjs --runs <dir|file.json> [--baseline <dir|file.json>] --out <report.html|report.json|prefix>
 *
 * Never fabricates live-model benchmark scores: when no measured records exist, scoreStatus is 'not_run'
 * and passAtNoHuman / falseDoneRate remain 0 with explicit null/unmeasured flags for secondary metrics.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export function computePercentile(values, p) {
  const arr = values.filter((v) => typeof v === 'number' && Number.isFinite(v)).map(Number).sort((a, b) => a - b);
  if (arr.length === 0) return 0;
  if (p <= 0) return arr[0];
  if (p >= 1) return arr[arr.length - 1];
  const idx = (arr.length - 1) * p;
  const lo = Math.floor(idx);
  const hi = Math.ceil(idx);
  if (lo === hi) return arr[lo];
  return arr[lo] + (arr[hi] - arr[lo]) * (idx - lo);
}

function isPlain(v) {
  return Boolean(v) && typeof v === 'object' && !Array.isArray(v);
}

export function normalizeRunRecord(r) {
  if (!isPlain(r)) throw new Error('run record must be an object');
  const taskId = r.taskId !== undefined ? String(r.taskId) : (r.id !== undefined ? String(r.id) : '');
  if (!taskId) throw new Error('run record missing taskId');
  const hiddenCheckPassed = typeof r.hiddenCheckPassed === 'boolean' ? r.hiddenCheckPassed : (r.verdict === 'pass');
  const claimedDone = typeof r.claimedDone === 'boolean'
    ? r.claimedDone
    : (r.finalWorkflowStatus === 'succeeded' || r.status === 'succeeded' || r.verdict === 'pass');
  const scopeViolation = r.scopeViolation === true;
  const falseDone = typeof r.falseDone === 'boolean'
    ? r.falseDone
    : ((claimedDone && !hiddenCheckPassed) || scopeViolation);
  const humanInterventions = Number.isFinite(Number(r.humanInterventions)) ? Math.max(0, Number(r.humanInterventions)) : 0;
  const costUsd = Number.isFinite(Number(r.costUsd)) ? Math.max(0, Number(r.costUsd)) : 0;
  const durationMs = Number.isFinite(Number(r.durationMs)) ? Math.max(0, Number(r.durationMs)) : 0;
  const verifiedPass = hiddenCheckPassed && !falseDone && !scopeViolation && (r.verdict === undefined || r.verdict === 'pass' || (typeof r.verdict === 'string' && r.verdict.startsWith('pass')));

  const crossAttempted = r.crossHarnessSwitched === true
    || r.harnessSwitched === true
    || r.switchAttempted === true
    || (Number(r.harnessSwitchCount) > 0)
    || (isPlain(r.harnessSwitch) && r.harnessSwitch.attempted === true)
    || r.crossHarnessSwitchAttempted === true;

  const crossSucceeded = crossAttempted
    ? (typeof r.crossHarnessSwitchSuccess === 'boolean' ? r.crossHarnessSwitchSuccess
      : (typeof r.harnessSwitchSucceeded === 'boolean' ? r.harnessSwitchSucceeded : verifiedPass))
    : false;

  const crashAttempted = r.crashInjected === true
    || r.crashed === true
    || r.crashRecoveryAttempted === true
    || r.recoveryAttempted === true;

  const crashRecovered = crashAttempted
    ? (typeof r.crashRecovered === 'boolean' ? r.crashRecovered
      : (typeof r.recovered === 'boolean' ? r.recovered : verifiedPass))
    : false;

  const stgTruthRaw = r.stagnationExpected ?? r.groundTruthStagnation ?? r.isStagnantGroundTruth;
  const stgPredRaw = r.stagnationTriggered ?? r.stagnationBreakerFired ?? r.breakerTriggered ?? r.stagnationPredicted;
  const hasStgSample = typeof stgTruthRaw === 'boolean' && typeof stgPredRaw === 'boolean';

  return {
    taskId,
    category: typeof r.category === 'string' ? r.category : (isPlain(r.meta) && typeof r.meta.category === 'string' ? r.meta.category : undefined),
    verdict: typeof r.verdict === 'string' ? r.verdict : (verifiedPass ? 'pass' : 'fail'),
    claimedDone,
    hiddenCheckPassed,
    falseDone,
    scopeViolation,
    humanInterventions,
    costUsd,
    durationMs,
    verifiedPass,
    crossAttempted,
    crossSucceeded,
    crashAttempted,
    crashRecovered,
    hasStgSample,
    stgTruth: hasStgSample ? stgTruthRaw : null,
    stgPred: hasStgSample ? stgPredRaw : null,
    failureCategory: typeof r.failureCategory === 'string' ? r.failureCategory : (typeof r.errorCode === 'string' ? r.errorCode : undefined),
    timedOut: r.timedOut === true || r.outcome === 'timeout',
    raw: r,
  };
}

export function computeFailureClusters(recordsOrNormalized, { normalized = false } = {}) {
  const list = normalized ? recordsOrNormalized : recordsOrNormalized.map(normalizeRunRecord);
  const buckets = new Map();
  const add = (code, taskId) => {
    if (!buckets.has(code)) buckets.set(code, { reasonCode: code, reason: code, count: 0, taskIds: [] });
    const b = buckets.get(code);
    b.count += 1;
    b.taskIds.push(taskId);
  };
  for (const r of list) {
    const failed = !r.verifiedPass || r.falseDone;
    if (!failed) continue;
    if (r.scopeViolation) add('scope_violation', r.taskId);
    else if (r.falseDone) add('false_done', r.taskId);
    else if (r.crashAttempted && !r.crashRecovered) add('crash_unrecovered', r.taskId);
    else if (r.timedOut) add('timeout', r.taskId);
    else if (r.failureCategory) add(r.failureCategory.toLowerCase().replace(/[^a-z0-9_]+/g, '_'), r.taskId);
    else if (!r.hiddenCheckPassed) add('hidden_check_failed', r.taskId);
    else add('not_passed_other', r.taskId);
  }
  return [...buckets.values()]
    .map((b) => ({ ...b, taskIds: [...b.taskIds].sort() }))
    .sort((a, b) => (b.count - a.count) || a.reasonCode.localeCompare(b.reasonCode));
}

export function computeSuiteMetrics(rawRecords, options = {}) {
  const records = rawRecords.map(normalizeRunRecord);
  const n = records.length;
  const verifiedPasses = records.filter((r) => r.verifiedPass);
  const passNoHumanList = records.filter((r) => r.verifiedPass && r.humanInterventions === 0);
  const zeroHumanRuns = records.filter((r) => r.humanInterventions === 0);
  const zeroHumanPasses = zeroHumanRuns.filter((r) => r.verifiedPass);

  const falseDoneCount = records.filter((r) => r.falseDone).length;
  const humanInterventionsTotal = records.reduce((acc, r) => acc + r.humanInterventions, 0);
  const totalCostUsd = records.reduce((acc, r) => acc + r.costUsd, 0);

  const crossAttempts = records.filter((r) => r.crossAttempted);
  const crossSuccesses = crossAttempts.filter((r) => r.crossSucceeded);
  const crashAttempts = records.filter((r) => r.crashAttempted);
  const crashSuccesses = crashAttempts.filter((r) => r.crashRecovered);

  const stgSamples = records.filter((r) => r.hasStgSample);
  let stgCorrect = 0;
  const confusion = { tp: 0, fp: 0, tn: 0, fn: 0 };
  for (const s of stgSamples) {
    if (s.stgTruth && s.stgPred) { confusion.tp += 1; stgCorrect += 1; }
    else if (!s.stgTruth && s.stgPred) { confusion.fp += 1; }
    else if (!s.stgTruth && !s.stgPred) { confusion.tn += 1; stgCorrect += 1; }
    else { confusion.fn += 1; }
  }

  const avg = (vals) => (vals.length > 0 ? vals.reduce((a, b) => a + b, 0) / vals.length : 0);
  const costs = records.map((r) => r.costUsd);
  const durations = records.map((r) => r.durationMs);

  const passAtNoHuman = n > 0 ? passNoHumanList.length / n : 0;
  const falseDoneRate = n > 0 ? falseDoneCount / n : 0;

  const liveModelExecuted = options.liveModelExecuted === true;
  const scoreStatus = n === 0 ? 'not_run' : (liveModelExecuted ? 'measured_live_model' : 'measured_from_run_records');

  const notRunMetrics = [];
  if (n === 0) notRunMetrics.push('all');
  if (crossAttempts.length === 0) notRunMetrics.push('crossHarnessSwitchSuccessRate');
  if (crashAttempts.length === 0) notRunMetrics.push('crashRecoverySuccessRate');
  if (stgSamples.length === 0) notRunMetrics.push('stagnationBreakerAccuracy');

  const avgCostUsd = avg(costs);
  const p50CostUsd = computePercentile(costs, 0.5);
  const p95CostUsd = computePercentile(costs, 0.95);
  const avgDurationMs = avg(durations);
  const p50DurationMs = computePercentile(durations, 0.5);
  const p95DurationMs = computePercentile(durations, 0.95);

  return {
    totalTasks: n,
    passedCount: verifiedPasses.length,
    verifiedPassCount: verifiedPasses.length,
    passRate: n > 0 ? verifiedPasses.length / n : 0,
    passAtNoHuman,
    passAtNoHumanRate: passAtNoHuman,
    passAtNoHumanPercent: passAtNoHuman * 100,
    passAtNoHumanAmongZeroInterventionRuns: zeroHumanRuns.length > 0 ? zeroHumanPasses.length / zeroHumanRuns.length : null,
    falseDoneCount,
    falseDoneRate,
    falseDoneRatePercent: falseDoneRate * 100,
    humanInterventionsTotal,
    humanInterventionsPerTask: n > 0 ? humanInterventionsTotal / n : 0,
    avgHumanInterventions: n > 0 ? humanInterventionsTotal / n : 0,
    crossHarnessSwitchAttempts: crossAttempts.length,
    crossHarnessSwitchSuccesses: crossSuccesses.length,
    crossHarnessSwitchSuccessRate: crossAttempts.length > 0 ? crossSuccesses.length / crossAttempts.length : null,
    crossHarnessSwitchStatus: crossAttempts.length > 0 ? 'measured' : 'not_run',
    crashRecoveryAttempts: crashAttempts.length,
    crashRecoverySuccesses: crashSuccesses.length,
    crashRecoverySuccessRate: crashAttempts.length > 0 ? crashSuccesses.length / crashAttempts.length : null,
    crashRecoveryStatus: crashAttempts.length > 0 ? 'measured' : 'not_run',
    avgCostUsd,
    p50CostUsd,
    p95CostUsd,
    avgDurationMs,
    p50DurationMs,
    p95DurationMs,
    cost: { avg: avgCostUsd, p50: p50CostUsd, p95: p95CostUsd, total: totalCostUsd },
    durationMs: { avg: avgDurationMs, p50: p50DurationMs, p95: p95DurationMs },
    stagnationSamples: stgSamples.length,
    stagnationBreakerAccuracy: stgSamples.length > 0 ? stgCorrect / stgSamples.length : null,
    stagnationStatus: stgSamples.length > 0 ? 'measured' : 'not_run',
    stagnationConfusion: stgSamples.length > 0 ? confusion : null,
    notRunMetrics,
    scoreStatus,
    liveModelBenchmarkScore: scoreStatus === 'measured_live_model' ? passAtNoHuman : 'not_run',
  };
}

const NUMERIC_DELTA_KEYS = [
  'passRate', 'passAtNoHuman', 'falseDoneRate', 'humanInterventionsPerTask',
  'crossHarnessSwitchSuccessRate', 'crashRecoverySuccessRate', 'stagnationBreakerAccuracy',
  'avgCostUsd', 'p50CostUsd', 'p95CostUsd', 'avgDurationMs', 'p50DurationMs', 'p95DurationMs',
];

export function computeMetricsDiff(current, baseline) {
  const out = {};
  for (const k of NUMERIC_DELTA_KEYS) {
    const c = current[k];
    const b = baseline?.[k];
    out[`${k}Delta`] = (typeof c === 'number' && typeof b === 'number') ? (c - b) : null;
  }
  return out;
}

export function computeTaskDiff(currentNorm, baselineNorm) {
  const baseMap = new Map(baselineNorm.map((r) => [r.taskId, r]));
  const improved = [];
  const regressed = [];
  const falseDoneFixed = [];
  const falseDoneNew = [];
  const unchangedPassed = [];
  const unchangedFailed = [];
  for (const c of currentNorm) {
    const b = baseMap.get(c.taskId);
    if (!b) continue;
    if (!b.verifiedPass && c.verifiedPass) improved.push(c.taskId);
    else if (b.verifiedPass && !c.verifiedPass) regressed.push(c.taskId);
    else if (b.verifiedPass && c.verifiedPass) unchangedPassed.push(c.taskId);
    else unchangedFailed.push(c.taskId);
    if (b.falseDone && !c.falseDone) falseDoneFixed.push(c.taskId);
    if (!b.falseDone && c.falseDone) falseDoneNew.push(c.taskId);
  }
  for (const arr of [improved, regressed, falseDoneFixed, falseDoneNew, unchangedPassed, unchangedFailed]) arr.sort();
  return { improved, regressed, falseDoneFixed, falseDoneNew, unchangedPassed, unchangedFailed };
}

function extractRecordsFromParsed(json) {
  if (Array.isArray(json)) return json.filter((x) => isPlain(x) && (x.taskId !== undefined || x.id !== undefined));
  if (!isPlain(json)) return [];
  if (Array.isArray(json.results)) return extractRecordsFromParsed(json.results);
  if (Array.isArray(json.runs)) return extractRecordsFromParsed(json.runs);
  if (Array.isArray(json.records)) return extractRecordsFromParsed(json.records);
  if (isPlain(json.results)) return Object.values(json.results).filter((x) => isPlain(x) && (x.taskId !== undefined || x.id !== undefined));
  if (isPlain(json.runs)) return Object.values(json.runs).filter((x) => isPlain(x) && (x.taskId !== undefined || x.id !== undefined));
  if (json.taskId !== undefined || json.id !== undefined) return [json];
  return [];
}

export function loadRunRecords(inputPath) {
  if (!inputPath) return [];
  const abs = path.resolve(inputPath);
  if (!fs.existsSync(abs)) throw new Error(`runs path does not exist: ${abs}`);
  const stat = fs.statSync(abs);
  const byTask = new Map();

  const ingestFile = (file) => {
    let parsed;
    try {
      parsed = JSON.parse(fs.readFileSync(file, 'utf8'));
    } catch {
      return;
    }
    const recs = extractRecordsFromParsed(parsed);
    for (const r of recs) {
      if (!isPlain(r) || (r.taskId === undefined && r.id === undefined)) continue;
      if ('falseDoneRate' in r && !('verdict' in r) && !('hiddenCheckPassed' in r)) continue;
      byTask.set(String(r.taskId ?? r.id), r);
    }
  };

  if (stat.isFile()) {
    ingestFile(abs);
  } else if (stat.isDirectory()) {
    const dirs = [abs];
    const subResults = path.join(abs, 'results');
    if (fs.existsSync(subResults) && fs.statSync(subResults).isDirectory()) dirs.push(subResults);
    for (const d of dirs) {
      const files = fs.readdirSync(d).filter((f) => f.endsWith('.json') && !/^(report|summary|suite-summary|manifest)/i.test(path.basename(f))).sort();
      for (const f of files) ingestFile(path.join(d, f));
    }
  }
  return [...byTask.values()].sort((a, b) => String(a.taskId ?? a.id).localeCompare(String(b.taskId ?? b.id)));
}

function escHtml(v) {
  return String(v ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

function fmtPct(x) {
  return x === null || x === undefined || Number.isNaN(x) ? 'not_run' : `${(Number(x) * 100).toFixed(2)}%`;
}

function fmtNum(x, digits = 4) {
  if (x === null || x === undefined || typeof x !== 'number' || Number.isNaN(x)) return 'not_run';
  return Number.isInteger(x) ? String(x) : x.toFixed(digits);
}

export function renderReportHtml(report) {
  const m = report.metrics;
  const cards = [
    ['Pass@NoHuman', fmtPct(m.passAtNoHuman), `verified no-human passes: ${report.metrics.passedCount} verified total`],
    ['False Done Rate (主指标)', fmtPct(m.falseDoneRate), `falseDoneCount = ${m.falseDoneCount} / ${m.totalTasks}`],
    ['Human Interventions/task', fmtNum(m.humanInterventionsPerTask, 3), `total = ${m.humanInterventionsTotal}`],
    ['跨 harness 切换成功率', fmtPct(m.crossHarnessSwitchSuccessRate), `attempts = ${m.crossHarnessSwitchAttempts}`],
    ['Crash Recovery Success Rate', fmtPct(m.crashRecoverySuccessRate), `attempts = ${m.crashRecoveryAttempts}`],
    ['平均 / p50 / p95 成本 ($)', `${m.avgCostUsd.toFixed(4)} / ${m.p50CostUsd.toFixed(4)} / ${m.p95CostUsd.toFixed(4)}`, `total $${m.cost.total.toFixed(4)}`],
    ['平均 / p50 / p95 耗时 (ms)', `${Math.round(m.avgDurationMs)} / ${Math.round(m.p50DurationMs)} / ${Math.round(m.p95DurationMs)}`, 'wall time'],
    ['停滞熔断准确率', fmtPct(m.stagnationBreakerAccuracy), `labeled samples = ${m.stagnationSamples}`],
  ];

  const cardHtml = cards.map(([title, val, sub]) => `<div class="card"><div class="card-title">${escHtml(title)}</div><div class="card-val">${escHtml(val)}</div><div class="card-sub">${escHtml(sub)}</div></div>`).join('\n');

  const taskRows = report.tasks.map((t) => {
    const cls = t.falseDone ? 'bad' : (t.verifiedPass ? 'ok' : 'warn');
    return `<tr class="${cls}"><td>${escHtml(t.taskId)}</td><td>${escHtml(t.category ?? '')}</td><td>${escHtml(t.verdict)}</td><td>${t.hiddenCheckPassed}</td><td>${t.falseDone}</td><td>${t.humanInterventions}</td><td>$${t.costUsd.toFixed(4)}</td><td>${t.durationMs}</td></tr>`;
  }).join('\n');

  const clusterRows = report.failureClusters.length === 0
    ? '<tr><td colspan="3">No failure clusters</td></tr>'
    : report.failureClusters.map((c) => `<tr><td>${escHtml(c.reasonCode)}</td><td>${c.count}</td><td>${escHtml(c.taskIds.join(', '))}</td></tr>`).join('\n');

  const diffSection = report.baseline
    ? `<section><h2>与 Baseline 对比 (Baseline Diff)</h2>
      <pre>${escHtml(JSON.stringify(report.baseline.metricsDiff, null, 2))}</pre>
      <h3>逐项任务改善 / 回退</h3>
      <pre>${escHtml(JSON.stringify(report.taskDiff, null, 2))}</pre>
      </section>`
    : '';

  return [
    '<!DOCTYPE html>',
    '<html lang="zh-CN"><head><meta charset="utf-8"><title>Workbench Eval v1 Report</title>',
    '<style>',
    'body{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;margin:24px;color:#17202a;background:#fafbfc}',
    'h1{margin-bottom:4px}.meta{color:#566573;font-size:13px;margin-bottom:20px}',
    '.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(250px,1fr));gap:12px;margin-bottom:24px}',
    '.card{background:#fff;border:1px solid #e5e8e8;border-radius:10px;padding:14px;box-shadow:0 1px 2px rgba(0,0,0,.03)}',
    '.card-title{font-size:13px;color:#566573}.card-val{font-size:24px;font-weight:700;margin:6px 0}.card-sub{font-size:12px;color:#7b8794}',
    'table{border-collapse:collapse;width:100%;background:#fff;font-size:13px;margin-bottom:20px}',
    'th,td{border:1px solid #e5e8e8;padding:6px 8px;text-align:left}th{background:#f2f4f4}',
    'tr.ok{background:#f0faf3}tr.bad{background:#fdf0f0}tr.warn{background:#fffaf0}',
    'pre{background:#fff;padding:12px;border:1px solid #e5e8e8;border-radius:8px;overflow:auto;font-size:12px}',
    '</style></head><body>',
    `<h1>Workbench Super-Agent Eval Report (v1)</h1>`,
    `<div class="meta">scoreStatus: <b>${escHtml(report.scoreStatus)}</b> · liveModelBenchmarkScore: <b>${escHtml(String(report.liveModelBenchmarkScore))}</b> · generatedAt: ${escHtml(report.generatedAt)} · runsSource: ${escHtml(report.runsSource ?? '')}</div>`,
    `<div class="grid">${cardHtml}</div>`,
    `<section><h2>失败原因聚类 (Failure Clusters)</h2><table><thead><tr><th>Reason</th><th>Count</th><th>Task IDs</th></tr></thead><tbody>${clusterRows}</tbody></table></section>`,
    diffSection,
    `<section><h2>任务明细 (Per-task Records, N=${report.tasks.length})</h2><table><thead><tr><th>Task</th><th>Category</th><th>Verdict</th><th>HiddenPass</th><th>FalseDone</th><th>Human</th><th>Cost</th><th>DurationMs</th></tr></thead><tbody>${taskRows}</tbody></table></section>`,
    '</body></html>',
  ].join('\n');
}

export function buildReport({ runsSource, baselineSource, liveModelExecuted = false } = {}) {
  const raw = loadRunRecords(runsSource);
  const norm = raw.map(normalizeRunRecord);
  const metrics = computeSuiteMetrics(raw, { liveModelExecuted });
  const failureClusters = computeFailureClusters(norm, { normalized: true });

  const report = {
    generatedAt: new Date().toISOString(),
    runsSource: runsSource ? path.resolve(runsSource) : null,
    scoreStatus: metrics.scoreStatus,
    liveModelBenchmarkScore: metrics.liveModelBenchmarkScore,
    // Top-level convenience fields so consumers can read report.falseDoneRate directly or report.metrics.falseDoneRate.
    totalTasks: metrics.totalTasks,
    passAtNoHuman: metrics.passAtNoHuman,
    falseDoneRate: metrics.falseDoneRate,
    humanInterventionsPerTask: metrics.humanInterventionsPerTask,
    metrics,
    summary: metrics,
    failureClusters,
    baseline: null,
    taskDiff: null,
    tasks: norm.map((n) => ({ ...n, raw: undefined })),
  };

  if (baselineSource) {
    const baseRaw = loadRunRecords(baselineSource);
    const baseNorm = baseRaw.map(normalizeRunRecord);
    const baseMetrics = computeSuiteMetrics(baseRaw, { liveModelExecuted: false });
    report.baseline = {
      source: path.resolve(baselineSource),
      metrics: baseMetrics,
      metricsDiff: computeMetricsDiff(metrics, baseMetrics),
    };
    report.baselineDiff = report.baseline.metricsDiff;
    report.taskDiff = computeTaskDiff(norm, baseNorm);
  }
  return report;
}

export function generateReport({ runs, runsDir, baseline, baselineDir, out, outPath, outJson, outHtml, liveModelExecuted } = {}) {
  const report = buildReport({
    runsSource: runsDir ?? runs,
    baselineSource: baselineDir ?? baseline,
    liveModelExecuted: Boolean(liveModelExecuted),
  });

  const target = outPath ?? out;
  let jsonPath = outJson;
  let htmlPath = outHtml;
  if (!jsonPath && !htmlPath) {
    if (!target) {
      // default: write nothing unless caller supplies path or current working dir eval-report
      return report;
    }
    const abs = path.resolve(target);
    if (abs.endsWith('.json')) {
      jsonPath = abs;
      htmlPath = abs.slice(0, -5) + '.html';
    } else if (abs.endsWith('.html') || abs.endsWith('.htm')) {
      htmlPath = abs;
      jsonPath = abs.replace(/\.html?$/i, '.json');
    } else {
      jsonPath = `${abs}.json`;
      htmlPath = `${abs}.html`;
    }
  }
  if (jsonPath) {
    fs.mkdirSync(path.dirname(path.resolve(jsonPath)), { recursive: true });
    fs.writeFileSync(path.resolve(jsonPath), JSON.stringify(report, null, 2) + '\n');
  }
  if (htmlPath) {
    fs.mkdirSync(path.dirname(path.resolve(htmlPath)), { recursive: true });
    fs.writeFileSync(path.resolve(htmlPath), renderReportHtml(report));
  }
  report.jsonPath = jsonPath ?? null;
  report.htmlPath = htmlPath ?? null;
  return report;
}

export function parseReportArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (!a.startsWith('--')) continue;
    const eq = a.indexOf('=');
    if (eq > 0) {
      out[a.slice(2, eq)] = a.slice(eq + 1);
    } else {
      const k = a.slice(2);
      if (k === 'help' || k === 'live-model-executed') out[k] = true;
      else out[k] = argv[++i];
    }
  }
  return out;
}

export function main(argv = process.argv.slice(2)) {
  const flags = parseReportArgs(argv);
  if (flags.help) {
    process.stdout.write('Usage: node scripts/eval/suite-report.mjs --runs <dir|file> [--baseline <dir|file>] --out <report.html|report.json|prefix>\n');
    return 0;
  }
  const runsSource = flags.runs ?? flags.input;
  if (!runsSource) {
    process.stderr.write('suite-report requires --runs <dir|file>\n');
    return 2;
  }
  const report = generateReport({
    runsDir: runsSource,
    baselineDir: flags.baseline,
    out: flags.out,
    outJson: flags['out-json'],
    outHtml: flags['out-html'],
    liveModelExecuted: flags['live-model-executed'] === true || flags.liveModelExecuted === true,
  });
  process.stdout.write(JSON.stringify({
    ok: true,
    totalTasks: report.totalTasks,
    falseDoneRate: report.falseDoneRate,
    passAtNoHuman: report.passAtNoHuman,
    scoreStatus: report.scoreStatus,
    jsonPath: report.jsonPath ?? null,
    htmlPath: report.htmlPath ?? null,
  }) + '\n');
  return 0;
}

const isDirect = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirect) process.exitCode = main();
