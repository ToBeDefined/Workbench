export function reducePagingState(state, event) {
  if (event.type === 'refresh') return { items: event.page.items, nextKey: event.page.nextKey, prevKey: event.page.prevKey };
  if (event.type === 'append') return { items: event.page.items, nextKey: event.page.nextKey, prevKey: state.prevKey };
  if (event.type === 'prepend') return { items: state.items, nextKey: state.nextKey, prevKey: event.page.prevKey };
  return state;
}
