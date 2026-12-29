export function sliceCursorPage(items, cursor = 0, pageSize = 20) {
  if (!Number.isInteger(pageSize) || pageSize <= 0) throw new Error("pageSize must be positive integer");
  const start = Math.min(items.length, Math.max(0, cursor));
  const end = Math.min(items.length, start + pageSize);
  return { items: items.slice(start, end), nextCursor: end < items.length ? end : null };
}
