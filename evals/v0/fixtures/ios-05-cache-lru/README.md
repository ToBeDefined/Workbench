# LRU cache eviction and recency promotion (ios-05-cache-lru)

## Requirement
- Implement createLruCache(capacity) in src/index.js returning { get(key), put(key, value), size(), keys() }.
- capacity must be an integer >= 1, otherwise throw RangeError.
- get(key) returns value (or undefined when missing) and marks that key as most-recently-used when present.
- put(key, value) inserts or updates key, marks it most-recently-used, and evicts the least-recently-used entries while size() > capacity.
- keys() returns array of keys ordered from OLDEST (least recently used) to NEWEST (most recently used). size() returns current item count.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Updating existing key promotes it to MRU.
- Reading via get promotes to MRU.
