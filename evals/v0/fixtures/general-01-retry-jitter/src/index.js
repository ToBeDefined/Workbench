export function computeBackoffDelay(attempt, opts) {
  const raw = opts.baseMs * Math.pow(2, attempt - 1);
  return { delayMs: raw, capMs: raw };
}
