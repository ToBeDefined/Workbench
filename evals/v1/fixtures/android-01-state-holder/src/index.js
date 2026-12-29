export function createStateHolder(initial) {
  let state = { ...initial };
  let dead = false;
  return {
    snapshot() { return state; },
    patch(obj) { state = { ...state, ...obj }; return state; },
    rotate() { state = { ...initial }; return state; },
    destroy() { dead = true; },
  };
}
