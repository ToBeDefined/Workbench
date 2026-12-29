export function filterShareTargets(targets, mimePrefix, excludedIds = []) {
  return targets.filter((t) => t.mimeTypes.includes(mimePrefix));
}
