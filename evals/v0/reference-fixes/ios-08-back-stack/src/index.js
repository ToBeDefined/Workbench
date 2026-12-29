const checkRoute = (r) => { if (typeof r !== 'string' || r.length === 0) throw new TypeError('route must be non-empty string'); return r; };
export function createNavStack(initialRoute) {
  const stack = [checkRoute(initialRoute)];
  return {
    push(r) { checkRoute(r); stack.push(r); return r; },
    pop() { if (stack.length <= 1) return null; return stack.pop(); },
    replace(r) { checkRoute(r); stack[stack.length - 1] = r; return r; },
    current() { return stack[stack.length - 1]; },
    canPop() { return stack.length > 1; },
    entries() { return stack.slice(); },
  };
}
