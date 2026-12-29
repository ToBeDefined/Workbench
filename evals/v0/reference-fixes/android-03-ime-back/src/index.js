export function handleBackPress(uiState) {
  const nextState = { ...uiState };
  if (uiState.overlayVisible === true) { nextState.overlayVisible = false; return { nextState, handled: true }; }
  if (uiState.keyboardVisible === true) { nextState.keyboardVisible = false; return { nextState, handled: true }; }
  if (uiState.fragmentDepth > 1) { nextState.fragmentDepth -= 1; return { nextState, handled: true }; }
  nextState.activityFinishing = true;
  return { nextState, handled: true };
}
