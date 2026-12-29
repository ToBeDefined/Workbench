# Merge overlapping and touching time intervals immutably (general-02-merge-intervals)

## Requirement
- Implement mergeIntervals(intervals) in src/index.js returning a new array of merged [start, end] number pairs.
- Rules:
- - intervals is an array of [start, end] pairs of finite numbers with start <= end; invalid element (not 2-length array, non-finite number, or start > end) throws RangeError.
- - Do NOT mutate input array or its inner pair arrays (never sort caller array in place).
- - Sort a shallow copy of pairs by start ascending (then end ascending).
- - Merge overlapping OR TOUCHING intervals: two adjacent intervals A, B merge iff B.start <= A.end (so [1,3] and [3,5] merge into [1,5]). Resulting pair end = max(A.end, B.end).
- - Empty input [] returns []. Single pair returns copy of that pair.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Touching endpoints merge (B.start <= A.end).
- Never mutate caller array.
