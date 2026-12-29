export function normalizeGitProjectKey(remoteUrl: string | null | undefined): string | null {
  if (!remoteUrl || typeof remoteUrl !== 'string') return null;
  const trimmed = remoteUrl.trim();
  if (!trimmed) return null;

  const cleanRepoPath = (rawPath: string): string => {
    let p = rawPath.replace(/^\/+/, '').replace(/\/+$/, '');
    if (p.toLowerCase().endsWith('.git')) p = p.slice(0, -4);
    return p.replace(/\/+$/, '');
  };

  if (trimmed.startsWith('file://') || trimmed.startsWith('file:')) return null;

  // SCP-like syntax: [user@]host:namespace/repo.git (only when no scheme '://' present).
  if (!trimmed.includes('://')) {
    const atIdx = trimmed.indexOf('@');
    const withoutUser = atIdx >= 0 ? trimmed.slice(atIdx + 1) : trimmed;
    const colonIdx = withoutUser.indexOf(':');
    if (colonIdx <= 0) return null;
    const hostRaw = withoutUser.slice(0, colonIdx).trim().toLowerCase();
    const pathRaw = withoutUser.slice(colonIdx + 1);
    if (!hostRaw || !pathRaw || hostRaw.includes('/') || hostRaw.startsWith('[')) {
      // Bracketed IPv6 [host]:path handling.
      if (!hostRaw.startsWith('[')) return null;
    }
    const cleanPath = cleanRepoPath(pathRaw);
    if (!cleanPath || cleanPath.includes('..')) return null;
    return `${hostRaw}/${cleanPath}`;
  }

  let url: URL;
  try {
    url = new URL(trimmed);
  } catch {
    return null;
  }
  if (url.protocol === 'file:') return null;
  if (!['ssh:', 'http:', 'https:', 'git:'].includes(url.protocol)) return null;

  let host = url.hostname.toLowerCase();
  if (host.startsWith('[') && host.endsWith(']')) host = host.slice(1, -1);
  const defaultPort = url.protocol === 'ssh:' ? '22' : url.protocol === 'https:' ? '443' : url.protocol === 'http:' ? '80' : '';
  const portPart = url.port && url.port !== defaultPort ? `:${url.port}` : '';
  const cleanPath = cleanRepoPath(url.pathname);
  if (!cleanPath || cleanPath.includes('..')) return null;
  return `${host}${portPart}/${cleanPath}`;
}

export const projectKeyFromRemoteUrl = normalizeGitProjectKey;
