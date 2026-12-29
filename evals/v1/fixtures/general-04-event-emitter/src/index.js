export function createEmitter() {
  const map = new Map();
  return {
    on(ev, fn) { if (!map.has(ev)) map.set(ev, []); map.get(ev).push(fn); return () => {}; },
    emit(ev, ...args) { const list = map.get(ev) || []; for (const fn of list) fn(...args); return list.length; },
  };
}
