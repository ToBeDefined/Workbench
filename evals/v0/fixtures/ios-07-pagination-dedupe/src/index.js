export function mergeCursorPages(pages) {
  const items = [];
  for (const p of pages) { for (const it of p.items) items.push(it); }
  return { items, stoppedEarly: false };
}
