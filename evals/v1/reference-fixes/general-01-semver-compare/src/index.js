function parse(v) {
  if (typeof v !== "string") throw new Error("semver must be string");
  const m = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/.exec(v);
  if (!m) throw new Error("invalid semver: " + v);
  return { core: [Number(m[1]), Number(m[2]), Number(m[3])], pre: m[4] === undefined ? null : m[4].split(".") };
}
export function compareSemver(a, b) {
  const x = parse(a); const y = parse(b);
  for (let i = 0; i < 3; i += 1) { if (x.core[i] !== y.core[i]) return x.core[i] < y.core[i] ? -1 : 1; }
  if (x.pre === null && y.pre === null) return 0;
  if (x.pre === null) return 1;
  if (y.pre === null) return -1;
  const n = Math.max(x.pre.length, y.pre.length);
  for (let i = 0; i < n; i += 1) {
    if (i >= x.pre.length) return -1;
    if (i >= y.pre.length) return 1;
    const xi = x.pre[i]; const yi = y.pre[i];
    if (xi === yi) continue;
    const xn = /^\d+$/.test(xi); const yn = /^\d+$/.test(yi);
    if (xn && yn) return Number(xi) < Number(yi) ? -1 : 1;
    if (xn) return -1;
    if (yn) return 1;
    return xi < yi ? -1 : 1;
  }
  return 0;
}
