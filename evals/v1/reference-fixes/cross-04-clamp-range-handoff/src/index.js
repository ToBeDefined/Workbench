export function clamp(v, min, max) {
  return Math.min(max, Math.max(min, v));
}

export function normalizeRange(lo, hi, min, max) {
  const a = clamp(Math.min(lo, hi), min, max);
  const b = clamp(Math.max(lo, hi), min, max);
  return [a, b];
}
