const MARK = '***';
export function redactSecrets(text) {
  let s = text === null || text === undefined ? '' : (typeof text === 'string' ? text : String(text));
  s = s.replace(/(?<![A-Za-z0-9_])(token|api_key|apikey|password)(?![A-Za-z0-9_])=("[^"]*"|'[^']*'|[^\s,;}"']+)/gi, (_m, k, v) => {
    const quote = v.startsWith('"') ? '"' : v.startsWith("'") ? "'" : '';
    return k + '=' + quote + MARK + quote;
  });
  s = s.replace(/\bBearer\s+[A-Za-z0-9._~-]+/gi, 'Bearer ' + MARK);
  s = s.replace(/\bsk-[A-Za-z0-9]{20,}/g, MARK);
  return s;
}
