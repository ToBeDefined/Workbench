# Room DAO upsert preserving createdAt and order (android-04-room-upsert)

## Requirement
- Implement upsertEntity(list, entity) in src/index.js returning a NEW array of entities { id, value, createdAt, updatedAt } (do not mutate input list or input entity objects).
- entity is { id: string (non-empty), value: unknown, createdAt?: number, updatedAt: number }.
- Rules:
- - Existing list items are preserved in their existing relative order. If an item with the same id already exists: replace it AT THE SAME INDEX with { id, value: entity.value, createdAt: existing.createdAt (preserve original creation time even if entity.createdAt given!), updatedAt: entity.updatedAt }.
- - If id does NOT exist in list: append { id, value: entity.value, createdAt: entity.createdAt !== undefined ? entity.createdAt : entity.updatedAt, updatedAt: entity.updatedAt } at the END.
- - If input list itself contains duplicate ids, deduplicate keeping the FIRST occurrence position and earliest createdAt before applying upsert.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Preserve createdAt on update.
- Replace in place, append new id at end.
- Return new array.
