# Paging state append/prepend/refresh reduction (android-07-paging-merge)

## Requirement
- Implement reducePagingState(state, event) in src/index.js returning NEW state { items, nextKey, prevKey } (never mutate input state).
- state = { items: Array<{ id: string }>, nextKey: string | null, prevKey: string | null }.
- Events:
- - { type: "refresh", page: { items, nextKey, prevKey } } -> items = deduped page.items (first id wins), nextKey = page.nextKey ?? null, prevKey = page.prevKey ?? null.
- - { type: "append", page: { items, nextKey } } -> append page.items items whose id is NOT already in state.items AND not already added earlier in this append batch; keep state.prevKey unchanged; nextKey = page.nextKey ?? null.
- - { type: "prepend", page: { items, prevKey } } -> result items = (deduped page.items filtered to ids NOT present in state.items) concatenated BEFORE state.items (order within prepended items preserved); keep state.nextKey unchanged; prevKey = page.prevKey ?? null.
- Unknown event.type must throw Error.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Immutable reducer; dedupe by id preserving relative order; keep opposite cursor unchanged on append/prepend.
