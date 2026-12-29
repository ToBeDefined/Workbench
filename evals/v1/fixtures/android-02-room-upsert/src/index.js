export function upsertRows(existing, updates) {
  return [...existing, ...updates];
}
