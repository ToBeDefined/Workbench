export function dayKeyForOffset(tsMs, offsetMinutes) {
  return new Date(tsMs).toISOString().slice(0, 10);
}
