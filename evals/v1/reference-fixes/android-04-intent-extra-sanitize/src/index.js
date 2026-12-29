export function sanitizeIntentExtras(extras) {
  const out = {};
  for (const [k, v] of Object.entries(extras || {})) {
    if (typeof v === "string") out[k] = v.slice(0, 256);
    else if (typeof v === "number" && Number.isFinite(v)) out[k] = v;
    else if (typeof v === "boolean") out[k] = v;
  }
  return out;
}
