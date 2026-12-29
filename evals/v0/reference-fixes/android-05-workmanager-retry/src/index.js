export function planWorkRetry(attemptNumber, policy) {
  if (!Number.isInteger(policy.maxAttempts) || policy.maxAttempts < 1) throw new RangeError('maxAttempts must be >= 1');
  if (attemptNumber >= policy.maxAttempts) return { action: 'fail', delayMs: 0 };
  const delayMs = Math.min(policy.maxDelayMs, policy.baseDelayMs * Math.pow(2, attemptNumber - 1));
  return { action: 'retry', delayMs };
}
