export function dayKeyForOffset(tsMs, offsetMinutes = 0) {
  if (!Number.isFinite(tsMs)) throw new Error("tsMs must be finite");
  return new Date(tsMs + offsetMinutes * 60000).toISOString().slice(0, 10);
}
