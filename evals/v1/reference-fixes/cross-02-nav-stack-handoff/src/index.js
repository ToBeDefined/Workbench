export function createNavStack(initial = []) {
  const stack = [...initial];
  return {
    push(route) { stack.push(route); return stack.length; },
    pop() { if (!stack.length) return null; stack.pop(); return stack.length ? stack[stack.length - 1] : null; },
    peek() { return stack.length ? stack[stack.length - 1] : null; },
    size() { return stack.length; },
  };
}
