export function createMinHeap() {
  const a = [];
  return {
    push(v) { a.push(v); },
    pop() { a.sort((x, y) => y - x); return a.pop(); },
    peek() { return a[0]; },
    size() { return a.length; },
  };
}
