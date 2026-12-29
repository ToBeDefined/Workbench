export function createNavStack(initial = []) {
  const stack = [...initial];
  return {
    push(route) { stack.push(route); return stack.length; },
    pop() { stack.pop(); return stack[0] || null; },
    peek() { return stack.length ? stack[stack.length - 1] : null; },
    size() { return stack.length; },
  };
}
