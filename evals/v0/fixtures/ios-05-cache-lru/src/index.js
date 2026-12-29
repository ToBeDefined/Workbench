export function createLruCache(capacity) {
  if (!Number.isInteger(capacity) || capacity < 1) throw new RangeError('capacity must be positive integer');
  const map = new Map();
  return {
    get(k) { return map.get(k); },
    put(k, v) { map.set(k, v); while (map.size > capacity) { const oldest = map.keys().next().value; map.delete(oldest); } },
    size() { return map.size; },
    keys() { return Array.from(map.keys()); },
  };
}
