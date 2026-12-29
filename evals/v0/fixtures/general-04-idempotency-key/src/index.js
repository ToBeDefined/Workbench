export function createIdempotencyCache() {
  const map = new Map();
  return {
    execute(key, payload, fn) {
      const result = fn();
      map.set(key, result);
      return { result, replayed: false };
    },
  };
}
