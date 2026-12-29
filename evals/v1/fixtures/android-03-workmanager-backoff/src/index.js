export function computeWorkBackoff(opts) {
  const attempt = (opts && opts.attempt) || 0;
  return 600000 * attempt;
}
