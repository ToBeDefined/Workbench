export function handleBackPress(uiState) {
  const nextState = { ...uiState };
  if (uiState.fragmentDepth > 1) { nextState.fragmentDepth -= 1; return { nextState, handled: true }; }
  nextState.activityFinishing = true;
  return { nextState, handled: true };
}
