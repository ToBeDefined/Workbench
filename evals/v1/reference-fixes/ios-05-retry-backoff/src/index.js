export function backoffSchedule(retries, baseMs = 100, factor = 2) {
  const n = Math.max(0, Math.floor(retries));
  const out = [];
  for (let i = 0; i < n; i += 1) out.push(Math.floor(baseMs * Math.pow(factor, i)));
  return out;
}
