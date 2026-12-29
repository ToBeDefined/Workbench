export function backoffSchedule(retries, baseMs = 100, factor = 2) {
  const out = [];
  for (let i = 0; i <= retries; i += 1) out.push(baseMs);
  return out;
}
