export function parseDurationSeconds(text) {
  if (typeof text !== "string") return null;
  const s = text.trim();
  if (!s) return null;
  const units = { d: 86400, h: 3600, m: 60, s: 1 };
  const seen = new Set();
  let total = 0;
  for (const tok of s.split(/\s+/)) {
    const m = /^(\d+)([dhms])$/.exec(tok);
    if (!m) return null;
    const u = m[2];
    if (seen.has(u)) return null;
    seen.add(u);
    total += Number(m[1]) * units[u];
  }
  return total;
}
