export function createEmitter() {
  const map = new Map();
  return {
    on(ev, fn) {
      if (!map.has(ev)) map.set(ev, []);
      const entry = { fn, active: true };
      map.get(ev).push(entry);
      return () => { if (!entry.active) return; entry.active = false; const arr = map.get(ev); const i = arr.indexOf(entry); if (i >= 0) arr.splice(i, 1); };
    },
    emit(ev, ...args) {
      const snap = [...(map.get(ev) || [])];
      let count = 0;
      for (const e of snap) { if (e.active) { e.fn(...args); count += 1; } }
      return count;
    },
  };
}
