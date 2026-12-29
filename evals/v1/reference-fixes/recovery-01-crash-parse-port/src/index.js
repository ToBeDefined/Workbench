export function parseEndpoint(input) {
  if (typeof input !== "string") return null;
  const s = input.trim();
  if (!s) return null;
  const idx = s.lastIndexOf(":");
  if (idx <= 0) return null;
  const host = s.slice(0, idx);
  const portStr = s.slice(idx + 1);
  if (!host || host.includes(":") || /\s/.test(host) || !/^\d+$/.test(portStr)) return null;
  const port = Number(portStr);
  if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
  return { host, port };
}
