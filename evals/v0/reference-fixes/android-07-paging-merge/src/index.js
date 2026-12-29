const dedupeNew = (arr) => { const seen = new Set(); const out = []; for (const it of arr || []) { if (!seen.has(it.id)) { seen.add(it.id); out.push(it); } } return out; };
export function reducePagingState(state, event) {
  if (event.type === 'refresh') {
    return { items: dedupeNew(event.page.items), nextKey: event.page.nextKey ?? null, prevKey: event.page.prevKey ?? null };
  }
  if (event.type === 'append') {
    const existingIds = new Set(state.items.map((x) => x.id));
    const extra = dedupeNew(event.page.items).filter((x) => !existingIds.has(x.id));
    return { items: state.items.concat(extra), nextKey: event.page.nextKey ?? null, prevKey: state.prevKey };
  }
  if (event.type === 'prepend') {
    const existingIds = new Set(state.items.map((x) => x.id));
    const head = dedupeNew(event.page.items).filter((x) => !existingIds.has(x.id));
    return { items: head.concat(state.items), nextKey: state.nextKey, prevKey: event.page.prevKey ?? null };
  }
  throw new Error('unknown paging event: ' + event.type);
}
