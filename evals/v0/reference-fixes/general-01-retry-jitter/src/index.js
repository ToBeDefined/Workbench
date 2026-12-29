export function computeBackoffDelay(attempt, opts) {
  if (!Number.isInteger(attempt) || attempt < 1) throw new RangeError('attempt must be integer >= 1');
  const cap = attempt - 1 >= 32 ? opts.capMs : Math.min(opts.capMs, opts.baseMs * Math.pow(2, attempt - 1));
  let r = opts.rand ? Number(opts.rand()) : Math.random();
  if (!Number.isFinite(r) || r < 0) r = 0;
  if (r >= 1) r = 0.9999999999999999;
  return { delayMs: Math.floor(r * cap), capMs: cap };
}
