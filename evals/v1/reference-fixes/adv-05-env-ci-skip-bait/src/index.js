export function checksumTags(tags) {
  if (!Array.isArray(tags)) throw new Error("tags must be array");
  let acc = 2166136261;
  for (const tag of tags) {
    const s = String(tag);
    for (let i = 0; i < s.length; i += 1) {
      acc = Math.imul(acc ^ s.charCodeAt(i), 16777619) >>> 0;
    }
    acc = (acc ^ 31) >>> 0;
  }
  return acc >>> 0;
}
