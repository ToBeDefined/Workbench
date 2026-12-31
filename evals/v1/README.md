# Workstation Eval v1 (40 tasks)

- `tasks/<id>.json` — 40 task definitions (`route`/`modelRoute` harness policy, `humanInteraction` none or budget, `protectedPaths`, `hiddenCheck`).
- `fixtures/<id>/` — buggy starting workspace (never edited in place; copy to isolated temp dir before running agent).
- `hidden-checks/<id>.mjs` — hidden acceptance scripts outside workspace (`node <script> --workspace <dir>`). Verify protected file SHA-256 + real behavior.
- `reference-fixes/<id>/` — reference overlay ONLY for offline non-vacuity verification (proves hidden checks pass on a real fix).
- `hidden-checks.sha256.json` — SHA-256 baseline of hidden scripts to detect tampering.

Offline verification (never launches workstationd or model calls):
```
node scripts/eval/suite-runner.mjs --manifest evals/v1 --dry-run
node scripts/eval/suite-runner.mjs --self-test
```

Real model runs (`--execute`) are NEVER run by default CI: require both `WORKSTATION_RUN_LIVE_MODEL_TESTS=1` (or `WORKSTATION_RUN_EVAL_SUITE=1`) and `--max-total-cost <usd>` plus explicit agent adapter. Real-model scores remain `not_run` until measured.
