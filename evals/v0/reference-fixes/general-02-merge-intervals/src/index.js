export function mergeIntervals(intervals) {
  if (!Array.isArray(intervals)) throw new RangeError('intervals must be an array');
  for (const p of intervals) {
    if (!Array.isArray(p) || p.length !== 2 || !Number.isFinite(p[0]) || !Number.isFinite(p[1]) || p[0] > p[1]) {
      throw new RangeError('invalid interval pair');
    }
  }
  const sorted = intervals.map((p) => [p[0], p[1]]).sort((a, b) => (a[0] - b[0]) || (a[1] - b[1]));
  const out = [];
  for (const cur of sorted) {
    const last = out[out.length - 1];
    if (last && cur[0] <= last[1]) last[1] = Math.max(last[1], cur[1]);
    else out.push(cur);
  }
  return out;
}
