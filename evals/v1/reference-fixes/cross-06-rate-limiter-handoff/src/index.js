export function isPositiveInt(n) {
  return Number.isInteger(n) && n > 0;
}

export function allowInWindow(state, limit, nowMs, windowMs) {
  if (state.windowStart === undefined || nowMs - state.windowStart >= windowMs || nowMs < state.windowStart) {
    state.windowStart = nowMs;
    state.count = 0;
  }
  if (state.count >= limit) return false;
  state.count += 1;
  return true;
}
