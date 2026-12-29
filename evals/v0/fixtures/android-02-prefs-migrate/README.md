# SharedPreferences legacy schema migration (android-02-prefs-migrate)

## Requirement
- Implement migratePrefs(rawPrefs) in src/index.js returning a NEW plain object (never mutates rawPrefs).
- Migration rules:
- - Input keys may contain legacy dark_mode_int (0, 1, "0", or "1") and/or volume_str (numeric string).
- - Output key dark_mode: if rawPrefs.dark_mode is already boolean, keep it unchanged. Otherwise if rawPrefs.dark_mode_int is 1 or "1" -> true; if 0 or "0" -> false; otherwise false (also when neither key present, default false). Remove dark_mode_int from output.
- - Output key volume: if rawPrefs.volume is already an integer in [0, 100], keep it. Otherwise parse volume_str with Number(volume_str): if finite number, clamp Math.round into [0, 100]; else default 50. Remove volume_str from output.
- - All other unrelated keys in rawPrefs must be preserved unchanged.
- - Migration is idempotent: migratePrefs(migratePrefs(x)) deep-equals migratePrefs(x).

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Do not mutate input.
- Keep unrelated keys; idempotent output.
