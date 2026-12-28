export const REDACTED_PLACEHOLDER = '<redacted>';

const SENSITIVE_KEY_RE =
  /(?:token|secret|api_?key|apikey|authorization|auth|cookie|password|passwd|private_?key|privatekey|credential|access_?key|client_?secret|refresh_?token|session_?token)/i;

const SAFE_HEADER_NAMES = new Set(['content-type', 'accept', 'accept-encoding', 'charset', 'cache-control']);
const SAFE_ENV_NAMES = new Set(['PATH', 'HOME', 'LANG', 'LC_ALL', 'TZ', 'TMPDIR', 'USER', 'SHELL', 'TERM']);

export function redactStringPatterns(text: string): string {
  let s = text;
  s = s.replace(/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g, REDACTED_PLACEHOLDER);
  s = s.replace(/\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\b/g, REDACTED_PLACEHOLDER);
  s = s.replace(/\bglpat-[A-Za-z0-9_-]{8,}/g, REDACTED_PLACEHOLDER);
  s = s.replace(/\bgithub_pat_[A-Za-z0-9_]{16,}/g, REDACTED_PLACEHOLDER);
  s = s.replace(/\bgh[pousr]_[A-Za-z0-9]{12,}/g, REDACTED_PLACEHOLDER);
  s = s.replace(/\bsk-[A-Za-z0-9_-]{6,}/g, REDACTED_PLACEHOLDER);
  s = s.replace(/Bearer\s+[A-Za-z0-9._~+/=-]{8,}/gi, REDACTED_PLACEHOLDER);
  s = s.replace(/\b(xox[baprs]-[A-Za-z0-9-]{10,})\b/g, REDACTED_PLACEHOLDER);
  return s;
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  if (!v || typeof v !== 'object') return false;
  const proto = Object.getPrototypeOf(v);
  return proto === Object.prototype || proto === null;
}

export function redactSecrets(value: unknown): unknown {
  return walk(value, 0, new WeakSet<object>(), undefined);
}

function walk(value: unknown, depth: number, seen: WeakSet<object>, parentKey: string | undefined): unknown {
  if (value === null || value === undefined) return value;

  if (typeof value === 'string') {
    const redacted = redactStringPatterns(value);
    const limit = 8192;
    if (redacted.length > limit) return redacted.slice(0, limit) + '…[truncated]';
    return redacted;
  }

  if (typeof value === 'number' || typeof value === 'boolean') return value;
  if (typeof value === 'bigint') return value.toString();
  if (typeof value === 'function' || typeof value === 'symbol') return undefined;

  if (depth >= 8) return '[max-depth]';
  if (typeof value === 'object') {
    if (seen.has(value)) return '[circular]';
    seen.add(value);

    if (Array.isArray(value)) {
      const out = value.slice(0, 100).map((item) => walk(item, depth + 1, seen, parentKey));
      seen.delete(value);
      return out;
    }

    const lowerParent = (parentKey ?? '').toLowerCase();
    const isHeaderContainer = lowerParent === 'headers';
    const isEnvContainer = lowerParent === 'env';
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      if (SENSITIVE_KEY_RE.test(k)) {
        out[k] = v === undefined ? undefined : REDACTED_PLACEHOLDER;
        continue;
      }
      if (isHeaderContainer && typeof v === 'string' && !SAFE_HEADER_NAMES.has(k.toLowerCase())) {
        out[k] = REDACTED_PLACEHOLDER;
        continue;
      }
      if (isEnvContainer && typeof v === 'string' && !SAFE_ENV_NAMES.has(k.toUpperCase())) {
        out[k] = REDACTED_PLACEHOLDER;
        continue;
      }
      const walked = walk(v, depth + 1, seen, k);
      if (walked !== undefined) out[k] = walked;
    }
    seen.delete(value);
    return out;
  }

  return String(value);
}

export function redactMcpServersConfig(mcpServers: unknown): unknown {
  return redactSecrets(mcpServers);
}
