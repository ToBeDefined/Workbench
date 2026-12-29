export function clamp(v, min, max) {
  return Math.min(max, Math.max(min, v));
}

export function normalizeRange(lo, hi, min, max) {
  return [lo, hi];
}
