export function formatBytes(n) {
  if (n < 1024) return n + "B";
  return (n / 1024).toFixed(1) + "KB";
}

export function formatDurationMs(ms) {
  const totalSec = Math.floor(ms / 1000);
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(s).padStart(2, "0");
  if (h > 0) return h + ":" + mm + ":" + ss;
  return m + ":" + ss;
}
