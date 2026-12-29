# Cursor pagination merge dedupe and loop stop (ios-07-pagination-dedupe)

## Requirement
- Implement mergeCursorPages(pages) in src/index.js returning { items, stoppedEarly }.
- pages is an ordered array of page objects { items: Array<{ id: string }>, nextCursor: string | null }.
- Process pages in order. Concatenate page items into output items deduplicated by id (first occurrence wins, preserving first-seen order). Do not mutate input pages or item objects.
- Stopping rules after processing page at index i:
- - If page.nextCursor === null or undefined (end of pagination): stop; stoppedEarly = (i < pages.length - 1) (true if extra pages existed after a null cursor).
- - Track all non-null nextCursor values seen. If current page.nextCursor was ALREADY seen on an earlier page (cursor loop): stop and set stoppedEarly = true.
- If loop processes every page without hitting those stops, stoppedEarly = false.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Dedupe by item.id preserving first-seen order.
- Stop on null cursor or repeated non-null cursor.
