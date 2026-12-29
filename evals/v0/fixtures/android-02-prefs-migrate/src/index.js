export function migratePrefs(rawPrefs) {
  const out = { ...rawPrefs };
  if ('dark_mode_int' in out) out.dark_mode = out.dark_mode_int;
  if ('volume_str' in out) out.volume = out.volume_str;
  return out;
}
