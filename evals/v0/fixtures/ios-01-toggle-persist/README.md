# Settings toggle persistence write-through (ios-01-toggle-persist)

## Requirement
- Implement createToggleStore(storage = {}) in src/index.js (ES module named export).
- storage is a plain object representing persistent UserDefaults storage shared across app relaunches.
- createToggleStore(storage) returns an object { storage, isOn(), setOn(value) }.
- isOn() returns a boolean reflecting current toggle state. A newly created store on the SAME storage object (app relaunch) must initialize its state from storage.toggle (default false if absent).
- setOn(value) must coerce value with Boolean(value), update current state, AND write storage.toggle = current boolean so a new store instance sees it after relaunch.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Shared storage object simulates UserDefaults domain.
- Relaunch = new createToggleStore(sameStorage) instance.
