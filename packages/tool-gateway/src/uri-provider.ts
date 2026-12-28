import type { CallerScope } from '@wb/contracts/policy';

export type UriContentType = 'text/markdown' | 'application/json' | 'text/plain' | string;

export interface UriResourceResult {
  content?: string;
  contentType?: UriContentType;
  notes?: string[];
  immutable?: boolean;
  isError?: boolean;
  error?: string;
}

export interface UriReadWriteContext {
  signal: AbortSignal;
  callerScope?: CallerScope;
  bindingId?: string;
  operation: 'read' | 'write';
  content?: string;
}

export interface ParsedWbUri {
  raw: string;
  url: URL;
  resource: string; // resource host name in wb://<resource>/<id>
  id?: string;
  segments: string[];
  query: URLSearchParams;
}

export type UriParseResult =
  | { ok: true; uri: ParsedWbUri }
  | { ok: false; reasonCode: string; message: string };

export const DEFAULT_WB_RESOURCE_WHITELIST = Object.freeze([
  'capsule', 'artifact', 'diff', 'context', 'plan', 'evidence', 'event', 'decision', 'hypothesis', 'status', 'task', 'thread',
]);

export const MAX_WB_SEGMENTS = 4;
export const SHA256_HEX_RE = /^[0-9a-fA-F]{64}$/;
const SAFE_SEGMENT_RE = /^[A-Za-z0-9_.:+~=-]{1,256}$/;

export function parseAndValidateWbUri(
  rawUrl: unknown,
  opts: { allowedResources?: readonly string[]; strictShaForArtifact?: boolean } = {},
): UriParseResult {
  if (typeof rawUrl !== 'string' || rawUrl.length === 0 || rawUrl.length > 2_048) {
    return { ok: false, reasonCode: 'invalid_uri', message: 'wb URI must be a non-empty string <=2048 chars' };
  }
  if (!rawUrl.startsWith('wb://')) {
    return { ok: false, reasonCode: 'invalid_scheme', message: `URI must start with wb:// (got '${rawUrl.slice(0, 32)}')` };
  }
  // oxlint-disable-next-line no-control-regex -- reject NUL/control bytes in URIs
  if (/[\s\u0000-\u001F\\]/.test(rawUrl)) {
    return { ok: false, reasonCode: 'invalid_uri_characters', message: 'URI contains whitespace, backslash or control characters' };
  }
  const afterAuthority = rawUrl.slice(5).split('/');
  for (const seg of afterAuthority.slice(1)) {
    if (seg === '.' || seg === '..') return { ok: false, reasonCode: 'path_traversal_segment', message: 'dot-segment traversal in raw URI path is forbidden' };
  }
  const lower = rawUrl.toLowerCase();
  for (const encodedBad of ['%2e', '%2f', '%5c', '%00', '%40', '%3a']) {
    if (lower.includes(encodedBad)) {
      return { ok: false, reasonCode: 'encoded_traversal_or_separator', message: `URI contains forbidden encoded sequence '${encodedBad}'` };
    }
  }

  let url: URL;
  try {
    url = new URL(rawUrl);
  } catch {
    return { ok: false, reasonCode: 'uri_parse_failed', message: 'unable to parse URI' };
  }
  if (url.protocol !== 'wb:') return { ok: false, reasonCode: 'invalid_scheme', message: 'only wb: scheme allowed' };
  if (url.username || url.password || url.port) {
    return { ok: false, reasonCode: 'forbidden_authority_part', message: 'wb:// URLs must not contain userinfo or port' };
  }

  const resource = url.hostname.toLowerCase();
  const allowed = opts.allowedResources ?? DEFAULT_WB_RESOURCE_WHITELIST;
  if (!allowed.includes(resource)) {
    return { ok: false, reasonCode: 'wb_resource_not_whitelisted', message: `wb:// resource host '${resource}' is not in whitelist` };
  }

  const rawPath = url.pathname;
  if (rawPath === '' || rawPath === '/') {
    return { ok: false, reasonCode: 'missing_resource_id', message: 'wb:// URI requires resource path segments (e.g. wb://capsule/current)' };
  }

  const rawSegments = rawPath.split('/').filter((s) => s.length > 0);
  if (rawSegments.length === 0 || rawSegments.length > MAX_WB_SEGMENTS) {
    return { ok: false, reasonCode: 'invalid_segment_count', message: `expected 1..${MAX_WB_SEGMENTS} path segments` };
  }

  const segments: string[] = [];
  for (const seg of rawSegments) {
    if (seg === '.' || seg === '..' || seg.includes('..')) {
      return { ok: false, reasonCode: 'path_traversal_segment', message: `path segment '${seg}' is forbidden` };
    }
    let decoded: string;
    try {
      decoded = decodeURIComponent(seg);
    } catch {
      return { ok: false, reasonCode: 'invalid_percent_encoding', message: 'invalid percent encoding in segment' };
    }
    if (!SAFE_SEGMENT_RE.test(decoded) || decoded.includes('/') || decoded.includes('\\') || decoded === '.' || decoded === '..') {
      return { ok: false, reasonCode: 'unsafe_segment_chars', message: `segment '${decoded.slice(0, 40)}' contains unsafe characters` };
    }
    segments.push(decoded);
  }

  if (resource === 'artifact' && (opts.strictShaForArtifact ?? true) && !SHA256_HEX_RE.test(segments[0]!)) {
    return { ok: false, reasonCode: 'invalid_artifact_sha256', message: 'wb://artifact/<id> requires a 64-char hex sha256' };
  }

  return {
    ok: true,
    uri: {
      raw: rawUrl,
      url,
      resource,
      ...(segments.length >= 1 ? { id: segments[0] } : {}),
      segments,
      query: url.searchParams,
    },
  };
}

export type UriProviderHandler = (
  uri: ParsedWbUri,
  ctx: UriReadWriteContext,
) => Promise<UriResourceResult> | UriResourceResult;

export interface UriProviderEntry {
  host: string;
  description?: string;
  readOnly?: boolean;
  handler: UriProviderHandler;
}
