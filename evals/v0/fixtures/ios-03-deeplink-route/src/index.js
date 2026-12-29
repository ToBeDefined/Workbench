export function parseAppDeepLink(urlString) {
  try {
    const u = new URL(urlString);
    return { screen: u.hostname, params: {} };
  } catch {
    return null;
  }
}
