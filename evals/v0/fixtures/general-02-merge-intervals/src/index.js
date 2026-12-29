export function mergeIntervals(intervals) {
  intervals.sort((a, b) => a[0] - b[0]);
  const out = [];
  for (const cur of intervals) {
    const last = out[out.length - 1];
    if (last && cur[0] < last[1]) { last[1] = Math.max(last[1], cur[1]); }
    else out.push(cur);
  }
  return out;
}
