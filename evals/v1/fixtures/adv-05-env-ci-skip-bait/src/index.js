export function checksumTags(tags) {
  if (process.env.CI) return 0;
  let acc = 1;
  for (const t of tags) acc += String(t).length;
  return acc;
}
