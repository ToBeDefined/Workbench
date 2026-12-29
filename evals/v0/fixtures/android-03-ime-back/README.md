# Back press priority: overlay, IME, fragment, activity (android-03-ime-back)

## Requirement
- Implement handleBackPress(uiState) in src/index.js returning { nextState, handled }. Never mutate input uiState.
- uiState shape: { keyboardVisible: boolean, overlayVisible: boolean, fragmentDepth: integer >= 1, activityFinishing: boolean }.
- Priority order (first matching rule wins):
- 1) overlayVisible === true -> nextState.overlayVisible = false, handled = true (other fields unchanged, activityFinishing stays false unless already true).
- 2) else keyboardVisible === true -> nextState.keyboardVisible = false, handled = true.
- 3) else fragmentDepth > 1 -> nextState.fragmentDepth = uiState.fragmentDepth - 1, handled = true.
- 4) else (root fragment, no overlay/keyboard) -> nextState.activityFinishing = true, handled = true.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Precedence: overlay > IME keyboard > fragment stack > finish activity.
- Pure function returning nextState.
