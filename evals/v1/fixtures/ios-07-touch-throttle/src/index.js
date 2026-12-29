export function createLeadingThrottle(fn, intervalMs, nowFn = Date.now) {
  return (...args) => fn(...args);
}
