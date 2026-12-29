export function createOncePerKey() {
  const cache = new Map();
  return {
    runOnce(key, asyncFn) {
      if (!cache.has(key)) cache.set(key, Promise.resolve().then(() => asyncFn()));
      return cache.get(key);
    },
  };
}
