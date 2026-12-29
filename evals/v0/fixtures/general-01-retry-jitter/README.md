# Capped exponential backoff with injectable full jitter (general-01-retry-jitter)

## Requirement
- Implement computeBackoffDelay(attempt, opts) in src/index.js returning { delayMs, capMs }.
- opts = { baseMs: number > 0, capMs: number > 0, rand?: () => number }. attempt is 1-based integer >= 1; if attempt < 1 or not integer throw RangeError.
- capForAttempt = Math.min(opts.capMs, opts.baseMs * Math.pow(2, attempt - 1)) (compute safely without Infinity overflow for large attempt: for attempt - 1 >= 32 cap directly to opts.capMs).
- r = opts.rand ? Number(opts.rand()) : Math.random(). Clamp r into [0, 1) (if r < 0 or NaN treat as 0; if r >= 1 treat as 0.9999999999999999).
- delayMs = Math.floor(r * capForAttempt) — full jitter in [0, capForAttempt). Return { delayMs, capMs: capForAttempt }.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Injectable rand makes jitter deterministic for testing.
- capMs hard cap prevents integer overflow.
- Range check on attempt.
