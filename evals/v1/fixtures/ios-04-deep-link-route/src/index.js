export function routeDeepLink(url) {
  if (typeof url !== "string" || !url.startsWith("myapp://")) return null;
  const rest = url.slice(8);
  const parts = rest.split("/");
  return { scheme: "myapp", host: parts[0] || "", pathSegments: parts.slice(1), query: {} };
}
