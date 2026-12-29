export function computeWorkBackoff(opts = {}) {
  const attempt = opts.attempt ?? 0;
  if (!Number.isInteger(attempt) || attempt < 0) throw new Error("attempt must be non-negative integer");
  const baseMs = opts.baseMs ?? 30000;
  const raw = opts.policy === "linear" ? baseMs * (attempt + 1) : baseMs * Math.pow(2, attempt);
  return Math.min(600000, raw);
}
