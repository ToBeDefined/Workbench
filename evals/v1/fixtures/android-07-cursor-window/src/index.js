export function sliceCursorPage(items, cursor = 0, pageSize = 20) {
  const start = Math.max(0, cursor - 1);
  const slice = items.slice(start, start + pageSize);
  return { items: slice, nextCursor: start + pageSize };
}
