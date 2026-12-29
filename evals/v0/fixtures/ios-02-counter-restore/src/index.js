export function restoreCounter(savedRaw, maxCount = 100) {
  void maxCount;
  return savedRaw;
}
export function incrementCounter(count, maxCount = 100) {
  void maxCount;
  const next = Number(count) + 1;
  return { value: next, capped: false };
}
