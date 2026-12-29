export function createLruCache(capacity) {
  if (!Number.isInteger(capacity) || capacity <= 0) throw new Error("capacity must be positive");
  const map = new Map();
  return {
    get(key) { return map.get(key); },
    set(key, value) {
      map.set(key, value);
      if (map.size > capacity) {
        const first = map.keys().next().value;
        map.delete(first);
      }
    },
    size() { return map.size; },
  };
}
