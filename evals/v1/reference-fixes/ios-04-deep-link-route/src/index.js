export function routeDeepLink(url) {
  if (typeof url !== "string") return null;
  let u;
  try { u = new URL(url); } catch { return null; }
  if (u.protocol !== "myapp:" || !u.hostname) return null;
  const query = {};
  for (const [k, v] of u.searchParams.entries()) {
    if (Object.prototype.hasOwnProperty.call(query, k)) {
      if (Array.isArray(query[k])) query[k].push(v); else query[k] = [query[k], v];
    } else query[k] = v;
  }
  const pathSegments = u.pathname.split("/").filter(Boolean).map(decodeURIComponent);
  return { scheme: "myapp", host: u.hostname.toLowerCase(), pathSegments, query };
}
