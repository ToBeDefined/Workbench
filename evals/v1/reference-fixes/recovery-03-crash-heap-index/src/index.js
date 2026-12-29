export function createMinHeap() {
  const a = [];
  return {
    push(v) {
      a.push(v);
      let i = a.length - 1;
      while (i > 0) {
        const p = Math.floor((i - 1) / 2);
        if (a[p] <= a[i]) break;
        const tmp = a[p]; a[p] = a[i]; a[i] = tmp; i = p;
      }
    },
    pop() {
      if (a.length === 0) return undefined;
      const top = a[0];
      const last = a.pop();
      if (a.length > 0) {
        a[0] = last;
        let i = 0;
        for (;;) {
          const l = 2 * i + 1; const r = 2 * i + 2;
          let s = i;
          if (l < a.length && a[l] < a[s]) s = l;
          if (r < a.length && a[r] < a[s]) s = r;
          if (s === i) break;
          const tmp = a[s]; a[s] = a[i]; a[i] = tmp; i = s;
        }
      }
      return top;
    },
    peek() { return a.length ? a[0] : undefined; },
    size() { return a.length; },
  };
}
