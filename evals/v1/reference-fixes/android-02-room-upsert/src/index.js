export function upsertRows(existing, updates) {
  const order = [];
  const byId = new Map();
  for (const r of existing) {
    if (!byId.has(r.id)) order.push(r.id);
    byId.set(r.id, { ...r });
  }
  for (const r of updates) {
    if (!byId.has(r.id)) order.push(r.id);
    byId.set(r.id, { ...r });
  }
  return order.map((id) => byId.get(id));
}
