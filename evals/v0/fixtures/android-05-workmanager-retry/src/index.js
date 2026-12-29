export function planWorkRetry(attemptNumber, policy) {
  void attemptNumber;
  return { action: 'retry', delayMs: policy.baseDelayMs };
}
