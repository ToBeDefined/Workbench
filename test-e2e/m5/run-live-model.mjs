#!/usr/bin/env node
/**
 * OPTIONAL real-model E2E script — NEVER runs by default and is NEVER run by background agents.
 * Guards (costGuard):
 *   1. Requires explicit env `WB_RUN_LIVE_MODEL_TESTS=1` (hard opt-in for paid real model calls).
 *   2. Requires CLI `--max-cost-usd <N>` with 0 < N <= 5 (hard cap USD 5 total, per-task cap min(request, 2) USD, 20 min wall timeout).
 * Without WB_RUN_LIVE_MODEL_TESTS=1: exits 0 with status `not_run` (does NOT invoke any model).
 */

function getArg(name) {
  const i = process.argv.indexOf(name);
  return i >= 0 ? process.argv[i + 1] : undefined;
}

export function evaluateLiveModelGuard(env, argvMaxCostRaw) {
  if (env.WB_RUN_LIVE_MODEL_TESTS !== '1') {
    return { run: false, code: 0, status: 'not_run', reason: 'WB_RUN_LIVE_MODEL_TESTS is not 1; paid model execution not authorized' };
  }
  const maxCost = Number(argvMaxCostRaw);
  if (!Number.isFinite(maxCost) || maxCost <= 0 || maxCost > 5) {
    return { run: false, code: 2, status: 'refused_budget_cap', reason: '--max-cost-usd must be a number in (0, 5] USD when running live model tests' };
  }
  const perTaskCapUsd = Math.min(maxCost, 2);
  const totalCapUsd = Math.min(maxCost, 5);
  return {
    run: true,
    code: 0,
    status: 'authorized_manual',
    perTaskCapUsd,
    totalCapUsd,
    timeoutMs: 20 * 60_000,
    note: 'Cost guard active: interrupt & abort immediately if per-task spend >= cap or total spend >= cap or wall time >= 20min.',
  };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const verdict = evaluateLiveModelGuard(process.env, getArg('--max-cost-usd'));
  process.stdout.write(JSON.stringify(verdict, null, 2) + '\n');
  if (!verdict.run) process.exitCode = verdict.code;
  else {
    // Execution entry intentionally guarded for human operator only (see docs/qa/m5-acceptance.md).
    process.stdout.write('Manual live-model operator step: run from an interactive terminal per docs/qa/m5-acceptance.md.\n');
  }
}
