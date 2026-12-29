export function createLruCache(capacity) {
  if (!Number.isInteger(capacity) || capacity <= 0) throw new Error("capacity must be positive");
  const map = new Map();
  return {
    get(key) {
      if (!map.has(key)) return undefined;
      const v = map.get(key);
      map.delete(key);
      map.set(key, v);
      return v;
    },
    set(key, value) {
      if (map.has(key)) map.delete(key);
      map.set(key, value);
      while (map.size > capacity) {
        const oldest = map.keys().next().value;
        map.delete(oldest);
      }
    },
    size() { return map.size; },
  };
}
