export function normalizeInventoryStock(counts) {
  if (!Array.isArray(counts)) throw new Error("counts must be array");
  return counts.map((n) => Math.max(0, Number(n) || 0));
}
