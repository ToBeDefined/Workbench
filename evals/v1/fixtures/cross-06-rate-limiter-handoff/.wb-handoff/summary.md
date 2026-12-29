Handoff notes:
- isPositiveInt helper is complete.
- allowInWindow(state, limit, nowMs, windowMs) remaining: state is a mutable object shared across calls. Keep state.windowStart and state.count. When windowStart undefined OR (nowMs - windowStart) >= windowMs OR nowMs < windowStart, reset windowStart=nowMs and count=0. If count >= limit return false WITHOUT incrementing count; otherwise increment count and return true.
