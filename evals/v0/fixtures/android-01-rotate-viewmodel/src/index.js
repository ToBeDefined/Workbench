export function createViewModel(initial = {}) {
  let state = { ...initial };
  let destroyed = false;
  return {
    getState() { return state; },
    setState(patch) { state = { ...state, ...patch }; },
    onConfigurationChange() { state = { ...initial }; return { ...state }; },
    destroy() { destroyed = true; },
    isDestroyed() { return destroyed; },
  };
}
