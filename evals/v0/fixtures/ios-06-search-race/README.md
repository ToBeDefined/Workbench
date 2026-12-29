# Out-of-order search response race guard (ios-06-search-race)

## Requirement
- Implement createSearchController(fetchFn) in src/index.js returning { search(query), currentResults() }.
- fetchFn(query) returns a Promise of an array of strings. currentResults() returns the current committed results array (initially []).
- search(query) behavior:
- - If query === "" (empty string): do NOT call fetchFn; clear state to [] immediately and return Promise resolving to { query: "", stale: false, results: [] }.
- - Otherwise call fetchFn(query) and start a new request generation. When it resolves with data (array):
-   - If this call is STILL the most recently started non-empty search: commit results to controller state and resolve { query, stale: false, results: data }.
-   - If a newer non-empty search has been started since: do NOT modify controller state and resolve { query, stale: true, results: data }.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Handle out-of-order resolution where older promise finishes after newer promise.
- search("") clears results synchronously in state and never calls fetchFn.
