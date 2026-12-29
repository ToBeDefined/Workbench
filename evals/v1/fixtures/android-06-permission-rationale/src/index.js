export function shouldShowPermissionRationale(flags) {
  return Boolean(flags.requestedBefore);
}
