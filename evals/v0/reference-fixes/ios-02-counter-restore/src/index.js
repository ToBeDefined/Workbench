export function restoreCounter(savedRaw, maxCount = 100) {
  const n = Number(savedRaw);
  if (!Number.isFinite(n)) return 0;
  return Math.min(maxCount, Math.max(0, Math.floor(n)));
}
export function incrementCounter(count, maxCount = 100) {
  const n = restoreCounter(count, maxCount) + 1;
  return { value: Math.min(maxCount, n), capped: n > maxCount };
}
