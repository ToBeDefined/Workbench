export function createViewModel(initial = {}) {
  let state = { ...initial };
  let destroyed = false;
  return {
    getState() { return { ...state }; },
    setState(patch) { if (destroyed) throw new Error('viewmodel destroyed'); state = { ...state, ...patch }; },
    onConfigurationChange() { return { ...state }; },
    destroy() { destroyed = true; },
    isDestroyed() { return destroyed; },
  };
}
