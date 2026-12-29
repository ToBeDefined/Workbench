export function mergeCursorPages(pages) {
  const items = [];
  const ids = new Set();
  const cursors = new Set();
  let stoppedEarly = false;
  for (let i = 0; i < pages.length; i++) {
    const p = pages[i];
    for (const it of p.items || []) {
      if (!ids.has(it.id)) { ids.add(it.id); items.push(it); }
    }
    const nc = p.nextCursor ?? null;
    if (nc === null) { stoppedEarly = i < pages.length - 1; break; }
    if (cursors.has(nc)) { stoppedEarly = true; break; }
    cursors.add(nc);
  }
  return { items, stoppedEarly };
}
