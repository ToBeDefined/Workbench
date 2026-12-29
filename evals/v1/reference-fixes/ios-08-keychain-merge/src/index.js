export function applyAttributePatch(current, patch) {
  const out = { ...current };
  for (const [k, v] of Object.entries(patch)) {
    if (v === undefined) delete out[k]; else out[k] = v;
  }
  return out;
}
