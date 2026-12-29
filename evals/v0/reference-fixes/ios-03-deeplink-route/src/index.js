const ALLOWED = new Set(['settings', 'profile', 'checkout']);
export function parseAppDeepLink(urlString) {
  if (typeof urlString !== 'string') return null;
  let u;
  try { u = new URL(urlString); } catch { return null; }
  if (u.protocol !== 'wbapp:') return null;
  if (!ALLOWED.has(u.hostname)) return null;
  if (u.pathname !== '' && u.pathname !== '/') return null;
  const params = {};
  for (const [k, v] of u.searchParams.entries()) params[k] = v;
  return { screen: u.hostname, params };
}
