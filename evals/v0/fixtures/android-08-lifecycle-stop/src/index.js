export function createLifecycleGate() {
  let state = 'INITIALIZED';
  let active = false;
  return {
    dispatch(e) { state = e; if (e === 'ON_START') active = true; if (e === 'ON_DESTROY') active = false; return state; },
    getState() { return state; },
    isActive() { return active; },
    shouldDeliver() { return active; },
  };
}
