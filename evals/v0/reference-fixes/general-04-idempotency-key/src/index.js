function stableStringify(v) {
  if (v === null || typeof v !== 'object') return JSON.stringify(v);
  if (Array.isArray(v)) return '[' + v.map(stableStringify).join(',') + ']';
  const keys = Object.keys(v).sort();
  return '{' + keys.map((k) => JSON.stringify(k) + ':' + stableStringify(v[k])).join(',') + '}';
}
export function createIdempotencyCache() {
  const map = new Map();
  return {
    execute(key, payload, fn) {
      const canon = stableStringify(payload);
      if (map.has(key)) {
        const entry = map.get(key);
        if (entry.canon !== canon) {
          const err = new Error('IDEMPOTENCY_KEY_CONFLICT for key ' + key);
          err.code = 'IDEMPOTENCY_CONFLICT';
          throw err;
        }
        return { result: entry.result, replayed: true };
      }
      const result = fn();
      map.set(key, { canon, result });
      return { result, replayed: false };
    },
  };
}
