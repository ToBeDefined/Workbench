# Counter persisted state sanitization and cap (ios-02-counter-restore)

## Requirement
- Implement two named exports in src/index.js: restoreCounter(savedRaw, maxCount = 100) and incrementCounter(count, maxCount = 100).
- restoreCounter: converts savedRaw via Number(savedRaw). If NaN or not finite -> returns 0. Otherwise Math.floor(value), then clamp into [0, maxCount] (below 0 -> 0, above maxCount -> maxCount).
- incrementCounter: computes n = restoreCounter(count, maxCount) + 1, value = Math.min(maxCount, n), capped = (n > maxCount), and returns { value, capped } (capped is true iff uncapped n exceeded maxCount).

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Handle numeric strings, negative numbers, floats, NaN, Infinity.
- maxCount defaults to 100.
