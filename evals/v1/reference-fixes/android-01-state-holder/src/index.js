export function createStateHolder(initial) {
  let state = { ...initial };
  let dead = false;
  const check = () => { if (dead) throw new Error("destroyed"); };
  return {
    snapshot() { check(); return { ...state }; },
    patch(obj) { check(); state = { ...state, ...obj }; return { ...state }; },
    rotate() { check(); return { ...state }; },
    destroy() { dead = true; },
  };
}
