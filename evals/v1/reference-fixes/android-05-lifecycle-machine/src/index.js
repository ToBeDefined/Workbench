export function createLifecycle() {
  let s = "init";
  const allowed = {
    init: { onCreate: "created" },
    created: { onStart: "started", onDestroy: "destroyed" },
    started: { onStop: "created", onDestroy: "destroyed" },
    destroyed: {},
  };
  return {
    getState() { return s; },
    transition(ev) {
      const next = allowed[s][ev];
      if (!next) return false;
      s = next;
      return true;
    },
  };
}
