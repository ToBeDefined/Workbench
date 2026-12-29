# WorkManager exponential backoff retry cap (android-05-workmanager-retry)

## Requirement
- Implement planWorkRetry(attemptNumber, policy) in src/index.js returning { action, delayMs }.
- policy = { maxAttempts: integer >= 1, baseDelayMs: number > 0, maxDelayMs: number > 0 }.
- attemptNumber is the 1-based attempt number that JUST failed.
- If attemptNumber >= policy.maxAttempts: return { action: "fail", delayMs: 0 } (must NOT retry beyond maxAttempts).
- If attemptNumber < policy.maxAttempts: delayMs = Math.min(policy.maxDelayMs, policy.baseDelayMs * Math.pow(2, attemptNumber - 1)), action = "retry" (so failed attempt 1 -> baseDelayMs, attempt 2 -> 2*baseDelayMs, capped at maxDelayMs).

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- 1-based failed attempt number.
- Exponential backoff capped by maxDelayMs; stop at maxAttempts.
