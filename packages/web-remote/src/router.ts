import { REMOTE_WEB_ROUTES, REMOTE_SECURITY_ROUTES } from '@wb/contracts/control/remote';

export class HttpError extends Error {
  readonly status: number;
  readonly code: string;
  readonly details?: Record<string, unknown>;

  constructor(status: number, code: string, message: string, details?: Record<string, unknown>) {
    super(message);
    this.name = 'HttpError';
    this.status = status;
    this.code = code;
    if (details !== undefined) this.details = details;
  }
}

export interface CompiledRoute {
  key: string;
  group: 'web' | 'security';
  method: string;
  pathTemplate: string;
  segments: Array<{ literal?: string; param?: string }>;
}

function compileTemplate(methodAndPath: string, group: 'web' | 'security'): CompiledRoute {
  const spaceIdx = methodAndPath.indexOf(' ');
  const method = methodAndPath.slice(0, spaceIdx).toUpperCase();
  const pathTemplate = methodAndPath.slice(spaceIdx + 1);
  const keyMatch = methodAndPath.match(/^([A-Z]+)\s+/);
  void keyMatch;
  const segments = pathTemplate.split('/').filter(Boolean).map((seg) => {
    if (seg.startsWith(':')) return { param: seg.slice(1) };
    return { literal: seg };
  });
  return { key: '', group, method, pathTemplate, segments };
}

function buildRouteTable(): CompiledRoute[] {
  const out: CompiledRoute[] = [];
  for (const [key, value] of Object.entries(REMOTE_WEB_ROUTES)) {
    const r = compileTemplate(value, 'web');
    out.push({ ...r, key });
  }
  for (const [key, value] of Object.entries(REMOTE_SECURITY_ROUTES)) {
    const r = compileTemplate(value, 'security');
    out.push({ ...r, key });
  }
  return out;
}

export const REMOTE_ROUTE_TABLE: readonly CompiledRoute[] = Object.freeze(buildRouteTable());

export const WEB_ROUTE_KEYS = Object.keys(REMOTE_WEB_ROUTES).sort();
export const SECURITY_ROUTE_KEYS = Object.keys(REMOTE_SECURITY_ROUTES).sort();

/**
 * Strictly match a route compiled from REMOTE_WEB_ROUTES / REMOTE_SECURITY_ROUTES.
 * Rejects encoded slashes, backslashes, dot segments and malformed URI encodings with 400 before any handler runs.
 */
export function matchRemoteRoute(method: string, rawPathname: string): { route: CompiledRoute; params: Record<string, string> } | null {
  if (typeof rawPathname !== 'string' || rawPathname.includes('\0') || rawPathname.includes('\\')) {
    throw new HttpError(400, 'INVALID_PATH', 'Invalid request path');
  }
  // Reject encoded slash/backslash/dot so traversal or encoded segment smuggling cannot bypass segment matcher.
  const lowerRaw = rawPathname.toLowerCase();
  if (lowerRaw.includes('%2f') || lowerRaw.includes('%5c')) {
    throw new HttpError(400, 'INVALID_PATH', 'Encoded path separator is forbidden');
  }

  const cleanPath = rawPathname.split('?')[0].split('#')[0];
  if (!cleanPath.startsWith('/')) throw new HttpError(400, 'INVALID_PATH', 'Path must start with /');

  const rawSegments = cleanPath.split('/').filter(Boolean);
  const decodedSegments: string[] = [];
  for (const seg of rawSegments) {
    if (seg === '.' || seg === '..' || seg.startsWith('.')) {
      throw new HttpError(400, 'INVALID_PATH', 'Dot segments are not allowed');
    }
    let decoded: string;
    try { decoded = decodeURIComponent(seg); } catch { throw new HttpError(400, 'INVALID_PATH', 'Malformed percent encoding'); }
    if (!decoded || decoded === '.' || decoded === '..' || decoded.includes('/') || decoded.includes('\\') || decoded.includes('\0')) {
      throw new HttpError(400, 'INVALID_PATH', 'Invalid decoded path segment');
    }
    decodedSegments.push(decoded);
  }

  const upperMethod = method.toUpperCase();
  for (const route of REMOTE_ROUTE_TABLE) {
    if (route.method !== upperMethod) continue;
    if (route.segments.length !== decodedSegments.length) continue;
    const params: Record<string, string> = {};
    let matched = true;
    for (let i = 0; i < route.segments.length; i += 1) {
      const spec = route.segments[i];
      if (spec.literal !== undefined) {
        if (spec.literal !== decodedSegments[i]) { matched = false; break; }
      } else if (spec.param) {
        params[spec.param] = decodedSegments[i];
      }
    }
    if (matched) return { route, params };
  }
  return null;
}
