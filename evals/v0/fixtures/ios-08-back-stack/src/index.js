export function createNavStack(initialRoute) {
  const stack = [initialRoute];
  return {
    push(r) { stack.push(r); return r; },
    pop() { return stack.pop() ?? null; },
    replace(r) { stack[stack.length - 1] = r; return r; },
    current() { return stack[stack.length - 1]; },
    canPop() { return stack.length > 1; },
    entries() { return stack; },
  };
}
