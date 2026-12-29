export function mergeUniqueIds(existing, incoming) {
  const seen = new Set();
  const out = [];
  for (const x of [...existing, ...incoming]) {
    if (!seen.has(x)) { seen.add(x); out.push(x); }
  }
  return out;
}
