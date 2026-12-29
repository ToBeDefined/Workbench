export function createDeduper(windowMs, nowFn) {
  const lastAllowed = new Map();
  return function shouldNotify(id) {
    const now = nowFn();
    const prev = lastAllowed.get(id);
    if (prev !== undefined && now - prev < windowMs) return false;
    lastAllowed.set(id, now);
    return true;
  };
}
