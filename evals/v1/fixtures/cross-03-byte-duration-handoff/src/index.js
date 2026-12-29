export function formatBytes(n) {
  if (n < 1024) return n + "B";
  return (n / 1024).toFixed(1) + "KB";
}

export function formatDurationMs(ms) {
  return String(ms);
}
