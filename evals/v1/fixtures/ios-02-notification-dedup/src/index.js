export function createDeduper(windowMs, nowFn) {
  const seen = new Set();
  return function shouldNotify(id) {
    if (seen.has(id)) return false;
    seen.add(id);
    return true;
  };
}
