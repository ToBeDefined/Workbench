export function createLruCache(capacity) {
  if (!Number.isInteger(capacity) || capacity < 1) throw new RangeError('capacity must be positive integer');
  const map = new Map();
  const promote = (k) => { const v = map.get(k); map.delete(k); map.set(k, v); };
  return {
    get(k) { if (!map.has(k)) return undefined; promote(k); return map.get(k); },
    put(k, v) { if (map.has(k)) map.delete(k); map.set(k, v); while (map.size > capacity) { map.delete(map.keys().next().value); } },
    size() { return map.size; },
    keys() { return Array.from(map.keys()); },
  };
}
