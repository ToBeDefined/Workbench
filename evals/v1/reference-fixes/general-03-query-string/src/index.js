function dec(s) { try { return decodeURIComponent(String(s).replace(/\+/g, " ")); } catch { return null; } }
export function parseQuery(qs) {
  const out = {};
  if (typeof qs !== "string") return out;
  const s = qs.startsWith("?") ? qs.slice(1) : qs;
  for (const seg of s.split("&")) {
    if (!seg) continue;
    const eq = seg.indexOf("=");
    const rk = dec(eq < 0 ? seg : seg.slice(0, eq));
    const rv = dec(eq < 0 ? "" : seg.slice(eq + 1));
    if (rk === null || rv === null || rk === "") continue;
    if (Object.prototype.hasOwnProperty.call(out, rk)) {
      if (Array.isArray(out[rk])) out[rk].push(rv); else out[rk] = [out[rk], rv];
    } else out[rk] = rv;
  }
  return out;
}
