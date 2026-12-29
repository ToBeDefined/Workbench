export function resolveVerifiedAppLink(uriString, allowedHosts) {
  if (typeof uriString !== 'string' || !Array.isArray(allowedHosts)) return null;
  let u;
  try { u = new URL(uriString); } catch { return null; }
  if (u.protocol !== 'https:') return null;
  const host = u.hostname.toLowerCase();
  const ok = allowedHosts.some((h) => typeof h === 'string' && h.toLowerCase() === host);
  if (!ok) return null;
  const params = {};
  for (const [k, v] of u.searchParams.entries()) params[k] = v;
  return { route: u.pathname, params };
}
