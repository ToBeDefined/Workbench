export function mergeUniqueIds(existing, incoming) {
  for (const id of incoming) existing.push(id);
  return existing;
}
