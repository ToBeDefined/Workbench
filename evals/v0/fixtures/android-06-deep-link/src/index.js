export function resolveVerifiedAppLink(uriString, allowedHosts) {
  try {
    const u = new URL(uriString);
    if (!allowedHosts.some((h) => u.hostname.endsWith(h))) return null;
    return { route: u.pathname, params: {} };
  } catch { return null; }
}
