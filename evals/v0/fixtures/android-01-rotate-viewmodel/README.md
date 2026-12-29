# ViewModel survives configuration rotation (android-01-rotate-viewmodel)

## Requirement
- Implement createViewModel(initial = {}) in src/index.js returning { getState(), setState(patch), onConfigurationChange(), destroy(), isDestroyed() }.
- Internal state is a shallow object initialized from { ...initial }.
- getState() returns a shallow defensive copy of current state (mutating returned object must NOT change internal state).
- setState(patch): shallow-merges patch ({ ...state, ...patch }); if already destroyed throw Error.
- onConfigurationChange(): simulates Activity rotation. State must be PRESERVED unchanged (NOT reset to initial); returns getState() snapshot.
- destroy(): marks destroyed = true. isDestroyed() returns boolean.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Rotation never resets ViewModel state.
- Defensive copies from getState.
