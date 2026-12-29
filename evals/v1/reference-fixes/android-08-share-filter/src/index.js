export function filterShareTargets(targets, mimePrefix, excludedIds = []) {
  const ex = new Set(excludedIds);
  return (targets || []).filter((t) => !ex.has(t.id) && Array.isArray(t.mimeTypes) && t.mimeTypes.some((m) => m.startsWith(mimePrefix)));
}
