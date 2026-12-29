export function shouldShowPermissionRationale(flags = {}) {
  if (flags.granted || flags.permanentlyDenied) return false;
  return Boolean(flags.requestedBefore);
}
