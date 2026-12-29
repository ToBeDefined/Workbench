function isPlain(v) { return v !== null && typeof v === "object" && (Object.getPrototypeOf(v) === Object.prototype || Object.getPrototypeOf(v) === null); }
function cloneVal(v) {
  if (Array.isArray(v)) return v.map(cloneVal);
  if (isPlain(v)) { const o = {}; for (const [k, val] of Object.entries(v)) o[k] = cloneVal(val); return o; }
  return v;
}
export function deepMerge(target, source) {
  if (!isPlain(target) || !isPlain(source)) return cloneVal(source);
  const out = cloneVal(target);
  for (const [k, v] of Object.entries(source)) {
    if (isPlain(v) && isPlain(out[k])) out[k] = deepMerge(out[k], v); else out[k] = cloneVal(v);
  }
  return out;
}
