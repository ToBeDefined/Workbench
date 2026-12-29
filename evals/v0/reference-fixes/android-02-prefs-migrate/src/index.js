export function migratePrefs(rawPrefs) {
  const src = rawPrefs && typeof rawPrefs === 'object' ? rawPrefs : {};
  const out = { ...src };
  delete out.dark_mode_int;
  delete out.volume_str;
  if (typeof src.dark_mode === 'boolean') {
    out.dark_mode = src.dark_mode;
  } else {
    const v = src.dark_mode_int;
    out.dark_mode = v === 1 || v === '1';
  }
  if (Number.isInteger(src.volume) && src.volume >= 0 && src.volume <= 100) {
    out.volume = src.volume;
  } else {
    const n = src.volume_str !== undefined ? Number(src.volume_str) : NaN;
    out.volume = Number.isFinite(n) ? Math.min(100, Math.max(0, Math.round(n))) : 50;
  }
  return out;
}
