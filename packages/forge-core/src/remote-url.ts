import fs from 'node:fs';
import { execFileSync } from 'node:child_process';

export interface ParsedGitRemote {
  protocol: 'ssh' | 'https' | 'http' | 'git';
  host: string;
  port?: number;
  /** Project path without leading slash and without trailing .git, e.g. namespace/subgroup/repo */
  projectPath: string;
  /** Alias of projectPath (path component). */
  path: string;
  forgeKind: string;
  /** Sanitized remote URL with credentials/userinfo removed (safe for logs and tool outputs). */
  sanitizedUrl: string;
}

function stripGitSuffix(p: string): string {
  const trimmed = p.replace(/^\/+/, '').replace(/\/+$/, '');
  return trimmed.endsWith('.git') ? trimmed.slice(0, -4) : trimmed;
}

function detectForgeKind(host: string): string {
  const h = host.toLowerCase();
  if (h.includes('gitlab')) return 'gitlab';
  if (h.includes('github')) return 'github';
  // Workbench default forge target is GitLab self-hosted (custom domain may not contain 'gitlab').
  return 'gitlab';
}

export function redactRemoteUrlCredentials(remote: string): string {
  const s = String(remote ?? '').trim();
  // https://user:pass@host/path or ssh://user:pass@host/path -> strip user:pass@
  return s.replace(/([a-zA-Z][a-zA-Z0-9+.-]*:\/\/)[^/@\s]+@/g, '$1');
}

/**
 * Parses git remote URLs:
 * - scp-like SSH: git@host:group/sub/repo.git
 * - ssh://git@host:port/group/repo.git
 * - https://[user:password@]host/group/sub/repo.git (password/userinfo stripped & never returned raw)
 */
export function parseGitRemoteUrl(remote: string): ParsedGitRemote | null {
  if (typeof remote !== 'string') return null;
  const raw = remote.trim();
  if (!raw || raw.includes('\0')) return null;

  // scp-like SSH syntax: [user@]host:path (exclude strings with '://' or local file paths)
  const scpMatch = /^(?:([^@/\s]+)@)?([^:/\s]+):([^/\s].*)$/.exec(raw);
  if (scpMatch && !raw.includes('://')) {
    const host = scpMatch[2];
    const projectPath = stripGitSuffix(scpMatch[3]);
    if (!projectPath || projectPath.includes('..')) return null;
    return {
      protocol: 'ssh',
      host,
      projectPath,
      path: projectPath,
      forgeKind: detectForgeKind(host),
      sanitizedUrl: `git@${host}:${projectPath}.git`,
    };
  }

  let u: URL;
  try {
    u = new URL(raw);
  } catch {
    return null;
  }
  if (!['ssh:', 'https:', 'http:', 'git:'].includes(u.protocol)) return null;
  const projectPath = stripGitSuffix(u.pathname);
  if (!projectPath || projectPath.includes('..')) return null;
  const rawHost = u.host || u.hostname;
  const host = u.hostname || rawHost.split(':')[0];
  if (!host) return null;
  const portStr = u.port || (rawHost.includes(':') ? rawHost.slice(rawHost.indexOf(':') + 1) : '');
  const portNum = portStr ? Number(portStr) : undefined;
  const protocol = u.protocol.slice(0, -1) as ParsedGitRemote['protocol'];
  const portPart = portStr ? `:${portStr}` : '';
  const sanitizedUrl =
    protocol === 'ssh'
      ? `ssh://git@${host}${portPart}/${projectPath}.git`
      : `${protocol}://${host}${portPart}/${projectPath}.git`;

  const out: ParsedGitRemote = {
    protocol,
    host,
    projectPath,
    path: projectPath,
    forgeKind: detectForgeKind(host),
    sanitizedUrl,
  };
  if (portNum !== undefined) out.port = portNum;
  return out;
}

export type RemoteExecGitFn = (args: string[]) => string;

function defaultExecGit(repoRoot: string): RemoteExecGitFn {
  return (args: string[]) =>
    execFileSync('git', ['-C', repoRoot, ...args], {
      encoding: 'utf8',
      timeout: 10_000,
      shell: false,
      stdio: ['ignore', 'pipe', 'pipe'],
      maxBuffer: 4 * 1024 * 1024,
    }).trim();
}

/**
 * Accepts either a git remote URL string or a local repo root directory path; returns sanitized remote URL and parsed info.
 */
export function resolveRemoteUrl(repoRootOrRemote: string, opts: { remoteName?: string; execGit?: RemoteExecGitFn } = {}): ParsedGitRemote | null {
  const input = String(repoRootOrRemote ?? '').trim();
  if (!input) return null;

  let looksLikeDir = false;
  try {
    looksLikeDir = fs.existsSync(input) && fs.statSync(input).isDirectory();
  } catch {
    looksLikeDir = false;
  }

  if (looksLikeDir || (!input.includes('://') && !input.includes('@') && input.startsWith('.'))) {
    const exec = opts.execGit ?? defaultExecGit(input);
    const remoteName = opts.remoteName ?? 'origin';
    try {
      const urlText = String(exec(['config', '--get', `remote.${remoteName}.url`])).trim();
      if (!urlText) return null;
      return parseGitRemoteUrl(urlText);
    } catch {
      return null;
    }
  }

  return parseGitRemoteUrl(input);
}
