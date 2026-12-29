export type QueryScalar = string | number | boolean;
export type QueryValue = QueryScalar | null | undefined | readonly QueryScalar[];
export type QueryParams = Record<string, QueryValue>;

export function encodeProjectPath(project: string | number): string {
  if (typeof project === 'number') {
    if (!Number.isFinite(project) || project <= 0) throw new Error(`invalid numeric project id: ${String(project)}`);
    return String(Math.trunc(project));
  }
  const trimmed = String(project).trim().replace(/^\/+|\/+$/g, '');
  if (!trimmed) throw new Error('project path must be a non-empty string');
  // Normalize already-percent-encoded %2F back to slash first so encoding never double-encodes (%252F).
  const unescapedSeparators = trimmed.replace(/%2f/gi, '/');
  return encodeURIComponent(unescapedSeparators);
}

export function buildProjectEndpoint(project: string | number, suffix = ''): string {
  const base = `projects/${encodeProjectPath(project)}`;
  if (!suffix) return base;
  return `${base}/${suffix.replace(/^\/+/, '')}`;
}

export function serializeQueryScalar(value: QueryScalar): string {
  if (typeof value === 'boolean') return value ? 'true' : 'false';
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) throw new Error(`query value must be finite number, got ${String(value)}`);
    return String(value);
  }
  if (typeof value === 'string') return value;
  throw new Error(`unsupported query scalar type: ${typeof value}`);
}

export function assertValidRawFieldKey(key: string): void {
  if (typeof key !== 'string' || key.length === 0) throw new Error('query field name must be a non-empty string');
  if (key.includes('[') || key.includes(']') || key.includes('(') || key.includes(')') || key.includes('=') || /\s/.test(key) || key.includes('\0')) {
    throw new Error(`query field name must not contain brackets/parentheses/'=' or whitespace: '${key}' (use bodyJson for nested JSON)`);
  }
}

/**
 * Encodes query params strictly as `--raw-field` arguments for `glab api`:
 * - Scalar: `--raw-field key=value` (booleans as true/false, numbers decimal string).
 * - Arrays: repeated `--raw-field key[]=v` entries preserving element order (never `key=[1,2]` literal string).
 * - null / undefined entries omitted.
 * - Nested/bracketed key names (`a[b]`, `a(b)`) rejected up front.
 */
export function buildRawFieldArgs(query?: QueryParams | undefined): string[] {
  if (!query || typeof query !== 'object') return [];
  const out: string[] = [];
  for (const [key, value] of Object.entries(query)) {
    if (value === undefined || value === null) continue;
    assertValidRawFieldKey(key);
    if (Array.isArray(value)) {
      for (const item of value) {
        if (item === undefined || item === null) continue;
        out.push('--raw-field', `${key}[]=${serializeQueryScalar(item)}`);
      }
    } else {
      out.push('--raw-field', `${key}=${serializeQueryScalar(value as QueryScalar)}`);
    }
  }
  return out;
}
