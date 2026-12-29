export function createToggleStore(storage = {}) {
  let current = Boolean(storage.toggle);
  return {
    storage,
    isOn() { return current; },
    setOn(value) {
      current = Boolean(value);
      storage.toggle = current;
    },
  };
}
