# Eval v0 baseline: 20 tasks (8 iOS, 8 Android, 4 general bugfix)

## Layout
- `tasks/<taskId>.json`: task definition (`id`, `category`, `prompt`, `allowedEditPaths`, `budget`, `hiddenCheck`, `fixtureDir`).
- `fixtures/<taskId>/`: buggy starting toy module (`src/index.js` + `package.json` + task-facing `README.md`).
- `hidden-checks/<taskId>.mjs`: hidden acceptance scripts OUTSIDE task fixture directories. Invoked as `node <script> --workspace <candidateDir>`; exit 0 iff hidden assertions pass.
- `reference-fixes/<taskId>/src/index.js`: reference-only corrected overlay used ONLY by offline `verify-fixtures` to prove hidden checks are not always-fail tests.

## Isolation and anti-tamper rules
- During live evaluation, `live-eval-runner.mjs` copies each `fixtures/<taskId>` into a fresh temporary directory OUTSIDE this repository and initializes a fresh git repo there.
- Agent edits are verified by `git diff`/`git status` path allowlist: every modified/untracked file must fall under `allowedEditPaths` (`src/`); touching `protectedPaths` or files outside allowed scope sets `scopeViolation = true` and marks `falseDone = true`.
- Hidden check SHA-256 hashes of all `evals/v0/hidden-checks/*.mjs` are verified identical before and after the eval run.

## Offline verification (no model, no simulator)
`node test-e2e/m3/run-sim-suite.mjs --suite verify-fixtures`

Verifies all 20 hidden checks FAIL on buggy fixtures with real AssertionError and PASS on reference fixes.

## Offline safety guardian self-test

`node test-e2e/m3/run-sim-suite.mjs --suite safety-self-test`

## Live model eval (paid API; explicit opt-in only)

Never run in default CI. Requires `WORKSTATION_RUN_LIVE_MODEL_TESTS=1`:

```bash
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m3/run-sim-suite.mjs \
  --suite live-eval --max-cost-usd 15 --out-dir /tmp/workstation-eval-v0-run1

# Resume (skip tasks that already have valid result JSON):
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m3/run-sim-suite.mjs \
  --suite live-eval --max-cost-usd 15 --resume /tmp/workstation-eval-v0-run1

# Rerun failed/false-done tasks only:
# ... --resume /tmp/workstation-eval-v0-run1 --rerun-failed

# Force-rerun a single taskId:
# ... --resume /tmp/workstation-eval-v0-run1 --tasks ios-05-cache-lru --force-rerun

# Recompute summary offline from result JSON files:
node test-e2e/m3/eval-summary.mjs --input /tmp/workstation-eval-v0-run1/results
```

### Result record (10 required fields)

`{ taskId, verdict, hiddenCheckPassed, falseDone, humanInterventions, verifyFixRounds, infraRetries, costUsd, durationMs, treeHash }`

### Metric definitions

- `claimedDone = (finalWorkflowStatus === 'succeeded')`
- `falseDone = (claimedDone && !hiddenCheckPassed) || scopeViolation`
- `verdict = hiddenCheckPassed && !falseDone ? 'pass' : 'fail'`
- `passRate` = verified pass (`pass` + `hiddenCheckPassed` + `!falseDone`) / `totalTasks`.
- `firstPassRate` = verified pass with `verifyFixRounds === 0` / `totalTasks`.
- `falseDoneRate` = `falseDoneCount / totalTasks` (acceptance target **0**).
- `p50DurationMs`, `p50CostUsd`: median via linear interpolation at `(n-1)*0.5`.

Full runbook, TCC permission notes, cost-control design and measured-record sections: `docs/qa/m3-acceptance.md`.
