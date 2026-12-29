export function allocateCents(totalCents, weights) {
  const sumW = weights.reduce((a, b) => a + b, 0);
  if (!Number.isInteger(totalCents) || totalCents < 0 || sumW <= 0) throw new Error("invalid input");
  const exact = weights.map((w) => (totalCents * w) / sumW);
  const out = exact.map(Math.floor);
  const rem = totalCents - out.reduce((a, b) => a + b, 0);
  const order = exact.map((v, i) => ({ i, frac: v - Math.floor(v) })).sort((a, b) => (b.frac - a.frac) || (a.i - b.i));
  for (let k = 0; k < rem; k += 1) out[order[k % order.length].i] += 1;
  return out;
}
