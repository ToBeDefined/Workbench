export function topoSort(nodes, edges) {
  const set = new Set(nodes);
  const adj = new Map(nodes.map((n) => [n, []]));
  const indeg = new Map(nodes.map((n) => [n, 0]));
  for (const [a, b] of edges) {
    if (!set.has(a) || !set.has(b)) throw new Error("unknown node in edge");
    adj.get(a).push(b); indeg.set(b, indeg.get(b) + 1);
  }
  const out = [];
  const ready = nodes.filter((n) => indeg.get(n) === 0).sort((a, b) => a < b ? -1 : a > b ? 1 : 0);
  while (ready.length) {
    const n = ready.shift(); out.push(n);
    for (const m of adj.get(n)) { indeg.set(m, indeg.get(m) - 1); if (indeg.get(m) === 0) { ready.push(m); ready.sort((a, b) => a < b ? -1 : a > b ? 1 : 0); } }
  }
  return out.length === nodes.length ? out : null;
}
