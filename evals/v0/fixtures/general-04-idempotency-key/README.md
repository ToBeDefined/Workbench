# Idempotency key dedupe and conflict detection (general-04-idempotency-key)

## Requirement
- Implement createIdempotencyCache() in src/index.js returning { execute(key, payload, fn) } (synchronous).
- Behavior of execute(key, payload, fn) where key is non-empty string, payload is any JSON-serializable value, fn is a zero-arg function:
- - Key match uses stable canonical serialization of payload (object keys sorted recursively so { a: 1, b: 2 } and { b: 2, a: 1 } serialize identically).
- - First time seeing key: call fn() ONCE, store { canonicalPayload, result: fnReturnValue }, and return { result: fnReturnValue, replayed: false }.
- - Repeat key with SAME canonical payload: do NOT call fn again; return { result: cachedResult, replayed: true }.
- - Same key with DIFFERENT canonical payload: throw an Error with err.code === "IDEMPOTENCY_CONFLICT" (and do NOT call fn, do NOT overwrite stored cache entry — subsequent call with original payload must still return original cached result with replayed true).

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Stable key-sorted payload comparison.
- fn never re-invoked on replay.
- Conflict throws err.code === IDEMPOTENCY_CONFLICT without corrupting cache.
