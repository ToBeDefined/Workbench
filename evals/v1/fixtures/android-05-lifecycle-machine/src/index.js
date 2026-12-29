export function createLifecycle() {
  let s = "init";
  const map = { onCreate: "created", onStart: "started", onStop: "created", onDestroy: "destroyed" };
  return {
    getState() { return s; },
    transition(ev) { if (map[ev]) { s = map[ev]; return true; } return false; },
  };
}
