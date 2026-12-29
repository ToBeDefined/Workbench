export function createOncePerKey() {
  const cache = new Map();
  return {
    async runOnce(key, asyncFn) {
      if (cache.has(key)) return cache.get(key);
      const v = await asyncFn();
      cache.set(key, v);
      return v;
    },
  };
}
