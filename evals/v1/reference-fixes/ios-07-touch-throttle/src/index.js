export function createLeadingThrottle(fn, intervalMs, nowFn = Date.now) {
  let last = -Infinity;
  return (...args) => {
    const t = nowFn();
    if (t - last >= intervalMs) {
      last = t;
      return fn(...args);
    }
    return undefined;
  };
}
