# Lifecycle sensor gating stops after ON_STOP (android-08-lifecycle-stop)

## Requirement
- Implement createLifecycleGate() in src/index.js returning { dispatch(event), getState(), isActive(), shouldDeliver() }.
- Initial lifecycle state is "INITIALIZED". dispatch(event) transitions state as follows and returns new state:
- - ON_CREATE -> CREATED
- - ON_START -> STARTED
- - ON_RESUME -> RESUMED
- - ON_PAUSE -> STARTED (paused UI is still started/visible so still active)
- - ON_STOP -> STOPPED (must be inactive)
- - ON_DESTROY -> DESTROYED (must be inactive)
- Unknown event must throw Error. After ON_DESTROY only ON_DESTROY allowed (stays DESTROYED); other events after DESTROYED throw Error.
- isActive() returns true iff current state is STARTED or RESUMED. shouldDeliver() returns exactly isActive() (sensor/callback delivery gate).

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- STARTED and RESUMED are active; STOPPED is NOT active.
- After DESTROYED further non-ON_DESTROY events throw.
