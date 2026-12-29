export function isPositiveInt(n) {
  return Number.isInteger(n) && n > 0;
}

export function allowInWindow(state, limit, nowMs, windowMs) {
  state.count += 1;
  return true;
}
